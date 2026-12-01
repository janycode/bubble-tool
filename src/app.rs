//! eframe 应用：承载设置窗口，接收托盘事件，管理进程生命周期。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tracing::{debug, error, info, warn};
use windows::Win32::Foundation::HWND;

use crate::core::config::{AppPaths, SettingsStore};
use crate::core::history::{self, HistoryEntry, HistoryLoadOutcome, HistoryStore};
use crate::core::notify::channel::{ChannelPreference, FallbackSystemChannel};
use crate::core::notify::policy::{Outcome, Policy, PolicyConfig};
use crate::core::notify::{Action, Notification, NotificationBus, Severity};
use crate::i18n::t;
use crate::platform::win::autostart;
use crate::platform::win::toast::{self, ToastEvent, WinToastSender};
use crate::platform::win::tray::{Tray, TrayBalloon, TrayEvent};
use crate::platform::win::win_util::{self, UiWindow};
use crate::ui::bubble::layout::Anchor;
use crate::ui::bubble::{BubbleManager, BubbleSettings};
use crate::ui::settings::{self, SettingsAction, SettingsPage};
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

/// 写一条历史；失败只记日志，不影响通知送达。
fn record_entry(history: &mut HistoryStore, entry: HistoryEntry) {
    let title = entry.title.clone();
    if let Err(error) = history.record(entry) {
        warn!(%error, %title, "写入通知历史失败");
    }
}

/// 把一次策略提交结果写入历史（直显/冷却/溢出淘汰；合并与入队不记录）。
fn record_outcome(
    history: &mut HistoryStore,
    received: &Notification,
    outcome: &Outcome,
    timestamp: i64,
) {
    for entry in history::entries_for_outcome(outcome, received, timestamp) {
        record_entry(history, entry);
    }
}

