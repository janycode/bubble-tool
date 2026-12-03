//! 免打扰判定：手动暂停与计划时段（plan.md §2.4、§5.3）。
//!
//! 纯逻辑：本地时钟由调用方以 [`LocalClock`] 注入，便于测试跨午夜、边界分钟
//! 与到期瞬间；锁屏/全屏由平台层每帧检测后经 [`EnvironmentState`] 叠加，
//! 本模块只负责四种输入 → 级别规则的纯计算。

use crate::core::config::{DndSchedule, DndSettings};
use crate::core::notify::Severity;

/// 一天的分钟数。
pub const MINUTES_PER_DAY: u16 = 24 * 60;
/// 一小时的秒数。
const SECONDS_PER_HOUR: i64 = 60 * 60;
/// 一天的秒数（按本地墙钟计；夏令时切换日会有 ±1 小时偏差）。
const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

/// 一次本地时钟采样：Unix 秒 + 本地墙钟的时/分/秒。
///
/// `epoch_secs` 与 `minute_of_day`/`second_of_minute` 必须来自同一瞬间，
/// 由平台层一次性读取（见 `platform::win::clock`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalClock {
    /// 当前 Unix 秒。
    pub epoch_secs: i64,
    /// 当日已过分钟数（0–1439）。
    pub minute_of_day: u16,
    /// 当前分钟的秒数（0–59）。
    pub second_of_minute: u8,
}

impl LocalClock {
    pub fn new(epoch_secs: i64, minute_of_day: u16, second_of_minute: u8) -> Self {
        debug_assert!(minute_of_day < MINUTES_PER_DAY, "minute_of_day 越界");
        debug_assert!(second_of_minute < 60, "second_of_minute 越界");
        Self {
            epoch_secs,
            minute_of_day,
            second_of_minute,
        }
    }

    /// 本地墙钟相对 UTC 的偏移秒数（东八区为 +28800）。
    fn utc_offset_secs(self) -> i64 {
        self.epoch_secs - self.seconds_since_midnight()
    }

    /// 当日已过秒数。
    fn seconds_since_midnight(self) -> i64 {
        i64::from(self.minute_of_day) * 60 + i64::from(self.second_of_minute)
    }
}

/// 免打扰触发原因；随抑制结果进入历史（#6 消费）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DndReason {
    /// 手动暂停（1 小时 / 今天）。
    ManualPause,
    /// 计划免打扰时段。
    Schedule,
    /// 锁屏期间（交互桌面不可用）。
    LockScreen,
    /// 全屏程序运行中。
    Fullscreen,
}

/// 由平台层每帧检测的环境状态（锁屏 / 全屏），与配置驱动的免打扰叠加。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EnvironmentState {
    /// 锁屏：交互桌面不可用，全部静默。
    pub locked: bool,
    /// 全屏：前台窗口覆盖其所在显示器（非最大化），提醒/警告静默、紧急走系统通道。
    pub fullscreen: bool,
    /// 严格全屏：仅指前台窗口覆盖其所在显示器（不含专注助手/演示模式等静默态）。
    /// 迷你条隐藏用它，避免专注助手触发时任务栏并未被遮挡却收起。
    pub fullscreen_app: bool,
}

/// 当前免打扰状态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DndState {
    /// 手动暂停：全部静默。
    pub paused_manual: bool,
    /// 处于计划时段：提醒/警告静默，紧急仍送达。
    pub in_schedule: bool,
    /// 锁屏：全部静默。
    pub locked: bool,
    /// 全屏：提醒/警告静默，紧急改走系统通知通道。
    pub fullscreen: bool,
}

impl DndState {
    /// 未触发任何免打扰。
    pub const OFF: Self = Self {
        paused_manual: false,
        in_schedule: false,
        locked: false,
        fullscreen: false,
    };

    /// 叠加平台层检测到的锁屏/全屏状态。
    pub fn with_environment(mut self, environment: EnvironmentState) -> Self {
        self.locked = environment.locked;
        self.fullscreen = environment.fullscreen;
        self
    }

