//! 通知模型：严重级别、正文与可选动作按钮。

use crossbeam_channel::{Receiver, Sender};

/// 严重级别（plan.md §2.2、GLOSSARY「严重级别」）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// 提醒：6 秒自动消失。
    Reminder,
    /// 警告：默认 10 秒自动消失，时长可配置。
    Warning,
    /// 紧急：常驻直到手动关闭。
    Urgent,
}

/// 单条通知最多携带的动作按钮数（plan.md §2.2：最多 2 个）。
pub const MAX_ACTIONS: usize = 2;

/// 气泡里的一个动作按钮：文案 + 打开的系统默认浏览器链接。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub label: String,
    pub url: String,
}

impl Action {
    pub fn new(label: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            url: url.into(),
        }
    }
}

/// 一次通知事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub severity: Severity,
    pub title: String,
    pub body: String,
    /// 动作按钮，按约定第一个为主动作（整卡点击执行）。
    pub actions: Vec<Action>,
}

impl Notification {
    pub fn new(severity: Severity, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            severity,
            title: title.into(),
            body: body.into(),
            actions: Vec::new(),
        }
    }

    pub fn reminder(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self::new(Severity::Reminder, title, body)
    }

    pub fn warning(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self::new(Severity::Warning, title, body)
    }

    pub fn urgent(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self::new(Severity::Urgent, title, body)
    }

    /// 挂上动作按钮；超过 [`MAX_ACTIONS`] 的部分被丢弃，保证界面最多两枚按钮。
    pub fn with_actions(mut self, actions: impl IntoIterator<Item = Action>) -> Self {
        self.actions = actions.into_iter().take(MAX_ACTIONS).collect();
        self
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
    fn actions_are_limited_to_two_and_first_is_primary() {
        let notification = Notification::reminder("标题", "正文").with_actions([
            Action::new("一", "https://example.com/1"),
            Action::new("二", "https://example.com/2"),
            Action::new("三", "https://example.com/3"),
        ]);
        assert_eq!(notification.actions.len(), MAX_ACTIONS);
        assert_eq!(notification.actions[0].label, "一");
        assert_eq!(notification.actions[1].label, "二");
        assert_eq!(
            notification
                .primary_action()
                .map(|action| action.label.as_str()),
            Some("一")
        );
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
