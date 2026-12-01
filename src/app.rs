//! eframe 应用：承载设置窗口，接收托盘事件，管理进程生命周期。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tracing::{debug, error, info};
use windows::Win32::Foundation::HWND;

use crate::core::config::{AppPaths, SettingsStore};
use crate::core::notify::policy::{Policy, PolicyConfig};
use crate::core::notify::{Action, Notification, NotificationBus};
use crate::i18n::t;
use crate::platform::win::autostart;
use crate::platform::win::tray::{Tray, TrayEvent};
use crate::platform::win::win_util::{self, UiWindow};
use crate::ui::bubble::layout::Anchor;
use crate::ui::bubble::{BubbleManager, BubbleSettings};
use crate::ui::settings::{self, SettingsAction};
use crate::ui::theme;

/// 从 eframe 创建上下文取得原生窗口句柄，供托盘线程直接显示/关闭窗口。
fn window_handle(cc: &eframe::CreationContext<'_>) -> Option<HWND> {
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut core::ffi::c_void)),
        _ => None,
    }
}

/// 设置页底部的操作结果提示。
struct Status {
    text: String,
    is_error: bool,
}

impl Status {
    fn success(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
        }
    }
}

/// 测试通知的动作链接（只用于演示与冒烟，指向项目主页与 #4 工单）。
const TEST_REPO_URL: &str = "https://github.com/janycode/bubble-tool";
const TEST_ISSUE_URL: &str = "https://github.com/janycode/bubble-tool/issues/4";

fn test_actions() -> [Action; 2] {
    [
        Action::new(t("bubble.test.action.repo"), TEST_REPO_URL),
        Action::new(t("bubble.test.action.issue"), TEST_ISSUE_URL),
    ]
}

/// 测试通知的进程内序号：每次点击都用独立来源与去重键，冷却不会吞掉重复测试。
static TEST_SERIAL: AtomicU64 = AtomicU64::new(0);

fn next_test_serial() -> u64 {
    TEST_SERIAL.fetch_add(1, Ordering::Relaxed)
}

/// 设置页「发送测试通知」与 `--test-bubble` 使用：提醒级 + 两个动作。
fn test_notification() -> Notification {
    let id = format!("test.{}", next_test_serial());
    Notification::reminder(t("bubble.test.title"), t("bubble.test.body"))
        .with_actions(test_actions())
        .with_source(id.clone())
        .with_dedup_key(id)
}

/// `--test-stack` 使用：提醒/警告/紧急各一条，验证堆叠、时长与常驻。
fn stack_test_notifications() -> [Notification; 3] {
    let serial = next_test_serial();
    let id = |kind: &str| format!("test.stack.{serial}.{kind}");
    [
        Notification::reminder(t("bubble.test.title"), t("bubble.test.body"))
            .with_actions(test_actions())
            .with_source(id("reminder"))
            .with_dedup_key(id("reminder")),
        Notification::warning(
            t("bubble.test.warning.title"),
            t("bubble.test.warning.body"),
        )
        .with_actions(test_actions())
        .with_source(id("warning"))
        .with_dedup_key(id("warning")),
        Notification::urgent(t("bubble.test.urgent.title"), t("bubble.test.urgent.body"))
            .with_actions(test_actions())
            .with_source(id("urgent"))
            .with_dedup_key(id("urgent")),
    ]
}

/// 合并演示：同一来源连发 5 条提醒，策略引擎应只弹一条并显示 ×5。
fn merge_demo_notifications(serial: u64) -> Vec<Notification> {
    let source = format!("demo.merge.{serial}");
    (0..5)
        .map(|_| {
            Notification::reminder(t("bubble.demo.merge.title"), t("bubble.demo.merge.body"))
                .with_source(source.clone())
        })
        .collect()
}

/// 冷却演示：不同来源共享同一 dedupKey，第二条应被 30 分钟冷却抑制。
fn cooldown_demo_notifications(serial: u64) -> Vec<Notification> {
    let key = format!("demo.cooldown.{serial}");
    ["a", "b"]
        .into_iter()
        .map(|role| {
            Notification::reminder(
                t("bubble.demo.cooldown.title"),
                t("bubble.demo.cooldown.body"),
            )
            .with_source(format!("demo.cooldown.{serial}.{role}"))
            .with_dedup_key(key.clone())
        })
        .collect()
}

