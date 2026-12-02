//! 系统通知通道与回退顺序（plan.md §2.3、§5.4）。
//!
//! 本模块只做与平台无关的决策与回退逻辑：
//! - [`ChannelPreference`]：通知源/测试源的通道偏好（自动 / 仅气泡 / 仅系统）；
//! - [`SystemChannel`]：策略引擎把「仅系统」通知交给它送达；
//! - [`FallbackSystemChannel`]：Toast 优先，发送失败重试一次后回退托盘 balloon，
//!   连续失败达到阈值后本次运行内回退为只走 balloon。
//!
//! 真正的 WinRT Toast（`platform::win::toast`）与托盘 balloon
//! （`platform::win::tray`）分别实现 [`ToastSender`] 与 [`BalloonSink`]，
//! 单元测试用 mock 覆盖回退顺序与连续失败回退。

use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use crate::core::notify::Notification;

/// 通道偏好（plan.md §2.3）：每个通知源可选自动 / 仅气泡 / 仅系统通知。
///
/// 序列化为 kebab-case，设置文件里是 `"auto"` / `"bubble"` / `"system"`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChannelPreference {
    /// 自动：沿用气泡通道；全屏下紧急改走系统通道，锁屏全部静默。
    #[default]
    Auto,
    /// 仅气泡：正常情况下不经过系统通知通道；全屏下紧急仍改走系统通道。
    Bubble,
    /// 仅系统通知：Toast 不可用或发送失败时回退托盘 balloon。
    System,
}

impl ChannelPreference {
    /// 设置界面下拉框的展示顺序。
    pub const ALL: [Self; 3] = [Self::Auto, Self::Bubble, Self::System];

    /// 下拉框文案的 i18n key。
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Auto => "settings.notification.channel.auto",
            Self::Bubble => "settings.notification.channel.bubble",
            Self::System => "settings.notification.channel.system",
        }
    }
}

/// 系统通知通道的一次送达结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// WinRT Toast 已发出。
    Toast,
    /// Toast 不可用或发送失败，已回退托盘 balloon。
    Balloon,
    /// Toast 与 balloon 都失败。
    Failed,
}

/// 策略引擎依赖的系统通道：负责 Toast → balloon 的回退顺序。
pub trait SystemChannel {
    /// 送达一条「仅系统通知」。实现内部决定 Toast / balloon 与重试。
    /// `silent` 要求 Toast 不播放系统提示音（托盘 balloon 无声音属性）。
    fn deliver(&mut self, notification: &Notification, silent: bool) -> Delivery;
}

/// 平台 Toast 发送器（WinRT 或测试 mock）。
pub trait ToastSender {
    /// 初始化/注册成功且系统允许通知时为 true。
    fn available(&self) -> bool;

    /// 发送一条 Toast；`silent` 时不播放系统提示音。失败返回可读原因。
    fn send(&mut self, notification: &Notification, silent: bool) -> Result<(), String>;
}

/// 托盘 balloon（`Shell_NotifyIconW` NIF_INFO）兜底。
pub trait BalloonSink {
    fn show(&mut self, notification: &Notification) -> Result<(), String>;
}

/// 连续多少次「重试后仍失败」后回退为只走 balloon。
pub const DEGRADE_AFTER_FAILURES: u32 = 3;

/// 组合 Toast 与 balloon 的系统通道。
///
/// 顺序：Toast 可用 → 发送；失败重试一次；仍失败 → 托盘 balloon；
/// 连续 [`DEGRADE_AFTER_FAILURES`] 次失败后本次运行内不再尝试 Toast。
#[derive(Debug)]
pub struct FallbackSystemChannel<T: ToastSender, B: BalloonSink> {
    toast: T,
    balloon: B,
    consecutive_failures: u32,
    degraded: bool,
}

impl<T: ToastSender, B: BalloonSink> FallbackSystemChannel<T, B> {
    pub fn new(toast: T, balloon: B) -> Self {
        Self {
            toast,
            balloon,
            consecutive_failures: 0,
            degraded: false,
        }
    }

