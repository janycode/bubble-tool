//! eframe 应用：承载设置窗口，接收托盘事件，管理进程生命周期。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tracing::{debug, error, info, warn};
use windows::Win32::Foundation::HWND;

use crate::core::config::{
    AppPaths, KeyHintPreset, KeyHintSettings, MiniBarSettings, PerformanceSettings, Settings,
    SettingsStore, SoundChoice, SoundSettings, ThemeMode, UpdateSettings, WindowMemory,
};
use crate::core::dnd::{self, DndState, EnvironmentState, LocalClock};
use crate::core::history::{self, HistoryEntry, HistoryLoadOutcome, HistoryStore, SuppressReason};
use crate::core::keyhint::{custom_rule, Hint, KEYHINT_SOURCE};
use crate::core::marketplace::service::{MarketplaceEvent, MarketplaceService};
use crate::core::marketplace::{
    InstallPermissionView, InstallState, MarketplaceError, MarketplaceListing,
};
use crate::core::notify::channel::{ChannelPreference, Delivery, FallbackSystemChannel};
use crate::core::notify::policy::{Outcome, Policy, PolicyConfig};
use crate::core::notify::{Action, Notification, NotificationBus, Severity};
use crate::core::plugins::config::{self, ConfigRepository};
use crate::core::plugins::install::PluginStore;
use crate::core::plugins::runtime::{self, PluginRuntime, PluginSummary, RuntimeEvent};
use crate::core::quickjs::manager::QuickJsRuntime;
use crate::core::sound::{SoundEvent, SoundQuiet, SoundService};
use crate::core::sources::performance::ThresholdMonitor;
use crate::core::sources::status_card::shared_store;
use crate::core::todos::{self, Todo, TodoLoadOutcome, TodoStore};
use crate::core::updater::{self, UpdateConfig, UpdateEvent, UpdateService, UpdateStatus};
use crate::i18n::{fill, t};
#[cfg(debug_assertions)]
use crate::inject_debug_card;
use crate::platform::win::autostart;
use crate::platform::win::clock;
use crate::platform::win::keyboard::KeyHintService;
use crate::platform::win::metrics::MetricsService;
use crate::platform::win::screen;
use crate::platform::win::session;
use crate::platform::win::sound::SystemSoundPlayer;
use crate::platform::win::taskbar::TaskbarWatcher;
use crate::platform::win::toast::{self, ToastEvent, WinToastSender};
use crate::platform::win::tray::{
    PauseKind, PauseRequest, Tray, TrayBalloon, TrayEvent, TrayState,
};
use crate::platform::win::win_util::{self, UiWindow};
use crate::ui::bubble::layout::Anchor;
use crate::ui::bubble::{BubbleManager, BubbleSettings};
use crate::ui::minibar::{EmbedFallback, MiniBar, MiniBarContext};
use crate::ui::plugin_form::FormDraft;
use crate::ui::preview::{
    self, InstanceAliasEdit, PreviewAction, PreviewAnchor, PreviewPanel, PreviewRuntime,
    PreviewView,
};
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

/// 把队列放行、改走系统通道的通知写入历史；droppable 来源不入历史。
fn record_system_delivered(history: &mut HistoryStore, delivered: &[Notification], timestamp: i64) {
    for notification in delivered {
        if notification.droppable {
            continue;
        }
        record_entry(history, HistoryEntry::system(notification, timestamp));
    }
}

/// 只有真正送达的通知才发声：合并、冷却、免打扰、入队与溢出都不响。
///
/// 按键提示（`droppable`）按 plan.md §2.2 不响铃；系统通知全部失败时也不响。
fn sound_severity_for_outcome(notification: &Notification, outcome: &Outcome) -> Option<Severity> {
    if notification.droppable {
        return None;
    }
    match outcome {
        Outcome::Shown => Some(notification.severity),
        // Toast 由系统播放提示音；只有回退到托盘 balloon 时才由应用补声音。
        Outcome::SystemDelivered(Delivery::Balloon) => Some(notification.severity),
        Outcome::SystemDelivered(Delivery::Toast)
        | Outcome::SystemDelivered(Delivery::Failed)
        | Outcome::Merged
        | Outcome::CooldownSuppressed
        | Outcome::SuppressedDnd { .. }
        | Outcome::Queued { .. }
        | Outcome::DroppedOverflow => None,
    }
}

/// 等待队列放行（已真正上屏）的通知是否发声。
fn sound_severity_for_bubble(notification: &Notification) -> Option<Severity> {
    (!notification.droppable).then_some(notification.severity)
}

/// 按键提示气泡：提醒级、可丢弃、不响、不入历史（plan.md §2.2、§5.9）。
fn keyhint_notification(hint: &Hint) -> Notification {
    Notification::reminder(hint.text.clone(), "")
        .with_source(KEYHINT_SOURCE)
        .with_dedup_key(format!("{KEYHINT_SOURCE}:{}", hint.rule_id))
        .with_droppable(true)
}

/// 应用更新提示的来源 id（plan.md §2.11）。
const UPDATE_SOURCE: &str = "app-update";

