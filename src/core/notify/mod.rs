//! 通知模型：来源、严重级别、去重键、正文与可选动作按钮。

pub mod catalog;
pub mod channel;
pub mod policy;

use std::borrow::Cow;

use crossbeam_channel::{Receiver, Sender};
use serde::{Deserialize, Serialize};

use self::channel::ChannelPreference;

/// 严重级别（plan.md §2.2、GLOSSARY「严重级别」）。
///
/// 派生 `Ord`：声音批次按 `Reminder < Warning < Urgent` 取最高级别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// 提醒：6 秒自动消失。
    Reminder,
    /// 警告：默认 10 秒自动消失，时长可配置。
    Warning,
    /// 紧急：常驻直到手动关闭。
    Urgent,
}

impl Severity {
    /// 界面文案 key；筛选器与历史行共用。
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Reminder => "severity.reminder",
            Self::Warning => "severity.warning",
            Self::Urgent => "severity.urgent",
        }
    }
}

/// 单条通知最多携带的动作按钮数（plan.md §2.2）。
pub const MAX_ACTIONS: usize = 3;

/// 动作按钮的语义类型：链接由壳层直接打开，其余交回宿主执行。
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    /// 用系统默认浏览器打开 [`Action::url`]。
    OpenUrl,
    /// 稍后：回传宿主推迟处理。
    Later,
    /// 已完成：回传宿主标记完成。
    Done,
    /// 重启软件：回传宿主执行重启并安装已就绪的更新。
    RestartApp,
    /// 打开应用内 Jenkins 控制台：回传宿主打开控制台弹窗。
    OpenJenkinsConsole,
}

/// 气泡里的一个动作按钮：文案 + 语义类型；链接动作附带要打开的地址。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub label: String,
    pub url: String,
    pub kind: ActionKind,
    /// 「稍后」推迟的分钟数；其他动作恒为 0。
    pub delay_minutes: u32,
}

impl Action {
    /// 链接动作：点击后用系统默认浏览器打开 `url`。
    pub fn new(label: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            url: url.into(),
            kind: ActionKind::OpenUrl,
            delay_minutes: 0,
        }
    }

    /// 回调动作「稍后」：点击后关闭气泡并回传宿主推迟处理。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn later(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            url: String::new(),
            kind: ActionKind::Later,
            delay_minutes: 0,
        }
    }

    /// 回调动作「稍后 N 分钟」：推迟时长由 `delay_minutes` 携带。
    pub fn later_minutes(label: impl Into<String>, delay_minutes: u32) -> Self {
        Self {
            label: label.into(),
            url: String::new(),
            kind: ActionKind::Later,
            delay_minutes,
        }
    }

    /// 回调动作「已完成」：点击后关闭气泡并回传宿主标记完成。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn done(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            url: String::new(),
            kind: ActionKind::Done,
            delay_minutes: 0,
        }
    }

    /// 回调动作「重启软件」：点击后关闭气泡并回传宿主重启安装已就绪的更新。
    pub fn restart_app(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            url: String::new(),
            kind: ActionKind::RestartApp,
            delay_minutes: 0,
        }
    }

    /// 回调动作「打开 Jenkins 控制台」：点击后回传宿主打开应用内控制台。
    pub fn open_jenkins_console(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            url: String::new(),
            kind: ActionKind::OpenJenkinsConsole,
            delay_minutes: 0,
        }
    }

    /// 是否为需要回传宿主的回调动作（稍后/已完成/重启软件/打开 Jenkins 控制台）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_callback(&self) -> bool {
        !matches!(self.kind, ActionKind::OpenUrl)
    }
}

/// 标题着色的统一语义：成功绿、失败红（`成功`/`失败` 只是示例，可按需扩展）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Success,
    Failure,
}

/// 标题中需要着色的片段：字节区间 `[start, end)` 指向 [`Notification::title`]。
///
/// 只用于「前缀 + 状态词」这类局部着色；区间必须落在 `title` 内且是字符边界，
/// 渲染前会做校验，越界时整条标题退回默认色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TitleTint {
    pub start: usize,
    pub end: usize,
    pub tone: Tone,
}