    /// 是否已因连续失败回退为只走 balloon。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn degraded(&self) -> bool {
        self.degraded
    }

    /// 当前连续失败次数（成功一次即清零）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    fn show_balloon(&mut self, notification: &Notification) -> Delivery {
        match self.balloon.show(notification) {
            Ok(()) => Delivery::Balloon,
            Err(error) => {
                warn!(
                    source = %notification.source,
                    %error,
                    "托盘 balloon 也发送失败，系统通知通道放弃本条"
                );
                Delivery::Failed
            }
        }
    }

    fn note_failure(&mut self, notification: &Notification, error: &str) {
        self.consecutive_failures += 1;
        warn!(
            source = %notification.source,
            title = %notification.title,
            error,
            consecutive_failures = self.consecutive_failures,
            "Toast 重试后仍失败，回退托盘 balloon"
        );
        if self.consecutive_failures >= DEGRADE_AFTER_FAILURES && !self.degraded {
            self.degraded = true;
            warn!(
                consecutive_failures = self.consecutive_failures,
                "Toast 连续失败达到阈值，本次运行内回退为只使用托盘 balloon"
            );
        }
    }
}

impl<T: ToastSender, B: BalloonSink> SystemChannel for FallbackSystemChannel<T, B> {
    fn deliver(&mut self, notification: &Notification, silent: bool) -> Delivery {
        if self.degraded || !self.toast.available() {
            debug!(
                source = %notification.source,
                degraded = self.degraded,
                "Toast 不可用，直接回退托盘 balloon"
            );
            return self.show_balloon(notification);
        }

        match self.toast.send(notification, silent) {
            Ok(()) => {
                self.consecutive_failures = 0;
                Delivery::Toast
            }
            Err(first) => {
                warn!(
                    source = %notification.source,
                    error = %first,
                    "Toast 发送失败，重试一次"
                );
                match self.toast.send(notification, silent) {
                    Ok(()) => {
                        self.consecutive_failures = 0;
                        Delivery::Toast
                    }
                    Err(second) => {
                        self.note_failure(notification, &second);
                        self.show_balloon(notification)
                    }
                }
            }
        }
    }
}

/// 未接入系统通道的策略（测试与只使用气泡通道的场景）。
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopSystemChannel;