/// 排队/溢出演示：25 条唯一提醒，3 条上屏、20 条排队、2 条溢出淘汰。
fn queue_demo_notifications(serial: u64) -> Vec<Notification> {
    (1..=25)
        .map(|index| {
            let id = format!("demo.queue.{serial}.{index}");
            Notification::reminder(
                t("bubble.demo.queue.title"),
                format!("{} #{index}", t("bubble.demo.queue.body")),
            )
            .with_source(id.clone())
            .with_dedup_key(id)
        })
        .collect()
}

pub struct BubbleApp {
    paths: AppPaths,
    store: SettingsStore,
    tray: Option<Tray>,
    ui: Arc<UiWindow>,
    notifications: NotificationBus,
    policy: Policy,
    bubbles: BubbleManager,
    quitting: bool,
    show_on_first_frame: bool,
    window_visible: bool,
    status: Option<Status>,
    /// 演示入口的进程内序号，保证连续点击也能独立演示。
    demo_serial: u64,
    /// 上一帧的等待队列长度，只在变化时写日志。
    last_queue_len: usize,
}

impl BubbleApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        paths: AppPaths,
        store: SettingsStore,
        test_bubbles: usize,
    ) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let ui = Arc::new(UiWindow::new());
        if let Some(hwnd) = window_handle(cc) {
            ui.set_handle(hwnd);
        } else {
            error!("无法取得设置窗口句柄，托盘将无法直接唤出窗口");
        }
        let ctx = cc.egui_ctx.clone();
        let tray = match Tray::start(Arc::new(move || ctx.request_repaint()), ui.clone()) {
            Ok(tray) => Some(tray),
            Err(error) => {
                error!("托盘启动失败：{error:#}");
                None
            }
        };
        if tray.is_none() {
            error!("托盘不可用，改为直接显示设置窗口");
        }
        let show_on_first_frame = tray.is_none();
        let notifications = NotificationBus::new();
        let policy = Policy::new(PolicyConfig::default());
        #[cfg(debug_assertions)]
        match test_bubbles {
            0 => {}
            1 => {
                info!("调试参数 --test-bubble：启动后立即发送一条测试通知");
                let _ = notifications.send(test_notification());
            }
            count => {
                info!(
                    count,
                    "调试参数 --test-stack：启动后发送提醒/警告/紧急三条测试气泡"
                );
                for notification in stack_test_notifications().into_iter().take(count) {
                    let _ = notifications.send(notification);
                }
            }
        }
        #[cfg(not(debug_assertions))]
        let _ = test_bubbles;
        Self {
            paths,
            store,
            tray,
            ui,
            notifications,
            policy,
            bubbles: BubbleManager::new(),
            quitting: false,
            show_on_first_frame,
            window_visible: false,
            status: None,
            demo_serial: 0,
            last_queue_len: 0,
        }
    }

    fn handle_tray_event(&mut self, ctx: &egui::Context, event: TrayEvent) {
        match event {
            TrayEvent::Settings => {
                info!("唤出设置窗口");
                self.show_settings(ctx);
            }
            TrayEvent::Exit => {
                info!("收到退出请求，关闭应用");
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn show_settings(&mut self, ctx: &egui::Context) {
        self.window_visible = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn hide_settings(&mut self, ctx: &egui::Context) {
        self.window_visible = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn set_autostart(&mut self, enabled: bool) {
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                error!(%error, "无法获取当前 exe 路径");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.autostart_failed")
                )));
                return;
            }
        };
        if let Err(error) = autostart::apply(enabled, &exe) {
            error!(%error, enabled, "切换开机自启失败");
            self.status = Some(Status::error(format!(
                "{}：{error}",
                t("settings.autostart_failed")
            )));
            return;
        }
        match self.store.set_autostart(enabled) {
            Ok(()) => {
                info!(enabled, "开机自启设置已保存");
                self.status = Some(Status::success(t("settings.saved")));
            }
            Err(error) => {
                error!(%error, "保存设置失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.persist_failed")
                )));
            }
        }
    }

    /// 统一处理设置落盘结果：成功给绿色提示，失败显示错误（内存值已回滚）。
    fn report_persist(&mut self, what: &str, result: std::io::Result<()>) {
        match result {
            Ok(()) => {
                info!("{what}已保存");
                self.status = Some(Status::success(t("settings.saved")));
            }
            Err(error) => {
                error!(%error, "{what}保存失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.persist_failed")
                )));
            }
        }
    }

    fn set_anchor(&mut self, anchor: Anchor) {
        let result = self.store.set_anchor(anchor);
        self.report_persist("气泡位置", result);
    }

    fn set_follow_cursor_monitor(&mut self, enabled: bool) {
        let result = self.store.set_follow_cursor_monitor(enabled);
        self.report_persist("跟随鼠标所在屏", result);
    }

    fn set_opacity(&mut self, percent: u8) {
        let result = self.store.set_opacity_percent(percent);
        self.report_persist("气泡不透明度", result);
    }

    fn set_warning_seconds(&mut self, seconds: u8) {
        let result = self.store.set_warning_seconds(seconds);
        self.report_persist("警告气泡时长", result);
    }

    fn open_dir(&mut self, path: PathBuf) {
        if let Err(error) = win_util::open_path(&path) {
            error!(%error, path = %path.display(), "打开目录失败");
            self.status = Some(Status::error(format!(
                "{}：{error}",
                t("settings.open_failed")
            )));
        }
    }

    fn send_test_notification(&mut self) {
        let sent = self.notifications.send(test_notification());
        if sent {
            info!("设置页触发测试通知");
            self.status = Some(Status::success(t("settings.notification.sent")));
        } else {
            error!("测试通知入队失败：通知通道已断开");
        }
    }

    fn next_demo_serial(&mut self) -> u64 {
        self.demo_serial = self.demo_serial.wrapping_add(1);
        self.demo_serial
    }

    fn send_demo(&mut self, notifications: Vec<Notification>) {
        let total = notifications.len();
        let mut sent = 0;
        for notification in notifications {
            if self.notifications.send(notification) {
                sent += 1;
            }
        }
        if sent == total {
            info!(sent, "设置页触发通知策略演示");
            self.status = Some(Status::success(t("settings.notification.demo_sent")));
        } else {
            error!(sent, total, "演示通知入队失败：通知通道已断开");
            self.status = Some(Status::error(t("settings.notification.demo_failed")));
        }
    }

    fn send_merge_demo(&mut self) {
        let serial = self.next_demo_serial();
        self.send_demo(merge_demo_notifications(serial));
    }

    fn send_cooldown_demo(&mut self) {
        let serial = self.next_demo_serial();
        self.send_demo(cooldown_demo_notifications(serial));
    }

    fn send_queue_demo(&mut self) {
        let serial = self.next_demo_serial();
        self.send_demo(queue_demo_notifications(serial));
    }

    fn handle_action(&mut self, action: SettingsAction) {
        match action {
            SettingsAction::SetAutostart(enabled) => self.set_autostart(enabled),
            SettingsAction::SetAnchor(anchor) => self.set_anchor(anchor),
            SettingsAction::SetFollowCursorMonitor(enabled) => {
                self.set_follow_cursor_monitor(enabled)
            }
            SettingsAction::SetOpacity(percent) => self.set_opacity(percent),
            SettingsAction::SetWarningSeconds(seconds) => self.set_warning_seconds(seconds),
            SettingsAction::OpenDataDir => self.open_dir(self.paths.data_dir.clone()),
            SettingsAction::OpenLogsDir => self.open_dir(self.paths.logs_dir.clone()),
            SettingsAction::SendTestNotification => self.send_test_notification(),
            SettingsAction::SendMergeDemo => self.send_merge_demo(),
            SettingsAction::SendCooldownDemo => self.send_cooldown_demo(),
            SettingsAction::SendQueueDemo => self.send_queue_demo(),
        }
    }
}