/// 更新就绪/可下载时给用户一条提醒气泡；同一版本只提示一次（冷却键按版本）。
fn update_notification(event: &UpdateEvent) -> Option<Notification> {
    let (title, body, version, kind) = match event {
        UpdateEvent::Ready { version, .. } => (
            t("update.notify.ready.title"),
            t("update.notify.ready.body").replace("{version}", version),
            version,
            "ready",
        ),
        UpdateEvent::Available { version, .. } => (
            t("update.notify.available.title"),
            t("update.notify.available.body").replace("{version}", version),
            version,
            "available",
        ),
        _ => return None,
    };
    Some(
        Notification::reminder(title, body)
            .with_source(UPDATE_SOURCE)
            .with_dedup_key(format!("{UPDATE_SOURCE}.{kind}.{version}")),
    )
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
#[cfg(debug_assertions)]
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

/// 到期待办生成的警告级通知：来源固定 `todo`，去重键按待办 id。
fn todo_reminder_notification(todo: &Todo) -> Notification {
    Notification::warning(
        todo.title.clone(),
        format!("{} {}", t("bubble.todo.body"), todos::format_due(todo.due)),
    )
    .with_source(todos::TODO_SOURCE)
    .with_dedup_key(todos::reminder_dedup_key(todo.id))
}

/// 由设置与免打扰状态推导托盘 tooltip 与勾选状态（纯函数，便于单测）。
///
/// 手动暂停优先展示「已暂停至 HH:MM」；否则计划时段生效时展示时段；
/// 都没有时回退为应用名。
fn tray_state(
    clock: LocalClock,
    settings: &Settings,
    state: DndState,
    pause_kind: Option<PauseKind>,
) -> TrayState {
    let paused_kind = if state.paused_manual {
        Some(pause_kind.unwrap_or(PauseKind::Active))
    } else {
        None
    };
    let schedule = &settings.dnd.schedule;
    let tooltip = if let Some(until) = settings.dnd.manual_until.filter(|_| state.paused_manual) {
        format!(
            "{} {}",
            t("tray.tooltip.paused_until"),
            dnd::format_minutes(dnd::local_minute_of_epoch(clock, until))
        )
    } else if state.in_schedule {
        format!(
            "{} {}–{}",
            t("tray.tooltip.schedule"),
            dnd::format_minutes(schedule.start_minutes),
            dnd::format_minutes(schedule.end_minutes)
        )
    } else {
        t("app.tray_tooltip").to_owned()
    };
    TrayState {
        paused_kind,
        tooltip,
    }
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
    /// 本地待办清单（`todos.json`），到期提醒只发一次。
    todos: TodoStore,
    /// 当前设置页；托盘「通知历史」可直接切到历史页。
    settings_page: SettingsPage,
    /// 从预览插件卡片跳转时要定位的插件 id（插件页高亮）。
    settings_focus_plugin: Option<String>,
    /// 定位插件是否还需滚动到可见区域（跳转后的首次绘制后清除）。
    settings_focus_scroll: bool,
    /// 历史页的级别筛选，`None` 为全部。
    history_filter: Option<Severity>,
    /// 清空历史前的二次确认状态。
    clear_history_confirm: bool,
    quitting: bool,
    show_on_first_frame: bool,
    window_visible: bool,
    /// 与迷你条点击回调共享的可见性标记：设置窗口可见时不再 poke（poke 会挪窗）。
    window_visible_flag: Arc<std::sync::atomic::AtomicBool>,
    status: Option<Status>,
    /// 当前状态提示的展示时刻；超时后由 [`BubbleApp::tick_status`] 清除。
    status_at: Option<std::time::Instant>,
    /// 窗口尺寸/位置的内存副本；每帧刷新，隐藏/退出时落盘。
    last_window_memory: Option<WindowMemory>,
    /// 演示入口的进程内序号，保证连续点击也能独立演示。
    demo_serial: u64,
    /// 上一帧的等待队列长度，只在变化时写日志。
    last_queue_len: usize,
    /// 本会话最近一次由托盘选择的暂停时长；重启后从磁盘恢复为 `None`。
    pause_kind: Option<PauseKind>,
    /// 上一次推给托盘的展示状态，避免每帧刷新 tooltip。
    last_tray_state: Option<TrayState>,
    /// 当前锁屏/全屏检测结果，每帧刷新。
    environment: EnvironmentState,
    /// 上一次写入策略的免打扰状态；只有变化时才更新策略并记日志。
    last_dnd_state: Option<DndState>,
    /// 后台声音服务；播放不阻塞 UI，失败不影响通知送达。
    sound: SoundService,
    /// 已下发给声音服务的设置，变化时同步。
    last_sound_settings: SoundSettings,
    /// 当前静默状态（含锁屏/全屏）。
    sound_quiet: SoundQuiet,
    /// 声明式插件运行时（独立调度线程 + 假 HTTP 可注入）。
    plugins: PluginRuntime,
    /// QuickJS 插件运行时：每插件独立线程/运行时，事件与声明式共用同一套模型。
    quickjs: QuickJsRuntime,
    /// 设置页展示的插件摘要（安装/启停/配置变更后刷新）。
    plugin_summaries: Vec<PluginSummary>,
    /// 设置页配置草稿；保存成功后丢弃，重新从磁盘读取。
    plugin_forms: BTreeMap<String, FormDraft>,
    /// 集市后台服务（索引拉取、下载与安装都在独立线程）。
    marketplace: MarketplaceService,
    /// 集市列表：签名索引条目与已安装注册表合并后的状态。
    marketplace_listings: Vec<MarketplaceListing>,
    /// 集市页忙状态（刷新/准备安装/安装/卸载进行中）。
    marketplace_busy: bool,
    /// 集市页最近一次错误；成功刷新后清空。
    marketplace_error: Option<MarketplaceError>,
    /// 已下载并校验、等待权限确认的安装包。
    marketplace_pending: Option<InstallPermissionView>,
    /// 待确认卸载的插件 id。
    marketplace_confirm_uninstall: Option<String>,
    /// 是否已成功加载过集市（首次进入页签自动刷新一次）。
    marketplace_loaded: bool,
    /// 全局键盘钩子服务；启动失败时为 `None`，其余功能不受影响。
    key_hints: Option<KeyHintService>,
    /// 已下发给钩子线程的按键提示设置，变化时同步。
    last_keyhint_settings: KeyHintSettings,
    /// 1 Hz 系统指标采样；状态卡片缓存由它写入（#14 预览读取）。
    metrics: MetricsService,
    /// 已下发给采样线程的性能阈值，变化时同步。
    last_performance_settings: PerformanceSettings,
    /// CPU/内存持续时长、磁盘与电量的边沿判定。
    threshold_monitor: ThresholdMonitor,
    /// 托盘左键唤出的预览面板（#14）：独立 viewport，只读状态卡片快照。
    preview: PreviewPanel,
    /// 悬浮迷你条（#25）：独立 deferred viewport，点击打开预览。
    minibar: MiniBar,
    /// Win11 任务栏嵌入探测缓存（#26）：限频刷新，只在请求嵌入时调用。
    taskbar: TaskbarWatcher,
    /// 本会话运行时嵌入失败后的回退原因；粘性，重新打开开关才重试。
    minibar_embed_fallback: Option<EmbedFallback>,
    /// 设置页展示的嵌入提示（初始化失败或运行时回退）。
    minibar_embed_notice: Option<EmbedFallback>,
    /// 应用自更新服务（#30）：后台检查/下载，安装助手在退出后替换 exe。
    updater: UpdateService,
    /// 后台线程写入、设置页读取的更新状态快照。
    update_status: UpdateStatus,
    /// 已下发给更新服务的设置，变化时同步。
    last_update_settings: UpdateSettings,
    /// 已应用的界面主题；与设置不同时在下一帧同步（含跟随系统）。
    theme_applied: Option<ThemeMode>,
    /// 调试构建：首帧打开预览面板（QA 截图用）。
    #[cfg(debug_assertions)]
    debug_preview_pending: bool,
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
        let environment = session::detect(ui.handle());
        info!(
            locked = environment.locked,
            fullscreen = environment.fullscreen,
            "锁屏/全屏检测已就绪"
        );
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
        // 调试构建支持 `--settings` 直接显示设置窗口，便于截图/冒烟。
        let show_on_first_frame = tray.is_none()
            || (cfg!(debug_assertions) && std::env::args().any(|arg| arg == "--settings"));
        // 调试构建：QA 可用 BUBBLETOOL_DEBUG_CARD 注入示例 Nacos 明细卡。
        #[cfg(debug_assertions)]
        if std::env::var_os("BUBBLETOOL_DEBUG_CARD").is_some() {
            inject_debug_card();
        }
        // 调试构建：QA 可用 BUBBLETOOL_SETTINGS_PAGE 指定初始设置页。
        let initial_page = if cfg!(debug_assertions) {
            std::env::var("BUBBLETOOL_SETTINGS_PAGE")
                .ok()
                .and_then(|name| settings::page_from_name(&name))
        } else {
            None
        };

        // 系统通知通道：开始菜单快捷方式注册 AUMID（失败不致命），
        // Toast 不可用或发送失败时由 FallbackSystemChannel 回退托盘 balloon。
        match toast::register_aumid() {
            Ok(shortcut) => info!(shortcut = %shortcut.display(), "AUMID 注册完成"),
            Err(error) => warn!(%error, "AUMID 注册失败，系统通知将回退托盘 balloon"),
        }
        let (toast_tx, toast_rx) = crossbeam_channel::unbounded();
        let toast_ui = ui.clone();
        let toast_wake = wake.clone();
        let toast_sender = WinToastSender::new(Arc::new(move || {
            let _ = toast_tx.send(ToastEvent::Activated);
            // 点击 Toast 打开预览面板：只唤醒隐藏窗口，不显示/激活设置窗口。
            toast_ui.poke();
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
        let last_sound_settings = store.settings().sound.clone();
        let sound = SoundService::start(SystemSoundPlayer::new, last_sound_settings.clone());
        let plugin_store = PluginStore::new(paths.plugins_dir.clone());
        let seeded = crate::core::plugins::seed::seed_official_packages(&plugin_store);
        if !seeded.is_empty() {
            info!(count = seeded.len(), "官方插件首次播种完成");
        }
        let plugins = PluginRuntime::spawn(plugin_store.clone(), paths.secrets_file.clone());
        let quickjs = QuickJsRuntime::spawn(plugin_store.clone(), paths.secrets_file.clone());
        let marketplace = MarketplaceService::spawn(plugin_store.clone());
        let plugin_summaries = runtime::load_summaries(&plugin_store, &paths.secrets_file);
        for summary in &plugin_summaries {
            if let Some(warning) = &summary.config_warning {
                warn!(plugin = %summary.id, %warning, "插件配置加载提示");
            }
            if let Some(error) = &summary.load_error {
                warn!(plugin = %summary.id, %error, "插件包加载失败");
            }
        }
        info!(count = plugin_summaries.len(), "已安装插件摘要已加载");
        let last_keyhint_settings = store.settings().keyhint.clone();
        let key_hints = match KeyHintService::start(wake.clone()) {
            Ok(service) => {
                service.apply_settings(&last_keyhint_settings);
                Some(service)
            }
            Err(error) => {
                error!("键盘钩子服务启动失败，按键提示不可用：{error:#}");
                None
            }
        };
        let last_performance_settings = store.settings().performance.clone();
        let metrics =
            MetricsService::start(last_performance_settings.clone(), shared_store().clone());
        // 预览面板在自己的 viewport 回调里触发刷新，不依赖根窗口跑帧。
        let refresher = metrics.refresher();
        let preview = PreviewPanel::new(PreviewRuntime {
            refresh: Arc::new(move || {
                info!("预览面板请求立即刷新系统指标");
                refresher.refresh();
            }),
        });
        // 迷你条点击与托盘左键同路径：请根窗口跑一帧处理 Preview 请求。
        // 设置窗口可见时不能 poke（poke 会把窗口挪到屏幕外再隐藏），只唤醒重绘。
        let window_visible_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let minibar_ui = ui.clone();
        let minibar_wake = wake.clone();
        let minibar_visible = window_visible_flag.clone();
        let minibar = MiniBar::new(Arc::new(move || {
            minibar_wake();
            if !minibar_visible.load(std::sync::atomic::Ordering::SeqCst) {
                minibar_ui.poke();
            }
        }));
        let (todos, todos_outcome) = TodoStore::load(&paths.todos_file);
        match &todos_outcome {
            TodoLoadOutcome::Rebuilt { reason } => {
                warn!(%reason, path = %paths.todos_file.display(), "待办文件损坏，已重建为空清单");
            }
            TodoLoadOutcome::Unreadable(reason) => {
                warn!(%reason, path = %paths.todos_file.display(), "待办文件不可读，从空清单开始");
            }
            TodoLoadOutcome::Loaded | TodoLoadOutcome::Missing => {
                debug!(count = todos.len(), "待办清单已加载");
            }
        }
        // 迷你条「待办」显示项只读共享计数：启动发布一次，之后仅在清单变化时更新。
        shared_store().set_todos_pending(todos.pending_count());
        // 应用自更新：后台线程负责 5 分钟首检 + 6 小时周期，UI 只读状态快照。
        let last_update_settings = store.settings().update.clone();
        let current_version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
            .unwrap_or_else(|_| semver::Version::new(0, 0, 0));
        let updater = UpdateService::spawn(
            paths.update_dir.clone(),
            current_version,
            UpdateConfig::from_settings(&last_update_settings),
        );
        let update_status = updater.status();
        let mut app = Self {
            paths,
            store,
            tray,
            ui,
            notifications,
            policy,
            toast_events: toast_rx,
            bubbles: BubbleManager::new(),
            history,
            todos,
            settings_page: initial_page.unwrap_or_default(),
            settings_focus_plugin: None,
            settings_focus_scroll: false,
            history_filter: None,
            clear_history_confirm: false,
            quitting: false,
            show_on_first_frame,
            window_visible: false,
            window_visible_flag,
            // 调试构建：QA 可用 BUBBLETOOL_DEBUG_STATUS 预置一条状态提示。
            status: if cfg!(debug_assertions)
                && std::env::var_os("BUBBLETOOL_DEBUG_STATUS").is_some()
            {
                Some(Status::success(t("settings.saved")))
            } else {
                None
            },
            status_at: None,
            last_window_memory: None,
            demo_serial: 0,
            last_queue_len: 0,
            pause_kind: None,
            last_tray_state: None,
            environment,
            last_dnd_state: None,
            sound,
            last_sound_settings,
            sound_quiet: SoundQuiet::OFF,
            plugins,
            quickjs,
            plugin_summaries,
            plugin_forms: BTreeMap::new(),
            marketplace,
            marketplace_listings: Vec::new(),
            marketplace_busy: false,
            marketplace_error: None,
            marketplace_pending: None,
            marketplace_confirm_uninstall: None,
            marketplace_loaded: false,
            key_hints,
            last_keyhint_settings,
            metrics,
            last_performance_settings,
            threshold_monitor: ThresholdMonitor::default(),
            preview,
            minibar,
            taskbar: TaskbarWatcher::new(),
            minibar_embed_fallback: None,
            minibar_embed_notice: None,
            updater,
            update_status,
            last_update_settings,
            theme_applied: None,
            #[cfg(debug_assertions)]
            debug_preview_pending: std::env::var_os("BUBBLETOOL_DEBUG_PREVIEW").is_some(),
        };
        app.sync_theme(&cc.egui_ctx);
        app
    }

    /// 采样线程每秒回传的样本 → 阈值判定 → 通知总线。
    ///
    /// 提醒同样经过策略引擎：免打扰静默、冷却与通道决策都不在这里重复实现。
    fn poll_performance(&mut self) {
        let performance = self.store.settings().performance.clone();
        if performance != self.last_performance_settings {
            debug!(?performance, "性能与电量阈值设置已更新");
            self.metrics.set_settings(performance.clone());
            self.last_performance_settings = performance.clone();
        }
        for sample in self.metrics.drain() {
            for alert in self.threshold_monitor.observe(&sample, &performance) {
                debug!(
                    kind = ?alert.kind,
                    percent = alert.percent,
                    threshold = alert.threshold,
                    "性能/电量阈值提醒"
                );
                if !self.notifications.send(alert.notification()) {
                    debug!("性能/电量提醒入队失败：通知通道已断开");
                }
            }
        }
    }

    fn handle_tray_event(&mut self, ctx: &egui::Context, event: TrayEvent) {
        match event {
            TrayEvent::Preview => {
                info!("托盘左键请求预览面板");
                self.toggle_preview(ctx);
            }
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
            TrayEvent::Pause(request) => self.handle_pause(request),
        }
    }

    /// 托盘/设置页的暂停操作：写入截止时间并立即刷新托盘状态。
    fn handle_pause(&mut self, request: PauseRequest) {
        let clock_now = clock::now();
        let (until, kind, message) = match request {
            PauseRequest::OneHour => (
                Some(dnd::pause_for_one_hour(clock_now)),
                Some(PauseKind::OneHour),
                t("tray.pause.saved_until"),
            ),
            PauseRequest::Today => (
                Some(dnd::pause_until_end_of_day(clock_now)),
                Some(PauseKind::Today),
                t("tray.pause.saved_until"),
            ),
            PauseRequest::Resume => (None, None, t("tray.pause.resumed")),
        };
        match self.store.set_dnd_manual_until(until) {
            Ok(()) => {
                self.pause_kind = kind;
                info!(?request, ?until, "暂停通知状态已更新");
                self.status = Some(Status::success(match until {
                    Some(until) => format!(
                        "{} {}",
                        message,
                        dnd::format_minutes(dnd::local_minute_of_epoch(clock_now, until))
                    ),
                    None => message.to_owned(),
                }));
            }
            Err(error) => {
                error!(%error, ?request, "保存暂停状态失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.persist_failed")
                )));
            }
        }
        self.refresh_dnd();
    }

    /// 重新评估免打扰状态：更新策略引擎与托盘 tooltip/菜单状态。
    ///
    /// 计划与手动暂停由本地时钟推导，锁屏/全屏来自每帧缓存的环境检测；
    /// 只有状态变化时才写入策略，避免每帧重复计算日志。
    fn refresh_dnd(&mut self) -> (LocalClock, DndState) {
        let clock_now = clock::now();
        let state =
            dnd::evaluate(clock_now, &self.store.settings().dnd).with_environment(self.environment);
        if self.last_dnd_state != Some(state) {
            self.last_dnd_state = Some(state);
            debug!(
                paused_manual = state.paused_manual,
                in_schedule = state.in_schedule,
                locked = state.locked,
                fullscreen = state.fullscreen,
                "免打扰状态变化"
            );
            self.policy.set_dnd(state);
        }
        if !state.paused_manual {
            self.pause_kind = None;
        }
        let desired = tray_state(clock_now, self.store.settings(), state, self.pause_kind);
        if self.last_tray_state.as_ref() != Some(&desired) {
            debug!(
                paused = desired.paused_kind.is_some(),
                tooltip = %desired.tooltip,
                "托盘免打扰状态更新"
            );
            if let Some(tray) = self.tray.as_ref() {
                tray.apply_state(desired.clone());
            }
            self.last_tray_state = Some(desired);
        }
        (clock_now, state)
    }

    /// 把最新设置与免打扰状态同步给后台声音服务；只在变化时发命令。
    fn sync_sound(&mut self, dnd_state: DndState) {
        if self.store.settings().sound != self.last_sound_settings {
            self.push_sound_settings();
        }
        let mut quiet = self.sound_quiet;
        // 只覆盖免打扰两项，保留 #10 将来写入的锁屏/全屏静默。
        quiet.apply_dnd(dnd_state);
        if quiet != self.sound_quiet {
            debug!(?quiet, "声音静默状态已同步到播放线程");
            self.sound.set_quiet(quiet);
            self.sound_quiet = quiet;
        }
    }

    /// 把设置里的声音配置下发给播放线程并记住已下发值。
    fn push_sound_settings(&mut self) {
        let settings = self.store.settings().sound.clone();
        debug!(volume = settings.volume_percent, "声音设置已同步到播放线程");
        self.sound.set_settings(settings.clone());
        self.last_sound_settings = settings;
    }

    /// 收取声明式与 QuickJS 插件的通知/卡片/状态事件；通知进入现有策略引擎。
    fn poll_plugin_events(&mut self) {
        let mut events = self.plugins.poll_events();
        events.extend(self.quickjs.poll_events());
        for event in events {
            self.handle_plugin_event(event);
        }
    }

    fn handle_plugin_event(&mut self, event: RuntimeEvent) {
        match event {
            RuntimeEvent::Notification(notification) => {
                let source = notification.source.clone();
                let title = notification.title.clone();
                if self.notifications.send(notification) {
                    debug!(%source, %title, "插件通知进入通知总线");
                } else {
                    warn!(%source, %title, "插件通知入队失败：总线已断开");
                }
            }
            RuntimeEvent::Card { plugin_id, card } => {
                debug!(plugin = %plugin_id, status = ?card.status, "插件卡片已更新");
            }
            RuntimeEvent::Status {
                plugin_id,
                last_poll_unix,
                last_error,
                next_delay_secs,
                baseline,
            } => {
                if let Some(summary) = self
                    .plugin_summaries
                    .iter_mut()
                    .find(|summary| summary.id == plugin_id)
                {
                    summary.last_poll_unix = last_poll_unix;
                    summary.last_error = last_error.clone();
                    summary.load_error = None;
                }
                debug!(
                    plugin = %plugin_id,
                    baseline,
                    next_delay_secs,
                    failed = last_error.is_some(),
                    "插件状态更新"
                );
            }
            RuntimeEvent::LoadError { plugin_id, message } => {
                warn!(plugin = %plugin_id, %message, "插件运行时加载失败");
                if plugin_id == "*" {
                    self.status = Some(Status::error(format!(
                        "{}：{message}",
                        t("settings.plugins.reload_failed")
                    )));
                } else if let Some(summary) = self
                    .plugin_summaries
                    .iter_mut()
                    .find(|summary| summary.id == plugin_id)
                {
                    summary.load_error = Some(message);
                }
            }
        }
    }

    /// 重新读取安装注册表/配置并刷新设置页摘要。
    fn refresh_plugin_summaries(&mut self) {
        let store = PluginStore::new(self.paths.plugins_dir.clone());
        self.plugin_summaries = runtime::load_summaries(&store, &self.paths.secrets_file);
        let known: std::collections::BTreeSet<&str> = self
            .plugin_summaries
            .iter()
            .map(|summary| summary.id.as_str())
            .collect();
        self.plugin_forms
            .retain(|id, _| known.contains(id.as_str()));
    }

    fn set_plugin_enabled(&mut self, id: String, enabled: bool) {
        let store = PluginStore::new(self.paths.plugins_dir.clone());
        match store.set_enabled(&id, enabled) {
            Ok(()) => {
                info!(plugin = %id, enabled, "插件启停状态已保存");
                self.plugins.reload();
                self.quickjs.reload();
                self.refresh_plugin_summaries();
                self.status = Some(Status::success(t("settings.saved")));
            }
            Err(error) => {
                error!(plugin = %id, %error, "保存插件启停状态失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.plugins.enable_failed")
                )));
            }
        }
    }

    fn save_plugin_config(&mut self, id: String, values: BTreeMap<String, serde_json::Value>) {
        let Some(manifest) = self
            .plugin_summaries
            .iter()
            .find(|summary| summary.id == id)
            .and_then(|summary| summary.manifest.clone())
        else {
            self.status = Some(Status::error(format!(
                "{}：{}",
                t("settings.plugins.save_failed"),
                t("settings.plugins.load_failed")
            )));
            return;
        };
        let store = PluginStore::new(self.paths.plugins_dir.clone());
        let repo = ConfigRepository::new(self.paths.secrets_file.clone());
        match repo.save_for(&store, &manifest, &values) {
            Ok(()) => {
                info!(plugin = %id, "插件配置已保存，重启运行时");
                self.plugin_forms.remove(&id);
                self.plugins.reload();
                self.quickjs.reload();
                self.refresh_plugin_summaries();
                self.status = Some(Status::success(t("settings.plugins.saved")));
            }
            Err(error) => {
                error!(plugin = %id, %error, "保存插件配置失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.plugins.save_failed")
                )));
            }
        }
    }

    fn reload_plugins(&mut self) {
        self.plugins.reload();
        self.quickjs.reload();
        self.refresh_plugin_summaries();
        info!("插件运行时已请求重新加载");
        self.status = Some(Status::success(t("settings.plugins.reloaded")));
    }

    /// 预览面板已扫描实例的备注名，供实例行展示与就地编辑。
    fn instance_aliases(&self) -> config::InstanceAliasMap {
        self.plugin_summaries
            .iter()
            .find(|summary| summary.id == preview::NACOS_PLUGIN_ID)
            .and_then(|summary| summary.config.get(config::INSTANCE_ALIAS_FIELD))
            .and_then(serde_json::Value::as_str)
            .map(config::instance_alias_map)
            .unwrap_or_default()
    }

    /// 预览面板实例行提交的备注名：写回同一份插件配置并重启运行时；
    /// 插件 KV（上一轮实例基线）落在 `state.json`，重启后不会误报出现/消失。
    fn set_instance_alias(&mut self, edit: InstanceAliasEdit) {
        let Some(manifest) = self
            .plugin_summaries
            .iter()
            .find(|summary| summary.id == edit.plugin_id)
            .and_then(|summary| summary.manifest.clone())
        else {
            self.status = Some(Status::error(format!(
                "{}：{}",
                t("settings.plugins.save_failed"),
                t("settings.plugins.load_failed")
            )));
            return;
        };
        let store = PluginStore::new(self.paths.plugins_dir.clone());
        let repo = ConfigRepository::new(self.paths.secrets_file.clone());
        match config::save_instance_alias(
            &repo,
            &store,
            &manifest,
            &edit.service,
            &edit.endpoint,
            &edit.alias,
        ) {
            Ok(()) => {
                info!(
                    plugin = %edit.plugin_id,
                    service = %edit.service,
                    endpoint = %edit.endpoint,
                    alias = %edit.alias,
                    "实例备注名已保存，重启插件运行时"
                );
                self.plugin_forms.remove(&edit.plugin_id);
                self.plugins.reload();
                self.quickjs.reload();
                self.refresh_plugin_summaries();
                self.status = Some(Status::success(t("settings.saved")));
            }
            Err(error) => {
                error!(plugin = %edit.plugin_id, %error, "保存实例备注名失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.plugins.save_failed")
                )));
            }
        }
    }

    /// 设置变化后同步频道/跳过版本/自动检查与自动下载开关。
    fn sync_update_settings(&mut self) {
        let settings = self.store.settings().update.clone();
        if settings == self.last_update_settings {
            return;
        }
        debug!(?settings, "更新设置已同步到后台线程");
        self.updater
            .configure(UpdateConfig::from_settings(&settings));
        self.last_update_settings = settings;
    }

    /// 收取更新事件：就绪/可下载时发提醒气泡，并刷新设置页状态快照。
    fn poll_updates(&mut self) {
        for event in self.updater.poll_events() {
            if let Some(notification) = update_notification(&event) {
                let source = notification.source.clone();
                let title = notification.title.clone();
                if self.notifications.send(notification) {
                    debug!(%source, %title, "应用更新提示进入通知总线");
                } else {
                    warn!(%source, %title, "应用更新提示入队失败");
                }
            }
            match &event {
                UpdateEvent::Failed { message } => warn!(%message, "应用更新检查失败"),
                UpdateEvent::Ready { version, .. } => info!(%version, "新版本已下载并就绪"),
                UpdateEvent::Available { version, .. } => {
                    info!(%version, "发现新版本，等待用户确认下载")
                }
                _ => {}
            }
        }
        self.update_status = self.updater.status();
    }

    fn set_update_settings(&mut self, update: UpdateSettings) {
        let result = self.store.set_update(update);
        self.report_persist("应用更新设置", result);
        self.sync_update_settings();
    }

    fn check_update(&mut self) {
        info!("设置页请求立即检查更新");
        self.updater.check_now();
        self.status = Some(Status::success(t("settings.update.checked")));
    }

    fn download_update(&mut self) {
        info!("设置页请求下载更新");
        self.updater.download_now();
        self.status = Some(Status::success(t("settings.update.download_started")));
    }

    fn skip_update_version(&mut self, version: String) {
        match self.store.skip_update_version(version.clone()) {
            Ok(()) => {
                info!(%version, "已跳过更新版本");
                self.status = Some(Status::success(t("settings.update.skipped_saved")));
            }
            Err(error) => {
                error!(%error, %version, "保存跳过版本失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.persist_failed")
                )));
            }
        }
        self.sync_update_settings();
    }

    fn clear_skipped_update_version(&mut self) {
        match self.store.clear_skipped_update_version() {
            Ok(()) => {
                info!("已取消跳过更新版本");
                self.status = Some(Status::success(t("settings.update.skip_cleared")));
            }
            Err(error) => {
                error!(%error, "清除跳过版本失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.persist_failed")
                )));
            }
        }
        self.sync_update_settings();
    }

    /// 启动更新助手并退出应用；助手在进程退出后替换 exe、失败回滚并重启。
    fn restart_and_install(&mut self, ctx: &egui::Context) {
        let Some(ready) = self.updater.status().ready else {
            self.status = Some(Status::error(t("settings.update.not_ready")));
            return;
        };
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                error!(%error, "无法获取当前 exe 路径，取消安装更新");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.update.install_failed")
                )));
                return;
            }
        };
        match updater::install_ready_update(&ready, &exe, cfg!(debug_assertions)) {
            Ok(plan) => {
                info!(
                    version = %ready.version,
                    script = %plan.script_path.display(),
                    "更新助手已启动，应用即将退出"
                );
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(error) => {
                error!(%error, "启动更新助手失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.update.install_failed")
                )));
            }
        }
    }

    /// 请求刷新集市；自动更新开关随命令下发（默认关）。
    fn refresh_marketplace(&mut self) {
        self.marketplace_busy = true;
        self.marketplace_error = None;
        let auto_update = self.store.settings().marketplace.auto_update;
        self.marketplace.refresh(auto_update);
    }

    /// 首次进入集市页签时自动加载一次；之后由用户点「刷新集市」。
    fn maybe_refresh_marketplace(&mut self) {
        if !self.marketplace_loaded && !self.marketplace_busy {
            self.refresh_marketplace();
        }
    }

    fn set_marketplace_auto_update(&mut self, enabled: bool) {
        match self.store.set_marketplace_auto_update(enabled) {
            Ok(()) => {
                info!(enabled, "集市自动更新设置已保存");
                self.status = Some(Status::success(t("settings.marketplace.auto_update_saved")));
            }
            Err(error) => {
                error!(%error, "保存集市自动更新设置失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.marketplace.auto_update_failed")
                )));
            }
        }
    }

    fn marketplace_plugin_name(&self, id: &str) -> String {
        self.marketplace_listings
            .iter()
            .find(|listing| listing.entry.id == id)
            .map(|listing| listing.entry.name.clone())
            .unwrap_or_else(|| id.to_owned())
    }

    /// 消费集市线程事件：更新列表/权限确认/错误，并在安装卸载后刷新插件运行时。
    fn poll_marketplace_events(&mut self) {
        for event in self.marketplace.poll_events() {
            match event {
                MarketplaceEvent::Listings(listings) => {
                    self.marketplace_listings = listings;
                    self.marketplace_error = None;
                    self.marketplace_busy = false;
                    self.marketplace_loaded = true;
                }
                MarketplaceEvent::Prepared(view) => {
                    info!(plugin = %view.id, version = %view.version, "集市安装包已准备，等待权限确认");
                    self.marketplace_pending = Some(view);
                    self.marketplace_busy = false;
                }
                MarketplaceEvent::Installed { id, version } => {
                    let name = self.marketplace_plugin_name(&id);
                    let was_update = self.marketplace_listings.iter().any(|listing| {
                        listing.entry.id == id
                            && matches!(listing.state, InstallState::UpdateAvailable { .. })
                    });
                    self.marketplace_pending = None;
                    self.marketplace_confirm_uninstall = None;
                    self.marketplace_busy = false;
                    self.plugins.reload();
                    self.quickjs.reload();
                    self.refresh_plugin_summaries();
                    let text = if was_update {
                        fill(
                            "settings.marketplace.updated",
                            &[("name", name.as_str()), ("version", version.as_str())],
                        )
                    } else {
                        fill(
                            "settings.marketplace.installed",
                            &[("name", name.as_str()), ("version", version.as_str())],
                        )
                    };
                    self.status = Some(Status::success(text));
                }
                MarketplaceEvent::Uninstalled { id } => {
                    let name = self.marketplace_plugin_name(&id);
                    self.marketplace_pending = None;
                    self.marketplace_confirm_uninstall = None;
                    self.marketplace_busy = false;
                    self.plugins.reload();
                    self.quickjs.reload();
                    self.refresh_plugin_summaries();
                    self.status = Some(Status::success(fill(
                        "settings.marketplace.uninstalled",
                        &[("name", name.as_str())],
                    )));
                }
                MarketplaceEvent::AutoUpdateSkipped { id } => {
                    warn!(plugin = %id, "集市插件权限有变化，跳过自动更新");
                    self.status = Some(Status::error(fill(
                        "settings.marketplace.auto_update_skipped",
                        &[("id", id.as_str())],
                    )));
                }
                MarketplaceEvent::Failed(error) => {
                    warn!(code = error.code(), message = %error, "集市操作失败");
                    self.marketplace_busy = false;
                    self.marketplace_pending = None;
                    self.marketplace_confirm_uninstall = None;
                    self.status = Some(Status::error(format!(
                        "{}：{}",
                        t("settings.marketplace.failed"),
                        error.message()
                    )));
                    self.marketplace_error = Some(error);
                }
            }
        }
    }

    /// 播放线程回传的回退/失败提示；只更新设置页状态，不影响通知送达。
    fn poll_sound_events(&mut self) {
        for event in self.sound.poll_events() {
            match event {
                SoundEvent::CustomFallback { severity, reason } => {
                    warn!(?severity, %reason, "自定义音效不可用，已回退内置音效");
                    self.status = Some(Status::error(format!(
                        "{}：{reason}",
                        t("settings.sound.custom_fallback")
                    )));
                }
                SoundEvent::PlaybackFailed { severity, reason } => {
                    warn!(?severity, %reason, "音效播放失败");
                    self.status = Some(Status::error(format!(
                        "{}：{reason}",
                        t("settings.sound.play_failed")
                    )));
                }
            }
        }
    }

    /// 托盘左键/二次启动：切换预览面板，不显示也不激活设置窗口（#14）。
    fn toggle_preview(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        // 图标被折叠或任务栏未就绪时拿不到矩形，回退主屏右下（纯逻辑在 ui::preview）。
        let icon = self.tray.as_ref().and_then(Tray::icon_rect);
        // 图标存在时跟随光标所在屏，取得与托盘一致的 DPI 缩放与工作区。
        let target = screen::target_display(icon.is_some());
        let snapshot = shared_store().snapshot(now);
        let height = preview::panel_height_pts(snapshot.as_ref());
        let open = self.preview.toggle(
            ctx,
            now,
            PreviewAnchor {
                icon,
                work: target.work,
                scale: target.scale,
            },
            height,
        );
        if open {
            info!(icon_anchored = icon.is_some(), "预览面板已打开");
        } else {
            info!("预览面板已关闭");
        }
        ctx.request_repaint();
    }

    /// 按当前设置与主屏工作区登记迷你条；配置/任务栏变化时重排或重建 viewport。
    fn update_minibar(&mut self, ctx: &egui::Context) {
        let settings = self.store.settings().minibar.clone();
        // 悬浮模式默认贴主屏底部；嵌入位置由任务栏探测决定。
        let target = screen::target_display(false);
        let embed_supported = self.taskbar.support().is_supported();
        let embed_requested = settings.enabled
            && settings.embed_in_taskbar
            && embed_supported
            && self.minibar_embed_fallback.is_none();
        // 只有请求嵌入时才探测任务栏（UIA 调用较重，watcher 内部限频）。
        let probe = if embed_requested {
            self.taskbar.refresh(Instant::now())
        } else {
            None
        };
        let slot = probe.as_ref().map(|probe| probe.slot());
        let init_failure = self.minibar.update(
            ctx,
            MiniBarContext {
                settings: &settings,
                work: target.work,
                scale: target.scale,
                taskbar: slot.as_ref(),
                embed_supported,
                embed_requested,
                // 前台窗口真正覆盖任务栏时收起迷你条（含悬浮模式）；
                // 专注助手/演示模式不算，避免任务栏仍可见时误收起。
                suppress: self.environment.fullscreen_app,
            },
        );
        if let Some(reason) = self.minibar.take_embed_fallback() {
            warn!(?reason, "任务栏嵌入失败，本会话回退悬浮");
            self.minibar_embed_fallback = Some(reason);
        }
        self.minibar_embed_notice = if settings.enabled && settings.embed_in_taskbar {
            self.minibar_embed_fallback.or(init_failure).or_else(|| {
                if embed_requested && slot.is_none() {
                    self.taskbar.failure()
                } else {
                    None
                }
            })
        } else {
            None
        };
    }

    /// 预览面板动作：卡片跳转切到对应设置页并显示窗口。
    ///
    /// 「刷新」由面板回调直接触发采样，「关闭」由面板自己隐藏 viewport，
    /// 因此只有跳设置需要根窗口参与。
    fn handle_preview_action(&mut self, ctx: &egui::Context, action: PreviewAction) {
        match action {
            PreviewAction::OpenSettings(target) => {
                info!(?target, "预览卡片打开对应设置页");
                self.settings_page = target.page;
                self.settings_focus_scroll = target.plugin.is_some();
                self.settings_focus_plugin = target.plugin;
                self.show_settings(ctx);
            }
            PreviewAction::OpenUrl(url) => {
                if let Err(error) = crate::platform::win::win_util::open_url(&url) {
                    warn!(%url, %error, "打开卡片链接失败");
                }
            }
            PreviewAction::SetInstanceAlias(edit) => self.set_instance_alias(edit),
            PreviewAction::Close | PreviewAction::Refresh => {}
        }
    }

    /// 把最新按键提示设置同步给钩子线程；只在变化时发命令。
    fn sync_key_hints(&mut self) {
        let settings = self.store.settings().keyhint.clone();
        if settings == self.last_keyhint_settings {
            return;
        }
        if let Some(key_hints) = self.key_hints.as_ref() {
            key_hints.apply_settings(&settings);
        }
        self.last_keyhint_settings = settings;
    }

    /// 把钩子线程命中的按键提示送入通知策略；文案已在钩子侧通过 2 秒节流。
    fn poll_key_hints(&mut self) {
        let Some(key_hints) = self.key_hints.as_ref() else {
            return;
        };
        for hint in key_hints.poll() {
            let rule_id = hint.rule_id.clone();
            if self.notifications.send(keyhint_notification(&hint)) {
                debug!(rule = %rule_id, "按键提示已提交通知策略");
            } else {
                error!(rule = %rule_id, "按键提示入队失败：通知通道已断开");
            }
        }
    }

    /// 锁屏/解锁或会话切换后重建钩子（唤醒由钩子线程自行处理）。
    fn request_keyhook_rebuild(&self) {
        if let Some(key_hints) = self.key_hints.as_ref() {
            key_hints.rebuild();
        }
    }

    fn set_key_hint_enabled(&mut self, enabled: bool) {
        let result = self.store.set_key_hint_enabled(enabled);
        self.report_persist("按键提示开关", result);
        self.sync_key_hints();
    }

    fn set_key_hint_preset_enabled(&mut self, preset: KeyHintPreset, enabled: bool) {
        let result = self.store.set_key_hint_preset_enabled(preset, enabled);
        self.report_persist("按键提示预设开关", result);
        self.sync_key_hints();
    }

    fn set_key_hint_preset_text(&mut self, preset: KeyHintPreset, text: String) {
        let result = self.store.set_key_hint_preset_text(preset, text);
        self.report_persist("按键提示预设文案", result);
        self.sync_key_hints();
    }

    fn add_key_hint_custom(&mut self) {
        let rule = custom_rule("", t("settings.keyhint.custom_default_text"));
        match self.store.add_key_hint_custom(rule.chord, rule.text) {
            Ok(true) => self.status = Some(Status::success(t("settings.saved"))),
            Ok(false) => {
                self.status = Some(Status::error(t("settings.keyhint.custom_full")));
            }
            Err(error) => {
                error!(%error, "添加按键提示自定义规则失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.persist_failed")
                )));
            }
        }
        self.sync_key_hints();
    }

    fn update_key_hint_custom(&mut self, index: usize, chord: String, text: String) {
        let result = self.store.update_key_hint_custom(index, chord, text);
        self.report_persist("按键提示自定义规则", result.map(|_| ()));
        self.sync_key_hints();
    }

    fn remove_key_hint_custom(&mut self, index: usize) {
        let result = self.store.remove_key_hint_custom(index);
        self.report_persist("按键提示自定义规则", result.map(|_| ()));
        self.sync_key_hints();
    }

    fn show_settings(&mut self, ctx: &egui::Context) {
        self.window_visible = true;
        self.window_visible_flag
            .store(true, std::sync::atomic::Ordering::SeqCst);
        // 从预览卡片跳设置时根窗口可能仍在屏幕外：原生显示会按需居中并置前。
        self.ui.show();
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn hide_settings(&mut self, ctx: &egui::Context) {
        self.record_window_memory();
        self.window_visible = false;
        self.window_visible_flag
            .store(false, std::sync::atomic::Ordering::SeqCst);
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

    fn set_theme(&mut self, ctx: &egui::Context, theme: ThemeMode) {
        let result = self.store.set_theme(theme);
        self.report_persist("界面主题", result);
        // 仅在落盘成功（内存值未回滚）后切换主题。
        if self.store.settings().appearance.theme == theme {
            self.apply_theme(ctx);
        }
    }

    /// 状态提示计时：首次出现时记时，超时后清除（成功 3s / 失败 6s）。
    fn tick_status(&mut self, ctx: &egui::Context) {
        if self.status.is_some() && self.status_at.is_none() {
            self.status_at = Some(Instant::now());
        }
        let Some(at) = self.status_at else {
            return;
        };
        let ttl = match self.status.as_ref().map(|status| status.is_error) {
            Some(true) => crate::ui::settings::widgets::STATUS_ERROR_SECONDS,
            _ => crate::ui::settings::widgets::STATUS_SUCCESS_SECONDS,
        };
        if at.elapsed().as_secs_f64() >= ttl {
            self.status = None;
            self.status_at = None;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    /// 每帧刷新窗口尺寸/位置副本（不落盘）。
    fn refresh_window_memory(&mut self, ctx: &egui::Context) {
        if !self.window_visible {
            return;
        }
        let Some(rect) = ctx.input(|input| input.viewport().inner_rect) else {
            return;
        };
        let ppp = ctx.input(|input| input.pixels_per_point());
        self.last_window_memory = Some(WindowMemory {
            width: (rect.width() / ppp).round() as i32,
            height: (rect.height() / ppp).round() as i32,
            x: Some((rect.min.x / ppp).round() as i32),
            y: Some((rect.min.y / ppp).round() as i32),
        });
    }

    /// 隐藏窗口时把副本落盘。
    fn record_window_memory(&mut self) {
        let Some(memory) = self.last_window_memory else {
            return;
        };
        if let Err(error) = self.store.set_window_memory(memory) {
            warn!(%error, "保存窗口尺寸失败");
        }
    }

    /// 主题设置变化时同步 egui 视觉与原生标题栏配色。
    fn sync_theme(&mut self, ctx: &egui::Context) {
        if self.theme_applied != Some(self.store.settings().appearance.theme) {
            self.apply_theme(ctx);
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        let mode = self.store.settings().appearance.theme;
        self.theme_applied = Some(mode);
        let (preference, system_theme) = match mode {
            ThemeMode::System => (
                egui::ThemePreference::System,
                egui::SystemTheme::SystemDefault,
            ),
            ThemeMode::Light => (egui::ThemePreference::Light, egui::SystemTheme::Light),
            ThemeMode::Dark => (egui::ThemePreference::Dark, egui::SystemTheme::Dark),
        };
        ctx.set_theme(preference);
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(system_theme));
        ctx.request_repaint();
    }

    fn set_bubble_scale(&mut self, percent: u8) {
        let result = self.store.set_bubble_scale(percent);
        self.report_persist("气泡大小", result);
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

    /// 保存性能与电量阈值并立即同步到采样线程，卡片徽标下一帧刷新。
    fn set_performance(&mut self, performance: PerformanceSettings) {
        let result = self.store.set_performance(performance);
        let saved = result.is_ok();
        self.report_persist("性能与电量阈值", result);
        if saved {
            let performance = self.store.settings().performance.clone();
            self.metrics.set_settings(performance.clone());
            self.last_performance_settings = performance;
        }
    }

    /// 保存迷你条开关、嵌入开关与显示项；下一帧 `update_minibar` 按新布局重建。
    fn set_minibar(&mut self, minibar: MiniBarSettings) {
        // 关闭后重新打开嵌入开关视为用户主动重试：清除本会话的回退状态。
        let retry_embed =
            minibar.embed_in_taskbar && !self.store.settings().minibar.embed_in_taskbar;
        let result = self.store.set_minibar(minibar);
        if result.is_ok() && retry_embed {
            self.minibar.reset_embed_fallback();
            self.minibar_embed_fallback = None;
            self.minibar_embed_notice = None;
        }
        self.report_persist("迷你条设置", result);
    }

    fn set_dnd_schedule_enabled(&mut self, enabled: bool) {
        let result = self.store.set_dnd_schedule_enabled(enabled);
        self.report_persist("计划免打扰", result);
        self.refresh_dnd();
    }

    fn set_dnd_schedule_start(&mut self, minutes: u16) {
        let result = self.store.set_dnd_schedule_start(minutes);
        self.report_persist("免打扰开始时间", result);
        self.refresh_dnd();
    }

    fn set_dnd_schedule_end(&mut self, minutes: u16) {
        let result = self.store.set_dnd_schedule_end(minutes);
        self.report_persist("免打扰结束时间", result);
        self.refresh_dnd();
    }

    fn set_test_channel(&mut self, channel: ChannelPreference) {
        let result = self.store.set_test_channel(channel);
        self.report_persist("测试源通道", result);
    }

    fn set_toast_silent(&mut self, silent: bool) {
        let result = self.store.set_toast_silent(silent);
        self.report_persist("系统通知静音", result);
    }

    /// 保存某一级别的提示音并立即下发给播放线程。
    fn set_sound_choice(&mut self, severity: Severity, choice: SoundChoice) {
        let result = self.store.set_sound_choice(severity, choice);
        self.report_persist("提示音设置", result);
        self.push_sound_settings();
    }

    /// 保存全局音量并立即下发给播放线程。
    fn set_sound_volume(&mut self, percent: u8) {
        let result = self.store.set_sound_volume_percent(percent);
        self.report_persist("提示音音量", result);
        self.push_sound_settings();
    }

    /// 设置页「试听」：跳过批次与静默立即播放，便于确认音量与音色。
    fn preview_sound(&mut self, severity: Severity) {
        info!(?severity, "设置页试听提示音");
        self.sound.preview(severity);
    }

    /// 到期待办 → 警告级通知。认领后立即落盘，保证每条待办只提醒一次；
    /// 启动后的首帧轮询会把停机期间错过的到期项补提醒一次。
    fn poll_todo_reminders(&mut self, now: i64) {
        match self.todos.claim_due(now) {
            Ok(due) => {
                for todo in due {
                    debug!(
                        id = todo.id,
                        title = %todo.title,
                        "待办到期，发送警告级提醒"
                    );
                    if !self.notifications.send(todo_reminder_notification(&todo)) {
                        warn!(id = todo.id, "待办提醒入队失败");
                    }
                }
            }
            Err(error) => warn!(%error, "检查待办到期失败"),
        }
    }

    /// 新增待办并即时落盘；成功后清空表单由界面负责。
    fn add_todo(&mut self, title: String, due: i64) {
        match self.todos.add(&title, due) {
            Ok(id) => {
                info!(id, %title, due, "待办已添加");
                self.status = Some(Status::success(t("settings.todos.added")));
                self.publish_todos_pending();
            }
            Err(error) => {
                error!(%error, %title, "添加待办失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.todos.add_failed")
                )));
            }
        }
    }

    /// 勾选/取消完成并即时落盘；失败时内存值已回滚。
    fn set_todo_done(&mut self, id: u64, done: bool) {
        match self.todos.set_done(id, done) {
            Ok(true) => {
                info!(id, done, "待办完成状态已保存");
                self.status = Some(Status::success(t("settings.saved")));
                self.publish_todos_pending();
            }
            Ok(false) => warn!(id, "待办不存在，忽略完成状态变更"),
            Err(error) => {
                error!(%error, id, "保存待办完成状态失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.todos.update_failed")
                )));
            }
        }
    }

    /// 删除待办并即时落盘。
    fn delete_todo(&mut self, id: u64) {
        match self.todos.remove(id) {
            Ok(true) => {
                info!(id, "待办已删除");
                self.status = Some(Status::success(t("settings.todos.deleted")));
                self.publish_todos_pending();
            }
            Ok(false) => warn!(id, "待办不存在，忽略删除"),
            Err(error) => {
                error!(%error, id, "删除待办失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.todos.delete_failed")
                )));
            }
        }
    }

    /// 待办清单变化后发布未完成数；迷你条每秒只读共享值，不触发额外写盘或轮询。
    fn publish_todos_pending(&self) {
        shared_store().set_todos_pending(self.todos.pending_count());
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

    fn handle_action(&mut self, ctx: &egui::Context, action: SettingsAction) {
        match action {
            SettingsAction::SetAutostart(enabled) => self.set_autostart(enabled),
            SettingsAction::SetAnchor(anchor) => self.set_anchor(anchor),
            SettingsAction::SetTheme(theme) => self.set_theme(ctx, theme),
            SettingsAction::SetFollowCursorMonitor(enabled) => {
                self.set_follow_cursor_monitor(enabled)
            }
            SettingsAction::SetOpacity(percent) => self.set_opacity(percent),
            SettingsAction::SetBubbleScale(percent) => self.set_bubble_scale(percent),
            SettingsAction::SetWarningSeconds(seconds) => self.set_warning_seconds(seconds),
            SettingsAction::SetPerformance(performance) => self.set_performance(performance),
            SettingsAction::SetMiniBar(minibar) => self.set_minibar(minibar),
            SettingsAction::ResumeDnd => self.handle_pause(PauseRequest::Resume),
            SettingsAction::SetDndScheduleEnabled(enabled) => {
                self.set_dnd_schedule_enabled(enabled)
            }
            SettingsAction::SetDndScheduleStart(minutes) => self.set_dnd_schedule_start(minutes),
            SettingsAction::SetDndScheduleEnd(minutes) => self.set_dnd_schedule_end(minutes),
            SettingsAction::SetTestChannel(channel) => self.set_test_channel(channel),
            SettingsAction::SetToastSilent(silent) => self.set_toast_silent(silent),
            SettingsAction::SetSoundChoice { severity, choice } => {
                self.set_sound_choice(severity, choice)
            }
            SettingsAction::SetSoundVolume(percent) => self.set_sound_volume(percent),
            SettingsAction::PreviewSound(severity) => self.preview_sound(severity),
            SettingsAction::SetPluginEnabled { id, enabled } => {
                self.set_plugin_enabled(id, enabled)
            }
            SettingsAction::SavePluginConfig { id, values } => self.save_plugin_config(id, values),
            SettingsAction::ReloadPlugins => self.reload_plugins(),
            SettingsAction::RefreshMarketplace => self.refresh_marketplace(),
            SettingsAction::SetMarketplaceAutoUpdate(enabled) => {
                self.set_marketplace_auto_update(enabled)
            }
            SettingsAction::InstallMarketplacePlugin(id) => {
                self.marketplace_busy = true;
                self.marketplace_error = None;
                self.marketplace_pending = None;
                self.marketplace.prepare_install(&id);
            }
            SettingsAction::ConfirmMarketplaceInstall => {
                self.marketplace_busy = true;
                self.marketplace.confirm_install();
            }
            SettingsAction::CancelMarketplaceInstall => {
                self.marketplace.cancel_prepare();
                self.marketplace_pending = None;
            }
            SettingsAction::RequestMarketplaceUninstall(id) => {
                self.marketplace_confirm_uninstall = Some(id);
            }
            SettingsAction::ConfirmMarketplaceUninstall => {
                if let Some(id) = self.marketplace_confirm_uninstall.take() {
                    self.marketplace_busy = true;
                    self.marketplace_error = None;
                    self.marketplace.uninstall(&id);
                }
            }
            SettingsAction::CancelMarketplaceUninstall => {
                self.marketplace_confirm_uninstall = None;
            }
            SettingsAction::SetKeyHintEnabled(enabled) => self.set_key_hint_enabled(enabled),
            SettingsAction::SetKeyHintPresetEnabled { preset, enabled } => {
                self.set_key_hint_preset_enabled(preset, enabled)
            }
            SettingsAction::SetKeyHintPresetText { preset, text } => {
                self.set_key_hint_preset_text(preset, text)
            }
            SettingsAction::AddKeyHintCustom => self.add_key_hint_custom(),
            SettingsAction::UpdateKeyHintCustom { index, chord, text } => {
                self.update_key_hint_custom(index, chord, text)
            }
            SettingsAction::RemoveKeyHintCustom(index) => self.remove_key_hint_custom(index),
            SettingsAction::AddTodo { title, due } => self.add_todo(title, due),
            SettingsAction::SetTodoDone { id, done } => self.set_todo_done(id, done),
            SettingsAction::DeleteTodo(id) => self.delete_todo(id),
            SettingsAction::OpenDataDir => self.open_dir(self.paths.data_dir.clone()),
            SettingsAction::OpenLogsDir => self.open_dir(self.paths.logs_dir.clone()),
            SettingsAction::SendTestNotification => self.send_test_notification(),
            SettingsAction::SendSystemTestNotification => self.send_system_test_notification(),
            SettingsAction::SendMergeDemo => self.send_merge_demo(),
            SettingsAction::SendCooldownDemo => self.send_cooldown_demo(),
            SettingsAction::SendQueueDemo => self.send_queue_demo(),
            SettingsAction::ShowPage(page) => {
                self.settings_page = page;
                // 手动切换页签后不再保留预览跳转的插件定位。
                self.settings_focus_plugin = None;
                self.settings_focus_scroll = false;
                self.clear_history_confirm = false;
                if page == SettingsPage::Marketplace {
                    self.maybe_refresh_marketplace();
                }
            }
            SettingsAction::SetHistoryFilter(severity) => self.history_filter = severity,
            SettingsAction::RequestClearHistory => self.clear_history_confirm = true,
            SettingsAction::CancelClearHistory => self.clear_history_confirm = false,
            SettingsAction::ConfirmClearHistory => self.clear_history(),
            SettingsAction::SetUpdateChannel(channel) => {
                let mut update = self.store.settings().update.clone();
                update.channel = channel;
                self.set_update_settings(update);
            }
            SettingsAction::SetUpdateAutoCheck(enabled) => {
                let mut update = self.store.settings().update.clone();
                update.auto_check = enabled;
                self.set_update_settings(update);
            }
            SettingsAction::SetUpdateAutoDownload(enabled) => {
                let mut update = self.store.settings().update.clone();
                update.auto_download = enabled;
                self.set_update_settings(update);
            }
            SettingsAction::CheckUpdate => self.check_update(),
            SettingsAction::DownloadUpdate => self.download_update(),
            SettingsAction::SkipUpdateVersion(version) => self.skip_update_version(version),
            SettingsAction::ClearSkippedUpdateVersion => self.clear_skipped_update_version(),
            SettingsAction::RestartAndInstall => self.restart_and_install(ctx),
        }
    }
}