/// 一次通知事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    /// 通知源 id，合并策略按它分组（plan.md §2.2）。
    pub source: String,
    /// 冷却去重键；`None` 时按 `source + title` 计算。
    pub dedup_key: Option<String>,
    /// 提醒项稳定标识；`None` 时按 `source` 归类（见 [`Notification::reminder_key`]）。
    pub kind: Option<String>,
    /// 是否可在队列压力下优先丢弃（按键提示等未来来源使用）。
    pub droppable: bool,
    /// 是否立即上屏：跳过同源合并与冷却（Nacos 写成功等关键反馈使用）。
    pub immediate: bool,
    /// 强制爆发（鬼畜连发）：不受全局鬼畜开关与提醒项归属限制（待办「强烈」使用）。
    pub burst: bool,
    pub severity: Severity,
    pub title: String,
    pub body: String,
    /// 通道偏好（plan.md §2.3）：自动 / 仅气泡 / 仅系统通知。
    pub channel: ChannelPreference,
    /// 动作按钮，按约定第一个为主动作（整卡点击执行）。
    pub actions: Vec<Action>,
    /// 标题局部着色；`None` 时整条标题用默认色。
    pub title_tint: Option<TitleTint>,
}

impl Notification {
    /// 未指定来源时的占位来源；正常调用方应显式设置来源。
    pub const DEFAULT_SOURCE: &'static str = "default";
    /// 默认去重键里 source 与 title 的分隔符，避免两者拼接产生歧义。
    const DEDUP_SEPARATOR: char = '\u{1f}';

    pub fn new(severity: Severity, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            source: Self::DEFAULT_SOURCE.to_owned(),
            dedup_key: None,
            kind: None,
            droppable: false,
            immediate: false,
            burst: false,
            severity,
            title: title.into(),
            body: body.into(),
            channel: ChannelPreference::Auto,
            actions: Vec::new(),
            title_tint: None,
        }
    }

    pub fn reminder(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self::new(Severity::Reminder, title, body)
    }

    /// 警告级（插件与测试入口会使用；release 内建来源暂未用到）。
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub fn warning(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self::new(Severity::Warning, title, body)
    }

    /// 紧急级（插件与测试入口会使用；release 内建来源暂未用到）。
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub fn urgent(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self::new(Severity::Urgent, title, body)
    }

    /// 挂上动作按钮；超过 [`MAX_ACTIONS`] 的部分被丢弃，保证界面最多三枚按钮。
    pub fn with_actions(mut self, actions: impl IntoIterator<Item = Action>) -> Self {
        self.actions = actions.into_iter().take(MAX_ACTIONS).collect();
        self
    }

    /// 显式指定通道偏好（自动 / 仅气泡 / 仅系统通知）。
    pub fn with_channel(mut self, channel: ChannelPreference) -> Self {
        self.channel = channel;
        self
    }

    /// 设置通知源 id。
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = source.into();
        self
    }

    /// 显式指定冷却去重键；不设置时按 `source + title` 计算。
    pub fn with_dedup_key(mut self, key: impl Into<String>) -> Self {
        self.dedup_key = Some(key.into());
        self
    }

    /// 显式指定提醒项标识；不设置时按 `source` 归类。
    pub fn with_kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = Some(kind.into());
        self
    }

    /// 标记为队列满时可优先丢弃的可丢弃通知。
    ///
    /// 按键提示等可丢弃来源会在后续工单使用；当前先提供模型与策略支持。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with_droppable(mut self, droppable: bool) -> Self {
        self.droppable = droppable;
        self
    }

    /// 给标题的 `[start, end)` 区间着色（字节偏移，指向 `title`）。
    pub fn with_title_tint(mut self, start: usize, end: usize, tone: Tone) -> Self {
        self.title_tint = Some(TitleTint { start, end, tone });
        self
    }

    /// 标记为立即上屏：跳过同源合并与冷却，仍入历史、仍响铃。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with_immediate(mut self, immediate: bool) -> Self {
        self.immediate = immediate;
        self
    }

    /// 强制爆发：不受全局鬼畜开关限制。
    pub fn with_burst(mut self, burst: bool) -> Self {
        self.burst = burst;
        self
    }

    /// 冷却使用的去重键：显式键优先，否则由来源与标题拼接。
    pub fn resolved_dedup_key(&self) -> Cow<'_, str> {
        match &self.dedup_key {
            Some(key) => Cow::Borrowed(key),
            None => Cow::Owned(format!(
                "{}{}{}",
                self.source,
                Self::DEDUP_SEPARATOR,
                self.title
            )),
        }
    }

    /// 提醒项匹配键：显式 `kind` 优先，缺省回退到 `source`。
    ///
    /// 鬼畜模式与提醒免打扰都按这个键归属到「一类提醒」，而不是单条通知。
    pub fn reminder_key(&self) -> &str {
        self.kind.as_deref().unwrap_or(&self.source)
    }

    /// 主动作：约定第一个动作按钮为整卡点击的默认行为。
    pub fn primary_action(&self) -> Option<&Action> {
        self.actions.first()
    }
}