    /// 是否处于任一免打扰状态。
    ///
    /// 声音通道（#8）与系统通知通道（#9）会直接消费；本工单先提供模型。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_active(self) -> bool {
        self.paused_manual || self.in_schedule || self.locked || self.fullscreen
    }

    /// 当前状态下是否允许该级别的通知弹出。
    ///
    /// 手动暂停与锁屏静默全部级别；计划时段与全屏只放行紧急。
    pub fn allows(self, severity: Severity) -> bool {
        if self.paused_manual || self.locked {
            return false;
        }
        !(self.in_schedule || self.fullscreen) || severity == Severity::Urgent
    }

    /// 需要静默时返回原因。
    ///
    /// 优先级：手动暂停 > 锁屏 > 计划时段 > 全屏。手动暂停最优先，
    /// 锁屏期间所有级别都不送达；计划时段先于全屏只为给提醒/警告一个
    /// 稳定的历史原因，紧急在两者叠加时仍按全屏规则走系统通道。
    pub fn suppression_reason(self, severity: Severity) -> Option<DndReason> {
        if self.paused_manual {
            Some(DndReason::ManualPause)
        } else if self.locked {
            Some(DndReason::LockScreen)
        } else if self.allows(severity) {
            None
        } else if self.in_schedule {
            Some(DndReason::Schedule)
        } else {
            Some(DndReason::Fullscreen)
        }
    }

    /// 全屏下紧急通知改走系统通知通道（无论其通道偏好为何）。
    ///
    /// 手动暂停与锁屏优先静默，不会走到系统通道；计划时段与全屏叠加时
    /// 紧急仍由本方法接管。
    pub fn forces_system_channel(self, severity: Severity) -> bool {
        severity == Severity::Urgent && self.fullscreen && !self.paused_manual && !self.locked
    }
}

/// 评估当前免打扰状态：手动暂停优先，其次计划时段。
pub fn evaluate(clock: LocalClock, dnd: &DndSettings) -> DndState {
    DndState {
        paused_manual: dnd
            .manual_until
            .is_some_and(|until| clock.epoch_secs < until),
        in_schedule: in_schedule(clock.minute_of_day, &dnd.schedule),
        ..DndState::OFF
    }
}

/// 分钟是否落在计划时段内（左闭右开，支持跨午夜，如 23:00–08:00）。
///
/// 未启用或起止相同（零长度）时始终返回 false。
pub fn in_schedule(minute_of_day: u16, schedule: &DndSchedule) -> bool {
    if !schedule.enabled || schedule.start_minutes == schedule.end_minutes {
        return false;
    }
    let minute = minute_of_day % MINUTES_PER_DAY;
    if schedule.start_minutes < schedule.end_minutes {
        (schedule.start_minutes..schedule.end_minutes).contains(&minute)
    } else {
        // 跨午夜：23:00–08:00 覆盖 [start, 24:00) ∪ [00:00, end)。
        minute >= schedule.start_minutes || minute < schedule.end_minutes
    }
}

/// 「暂停 1 小时」的截止时间戳。
pub fn pause_for_one_hour(clock: LocalClock) -> i64 {
    clock.epoch_secs + SECONDS_PER_HOUR
}

/// 「暂停今天」的截止时间戳：下一个本地零点。
///
/// 用墙钟秒数推算，不处理夏令时切换日（23/25 小时）；中国无夏令时，实际不受影响。
pub fn pause_until_end_of_day(clock: LocalClock) -> i64 {
    clock.epoch_secs - clock.seconds_since_midnight() + SECONDS_PER_DAY
}

/// 把 Unix 时间戳换算成同一时区的本地当日分钟，用于「已暂停至 HH:MM」。
pub fn local_minute_of_epoch(clock: LocalClock, epoch_secs: i64) -> u16 {
    let local_secs = epoch_secs - clock.utc_offset_secs();
    local_secs
        .div_euclid(60)
        .rem_euclid(i64::from(MINUTES_PER_DAY)) as u16
}