impl SystemChannel for NoopSystemChannel {
    fn deliver(&mut self, notification: &Notification, _silent: bool) -> Delivery {
        warn!(
            source = %notification.source,
            title = %notification.title,
            "策略未配置系统通道，仅系统通知被丢弃"
        );
        Delivery::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::notify::Notification;

    #[derive(Debug, Clone)]
    struct FakeToast {
        available: bool,
        /// 每次 `send` 依次取一个结果；耗尽后重复最后一个。
        results: Vec<Result<(), &'static str>>,
        sends: u32,
    }

    impl FakeToast {
        fn new(available: bool, results: Vec<Result<(), &'static str>>) -> Self {
            Self {
                available,
                results,
                sends: 0,
            }
        }

        fn succeed() -> Self {
            Self::new(true, vec![Ok(())])
        }
    }

    impl ToastSender for FakeToast {
        fn available(&self) -> bool {
            self.available
        }

        fn send(&mut self, _notification: &Notification, _silent: bool) -> Result<(), String> {
            let index = (self.sends as usize).min(self.results.len().saturating_sub(1));
            self.sends += 1;
            self.results[index].map_err(str::to_owned)
        }
    }

    #[derive(Debug)]
    struct FakeBalloon {
        result: Result<(), &'static str>,
        shown: Vec<String>,
    }

    impl Default for FakeBalloon {
        fn default() -> Self {
            Self {
                result: Ok(()),
                shown: Vec::new(),
            }
        }
    }

    impl FakeBalloon {
        fn failing() -> Self {
            Self {
                result: Err("托盘不可用"),
                shown: Vec::new(),
            }
        }
    }

    impl BalloonSink for FakeBalloon {
        fn show(&mut self, notification: &Notification) -> Result<(), String> {
            self.shown.push(notification.title.clone());
            self.result.map_err(str::to_owned)
        }
    }

    fn reminder(title: &str) -> Notification {
        Notification::reminder(title, "正文").with_source("test")
    }

    fn channel(
        toast: FakeToast,
        balloon: FakeBalloon,
    ) -> FallbackSystemChannel<FakeToast, FakeBalloon> {
        FallbackSystemChannel::new(toast, balloon)
    }

    #[test]
    fn channel_preference_serde_names_are_stable() {
        for (preference, name) in [
            (ChannelPreference::Auto, "auto"),
            (ChannelPreference::Bubble, "bubble"),
            (ChannelPreference::System, "system"),
        ] {
            assert_eq!(
                serde_json::to_value(preference).expect("序列化通道偏好"),
                serde_json::Value::String(name.to_owned()),
                "{preference:?}"
            );
            assert_eq!(
                serde_json::from_value::<ChannelPreference>(serde_json::Value::String(
                    name.to_owned()
                ))
                .expect("反序列化通道偏好"),
                preference
            );
        }
        assert_eq!(ChannelPreference::default(), ChannelPreference::Auto);
    }

    #[test]
    fn unavailable_toast_goes_straight_to_balloon() {
        let mut sender = channel(FakeToast::new(false, vec![Ok(())]), FakeBalloon::default());
        assert_eq!(sender.deliver(&reminder("一"), false), Delivery::Balloon);
        assert_eq!(sender.toast.sends, 0, "不可用时不应尝试 Toast");
        assert_eq!(sender.balloon.shown, ["一"]);
    }

    #[test]
    fn available_toast_delivers_without_balloon() {
        let mut sender = channel(FakeToast::succeed(), FakeBalloon::default());
        assert_eq!(sender.deliver(&reminder("一"), false), Delivery::Toast);
        assert_eq!(sender.toast.sends, 1);
        assert!(sender.balloon.shown.is_empty());
    }

    #[test]
    fn toast_failure_is_retried_once_before_balloon_fallback() {
        let mut sender = channel(
            FakeToast::new(true, vec![Err("首次失败"), Ok(())]),
            FakeBalloon::default(),
        );
        assert_eq!(sender.deliver(&reminder("一"), false), Delivery::Toast);
        assert_eq!(sender.toast.sends, 2, "失败后应重试一次");
        assert!(sender.balloon.shown.is_empty());
        assert_eq!(sender.consecutive_failures(), 0);
    }

    #[test]
    fn two_failed_attempts_fall_back_to_balloon() {
        let mut sender = channel(
            FakeToast::new(true, vec![Err("失败")]),
            FakeBalloon::default(),
        );
        assert_eq!(sender.deliver(&reminder("一"), false), Delivery::Balloon);
        assert_eq!(sender.toast.sends, 2, "一次发送 + 一次重试");
        assert_eq!(sender.balloon.shown, ["一"]);
        assert_eq!(sender.consecutive_failures(), 1);
    }

    #[test]
    fn consecutive_failures_degrade_to_balloon_only() {
        let mut sender = channel(
            FakeToast::new(true, vec![Err("失败")]),
            FakeBalloon::default(),
        );
        for _ in 0..(DEGRADE_AFTER_FAILURES - 1) {
            assert_eq!(sender.deliver(&reminder("一"), false), Delivery::Balloon);
        }
        assert!(!sender.degraded(), "未达到阈值前不应回退");
        assert_eq!(
            sender.toast.sends,
            (DEGRADE_AFTER_FAILURES - 1) * 2,
            "每次送达应尝试两次"
        );

        assert_eq!(sender.deliver(&reminder("一"), false), Delivery::Balloon);
        assert!(sender.degraded(), "达到阈值后应回退");
        assert_eq!(sender.toast.sends, DEGRADE_AFTER_FAILURES * 2);

        assert_eq!(sender.deliver(&reminder("二"), false), Delivery::Balloon);
        assert_eq!(
            sender.toast.sends,
            DEGRADE_AFTER_FAILURES * 2,
            "回退后不应再尝试 Toast"
        );
        assert_eq!(sender.balloon.shown, ["一", "一", "一", "二"]);
    }

    #[test]
    fn success_resets_the_consecutive_failure_counter() {
        let mut sender = channel(
            FakeToast::new(true, vec![Err("失败"), Err("失败"), Ok(())]),
            FakeBalloon::default(),
        );
        assert_eq!(sender.deliver(&reminder("一"), false), Delivery::Balloon);
        assert_eq!(sender.consecutive_failures(), 1);
        // 第三次（本次调用的重试）成功，计数清零。
        assert_eq!(sender.deliver(&reminder("二"), false), Delivery::Toast);
        assert_eq!(sender.consecutive_failures(), 0);
        assert!(!sender.degraded());
    }

    #[test]
    fn both_channels_failing_reports_failed() {
        let mut sender = channel(FakeToast::new(false, vec![Ok(())]), FakeBalloon::failing());
        assert_eq!(sender.deliver(&reminder("一"), false), Delivery::Failed);
    }
}