/// 通知进入 UI 线程的内部通道。
///
/// 本工单只承载「显示一条气泡」；#5 的策略引擎会在此之外增加队列/合并/冷却。
#[derive(Debug)]
pub struct NotificationBus {
    tx: Sender<Notification>,
    rx: Receiver<Notification>,
}

impl NotificationBus {
    pub fn new() -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        Self { tx, rx }
    }

    pub fn send(&self, notification: Notification) -> bool {
        self.tx.send(notification).is_ok()
    }

    /// 取出当前所有待处理通知；通道断开时视为没有通知。
    pub fn drain(&self) -> Vec<Notification> {
        let mut notifications = Vec::new();
        while let Ok(notification) = self.rx.try_recv() {
            notifications.push(notification);
        }
        notifications
    }
}

impl Default for NotificationBus {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reminder_is_a_severity_reminder_notification() {
        let notification = Notification::reminder("标题", "正文");
        assert_eq!(notification.severity, Severity::Reminder);
        assert_eq!(notification.title, "标题");
        assert_eq!(notification.body, "正文");
        assert!(notification.actions.is_empty());
        assert!(notification.primary_action().is_none());
    }

    #[test]
    fn warning_and_urgent_constructors_carry_their_severity() {
        assert_eq!(
            Notification::warning("警告", "正文").severity,
            Severity::Warning
        );
        assert_eq!(
            Notification::urgent("紧急", "正文").severity,
            Severity::Urgent
        );
    }

    #[test]
    fn actions_are_limited_to_three_and_first_is_primary() {
        let notification = Notification::reminder("标题", "正文").with_actions([
            Action::new("一", "https://example.com/1"),
            Action::new("二", "https://example.com/2"),
            Action::new("三", "https://example.com/3"),
            Action::new("四", "https://example.com/4"),
        ]);
        assert_eq!(notification.actions.len(), MAX_ACTIONS);
        assert_eq!(notification.actions[0].label, "一");
        assert_eq!(notification.actions[1].label, "二");
        assert_eq!(notification.actions[2].label, "三");
        assert_eq!(
            notification
                .primary_action()
                .map(|action| action.label.as_str()),
            Some("一")
        );
    }

    #[test]
    fn later_and_done_actions_are_callbacks_while_urls_open_directly() {
        let notification = Notification::reminder("标题", "正文").with_actions([
            Action::new("打开", "https://example.com"),
            Action::later("稍后"),
            Action::done("已完成"),
        ]);
        assert_eq!(notification.actions[0].kind, ActionKind::OpenUrl);
        assert!(!notification.actions[0].is_callback());
        assert_eq!(notification.actions[0].url, "https://example.com");
        assert_eq!(notification.actions[1].kind, ActionKind::Later);
        assert_eq!(notification.actions[2].kind, ActionKind::Done);
        assert!(notification.actions[1].is_callback());
        assert!(notification.actions[2].is_callback());
        assert_eq!(
            notification.primary_action().map(|action| action.kind),
            Some(ActionKind::OpenUrl)
        );
    }