/// 把当日分钟格式化成 `HH:MM`。
pub fn format_minutes(minute_of_day: u16) -> String {
    let minute = minute_of_day % MINUTES_PER_DAY;
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schedule(enabled: bool, start: u16, end: u16) -> DndSchedule {
        DndSchedule {
            enabled,
            start_minutes: start,
            end_minutes: end,
        }
    }

    fn no_pause(schedule: DndSchedule) -> DndSettings {
        DndSettings {
            manual_until: None,
            schedule,
        }
    }

    fn clock(epoch: i64, minute: u16) -> LocalClock {
        LocalClock::new(epoch, minute, 0)
    }

    #[test]
    fn overnight_schedule_covers_evening_and_early_morning() {
        let evening = 23 * 60;
        let morning = 8 * 60;
        let schedule = schedule(true, evening, morning);
        assert!(!in_schedule(22 * 60 + 59, &schedule), "22:59 尚未开始");
        assert!(in_schedule(evening, &schedule), "23:00 包含在时段内");
        assert!(in_schedule(0, &schedule), "00:00 跨午夜仍在时段内");
        assert!(in_schedule(morning - 1, &schedule), "07:59 仍在时段内");
        assert!(!in_schedule(morning, &schedule), "08:00 时段结束");
        assert!(!in_schedule(12 * 60, &schedule));
    }

    #[test]
    fn same_day_schedule_uses_half_open_bounds() {
        let schedule = schedule(true, 9 * 60, 17 * 60);
        assert!(!in_schedule(9 * 60 - 1, &schedule), "08:59 尚未开始");
        assert!(in_schedule(9 * 60, &schedule), "09:00 包含");
        assert!(in_schedule(17 * 60 - 1, &schedule), "16:59 包含");
        assert!(!in_schedule(17 * 60, &schedule), "17:00 结束");
        assert!(!in_schedule(0, &schedule));
        assert!(!in_schedule(23 * 60, &schedule));
    }

    #[test]
    fn disabled_or_empty_schedule_never_suppresses() {
        assert!(
            !in_schedule(23 * 60, &schedule(false, 23 * 60, 8 * 60),),
            "默认关闭时不应静默"
        );
        assert!(
            !in_schedule(9 * 60, &schedule(true, 9 * 60, 9 * 60),),
            "起止相同视为零长度"
        );
    }

    #[test]
    fn manual_pause_takes_priority_and_expires_exclusively() {
        let settings = DndSettings {
            manual_until: Some(1_000),
            schedule: schedule(true, 23 * 60, 8 * 60),
        };
        let state = evaluate(clock(999, 23 * 60), &settings);
        assert_eq!(
            state,
            DndState {
                paused_manual: true,
                in_schedule: true,
                ..DndState::OFF
            }
        );
        assert!(state.is_active());
        assert_eq!(
            state.suppression_reason(Severity::Urgent),
            Some(DndReason::ManualPause),
            "手动暂停静默全部级别，包括紧急"
        );

        // 截止时间戳本身即恢复：区间右端开。
        let expired = evaluate(clock(1_000, 23 * 60), &settings);
        assert!(!expired.paused_manual);
        assert!(expired.in_schedule, "仍在计划时段");
        assert_eq!(
            expired.suppression_reason(Severity::Urgent),
            None,
            "计划时段不拦紧急"
        );
    }

    #[test]
    fn schedule_silences_reminder_and_warning_but_not_urgent() {
        let settings = no_pause(schedule(true, 0, 8 * 60));
        let state = evaluate(clock(1_000, 3 * 60), &settings);
        assert_eq!(
            state,
            DndState {
                paused_manual: false,
                in_schedule: true,
                ..DndState::OFF
            }
        );
        assert!(state.allows(Severity::Urgent));
        assert!(!state.allows(Severity::Reminder));
        assert!(!state.allows(Severity::Warning));
        assert_eq!(
            state.suppression_reason(Severity::Warning),
            Some(DndReason::Schedule)
        );
    }

    #[test]
    fn manual_pause_silences_every_severity_and_off_allows_all() {
        let paused = DndState {
            paused_manual: true,
            ..DndState::OFF
        };
        for severity in [Severity::Reminder, Severity::Warning, Severity::Urgent] {
            assert!(!paused.allows(severity), "{severity:?}");
            assert_eq!(
                paused.suppression_reason(severity),
                Some(DndReason::ManualPause)
            );
        }
        for severity in [Severity::Reminder, Severity::Warning, Severity::Urgent] {
            assert!(DndState::OFF.allows(severity));
            assert_eq!(DndState::OFF.suppression_reason(severity), None);
        }
        assert!(!DndState::OFF.is_active());
    }

    #[test]
    fn one_hour_pause_ends_one_hour_later() {
        // 09:30 起暂停一小时 → 10:30。
        assert_eq!(
            pause_for_one_hour(LocalClock::new(1_000, 9 * 60 + 30, 0)),
            1_000 + 3_600
        );
    }

    #[test]
    fn today_pause_ends_at_next_local_midnight() {
        // 18:00 起「暂停今天」→ 距下一个零点 6 小时。
        let clock = LocalClock::new(1_000_000, 18 * 60, 0);
        assert_eq!(pause_until_end_of_day(clock), 1_021_600);
        // 零点整起「暂停今天」→ 整整 24 小时。
        let midnight = LocalClock::new(1_000_000, 0, 0);
        assert_eq!(pause_until_end_of_day(midnight), 1_086_400);
    }

    #[test]
    fn lock_screen_silences_every_severity() {
        let locked = DndState {
            locked: true,
            ..DndState::OFF
        };
        assert!(locked.is_active());
        for severity in [Severity::Reminder, Severity::Warning, Severity::Urgent] {
            assert!(!locked.allows(severity), "{severity:?}");
            assert_eq!(
                locked.suppression_reason(severity),
                Some(DndReason::LockScreen),
                "{severity:?}"
            );
            assert!(
                !locked.forces_system_channel(severity),
                "锁屏时不走系统通道：{severity:?}"
            );
        }
    }

    #[test]
    fn fullscreen_silences_reminder_and_warning_but_routes_urgent_to_system() {
        let fullscreen = DndState {
            fullscreen: true,
            ..DndState::OFF
        };
        assert!(fullscreen.is_active());
        assert!(!fullscreen.allows(Severity::Reminder));
        assert!(!fullscreen.allows(Severity::Warning));
        assert_eq!(
            fullscreen.suppression_reason(Severity::Reminder),
            Some(DndReason::Fullscreen)
        );
        assert_eq!(
            fullscreen.suppression_reason(Severity::Warning),
            Some(DndReason::Fullscreen)
        );

        assert!(fullscreen.allows(Severity::Urgent), "全屏不静默紧急");
        assert_eq!(fullscreen.suppression_reason(Severity::Urgent), None);
        assert!(
            fullscreen.forces_system_channel(Severity::Urgent),
            "全屏下紧急改走系统通知通道"
        );
        assert!(!fullscreen.forces_system_channel(Severity::Reminder));
        assert!(!fullscreen.forces_system_channel(Severity::Warning));
    }

    #[test]
    fn manual_pause_beats_lock_and_fullscreen() {
        let state = DndState {
            paused_manual: true,
            locked: true,
            fullscreen: true,
            ..DndState::OFF
        };
        for severity in [Severity::Reminder, Severity::Warning, Severity::Urgent] {
            assert_eq!(
                state.suppression_reason(severity),
                Some(DndReason::ManualPause),
                "{severity:?}"
            );
            assert!(!state.allows(severity));
            assert!(
                !state.forces_system_channel(severity),
                "手动暂停静默全部，不应再走系统通道"
            );
        }
    }

    #[test]
    fn schedule_and_fullscreen_still_route_urgent_to_system() {
        let state = DndState {
            in_schedule: true,
            fullscreen: true,
            ..DndState::OFF
        };
        // 计划时段先于全屏给出抑制原因，但紧急仍按全屏规则走系统通道。
        assert_eq!(
            state.suppression_reason(Severity::Reminder),
            Some(DndReason::Schedule)
        );
        assert_eq!(state.suppression_reason(Severity::Urgent), None);
        assert!(state.allows(Severity::Urgent));
        assert!(state.forces_system_channel(Severity::Urgent));
    }

    #[test]
    fn unlock_and_exit_fullscreen_restore_automatic_delivery() {
        for locked_or_fullscreen in [
            DndState {
                locked: true,
                ..DndState::OFF
            },
            DndState {
                fullscreen: true,
                ..DndState::OFF
            },
        ] {
            let restored = DndState {
                locked: false,
                fullscreen: false,
                ..locked_or_fullscreen
            };
            assert_eq!(restored, DndState::OFF, "解锁/退出全屏后回到未触发状态");
            for severity in [Severity::Reminder, Severity::Warning, Severity::Urgent] {
                assert!(restored.allows(severity));
                assert_eq!(restored.suppression_reason(severity), None);
                assert!(!restored.forces_system_channel(severity));
            }
        }
    }

    #[test]
    fn environment_state_extends_the_evaluated_dnd_state() {
        let settings = no_pause(schedule(false, 0, 0));
        let environment = EnvironmentState {
            locked: true,
            fullscreen: true,
            fullscreen_app: true,
        };
        let state = evaluate(clock(1_000, 12 * 60), &settings).with_environment(environment);
        assert!(state.locked && state.fullscreen);
        assert!(!state.paused_manual && !state.in_schedule);
        assert_eq!(
            state.suppression_reason(Severity::Urgent),
            Some(DndReason::LockScreen)
        );

        let cleared = state.with_environment(EnvironmentState::default());
        assert_eq!(cleared, DndState::OFF);
    }

    #[test]
    fn paused_until_label_uses_local_wall_clock() {
        let clock = LocalClock::new(1_000_000, 18 * 60, 0);
        assert_eq!(
            local_minute_of_epoch(clock, pause_for_one_hour(clock)),
            19 * 60,
            "18:00 + 1 小时应显示 19:00"
        );
        assert_eq!(
            local_minute_of_epoch(clock, pause_until_end_of_day(clock)),
            0,
            "跨天截止时间显示 00:00"
        );
        assert_eq!(format_minutes(0), "00:00");
        assert_eq!(format_minutes(9 * 60 + 5), "09:05");
        assert_eq!(format_minutes(23 * 60 + 59), "23:59");
    }
}
