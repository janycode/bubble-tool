//! 声音引擎：批次合并、静默规则与自定义音效降级（plan.md §2.4、§5.5）。
//!
//! 与平台无关：实际播放收敛到 [`SoundPlayer`]，时钟由调用方以 [`Instant`]
//! 注入；平台层（rodio / winmm）在 `platform::win::sound` 实现，测试用假播放器
//! 覆盖批次、静默与降级逻辑。

use std::time::{Duration, Instant};

use crate::core::config::{SoundChoice, SoundSettings};
use crate::core::notify::Severity;

/// 同一批通知的合并窗口：窗口内到达的多条只播放一次最高级别的音效。
pub const BATCH_WINDOW: Duration = Duration::from_millis(500);

/// 一次实际播放的音频来源。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoundPlayback {
    /// 程序合成的内置短音。
    Builtin(Severity),
    /// Windows 系统事件音（winmm，音量不受应用控制）。
    SystemEvent(Severity),
    /// 用户提供的 wav 文件。
    Custom(std::path::PathBuf),
}

/// 播放失败原因；只有自定义音效的问题会触发内置音效降级。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayError {
    /// 自定义 wav 不存在、无法读取或无法解码。
    InvalidCustom(String),
    /// 音频设备不可用。
    Device(String),
    /// 其他播放错误。
    Failed(String),
}

impl PlayError {
    pub fn message(&self) -> &str {
        match self {
            Self::InvalidCustom(message) | Self::Device(message) | Self::Failed(message) => message,
        }
    }
}

/// 平台播放器：内置音效与自定义 wav 受 `volume`（0–1）控制，系统事件音忽略它。
pub trait SoundPlayer {
    fn play(&mut self, playback: &SoundPlayback, volume: f32) -> Result<(), PlayError>;
}

/// 一次播放的结果；静音或静默时 `played` 为 `None`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayReport {
    pub severity: Severity,
    /// 最终实际播放的来源。
    pub played: Option<SoundPlayback>,
    /// 自定义音效不可用而降级为内置音效时的原因。
    pub fallback: Option<String>,
    /// 播放失败原因；播放失败不影响通知送达。
    pub error: Option<String>,
}

impl PlayReport {
    fn silenced(severity: Severity) -> Self {
        Self {
            severity,
            played: None,
            fallback: None,
            error: None,
        }
    }

    /// 是否需要向界面回显（降级或失败）。
    pub fn needs_notice(&self) -> bool {
        self.fallback.is_some() || self.error.is_some()
    }
}

/// 静默开关：任一生效即不发声（包括紧急级）。
///
/// `lock_screen` / `full_screen` 由 #10 锁屏与全屏检测接入，本工单只预留字段。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoundQuiet {
    pub manual_pause: bool,
    pub schedule: bool,
    pub lock_screen: bool,
    pub full_screen: bool,
}

impl SoundQuiet {
    pub const OFF: Self = Self {
        manual_pause: false,
        schedule: false,
        lock_screen: false,
        full_screen: false,
    };

    /// 任一项生效。
    pub fn is_active(self) -> bool {
        self.manual_pause || self.schedule || self.lock_screen || self.full_screen
    }

    /// 用免打扰状态更新前两项，保留 #10 写入的锁屏/全屏标记。
    pub fn apply_dnd(&mut self, dnd: crate::core::dnd::DndState) {
        self.manual_pause = dnd.paused_manual;
        self.schedule = dnd.in_schedule;
    }
}

/// 声音引擎：接收送达通知，按 500ms 窗口合并后播放最高级别。
pub struct SoundEngine<P: SoundPlayer> {
    settings: SoundSettings,
    quiet: SoundQuiet,
    batch: Option<Batch>,
    player: P,
}

/// 正在收集的批次。
#[derive(Clone, Copy, Debug)]
struct Batch {
    started: Instant,
    highest: Severity,
}

impl<P: SoundPlayer> SoundEngine<P> {
    pub fn new(settings: SoundSettings, player: P) -> Self {
        Self {
            settings,
            quiet: SoundQuiet::OFF,
            batch: None,
            player,
        }
    }