    #[test]
    fn later_minutes_action_carries_its_delay_and_stays_a_callback() {
        let action = Action::later_minutes("稍后 5 分钟", 5);
        assert_eq!(action.kind, ActionKind::Later);
        assert_eq!(action.delay_minutes, 5);
        assert!(action.is_callback());
        assert!(action.url.is_empty());
        assert_eq!(Action::later("稍后").delay_minutes, 0);
        assert_eq!(Action::done("已完成").delay_minutes, 0);
    }

    #[test]
    fn notifications_default_to_default_source_and_not_droppable() {
        let notification = Notification::reminder("标题", "正文");
        assert_eq!(notification.source, Notification::DEFAULT_SOURCE);
        assert!(notification.dedup_key.is_none());
        assert!(!notification.droppable);
    }

    #[test]
    fn builders_set_source_dedup_key_and_droppable() {
        let notification = Notification::reminder("标题", "正文")
            .with_source("performance")
            .with_dedup_key("cpu-high")
            .with_droppable(true);
        assert_eq!(notification.source, "performance");
        assert_eq!(notification.dedup_key.as_deref(), Some("cpu-high"));
        assert!(notification.droppable);
    }

    #[test]
    fn reminder_key_prefers_kind_and_falls_back_to_source() {
        let keyed = Notification::reminder("标题", "正文")
            .with_source("performance")
            .with_kind("performance.cpu");
        assert_eq!(keyed.reminder_key(), "performance.cpu");

        let unkeyed = Notification::reminder("标题", "正文").with_source("performance");
        assert_eq!(unkeyed.reminder_key(), "performance", "缺省回退来源");
        assert_eq!(unkeyed.kind, None);
    }

    #[test]
    fn dedup_key_defaults_to_source_and_title() {
        let first = Notification::reminder("CPU 过高", "正文").with_source("performance");
        let same = Notification::reminder("CPU 过高", "不同正文").with_source("performance");
        let other_title = Notification::reminder("内存过高", "正文").with_source("performance");
        let other_source = Notification::reminder("CPU 过高", "正文").with_source("battery");

        assert_eq!(first.resolved_dedup_key(), same.resolved_dedup_key());
        assert_ne!(first.resolved_dedup_key(), other_title.resolved_dedup_key());
        assert_ne!(
            first.resolved_dedup_key(),
            other_source.resolved_dedup_key()
        );
    }

    #[test]
    fn explicit_dedup_key_overrides_the_default() {
        let notification = Notification::reminder("标题", "正文")
            .with_source("performance")
            .with_dedup_key("shared-key");
        assert_eq!(notification.resolved_dedup_key(), "shared-key");
    }

    #[test]
    fn notifications_default_to_auto_channel() {
        let notification = Notification::reminder("标题", "正文");
        assert_eq!(
            notification.channel,
            crate::core::notify::channel::ChannelPreference::Auto
        );
    }

    #[test]
    fn builder_sets_the_channel_preference() {
        use crate::core::notify::channel::ChannelPreference;
        let notification =
            Notification::reminder("标题", "正文").with_channel(ChannelPreference::System);
        assert_eq!(notification.channel, ChannelPreference::System);
    }

    #[test]
    fn bus_delivers_notifications_in_order() {
        let bus = NotificationBus::new();
        assert!(bus.send(Notification::reminder("一", "a")));
        assert!(bus.send(Notification::reminder("二", "b")));
        let drained = bus.drain();
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0].title, "一");
        assert_eq!(drained[1].title, "二");
        assert!(bus.drain().is_empty());
    }
}