/// 把队列放行、真正上屏的通知写入历史；droppable 来源不入历史。
fn record_delivered(history: &mut HistoryStore, delivered: &[Notification], timestamp: i64) {
    for notification in delivered {
        if notification.droppable {
            continue;
        }
        record_entry(history, HistoryEntry::bubble(notification, timestamp));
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
///
/// 系统通知通道使用独立文案（Toast 里没有动作按钮，点击只打开设置窗口）。
fn test_notification(channel: ChannelPreference) -> Notification {
    let id = format!("test.{}", next_test_serial());
    let (title, body) = match channel {
        ChannelPreference::System => (t("bubble.system.test.title"), t("bubble.system.test.body")),
        _ => (t("bubble.test.title"), t("bubble.test.body")),
    };
    let notification = Notification::reminder(title, body)
        .with_source(id.clone())
        .with_dedup_key(id)
        .with_channel(channel);
    match channel {
        ChannelPreference::System => notification,
        _ => notification.with_actions(test_actions()),
    }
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
    policy: Policy<FallbackSystemChannel<WinToastSender, TrayBalloon>>,
    /// 运行中点击 Toast 的通知事件（WinRT 线程投递）。
    toast_events: crossbeam_channel::Receiver<ToastEvent>,
    bubbles: BubbleManager,
    /// 最近 200 条通知历史（含冷却/溢出抑制记录）。
    history: HistoryStore,
    /// 当前设置页；托盘「通知历史」可直接切到历史页。
    settings_page: SettingsPage,
    /// 历史页的级别筛选，`None` 为全部。
    history_filter: Option<Severity>,
    /// 清空历史前的二次确认状态。
    clear_history_confirm: bool,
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
        test_toast: bool,
    ) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let ui = Arc::new(UiWindow::new());
        if let Some(hwnd) = window_handle(cc) {
            ui.set_handle(hwnd);
        } else {
            error!("无法取得设置窗口句柄，托盘将无法直接唤出窗口");
        }
        let ctx = cc.egui_ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || ctx.request_repaint());
        let tray = match Tray::start(wake.clone(), ui.clone()) {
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

        // 系统通知通道：开始菜单快捷方式注册 AUMID（失败不致命），
        // Toast 不可用或发送失败时由 FallbackSystemChannel 回落托盘 balloon。
        match toast::register_aumid() {
            Ok(shortcut) => info!(shortcut = %shortcut.display(), "AUMID 注册完成"),
            Err(error) => warn!(%error, "AUMID 注册失败，系统通知将回落托盘 balloon"),
        }
        let (toast_tx, toast_rx) = crossbeam_channel::unbounded();
        let toast_ui = ui.clone();
        let toast_wake = wake.clone();
        let toast_sender = WinToastSender::new(Arc::new(move || {
            let _ = toast_tx.send(ToastEvent::Activated);
            toast_ui.show();
            toast_wake();
        }));
        let tray_balloon = TrayBalloon::new(tray.as_ref());
        debug!(
            balloon_available = tray_balloon.is_available(),
            "系统通知回退链已就绪（Toast → 托盘 balloon）"
        );
        let system = FallbackSystemChannel::new(toast_sender, tray_balloon);

        let notifications = NotificationBus::new();
        let policy = Policy::with_system(PolicyConfig::default(), system);
        #[cfg(debug_assertions)]
        match test_bubbles {
            0 => {}
            1 => {
                info!("调试参数 --test-bubble：启动后立即发送一条测试通知");
                let _ = notifications.send(test_notification(ChannelPreference::Auto));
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
        #[cfg(debug_assertions)]
        if test_toast {
            info!("调试参数 --test-toast：启动后立即发送一条系统通知测试");
            let _ = notifications.send(test_notification(ChannelPreference::System));
        }
        #[cfg(not(debug_assertions))]
        {
            let _ = test_bubbles;
            let _ = test_toast;
        }
        let (history, history_outcome) = HistoryStore::load(&paths.history_file);
        match &history_outcome {
            HistoryLoadOutcome::Repaired { skipped } => {
                warn!(skipped, path = %paths.history_file.display(), "通知历史文件有损坏，已重建");
            }
            HistoryLoadOutcome::Unreadable(reason) => {
                warn!(%reason, path = %paths.history_file.display(), "通知历史不可读，从空历史开始");
            }
            HistoryLoadOutcome::Loaded | HistoryLoadOutcome::Missing => {
                debug!(entries = history.len(), "通知历史已加载");
            }
        }
        Self {
            paths,
            store,
            tray,
            ui,
            notifications,
            policy,
            toast_events: toast_rx,
            bubbles: BubbleManager::new(),
            history,
            settings_page: SettingsPage::General,
            history_filter: None,
            clear_history_confirm: false,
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
            TrayEvent::History => {
                info!("托盘打开通知历史");
                self.settings_page = SettingsPage::History;
                self.show_settings(ctx);
            }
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

    fn set_test_channel(&mut self, channel: ChannelPreference) {
        let result = self.store.set_test_channel(channel);
        self.report_persist("测试源通道", result);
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
        let channel = self.store.settings().notification.test_channel;
        let sent = self.notifications.send(test_notification(channel));
        if sent {
            info!(?channel, "设置页触发测试通知");
            self.status = Some(Status::success(t("settings.notification.sent")));
        } else {
            error!("测试通知入队失败：通知通道已断开");
        }
    }

    /// 「系统通知测试」固定走仅系统通道，不受测试源通道下拉影响。
    fn send_system_test_notification(&mut self) {
        let sent = self
            .notifications
            .send(test_notification(ChannelPreference::System));
        if sent {
            info!("设置页触发系统通知测试");
            self.status = Some(Status::success(t("settings.notification.system_sent")));
        } else {
            error!("系统通知测试入队失败：通知通道已断开");
            self.status = Some(Status::error(t("settings.notification.demo_failed")));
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

    fn clear_history(&mut self) {
        match self.history.clear() {
            Ok(()) => {
                info!("通知历史已清空");
                self.clear_history_confirm = false;
                self.status = Some(Status::success(t("history.cleared")));
            }
            Err(error) => {
                error!(%error, "清空通知历史失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("history.clear_failed")
                )));
            }
        }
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
            SettingsAction::SetTestChannel(channel) => self.set_test_channel(channel),
            SettingsAction::OpenDataDir => self.open_dir(self.paths.data_dir.clone()),
            SettingsAction::OpenLogsDir => self.open_dir(self.paths.logs_dir.clone()),
            SettingsAction::SendTestNotification => self.send_test_notification(),
            SettingsAction::SendSystemTestNotification => self.send_system_test_notification(),
            SettingsAction::SendMergeDemo => self.send_merge_demo(),
            SettingsAction::SendCooldownDemo => self.send_cooldown_demo(),
            SettingsAction::SendQueueDemo => self.send_queue_demo(),
            SettingsAction::ShowPage(page) => {
                self.settings_page = page;
                self.clear_history_confirm = false;
            }
            SettingsAction::SetHistoryFilter(severity) => self.history_filter = severity,
            SettingsAction::RequestClearHistory => self.clear_history_confirm = true,
            SettingsAction::CancelClearHistory => self.clear_history_confirm = false,
            SettingsAction::ConfirmClearHistory => self.clear_history(),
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
        let toast_events: Vec<ToastEvent> = self.toast_events.try_iter().collect();
        for event in toast_events {
            match event {
                ToastEvent::Activated => {
                    info!("Toast 被点击，打开设置窗口");
                    self.show_settings(ctx);
                }
            }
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
        // 送达与抑制同时写入历史，合并与入队本身不记录。
        let now = Instant::now();
        let now_unix = history::now_unix_seconds();
        let pumped = self.policy.pump(now, &mut self.bubbles);
        if !pumped.is_empty() {
            debug!(
                drained = pumped.drained(),
                delivered = pumped.delivered.len(),
                merged = pumped.merged,
                "等待队列放行通知"
            );
        }
        record_delivered(&mut self.history, &pumped.delivered, now_unix);
        for notification in self.notifications.drain() {
            let source = notification.source.clone();
            let title = notification.title.clone();
            let outcome = self
                .policy
                .submit(notification.clone(), now, &mut self.bubbles);
            debug!(%source, %title, ?outcome, "通知策略处理完成");
            record_outcome(&mut self.history, &notification, &outcome, now_unix);
        }
        let queue_len = self.policy.queue_len();
        if queue_len != self.last_queue_len {
            self.last_queue_len = queue_len;
            debug!(queue_len, "通知等待队列长度变化");
        }
        self.bubbles.update(ctx);

        let mut action = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            let view = settings::SettingsView {
                page: self.settings_page,
                settings: self.store.settings(),
                paths: &self.paths,
                status: self
                    .status
                    .as_ref()
                    .map(|status| (status.text.as_str(), status.is_error)),
                history: settings::HistoryView {
                    store: &self.history,
                    filter: self.history_filter,
                    clear_confirm: self.clear_history_confirm,
                },
            };
            action = settings::settings_page(ui, &view);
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
    use std::time::Duration;

    use crate::core::history::{Delivery, SuppressReason};
    use crate::core::notify::policy::BubbleHost;
    use crate::core::notify::Severity;
    use crate::test_support::TempDir;

    /// 内存版气泡宿主，容量可调，用于验证「策略 → 历史」写入路径。
    struct StubBubbles {
        capacity: usize,
        visible: Vec<Notification>,
    }

    impl StubBubbles {
        fn new(capacity: usize) -> Self {
            Self {
                capacity,
                visible: Vec::new(),
            }
        }

        /// 模拟气泡自动消失：腾出可见槽位。
        fn clear(&mut self) {
            self.visible.clear();
        }
    }

    impl BubbleHost for StubBubbles {
        fn active_count(&self) -> usize {
            self.visible.len()
        }

        fn capacity(&self) -> usize {
            self.capacity
        }

        fn has_source(&self, source: &str) -> bool {
            self.visible
                .iter()
                .any(|notification| notification.source == source)
        }

        fn bump(&mut self, source: &str) -> bool {
            self.has_source(source)
        }

        fn try_show(&mut self, notification: Notification) -> Result<(), Box<Notification>> {
            if self.visible.len() >= self.capacity {
                return Err(Box::new(notification));
            }
            self.visible.push(notification);
            Ok(())
        }
    }

    #[test]
    fn policy_outcomes_and_queue_release_feed_history_without_duplicates() {
        let dir = TempDir::new("app-history-pipeline");
        let path = dir.path().join("history.jsonl");
        let (mut history, _) = HistoryStore::load(&path);
        let mut policy = Policy::default();
        let mut host = StubBubbles::new(1);
        let t0 = Instant::now();

        let first = Notification::reminder("CPU 过高", "正文").with_source("perf");
        let repeat = first.clone();
        let second = Notification::reminder("内存过高", "正文").with_source("memory");

        let outcome = policy.submit(first.clone(), t0, &mut host);
        assert_eq!(outcome, Outcome::Shown);
        record_outcome(&mut history, &first, &outcome, 100);
        assert_eq!(history.len(), 1, "直显写入一条送达");

        let outcome = policy.submit(repeat.clone(), t0 + Duration::from_secs(1), &mut host);
        assert_eq!(outcome, Outcome::Merged);
        record_outcome(&mut history, &repeat, &outcome, 101);
        assert_eq!(history.len(), 1, "合并不得重复记一条送达");

        let outcome = policy.submit(second.clone(), t0 + Duration::from_secs(2), &mut host);
        assert_eq!(outcome, Outcome::Queued { evicted: None });
        record_outcome(&mut history, &second, &outcome, 102);
        assert_eq!(history.len(), 1, "入队尚未送达，不记录");

        host.clear();
        let pumped = policy.pump(t0 + Duration::from_secs(3), &mut host);
        assert_eq!(pumped.delivered.len(), 1);
        record_delivered(&mut history, &pumped.delivered, 103);
        assert_eq!(history.len(), 2, "队列放行记一条送达");

        host.clear();
        let outcome = policy.submit(first.clone(), t0 + Duration::from_secs(4), &mut host);
        assert_eq!(outcome, Outcome::CooldownSuppressed);
        record_outcome(&mut history, &first, &outcome, 104);

        let key_hint = Notification::reminder("按键提示", "正文")
            .with_source("key-hint")
            .with_droppable(true);
        record_delivered(&mut history, &[key_hint], 105);
        assert_eq!(history.len(), 3, "droppable 通知不入历史");

        let entries = history.filtered(None);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].reason, Some(SuppressReason::Cooldown));
        assert_eq!(entries[0].title, "CPU 过高");
        assert_eq!(entries[1].title, "内存过高");
        assert_eq!(entries[1].delivery, Delivery::Bubble);
        assert_eq!(entries[1].timestamp, 103);
        assert_eq!(entries[2].timestamp, 100);

        let (reloaded, _) = HistoryStore::load(&path);
        assert_eq!(reloaded.len(), 3, "重启后历史仍可读");
    }

    #[test]
    fn test_notification_carries_the_requested_channel() {
        let cases = [
            (ChannelPreference::Auto, 2),
            (ChannelPreference::Bubble, 2),
            (ChannelPreference::System, 0),
        ];
        for (channel, actions) in cases {
            let notification = test_notification(channel);
            assert_eq!(notification.channel, channel, "{channel:?}");
            assert_eq!(
                notification.actions.len(),
                actions,
                "系统通知没有动作按钮：{channel:?}"
            );
        }
        assert_eq!(
            test_notification(ChannelPreference::System).title,
            t("bubble.system.test.title")
        );
    }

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
