//! 通知模型：严重级别与一次通知事件的最小字段集。
//!
//! M1-02 只消费提醒级；警告/紧急与动作按钮在 #4 等后续工单扩展。

use crossbeam_channel::{Receiver, Sender};

/// 严重级别（plan.md §2.2、GLOSSARY「严重级别」）。
///
/// 本工单只发送提醒级；警告/紧急的时长与常驻行为在后续切片实现。
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// 提醒：6 秒自动消失。
    Reminder,
    /// 警告：10 秒自动消失（后续工单）。
    Warning,
    /// 紧急：常驻（后续工单）。
    Urgent,
}

/// 一次通知事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub severity: Severity,
    pub title: String,
    pub body: String,
}

impl Notification {
    pub fn reminder(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            severity: Severity::Reminder,
            title: title.into(),
            body: body.into(),
        }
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