impl eframe::App for BubbleApp {
    /// 多 viewport 共用同一块 GL 画布：清屏必须全透明，气泡窗口外的阴影留白才能
    /// 真正透出桌面；设置窗口的内容由 CentralPanel 自绘不透明背景，不受影响。
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let events = self.tray.as_ref().map(Tray::poll).unwrap_or_default();
        for event in events {
            self.handle_tray_event(ctx, event);
        }

        if self.ui.exit_requested() {
            self.quitting = true;
        }

        if self.quitting {
            // 正在退出：不要取消关闭请求，让 eframe 结束事件循环。
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        if self.show_on_first_frame {
            self.show_on_first_frame = false;
            self.ui.show();
            self.show_settings(ctx);
        }

        if ctx.input(|input| input.viewport().close_requested()) && self.tray.is_some() {
            // 托盘常驻：关闭窗口只隐藏，进程继续运行。
            self.hide_settings(ctx);
        }

        // eframe 会在首帧渲染后强制显示窗口；只要逻辑上仍应隐藏就把它压回去。
        if !self.window_visible && !self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        // 外观设置每帧下发，改动在下一帧作用到新气泡与已显示的气泡。
        // 必须先于通知处理：启动时的 --test-bubble 气泡要在首帧就用上配置。
        let appearance = self.store.settings().appearance.clone();
        self.bubbles.configure(BubbleSettings {
            anchor: appearance.anchor,
            follow_cursor_monitor: appearance.follow_cursor_monitor,
            opacity: f32::from(appearance.opacity_percent) / 100.0,
            warning_visible: std::time::Duration::from_secs(appearance.warning_seconds.into()),
        });

        // 应用内部通知通道 → 策略引擎（合并/冷却/排队）→ 气泡组。
        // 先放行上一帧排队的通知，再处理新到达的通知，保证 FIFO 不插队。
        let now = Instant::now();
        let pumped = self.policy.pump(now, &mut self.bubbles);
        if !pumped.is_empty() {
            debug!(drained = pumped.drained(), "等待队列放行通知");
        }
        for notification in self.notifications.drain() {
            let source = notification.source.clone();
            let title = notification.title.clone();
            let outcome = self.policy.submit(notification, now, &mut self.bubbles);
            debug!(%source, %title, ?outcome, "通知策略处理完成");
        }
        let queue_len = self.policy.queue_len();
        if queue_len != self.last_queue_len {
            self.last_queue_len = queue_len;
            debug!(queue_len, "通知等待队列长度变化");
        }
        self.bubbles.update(ctx);

        let mut action = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            action = settings::general_page(
                ui,
                self.store.settings(),
                &self.paths,
                self.status
                    .as_ref()
                    .map(|status| (status.text.as_str(), status.is_error)),
            );
        });
        if let Some(action) = action {
            self.handle_action(action);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    use crate::core::notify::Severity;

    #[test]
    fn merge_demo_sends_five_reminders_from_one_source() {
        let notifications = merge_demo_notifications(7);
        assert_eq!(notifications.len(), 5);
        let source = notifications[0].source.clone();
        assert!(notifications
            .iter()
            .all(|notification| notification.source == source));
        assert!(notifications
            .iter()
            .all(|notification| notification.severity == Severity::Reminder));
    }

    #[test]
    fn cooldown_demo_shares_one_dedup_key_across_different_sources() {
        let notifications = cooldown_demo_notifications(3);
        assert_eq!(notifications.len(), 2);
        assert_ne!(notifications[0].source, notifications[1].source);
        assert_eq!(
            notifications[0].resolved_dedup_key(),
            notifications[1].resolved_dedup_key(),
            "不同来源必须共用同一个 dedupKey 才能演示冷却"
        );
    }

    #[test]
    fn queue_demo_sends_twenty_five_unique_reminders() {
        let notifications = queue_demo_notifications(4);
        assert_eq!(notifications.len(), 25);
        let sources: HashSet<&str> = notifications
            .iter()
            .map(|notification| notification.source.as_str())
            .collect();
        assert_eq!(sources.len(), 25, "来源必须唯一，否则会被合并");
        let keys: HashSet<String> = notifications
            .iter()
            .map(|notification| notification.resolved_dedup_key().into_owned())
            .collect();
        assert_eq!(keys.len(), 25, "去重键必须唯一，否则会被冷却");
        assert!(notifications
            .iter()
            .all(|notification| notification.severity == Severity::Reminder));
    }
}