impl eframe::App for BubbleApp {
    /// 多 viewport 共用同一块 GL 画布：清屏必须全透明，气泡窗口外的阴影留白才能
    /// 真正透出桌面；设置窗口的内容由 CentralPanel 自绘不透明背景，不受影响。
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.window_visible {
            self.record_window_memory();
        }
        // 应用退出统一 shutdown：停止 QuickJS 管理器并 join 各插件线程。
        self.quickjs.shutdown();
        self.updater.shutdown();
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
                    info!("Toast 被点击，唤出预览面板");
                    self.toggle_preview(ctx);
                }
            }
        }
        // 迷你条点击与托盘左键同路径：小条只置位请求，由根 viewport 处理。
        if self.minibar.take_preview_request() {
            info!("迷你条点击请求预览面板");
            self.toggle_preview(ctx);
        }
        self.sync_theme(ctx);
        self.tick_status(ctx);
        self.refresh_window_memory(ctx);
        self.poll_sound_events();
        self.poll_plugin_events();
        self.poll_marketplace_events();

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
        #[cfg(debug_assertions)]
        if self.debug_preview_pending {
            self.debug_preview_pending = false;
            self.toggle_preview(ctx);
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
            scale: f32::from(appearance.bubble_scale) / 100.0,
            warning_visible: std::time::Duration::from_secs(appearance.warning_seconds.into()),
        });

        // 锁屏/全屏每帧检测；状态变化才重新评估策略（refresh_dnd 内去重）。
        let environment = session::detect(self.ui.handle());
        if environment != self.environment {
            debug!(
                locked = environment.locked,
                fullscreen = environment.fullscreen,
                "锁屏/全屏状态变化"
            );
            if environment.locked != self.environment.locked {
                // 锁定/解锁与快速用户切换后重建低级键盘钩子（plan.md §5.9）。
                self.request_keyhook_rebuild();
            }
            self.environment = environment;
        }

        // 免打扰状态每帧重算：手动暂停到期、跨过计划时段边界都会在下一帧生效。
        let (dnd_clock, dnd_state) = self.refresh_dnd();
        // 到期检查与免打扰共用同一时钟采样；首帧即补发停机期间错过的提醒。
        self.poll_todo_reminders(dnd_clock.epoch_secs);
        // 送达时以当前免打扰状态判定是否发声（含紧急级）。
        self.sync_sound(dnd_state);
        self.policy
            .set_toast_silent(self.store.settings().notification.toast_silent);
        self.sync_key_hints();
        self.poll_key_hints();
        // 更新设置变化同步到后台线程；事件转通知，状态快照供「关于与更新」页。
        self.sync_update_settings();
        self.poll_updates();

        // 性能/电量样本 → 阈值提醒进入通知总线，随后同一帧走策略引擎。
        self.poll_performance();

        // 预览面板只读共享快照，不新增轮询；动作在下一帧回到这里。
        let preview_now = Instant::now();
        let preview_snapshot = shared_store().snapshot(preview_now);
        let preview_aliases = self.instance_aliases();
        if let Some(action) = self.preview.show(
            ctx,
            &PreviewView {
                snapshot: preview_snapshot.as_ref(),
                now: preview_now,
                paused: dnd_state.paused_manual || dnd_state.in_schedule,
                aliases: &preview_aliases,
            },
        ) {
            self.handle_preview_action(ctx, action);
        }
        self.update_minibar(ctx);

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
                system = pumped.system.len(),
                merged = pumped.merged,
                "等待队列放行通知"
            );
        }
        record_delivered(&mut self.history, &pumped.delivered, now_unix);
        record_system_delivered(&mut self.history, &pumped.system, now_unix);
        for notification in pumped.delivered.iter().chain(pumped.system.iter()) {
            if let Some(severity) = sound_severity_for_bubble(notification) {
                self.sound.delivered(severity);
            }
        }
        for notification in self.notifications.drain() {
            let source = notification.source.clone();
            let title = notification.title.clone();
            let outcome = self
                .policy
                .submit(notification.clone(), now, &mut self.bubbles);
            debug!(%source, %title, ?outcome, "通知策略处理完成");
            record_outcome(&mut self.history, &notification, &outcome, now_unix);
            if let Some(severity) = sound_severity_for_outcome(&notification, &outcome) {
                self.sound.delivered(severity);
            }
        }
        let queue_len = self.policy.queue_len();
        if queue_len != self.last_queue_len {
            self.last_queue_len = queue_len;
            debug!(queue_len, "通知等待队列长度变化");
        }
        let fallback_notifications = self.bubbles.update(ctx);
        // 气泡窗口创建失败时按 plan.md §2.3 回退系统通知；失败也写历史。
        for notification in fallback_notifications {
            let delivery = self.policy.deliver_system(&notification);
            debug!(
                source = %notification.source,
                title = %notification.title,
                ?delivery,
                "气泡渲染失败，改走系统通知"
            );
            let entry = match delivery {
                Delivery::Toast | Delivery::Balloon => {
                    HistoryEntry::system(&notification, now_unix)
                }
                Delivery::Failed => {
                    HistoryEntry::suppressed(&notification, SuppressReason::SystemFailed, now_unix)
                }
            };
            record_entry(&mut self.history, entry);
            if matches!(delivery, Delivery::Balloon) {
                self.sound.delivered(notification.severity);
            }
        }

        let mut action = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let mut view = settings::SettingsView {
                    page: self.settings_page,
                    settings: self.store.settings(),
                    paths: &self.paths,
                    status: self
                        .status
                        .as_ref()
                        .map(|status| (status.text.as_str(), status.is_error)),
                    dnd_state,
                    clock: dnd_clock,
                    plugins: settings::PluginsView {
                        summaries: &self.plugin_summaries,
                        forms: &mut self.plugin_forms,
                        selected: self.settings_focus_plugin.as_deref(),
                        scroll_to_selected: self.settings_focus_scroll,
                    },
                    marketplace: settings::MarketplaceView {
                        listings: &self.marketplace_listings,
                        auto_update: self.store.settings().marketplace.auto_update,
                        busy: self.marketplace_busy,
                        error: self.marketplace_error.as_ref(),
                        pending: self.marketplace_pending.as_ref(),
                        confirm_uninstall: self.marketplace_confirm_uninstall.as_deref(),
                    },
                    history: settings::HistoryView {
                        store: &self.history,
                        filter: self.history_filter,
                        clear_confirm: self.clear_history_confirm,
                    },
                    todos: &self.todos,
                    minibar_status: settings::MiniBarStatusView {
                        embed_supported: self.taskbar.support().is_supported(),
                        fallback: self.minibar_embed_notice,
                    },
                    update: settings::UpdateView {
                        status: &self.update_status,
                        current_version: env!("CARGO_PKG_VERSION"),
                        debug_blocked: updater::debug_install_blocked(),
                    },
                };
                action = settings::settings_page(ui, &mut view);
            });
        // 定位滚动只在跳转后的首次绘制生效，之后允许用户自由滚动。
        self.settings_focus_scroll = false;
        if let Some(action) = action {
            self.handle_action(ctx, action);
        }

        // 隐藏窗口平时不产生重绘事件；低频唤醒保证锁屏/全屏检测、暂停到期与
        // 计划时段边界在无人操作时也能及时生效（约 2 帧/秒，开销可忽略）。
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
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
    fn system_deliveries_from_the_queue_feed_history() {
        let dir = TempDir::new("app-system-history");
        let path = dir.path().join("history.jsonl");
        let (mut history, _) = HistoryStore::load(&path);

        let routed = Notification::urgent("全屏紧急", "正文").with_source("perf");
        let droppable = Notification::urgent("按键提示", "正文")
            .with_source("key-hint")
            .with_droppable(true);
        record_system_delivered(&mut history, &[routed, droppable], 100);

        let entries = history.filtered(None);
        assert_eq!(entries.len(), 1, "droppable 不入历史");
        assert_eq!(entries[0].title, "全屏紧急");
        assert_eq!(entries[0].delivery, Delivery::System);
        assert_eq!(entries[0].timestamp, 100);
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

    #[test]
    fn only_truly_delivered_notifications_request_a_sound() {
        use crate::core::notify::channel::Delivery;

        let reminder = Notification::reminder("标题", "正文").with_source("perf");
        let sound = |outcome: &Outcome| sound_severity_for_outcome(&reminder, outcome);

        assert_eq!(sound(&Outcome::Shown), Some(Severity::Reminder));
        assert_eq!(
            sound(&Outcome::SystemDelivered(Delivery::Toast)),
            None,
            "Toast 由系统播放提示音，应用不应补声音"
        );
        assert_eq!(
            sound(&Outcome::SystemDelivered(Delivery::Balloon)),
            Some(Severity::Reminder),
            "回退 balloon 时由应用补声音"
        );
        for outcome in [
            Outcome::Merged,
            Outcome::CooldownSuppressed,
            Outcome::SuppressedDnd {
                reason: crate::core::dnd::DndReason::ManualPause,
            },
            Outcome::Queued { evicted: None },
            Outcome::DroppedOverflow,
        ] {
            assert_eq!(sound(&outcome), None, "{outcome:?} 不应发声");
        }
        assert_eq!(
            sound(&Outcome::SystemDelivered(Delivery::Failed)),
            None,
            "系统通知全部失败时不应发声"
        );

        let urgent = Notification::urgent("紧急", "正文").with_source("perf");
        assert_eq!(
            sound_severity_for_outcome(&urgent, &Outcome::Shown),
            Some(Severity::Urgent),
            "批次按严重级别选择由声音引擎负责"
        );

        let key_hint = Notification::warning("按键提示", "正文").with_droppable(true);
        assert_eq!(
            sound_severity_for_outcome(&key_hint, &Outcome::Shown),
            None,
            "按键提示不响铃"
        );
        assert_eq!(sound_severity_for_bubble(&key_hint), None);
        assert_eq!(
            sound_severity_for_bubble(&reminder),
            Some(Severity::Reminder),
            "队列放行的通知要发声"
        );
    }

    #[test]
    fn update_events_produce_reminder_notifications_keyed_per_version() {
        use crate::core::updater::UpdateEvent;

        let ready = update_notification(&UpdateEvent::Ready {
            version: "1.0.1".to_owned(),
            notes: String::new(),
            staged_exe: PathBuf::from(r"D:\staging\BubbleTool-1.0.1.exe"),
        })
        .expect("就绪事件应产生提示");
        assert_eq!(ready.severity, Severity::Reminder);
        assert_eq!(ready.source, UPDATE_SOURCE);
        assert_eq!(ready.resolved_dedup_key(), "app-update.ready.1.0.1");
        assert!(ready.body.contains("1.0.1"));

        let available = update_notification(&UpdateEvent::Available {
            version: "2.0.0".to_owned(),
            notes: String::new(),
        })
        .expect("可下载事件应产生提示");
        assert_eq!(available.resolved_dedup_key(), "app-update.available.2.0.0");

        for event in [
            UpdateEvent::Checking,
            UpdateEvent::Downloading {
                version: "1.0.1".to_owned(),
            },
            UpdateEvent::UpToDate { latest: None },
            UpdateEvent::Skipped {
                version: "1.0.1".to_owned(),
            },
            UpdateEvent::Failed {
                message: "签名校验失败".to_owned(),
            },
        ] {
            assert!(update_notification(&event).is_none(), "{event:?}");
        }
    }

    #[test]
    fn key_hint_notifications_are_droppable_reminders_without_sound_or_history() {
        let hint = Hint {
            rule_id: "copy".to_owned(),
            text: "复制成功".to_owned(),
        };
        let notification = keyhint_notification(&hint);
        assert_eq!(notification.severity, Severity::Reminder);
        assert_eq!(notification.source, KEYHINT_SOURCE);
        assert_eq!(notification.body, "", "按键提示只有标题");
        assert!(notification.droppable, "队列满时优先丢弃");
        assert_eq!(notification.resolved_dedup_key(), "keyhint:copy");
        assert_eq!(
            sound_severity_for_outcome(&notification, &Outcome::Shown),
            None,
            "按键提示不响铃"
        );
        assert_eq!(sound_severity_for_bubble(&notification), None);

        let dir = TempDir::new("app-keyhint-history");
        let (mut history, _) = HistoryStore::load(&dir.path().join("history.jsonl"));
        record_outcome(&mut history, &notification, &Outcome::Shown, 1);
        record_delivered(&mut history, &[notification], 2);
        assert_eq!(history.len(), 0, "按键提示不入历史");
    }

    #[test]
    fn todo_reminders_are_warning_notifications_keyed_per_todo_id() {
        let first = Todo {
            id: 3,
            title: "交房租".to_owned(),
            due: 1_767_000_000,
            done: false,
            reminded: false,
        };
        let notification = todo_reminder_notification(&first);
        assert_eq!(notification.severity, Severity::Warning);
        assert_eq!(notification.source, "todo");
        assert_eq!(notification.resolved_dedup_key(), "todo.remind.3");
        assert_eq!(notification.title, "交房租");
        assert!(
            notification.body.starts_with(t("bubble.todo.body")),
            "正文应说明待办到期：{}",
            notification.body
        );

        let second = Todo { id: 4, ..first };
        assert_ne!(
            todo_reminder_notification(&second).resolved_dedup_key(),
            notification.resolved_dedup_key(),
            "不同待办必须使用不同的冷却去重键"
        );
    }

    #[test]
    fn due_todos_are_claimed_once_and_enqueued_as_reminders() {
        let dir = TempDir::new("app-todo-reminder");
        let (mut todos, _) = TodoStore::load(&dir.path().join("todos.json"));
        todos.add("停机期间到期", 1_000).expect("添加待办");
        let bus = NotificationBus::new();

        // 模拟启动首帧：补发停机期间错过的到期提醒；下一帧不得重复。
        for now in [2_000, 2_001] {
            for todo in todos.claim_due(now).expect("认领到期提醒") {
                assert!(bus.send(todo_reminder_notification(&todo)));
            }
        }
        let drained = bus.drain();
        assert_eq!(drained.len(), 1, "只提醒一次");
        assert_eq!(drained[0].title, "停机期间到期");
        assert_eq!(drained[0].severity, Severity::Warning);
    }

    #[test]
    fn tray_state_reflects_manual_pause_schedule_and_idle() {
        let clock_now = LocalClock::new(1_000_000, 18 * 60, 0);
        let mut settings = Settings::default();

        let idle = tray_state(clock_now, &settings, DndState::OFF, None);
        assert_eq!(idle.paused_kind, None);
        assert_eq!(idle.tooltip, t("app.tray_tooltip"));

        settings.dnd.manual_until = Some(1_000_000 + 3_600);
        let paused = DndState {
            paused_manual: true,
            ..DndState::OFF
        };
        let state = tray_state(clock_now, &settings, paused, Some(PauseKind::OneHour));
        assert_eq!(state.paused_kind, Some(PauseKind::OneHour));
        assert_eq!(state.tooltip, "已暂停至 19:00");

        // 重启后只知道仍在暂停，不知道当初选的是哪种时长。
        let state = tray_state(clock_now, &settings, paused, None);
        assert_eq!(state.paused_kind, Some(PauseKind::Active));

        settings.dnd.manual_until = None;
        settings.dnd.schedule.enabled = true;
        let scheduled = DndState {
            in_schedule: true,
            ..DndState::OFF
        };
        let state = tray_state(clock_now, &settings, scheduled, None);
        assert_eq!(state.paused_kind, None);
        assert_eq!(state.tooltip, "计划免打扰 23:00–08:00");
    }

    #[test]
    fn tray_state_ignores_an_expired_manual_pause() {
        let clock_now = LocalClock::new(1_000_000, 18 * 60, 0);
        let mut settings = Settings::default();
        settings.dnd.manual_until = Some(999_999);
        let state = tray_state(clock_now, &settings, DndState::OFF, Some(PauseKind::Today));
        assert_eq!(state.paused_kind, None, "过期暂停不应勾选菜单");
        assert_eq!(state.tooltip, t("app.tray_tooltip"));
    }
}