    /// 播放器（测试断言实际调用）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn player(&self) -> &P {
        &self.player
    }

    pub fn settings(&self) -> &SoundSettings {
        &self.settings
    }

    pub fn set_settings(&mut self, settings: SoundSettings) {
        self.settings = settings;
    }

    pub fn quiet(&self) -> SoundQuiet {
        self.quiet
    }

    pub fn set_quiet(&mut self, quiet: SoundQuiet) {
        self.quiet = quiet;
    }

    /// 送达一条通知时调用；静默期间返回 `false`，不进入批次。
    pub fn on_delivered(&mut self, severity: Severity, now: Instant) -> bool {
        if self.quiet.is_active() {
            return false;
        }
        match &mut self.batch {
            Some(batch) => batch.highest = batch.highest.max(severity),
            None => {
                self.batch = Some(Batch {
                    started: now,
                    highest: severity,
                })
            }
        }
        true
    }

    /// 批次到点（或静默生效）后应被唤醒的时间。
    pub fn deadline(&self) -> Option<Instant> {
        self.batch.map(|batch| batch.started + BATCH_WINDOW)
    }

    /// 到达窗口后播放批次内最高级别的音效；未到窗口或无批次返回 `None`。
    pub fn flush(&mut self, now: Instant) -> Option<PlayReport> {
        let batch = self.batch?;
        if now.saturating_duration_since(batch.started) < BATCH_WINDOW {
            return None;
        }
        self.batch = None;
        // 批次收集期间进入免打扰：整批丢弃，不发声。
        if self.quiet.is_active() {
            return Some(PlayReport::silenced(batch.highest));
        }
        Some(self.play(batch.highest))
    }

    /// 试听：跳过批次与静默，立即播放指定级别的配置音效。
    pub fn preview(&mut self, severity: Severity) -> PlayReport {
        self.play(severity)
    }

    /// 按当前配置播放一个级别的声音；自定义音效不可用时降级为内置音效。
    fn play(&mut self, severity: Severity) -> PlayReport {
        let choice = self.settings.choice(severity).clone();
        let volume = f32::from(self.settings.volume_percent) / 100.0;
        let mut report = PlayReport {
            severity,
            played: None,
            fallback: None,
            error: None,
        };
        match choice {
            SoundChoice::Silent => {}
            SoundChoice::Builtin => {
                let playback = SoundPlayback::Builtin(severity);
                match self.player.play(&playback, volume) {
                    Ok(()) => report.played = Some(playback),
                    Err(error) => report.error = Some(error.message().to_owned()),
                }
            }
            SoundChoice::SystemEvent => {
                let playback = SoundPlayback::SystemEvent(severity);
                match self.player.play(&playback, volume) {
                    Ok(()) => report.played = Some(playback),
                    Err(error) => report.error = Some(error.message().to_owned()),
                }
            }
            SoundChoice::Custom(path) => {
                let path = std::path::PathBuf::from(path);
                let reason = if path.as_os_str().is_empty() || !path.is_file() {
                    Some(format!("自定义音效文件不存在：{}", path.display()))
                } else {
                    let playback = SoundPlayback::Custom(path.clone());
                    match self.player.play(&playback, volume) {
                        Ok(()) => {
                            report.played = Some(playback);
                            None
                        }
                        Err(PlayError::InvalidCustom(reason)) => Some(reason),
                        Err(error) => {
                            report.error = Some(error.message().to_owned());
                            None
                        }
                    }
                };
                if let Some(reason) = reason {
                    // 自定义音效失效：降级为内置音效并带上提示原因。
                    let playback = SoundPlayback::Builtin(severity);
                    match self.player.play(&playback, volume) {
                        Ok(()) => {
                            report.played = Some(playback);
                            report.fallback = Some(reason);
                        }
                        Err(error) => report.error = Some(error.message().to_owned()),
                    }
                }
            }
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 记录调用的假播放器；`errors` 依次返回，耗尽后成功。
    #[derive(Default)]
    struct FakePlayer {
        calls: Vec<(SoundPlayback, f32)>,
        errors: Vec<PlayError>,
    }

    impl SoundPlayer for FakePlayer {
        fn play(&mut self, playback: &SoundPlayback, volume: f32) -> Result<(), PlayError> {
            self.calls.push((playback.clone(), volume));
            if self.errors.is_empty() {
                Ok(())
            } else {
                Err(self.errors.remove(0))
            }
        }
    }

    fn at(base: Instant, millis: u64) -> Instant {
        base + Duration::from_millis(millis)
    }

    #[test]
    fn batch_within_500ms_plays_only_the_highest_severity_once() {
        let t0 = Instant::now();
        let mut engine = SoundEngine::new(SoundSettings::default(), FakePlayer::default());

        assert!(engine.on_delivered(Severity::Reminder, t0));
        assert_eq!(engine.deadline(), Some(at(t0, 500)));
        assert!(engine.on_delivered(Severity::Urgent, at(t0, 200)));
        assert!(engine.on_delivered(Severity::Warning, at(t0, 499)));
        assert!(
            engine.flush(at(t0, 499)).is_none(),
            "窗口未到不应播放"
        );

        let report = engine.flush(at(t0, 500)).expect("窗口到点应播放");
        assert_eq!(report.severity, Severity::Urgent, "取最高严重级别");
        assert_eq!(
            report.played,
            Some(SoundPlayback::Builtin(Severity::Urgent))
        );
        assert!(!report.needs_notice());
        assert_eq!(
            engine.player().calls,
            vec![(SoundPlayback::Builtin(Severity::Urgent), 0.8)]
        );
        assert!(engine.flush(at(t0, 900)).is_none(), "一批只响一次");
        assert_eq!(engine.deadline(), None);
    }

    #[test]
    fn deliveries_outside_the_window_start_a_new_batch() {
        let t0 = Instant::now();
        let mut engine = SoundEngine::new(SoundSettings::default(), FakePlayer::default());

        engine.on_delivered(Severity::Reminder, t0);
        assert!(engine.flush(at(t0, 500)).is_some());

        engine.on_delivered(Severity::Warning, at(t0, 600));
        assert_eq!(engine.deadline(), Some(at(t0, 1100)));
        assert!(engine.flush(at(t0, 1099)).is_none());
        assert!(engine.flush(at(t0, 1100)).is_some());

        assert_eq!(
            engine.player().calls,
            vec![
                (SoundPlayback::Builtin(Severity::Reminder), 0.8),
                (SoundPlayback::Builtin(Severity::Warning), 0.8),
            ]
        );
    }

    #[test]
    fn flush_without_a_batch_does_nothing() {
        let mut engine = SoundEngine::new(SoundSettings::default(), FakePlayer::default());
        assert!(engine.flush(Instant::now()).is_none());
        assert_eq!(engine.deadline(), None);
        assert!(engine.player().calls.is_empty());
    }

    #[test]
    fn severity_orders_reminder_below_warning_below_urgent() {
        assert!(Severity::Reminder < Severity::Warning);
        assert!(Severity::Warning < Severity::Urgent);
        assert_eq!(Severity::Reminder.max(Severity::Urgent), Severity::Urgent);
    }

    #[test]
    fn manual_pause_and_schedule_silence_every_severity() {
        let t0 = Instant::now();
        for quiet in [
            SoundQuiet {
                manual_pause: true,
                ..SoundQuiet::OFF
            },
            SoundQuiet {
                schedule: true,
                ..SoundQuiet::OFF
            },
            SoundQuiet {
                lock_screen: true,
                ..SoundQuiet::OFF
            },
            SoundQuiet {
                full_screen: true,
                ..SoundQuiet::OFF
            },
        ] {
            let mut engine = SoundEngine::new(SoundSettings::default(), FakePlayer::default());
            engine.set_quiet(quiet);
            for severity in [Severity::Reminder, Severity::Warning, Severity::Urgent] {
                assert!(
                    !engine.on_delivered(severity, t0),
                    "{quiet:?} 期间 {severity:?} 不应进入批次"
                );
            }
            assert_eq!(engine.deadline(), None);
            assert!(engine.flush(at(t0, 1_000)).is_none());
            assert!(engine.player().calls.is_empty(), "{quiet:?} 期间不应发声");
        }
    }

    #[test]
    fn quiet_turned_on_during_the_batch_discards_it() {
        let t0 = Instant::now();
        let mut engine = SoundEngine::new(SoundSettings::default(), FakePlayer::default());
        engine.on_delivered(Severity::Urgent, t0);

        engine.set_quiet(SoundQuiet {
            manual_pause: true,
            ..SoundQuiet::OFF
        });
        let report = engine.flush(at(t0, 500)).expect("批次到点应被处理");
        assert_eq!(report.severity, Severity::Urgent);
        assert_eq!(report.played, None);
        assert!(engine.player().calls.is_empty(), "静默生效后整批丢弃");
    }

    #[test]
    fn apply_dnd_updates_only_the_dnd_flags() {
        let mut quiet = SoundQuiet {
            lock_screen: true,
            ..SoundQuiet::OFF
        };
        quiet.apply_dnd(crate::core::dnd::DndState {
            paused_manual: true,
            in_schedule: false,
        });
        assert!(quiet.lock_screen, "#10 写入的锁屏静默应保留");
        assert!(quiet.manual_pause);
        assert!(!quiet.schedule);

        quiet.apply_dnd(crate::core::dnd::DndState::OFF);
        assert!(!quiet.manual_pause);
        assert!(!quiet.schedule);
        assert!(quiet.lock_screen);
        assert!(quiet.is_active(), "锁屏标记仍然生效");
    }

    #[test]
    fn preview_plays_immediately_ignoring_batch_and_quiet() {
        let mut engine = SoundEngine::new(SoundSettings::default(), FakePlayer::default());
        engine.set_quiet(SoundQuiet {
            manual_pause: true,
            ..SoundQuiet::OFF
        });

        let report = engine.preview(Severity::Warning);
        assert_eq!(report.severity, Severity::Warning);
        assert_eq!(
            report.played,
            Some(SoundPlayback::Builtin(Severity::Warning))
        );
        assert_eq!(engine.deadline(), None, "试听不产生批次");
        assert_eq!(
            engine.player().calls,
            vec![(SoundPlayback::Builtin(Severity::Warning), 0.8)]
        );
    }

    #[test]
    fn silent_choice_plays_nothing() {
        let mut settings = SoundSettings::default();
        *settings.choice_mut(Severity::Urgent) = SoundChoice::Silent;
        let mut engine = SoundEngine::new(settings, FakePlayer::default());

        let report = engine.preview(Severity::Urgent);
        assert_eq!(report.played, None);
        assert!(!report.needs_notice());
        assert!(engine.player().calls.is_empty());
    }

    #[test]
    fn highest_severity_silent_still_silences_the_whole_batch() {
        let t0 = Instant::now();
        let mut settings = SoundSettings::default();
        *settings.choice_mut(Severity::Urgent) = SoundChoice::Silent;
        let mut engine = SoundEngine::new(settings, FakePlayer::default());

        engine.on_delivered(Severity::Reminder, t0);
        engine.on_delivered(Severity::Urgent, at(t0, 100));
        let report = engine.flush(at(t0, 500)).expect("批次到点");
        assert_eq!(report.severity, Severity::Urgent);
        assert_eq!(report.played, None, "最高级别的静音配置生效");
        assert!(engine.player().calls.is_empty());
    }

    #[test]
    fn missing_custom_wav_falls_back_to_builtin_with_a_notice() {
        let t0 = Instant::now();
        let mut settings = SoundSettings::default();
        *settings.choice_mut(Severity::Reminder) =
            SoundChoice::Custom(r"D:\definitely-missing\ping.wav".to_owned());
        let mut engine = SoundEngine::new(settings, FakePlayer::default());

        engine.on_delivered(Severity::Reminder, t0);
        let report = engine.flush(at(t0, 500)).expect("批次到点");
        assert_eq!(
            report.played,
            Some(SoundPlayback::Builtin(Severity::Reminder))
        );
        assert!(report.needs_notice(), "降级需要回显提示");
        assert!(report
            .fallback
            .as_deref()
            .is_some_and(|reason| reason.contains("不存在")));
        assert_eq!(
            engine.player().calls,
            vec![(SoundPlayback::Builtin(Severity::Reminder), 0.8)],
            "文件不存在时不应把 Custom 交给播放器"
        );
    }

    #[test]
    fn undecodable_custom_wav_falls_back_to_builtin() {
        let dir = crate::test_support::TempDir::new("sound-custom");
        let path = dir.path().join("broken.wav");
        std::fs::write(&path, b"not a wav").expect("写入损坏 wav");

        let mut settings = SoundSettings::default();
        *settings.choice_mut(Severity::Warning) =
            SoundChoice::Custom(path.display().to_string());
        let mut player = FakePlayer::default();
        player.errors.push(PlayError::InvalidCustom(
            "wav 解码失败：broken.wav".to_owned(),
        ));
        let mut engine = SoundEngine::new(settings, player);

        let report = engine.preview(Severity::Warning);
        assert_eq!(
            report.played,
            Some(SoundPlayback::Builtin(Severity::Warning))
        );
        assert_eq!(report.fallback.as_deref(), Some("wav 解码失败：broken.wav"));
        assert_eq!(
            engine.player().calls,
            vec![
                (SoundPlayback::Custom(path.clone()), 0.8),
                (SoundPlayback::Builtin(Severity::Warning), 0.8),
            ]
        );
    }

    #[test]
    fn device_failure_is_reported_and_not_retried() {
        let mut player = FakePlayer::default();
        player.errors.push(PlayError::Device("没有可用的音频设备".to_owned()));
        let mut engine = SoundEngine::new(SoundSettings::default(), player);

        let report = engine.preview(Severity::Urgent);
        assert_eq!(report.played, None);
        assert_eq!(report.error.as_deref(), Some("没有可用的音频设备"));
        assert!(report.fallback.is_none(), "设备失败不应重复尝试");
        assert_eq!(engine.player().calls.len(), 1);
    }

    #[test]
    fn volume_percent_maps_to_player_gain() {
        let mut settings = SoundSettings {
            volume_percent: 0,
            ..SoundSettings::default()
        };
        let mut engine = SoundEngine::new(settings.clone(), FakePlayer::default());
        engine.preview(Severity::Reminder);
        settings.volume_percent = 100;
        engine.set_settings(settings.clone());
        engine.preview(Severity::Reminder);

        assert_eq!(
            engine.player().calls,
            vec![
                (SoundPlayback::Builtin(Severity::Reminder), 0.0),
                (SoundPlayback::Builtin(Severity::Reminder), 1.0),
            ]
        );
    }

    #[test]
    fn each_severity_uses_its_own_configured_choice() {
        let mut settings = SoundSettings::default();
        *settings.choice_mut(Severity::Reminder) = SoundChoice::SystemEvent;
        *settings.choice_mut(Severity::Warning) = SoundChoice::Silent;
        *settings.choice_mut(Severity::Urgent) = SoundChoice::Builtin;
        let mut engine = SoundEngine::new(settings, FakePlayer::default());

        engine.preview(Severity::Reminder);
        engine.preview(Severity::Warning);
        engine.preview(Severity::Urgent);

        assert_eq!(
            engine.player().calls,
            vec![
                (SoundPlayback::SystemEvent(Severity::Reminder), 0.8),
                (SoundPlayback::Builtin(Severity::Urgent), 0.8),
            ],
            "静音级别不调用播放器"
        );
        assert_eq!(
            engine.settings().choice(Severity::Reminder),
            &SoundChoice::SystemEvent
        );
    }
}
