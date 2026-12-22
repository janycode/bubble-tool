//! eframe 应用：承载设置窗口，接收托盘事件，管理进程生命周期。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tracing::{debug, error, info, warn};
use windows::Win32::Foundation::HWND;

use crate::core::config::{
    effective_motion, AppPaths, EffectiveMotion, KeyHintPreset, KeyHintSettings, MiniBarSettings,
    MotionPreference, PerformanceSettings, Settings, SettingsStore, SoundChoice, SoundSettings,
    ThemeMode, UpdateSettings, WindowMemory,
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
use crate::core::notify::{Action, ActionKind, Notification, NotificationBus, Severity};
use crate::core::plugins::config::{self, ConfigRepository};
use crate::core::plugins::install::PluginStore;
use crate::core::plugins::manifest::PluginCategory;
use crate::core::plugins::probe::{self, ProbeOutcome};
use crate::core::plugins::runtime::{self, PluginRuntime, PluginSummary, RuntimeEvent};
use crate::core::quickjs::manager::QuickJsRuntime;
use crate::core::sound::{SoundEvent, SoundQuiet, SoundService};
use crate::core::sources::performance::ThresholdMonitor;
use crate::core::sources::status_card::shared_store;
use crate::core::todos::{self, Todo, TodoAlert, TodoLoadOutcome, TodoStore};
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
use crate::platform::win::toast::{ToastEvent, WinToastSender};
use crate::platform::win::tray::{
    PauseKind, PauseRequest, Tray, TrayBalloon, TrayEvent, TrayState,
};
use crate::platform::win::win_util::UiWindow;
use crate::ui::bubble::layout::Anchor;
use crate::ui::bubble::{BubbleManager, BubbleSettings, ReminderFilter};
use crate::ui::jenkins_console::{
    JenkinsBuildKind, JenkinsConsole, JenkinsConsoleAction, JenkinsQuickAction,
};
use crate::ui::minibar::{EmbedFallback, MiniBar, MiniBarContext};
use crate::ui::nacos_console::{NacosConsole, NacosConsoleAction};
use crate::ui::performance::{PerformanceConsole, PerformanceConsoleAction};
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

/// 天气分组保留优先级最高的插件 id：默认数据源优先，其余按注册表顺序。
const PREFERRED_WEATHER_PLUGIN: &str = "official.weather-open-meteo";

/// 已启用且分类为天气的插件 id（注册表顺序）。
fn enabled_weather_plugins(store: &PluginStore) -> Vec<String> {
    let Ok(registry) = store.load_registry() else {
        return Vec::new();
    };
    registry
        .plugins
        .iter()
        .filter(|plugin| {
            plugin.enabled
                && store
                    .load_manifest(&plugin.id)
                    .map(|manifest| manifest.category)
                    == Ok(PluginCategory::Weather)
        })
        .map(|plugin| plugin.id.clone())
        .collect()
}

/// 把天气分组收敛为单个插件，返回被停用的 id；不足两个时不动。
fn converge_weather_plugins(store: &PluginStore) -> Vec<String> {
    let mut ids = enabled_weather_plugins(store);
    if ids.len() <= 1 {
        return Vec::new();
    }
    ids.sort_by(|a, b| {
        let rank = |id: &str| if id == PREFERRED_WEATHER_PLUGIN { 0 } else { 1 };
        rank(a).cmp(&rank(b))
    });
    let disabled = ids[1..].to_vec();
    let Ok(mut registry) = store.load_registry() else {
        return Vec::new();
    };
    for entry in registry.plugins.iter_mut() {
        if disabled.contains(&entry.id) {
            entry.enabled = false;
        }
    }
    match store.save_registry(&registry) {
        Ok(()) => {
            info!(kept = %ids[0], disabled = ?disabled, "天气插件已收敛为单个");
            disabled
        }
        Err(error) => {
            warn!(%error, "保存天气插件收敛结果失败");
            Vec::new()
        }
    }
}

/// 写一条历史；失败只记日志，不影响通知送达。
fn record_entry(history: &mut HistoryStore, entry: HistoryEntry) {
    // 预览面板摘要卡展开时读取进程内最近通知，不依赖磁盘写入成功。
    history::shared_recent().record(entry.clone());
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

/// 减少动效下将「本应爆发」的通知降级为单条紧急气泡：升级为紧急级别并清除爆发标记，
/// 使后续策略上屏、通知历史与声音都按紧急级别处理（不克隆九锚点、不放大）。
fn downgrade_burst_for_reduced_motion(
    notification: Notification,
    reduced_motion: bool,
    would_burst: bool,
) -> Notification {
    if !(reduced_motion && would_burst) {
        return notification;
    }
    let mut urgent = notification;
    urgent.severity = Severity::Urgent;
    urgent.burst = false;
    urgent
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
        | Outcome::MutedReminder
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
///
/// 切换类规则把状态词（`{state}` 的替换结果，位于文案尾部）按语义着色。
fn keyhint_notification(hint: &Hint) -> Notification {
    let kind = if hint.rule_id.starts_with("custom:") {
        "keyhint.custom".to_owned()
    } else {
        format!("keyhint.{}", hint.rule_id)
    };
    let mut notification = Notification::reminder(hint.text.clone(), "")
        .with_source(KEYHINT_SOURCE)
        .with_dedup_key(format!("{KEYHINT_SOURCE}:{}", hint.rule_id))
        .with_droppable(true)
        .with_kind(kind);
    if let Some(state) = &hint.state {
        let start = hint.text.len().saturating_sub(state.word.len());
        notification = notification.with_title_tint(start, hint.text.len(), state.tone);
    }
    notification
}

/// 应用更新提示的来源 id（plan.md §2.11）。
const UPDATE_SOURCE: &str = "app-update";

/// 更新就绪/可下载时给用户一条紧急气泡；同一版本只提示一次（冷却键按版本）。
///
/// 固定紧急级：更新提醒必须常驻到用户手动关闭，避免自动消失导致错过新版本。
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
    let mut notification = Notification::urgent(title, body)
        .with_source(UPDATE_SOURCE)
        .with_dedup_key(format!("{UPDATE_SOURCE}.{kind}.{version}"))
        .with_kind(UPDATE_SOURCE);
    // 1. 已就绪气泡提供「重启软件」按钮，点击直接启动更新助手完成替换与重启。
    if kind == "ready" {
        notification =
            notification.with_actions([Action::restart_app(t("update.notify.action.restart"))]);
    }
    Some(notification)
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

/// 鬼畜测试通知：固定 `kind = "test"`，只要鬼畜总开关开启就会爆发。
fn burst_test_notification() -> Notification {
    Notification::reminder(
        t("settings.experimental.burst_test_title"),
        t("settings.experimental.burst_test_body"),
    )
    .with_source("burst-test")
    .with_kind("test")
    .with_actions(test_actions())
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

/// 到期待办通知：来源固定 `todo`，去重键按待办 id；级别/爆发由待办类型决定。
fn todo_reminder_notification(todo: &Todo) -> Notification {
    let (severity, burst) = match todo.alert {
        TodoAlert::Reminder => (Severity::Reminder, false),
        TodoAlert::Warning => (Severity::Warning, false),
        TodoAlert::Urgent => (Severity::Urgent, false),
        // 强烈 = 紧急 + 强制爆发（鬼畜），不受全局鬼畜开关限制。
        TodoAlert::Intense => (Severity::Urgent, true),
    };
    Notification::new(
        severity,
        todo.title.clone(),
        format!("{} {}", t("bubble.todo.body"), todos::format_due(todo.due)),
    )
    .with_source(todos::TODO_SOURCE)
    .with_dedup_key(todos::reminder_dedup_key(todo.id))
    .with_kind(todos::TODO_SOURCE)
    .with_burst(burst)
    .with_actions([
        Action::later_minutes(t("bubble.todo.action.later_5"), 5),
        Action::later_minutes(t("bubble.todo.action.later_30"), 30),
        Action::done(t("bubble.todo.action.done")),
    ])
}

/// 把气泡回调动作落到待办仓库：仅处理待办来源，按去重键关联待办 id。
///
/// 稍后 = 恢复未完成 + 推迟到 `now + delay_minutes` + 清除已提醒；
/// 已完成 = 标记完成。返回是否实际改变了待办。
fn apply_todo_action(
    todos: &mut TodoStore,
    notification: &Notification,
    action: &Action,
    now: i64,
) -> bool {
    if notification.source != todos::TODO_SOURCE {
        return false;
    }
    let dedup_key = notification.resolved_dedup_key();
    let Some(id) = todos::id_from_reminder_dedup_key(dedup_key.as_ref()) else {
        warn!(%dedup_key, "待办提醒去重键无法解析 id");
        return false;
    };
    match action.kind {
        ActionKind::Later => {
            let due = now + i64::from(action.delay_minutes) * 60;
            match todos.later(id, due) {
                Ok(true) => {
                    info!(
                        id,
                        due,
                        delay_minutes = action.delay_minutes,
                        "待办稍后处理"
                    );
                    true
                }
                Ok(false) => {
                    warn!(id, "待办不存在，忽略稍后");
                    false
                }
                Err(error) => {
                    warn!(%error, id, "待办稍后处理落盘失败");
                    false
                }
            }
        }
        ActionKind::Done => match todos.set_done(id, true) {
            Ok(true) => {
                info!(id, "待办标记已完成");
                true
            }
            Ok(false) => {
                warn!(id, "待办不存在，忽略已完成");
                false
            }
            Err(error) => {
                warn!(%error, id, "待办已完成落盘失败");
                false
            }
        },
        ActionKind::OpenUrl | ActionKind::RestartApp | ActionKind::OpenJenkinsConsole => false,
    }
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

/// 隐藏窗口帧循环心跳（见 `docs/keyhint-wake-fix.md`）。
///
/// winit 的隐藏窗口收不到系统生成的 `WM_PAINT`，心跳直接向根窗口投递 `WM_PAINT`，
/// 保证托盘常驻时后台轮询与按键提示也能及时处理。
///
/// 只投递 `WM_PAINT`，不再调用 `ctx.request_repaint()`：隐藏窗口下该调用只会把
/// eframe 的重绘时间表清空并让控制流停在 `Poll`，事件循环空转导致 CPU 满载，
/// 既不能驱动 `update` 也没有实际收益。
struct FrameHeartbeat {
    running: Arc<AtomicBool>,
}

impl FrameHeartbeat {
    fn start(ui: Arc<UiWindow>) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let flag = running.clone();
        let spawned = std::thread::Builder::new()
            .name("bubble-tool-frame-heartbeat".into())
            .spawn(move || {
                while flag.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    if !flag.load(Ordering::Relaxed) {
                        break;
                    }
                    ui.nudge();
                }
            });
        if let Err(error) = spawned {
            error!(%error, "帧心跳线程启动失败，隐藏窗口将无法自动唤醒");
        }
        Self { running }
    }
}

impl Drop for FrameHeartbeat {
    fn drop(&mut self) {
        // 不 join：线程最多 500ms 后自行退出，避免拖慢退出路径。
        self.running.store(false, Ordering::Relaxed);
    }
}

/// Nacos 写操作的乐观更新记录：写成功后先改共享卡片，轮询回来再纠正。
struct NacosOptimisticEdit {
    service: String,
    endpoint: String,
    prev_online: bool,
    prev_healthy: bool,
}

/// 一次 Nacos 写操作的「待确认目标」：在服务端确认前，抵制与该目标矛盾的卡片。
///
/// 写操作完成后仍可能有在途的旧轮询卡片到达（其数据早于本次写），
/// 若直接采纳就会把刚写入的上线/离线状态打回。这里记录写的目标状态，
/// 每收到一张 Nacos 卡片就核对：一致则确认并清除；不一致则把目标写回共享卡片。
struct NacosPendingWrite {
    service: String,
    endpoint: String,
    enable: bool,
    deadline: std::time::Instant,
}

/// 待确认写的最长保留时长（约一轮采集周期）；超时后不再覆盖服务端数据。
const NACOS_WRITE_CONFIRM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// 一次 Jenkins 快捷触发的在途状态：触发时该构建的最新号数与触发时刻。
/// 号数用于判定新构建是否完成；时刻用于超时兜底，避免卡片缺记录时永久置灰。
struct JenkinsInflight {
    baseline: u32,
    started_at: Instant,
}

/// 在途构建的加速轮询间隔：控制台打开且有在途构建时缩短等待。
const JENKINS_FAST_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

/// 构建明细的只读视图：插件卡片与共享卡片共用同一套最新构建查找逻辑。
trait BuildEntry {
    fn project(&self) -> &str;
    fn name(&self) -> &str;
    fn branch(&self) -> &str;
    fn number(&self) -> u32;
    fn timestamp(&self) -> i64;
    fn building(&self) -> bool;
}

impl BuildEntry for crate::core::plugins::card::CardBuild {
    fn project(&self) -> &str {
        &self.project
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn branch(&self) -> &str {
        &self.branch
    }
    fn number(&self) -> u32 {
        self.number
    }
    fn timestamp(&self) -> i64 {
        self.timestamp
    }
    fn building(&self) -> bool {
        self.building
    }
}

impl BuildEntry for crate::core::sources::status_card::BuildCard {
    fn project(&self) -> &str {
        &self.project
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn branch(&self) -> &str {
        &self.branch
    }
    fn number(&self) -> u32 {
        self.number
    }
    fn timestamp(&self) -> i64 {
        self.timestamp
    }
    fn building(&self) -> bool {
        self.building
    }
}

/// Jenkins 快捷区配置快照：开关与前后端两组服务名清单。
#[derive(Default)]
struct JenkinsQuickConfig {
    allow_trigger: bool,
    backend: Vec<String>,
    frontend: Vec<String>,
}

/// 语义化版本比较：取 x.y.z 前三段，缺失段按 0，用于插件能力 gate。
fn version_at_least(version: &str, major: u32, minor: u32, patch: u32) -> bool {
    let mut parts = version.split('.');
    let actual: (u32, u32, u32) = (
        parts.next().and_then(|part| part.parse().ok()).unwrap_or(0),
        parts.next().and_then(|part| part.parse().ok()).unwrap_or(0),
        parts.next().and_then(|part| part.parse().ok()).unwrap_or(0),
    );
    actual >= (major, minor, patch)
}

/// 拆分快捷构建键 `kind:project:branch`；缺 kind 时按后端处理，缺分支时仅项目名。
fn split_quick_key(key: &str) -> (JenkinsBuildKind, String, String) {
    let mut parts = key.splitn(3, ':');
    let first = parts.next().unwrap_or_default();
    let Some(second) = parts.next() else {
        return (JenkinsBuildKind::Backend, first.to_owned(), String::new());
    };
    // 1. 新格式带类型前缀；2. 旧格式 project:branch 统一按后端解析。
    if matches!(first, "backend" | "frontend") {
        let branch = parts.next().unwrap_or_default();
        (
            JenkinsBuildKind::parse(first),
            second.to_owned(),
            branch.to_owned(),
        )
    } else {
        (
            JenkinsBuildKind::Backend,
            first.to_owned(),
            second.to_owned(),
        )
    }
}

/// 构建明细是否对应某个快捷动作：按类型选择匹配字段。
fn build_matches_quick<T: BuildEntry>(
    build: &T,
    kind: JenkinsBuildKind,
    project: &str,
    branch: &str,
) -> bool {
    if build.branch() != branch {
        return false;
    }
    match kind {
        JenkinsBuildKind::Backend => build.project() == project,
        // 1. 前端测试 job 没有项目名参数，只能按 Job 短名匹配。
        JenkinsBuildKind::Frontend if branch == "test" => build.name() == project,
        // 2. 前端生产参数 PROJECT_NAME 已进入 project 字段，可精确匹配。
        JenkinsBuildKind::Frontend => build.project() == project,
    }
}

/// 取对应某个快捷动作的最新构建：优先按开始时间，其次按号数。
fn latest_quick_build<'a, T: BuildEntry>(
    builds: &'a [T],
    kind: JenkinsBuildKind,
    project: &str,
    branch: &str,
) -> Option<&'a T> {
    builds
        .iter()
        .filter(|build| build_matches_quick(*build, kind, project, branch))
        .max_by_key(|build| (build.timestamp(), build.number()))
}

/// 快捷动作目标 Job 的短名：后端统一 builder；前端测试为项目同名 Job；前端生产共享 client-prod。
fn quick_target_job_name<'a>(kind: JenkinsBuildKind, project: &'a str, branch: &str) -> &'a str {
    match kind {
        JenkinsBuildKind::Backend => "server-builder-image",
        JenkinsBuildKind::Frontend if branch == "main" => "client-prod",
        JenkinsBuildKind::Frontend => project,
    }
}

/// 取某个 Job 短名的最新构建：用于精确匹配失败时的号数单调回退。
fn latest_job_build<'a, T: BuildEntry>(builds: &'a [T], name: &str) -> Option<&'a T> {
    builds
        .iter()
        .filter(|build| build.name() == name)
        .max_by_key(|build| (build.timestamp(), build.number()))
}

/// 在途构建是否已完成：号数超过基线且不在构建中。
///
/// 先按类型/项目/分支精确匹配；匹配不到（共享 builder Job 的 lastBuild 已被其他项目顶掉）
/// 时回退到目标 Job 的最新构建，利用号数单调：该 Job 已有更大的已完成构建，说明本次构建必已结束。
fn jenkins_inflight_finished<T: BuildEntry>(builds: &[T], key: &str, baseline: u32) -> bool {
    let (kind, project, branch) = split_quick_key(key);
    latest_quick_build(builds, kind, &project, &branch)
        .or_else(|| latest_job_build(builds, quick_target_job_name(kind, &project, &branch)))
        .is_some_and(|build| build.number() > baseline && !build.building())
}

/// 在途构建是否已超时：以触发时刻起算的墙上时长达到阈值。
fn jenkins_inflight_timed_out(
    started_at: Instant,
    timeout: std::time::Duration,
    now: Instant,
) -> bool {
    now.saturating_duration_since(started_at) >= timeout
}

/// 依据待确认写纠正共享卡片中该实例的状态。
#[derive(Debug)]
enum PendingReconcile {
    /// 服务端已是目标状态，可以结束待确认。
    Confirmed,
    /// 实例暂不可见（服务过滤/采集失败）：保持待确认，稍后再核对。
    NotFound,
    /// 卡片仍是写前状态：返回纠正后的卡片。
    Corrected(crate::core::sources::status_card::StatusCard),
}

fn reconcile_pending_nacos_card(
    card: &crate::core::sources::status_card::StatusCard,
    pending: &NacosPendingWrite,
) -> PendingReconcile {
    let Some(instance) = card
        .services
        .iter()
        .find(|service| service.name == pending.service)
        .and_then(|service| {
            service
                .instances
                .iter()
                .find(|instance| instance.name == pending.endpoint)
        })
    else {
        return PendingReconcile::NotFound;
    };
    if instance.online == pending.enable {
        return PendingReconcile::Confirmed;
    }
    let mut card = card.clone();
    for service in &mut card.services {
        if service.name != pending.service {
            continue;
        }
        for instance in &mut service.instances {
            if instance.name == pending.endpoint {
                instance.online = pending.enable;
                instance.healthy = pending.enable;
            }
        }
    }
    recount_service_online(&mut card);
    PendingReconcile::Corrected(card)
}

/// 实例 online 变化后重算服务在线数，保持卡片统计一致。
fn recount_service_online(card: &mut crate::core::sources::status_card::StatusCard) {
    for service in &mut card.services {
        service.online = service
            .instances
            .iter()
            .filter(|instance| instance.online)
            .count();
    }
}

/// 插件配置连通性验证的后台状态：任务句柄与结果均收敛在此，不污染全局。
#[derive(Default)]
struct PluginProbeState {
    /// 正在验证的插件 id。
    running: Option<String>,
    /// 各插件最近一次验证结果。
    results: BTreeMap<String, ProbeOutcome>,
    /// 结果回传通道；有任务时存在。
    receiver: Option<std::sync::mpsc::Receiver<(String, ProbeOutcome)>>,
    /// 验证完成后待保存的配置；失败也保存。
    pending: Option<(String, BTreeMap<String, serde_json::Value>)>,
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
    /// 设置主窗口唤出首帧淡入的起始时刻；`None` 表示无淡入（直接终态）。
    settings_intro_started: Option<std::time::Instant>,
    /// 原生窗口是否已确认处于隐藏态：隐藏命令只在状态切换时下发一次。
    native_hidden: bool,
    /// 与迷你条点击回调共享的可见性标记：设置窗口可见时不再 poke（poke 会挪窗）。
    window_visible_flag: Arc<std::sync::atomic::AtomicBool>,
    /// 隐藏窗口帧心跳；只负责在 Drop 时停止线程，无需读取。
    _frame_heartbeat: FrameHeartbeat,
    status: Option<Status>,
    /// 当前状态提示的展示时刻；超时后由 [`BubbleApp::tick_status`] 清除。
    status_at: Option<std::time::Instant>,
    /// 窗口尺寸/位置的内存副本；每帧刷新，隐藏/退出时落盘。
    last_window_memory: Option<WindowMemory>,
    /// 最近一次 Nacos 写操作的乐观更新；成功由轮询纠正，失败回滚。
    nacos_optimistic: Option<NacosOptimisticEdit>,
    /// 最近一次 Nacos 写操作的待确认目标；服务端确认前抵制旧卡片。
    nacos_pending_write: Option<NacosPendingWrite>,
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
    /// 插件配置连通性验证的后台任务与结果。
    plugin_probe: PluginProbeState,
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
    /// 集市分类筛选；`None` 为全部。
    marketplace_filter: Option<PluginCategory>,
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
    /// 预览卡片「打开控制台」唤起的内置 Nacos 控制台弹窗：独立 viewport。
    nacos_console: NacosConsole,
    /// 预览 Jenkins 卡片「打开控制台」唤起的 Jenkins 控制台弹窗：独立 viewport。
    jenkins_console: JenkinsConsole,
    /// Jenkins 在途构建：键为 `project:branch`，值记录触发时的基线号数。
    jenkins_inflight: BTreeMap<String, JenkinsInflight>,
    /// 待回传的中止动作键；用于区分触发成功与中止成功。
    jenkins_pending_stop: Option<String>,
    /// 上一次 Jenkins 加速轮询的时刻；用于在途期间每 5 秒补拉。
    last_jenkins_fast_poll: Option<std::time::Instant>,
    /// 预览性能卡片「打开控制台」唤起的性能控制台弹窗：独立 viewport。
    performance_console: PerformanceConsole,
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
    /// 已解析的动效偏好；变化时重新计算生效档位。
    motion_pref_applied: Option<MotionPreference>,
    /// 当前生效动效档位（偏好 + 系统「显示动画」开关）。
    motion_effective: EffectiveMotion,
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
        // 气泡字体独立成族，外观预览样例与气泡窗口共用。
        let bubble_family = store.settings().appearance.bubble_font_family.clone();
        theme::install_bubble_fonts(&cc.egui_ctx, &bubble_family);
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
        let frame_heartbeat = FrameHeartbeat::start(ui.clone());
        let wake: Arc<dyn Fn() + Send + Sync> = {
            let ui = ui.clone();
            Arc::new(move || {
                // 可见窗口走正常重绘；隐藏窗口由 WM_PAINT 强制催帧。
                ctx.request_repaint();
                ui.nudge();
            })
        };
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

        // 系统通知通道：AUMID 注册已上移到 main()，须在第一个窗口创建前生效；
        // Toast 不可用或发送失败时由 FallbackSystemChannel 回退托盘 balloon。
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
        let disabled_weather = converge_weather_plugins(&plugin_store);
        if !disabled_weather.is_empty() {
            info!(?disabled_weather, "启动时收敛天气插件为单个");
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
        // 采样间隔由迷你条刷新频率决定（默认 2s）。
        metrics.set_sample_interval(store.settings().minibar.refresh_interval());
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
            settings_intro_started: None,
            // 首帧后 eframe 会强制显示窗口，需下发一次隐藏命令并置位。
            native_hidden: false,
            window_visible_flag,
            _frame_heartbeat: frame_heartbeat,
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
            nacos_optimistic: None,
            nacos_pending_write: None,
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
            plugin_probe: PluginProbeState::default(),
            marketplace,
            marketplace_listings: Vec::new(),
            marketplace_busy: false,
            marketplace_error: None,
            marketplace_pending: None,
            marketplace_confirm_uninstall: None,
            marketplace_filter: None,
            marketplace_loaded: false,
            key_hints,
            last_keyhint_settings,
            metrics,
            last_performance_settings,
            threshold_monitor: ThresholdMonitor::default(),
            preview,
            nacos_console: NacosConsole::default(),
            jenkins_console: JenkinsConsole::default(),
            jenkins_inflight: BTreeMap::new(),
            jenkins_pending_stop: None,
            last_jenkins_fast_poll: None,
            performance_console: PerformanceConsole::default(),
            minibar,
            taskbar: TaskbarWatcher::new(),
            minibar_embed_fallback: None,
            minibar_embed_notice: None,
            updater,
            update_status,
            last_update_settings,
            theme_applied: None,
            motion_pref_applied: None,
            motion_effective: EffectiveMotion::Full,
            #[cfg(debug_assertions)]
            debug_preview_pending: std::env::var_os("BUBBLETOOL_DEBUG_PREVIEW").is_some(),
        };
        app.sync_theme(&cc.egui_ctx);
        app.sync_motion(&cc.egui_ctx, true);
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
            TrayEvent::CheckUpdates => {
                info!("托盘请求检查更新");
                self.settings_page = SettingsPage::About;
                self.show_settings(ctx);
                self.check_update();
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
    fn poll_plugin_events(&mut self, ctx: &egui::Context) {
        let mut events = self.plugins.poll_events();
        events.extend(self.quickjs.poll_events());
        for event in events {
            self.handle_plugin_event(ctx, event);
        }
    }

    fn handle_plugin_event(&mut self, ctx: &egui::Context, event: RuntimeEvent) {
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
                if plugin_id == preview::NACOS_PLUGIN_ID {
                    // 卡片已写入共享快照：立即唤醒正在显示它的预览与控制台，
                    // 避免等下一次定时重绘才看到上下线后的全量状态。
                    self.reconcile_nacos_pending_write();
                    self.preview.request_repaint(ctx);
                    if self.nacos_console.is_open() {
                        self.nacos_console.finish_refresh();
                        self.nacos_console.request_repaint(ctx);
                    }
                }
                if plugin_id == preview::JENKINS_PLUGIN_ID {
                    self.reconcile_jenkins_inflight(&card.builds);
                    self.preview.request_repaint(ctx);
                    if self.jenkins_console.is_open() {
                        self.jenkins_console.finish_refresh();
                        self.jenkins_console.request_repaint(ctx);
                    }
                }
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
            RuntimeEvent::ActionResult {
                plugin_id,
                ok,
                message,
            } => {
                if ok {
                    info!(plugin = %plugin_id, %message, "插件写操作成功");
                } else {
                    warn!(plugin = %plugin_id, %message, "插件写操作失败");
                }
                if plugin_id == preview::NACOS_PLUGIN_ID {
                    // 结果由插件通知以宿主气泡呈现；这里只结束卡片/控制台的「操作中…」，
                    // 并在失败时回滚乐观更新的实例状态（成功则由随后的轮询纠正）。
                    if !ok {
                        self.rollback_nacos_optimistic();
                        self.nacos_pending_write = None;
                    } else {
                        self.nacos_optimistic = None;
                    }
                    self.preview.finish_action();
                    self.preview.request_repaint(ctx);
                    if self.nacos_console.is_open() {
                        self.nacos_console.finish_action();
                        self.nacos_console.request_repaint(ctx);
                    }
                }
                if plugin_id == preview::JENKINS_PLUGIN_ID {
                    self.handle_jenkins_action_result(ok, &message, ctx);
                }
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

    /// 为已安装插件加载包内图标（幂等，缺失/失败由调用方回退分类图标）。
    fn ensure_plugin_icons(&mut self, ctx: &egui::Context) {
        let store = PluginStore::new(self.paths.plugins_dir.clone());
        for summary in &self.plugin_summaries {
            let Some(manifest) = &summary.manifest else {
                continue;
            };
            let file = manifest
                .icon
                .clone()
                .unwrap_or_else(|| "icon.png".to_owned());
            let path = store.package_dir(&summary.id).join(file);
            crate::ui::plugin_icon::register(ctx, &summary.id, &path);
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

    fn plugin_category(&self, id: &str) -> Option<PluginCategory> {
        self.plugin_summaries
            .iter()
            .find(|summary| summary.id == id)
            .and_then(|summary| summary.manifest.as_ref())
            .map(|manifest| manifest.category)
    }

    /// 集市条目的分类：索引值优先；缺省（其他）时用已安装官方 manifest 兜底。
    fn listing_category(&self, listing: &MarketplaceListing) -> PluginCategory {
        if listing.entry.category != PluginCategory::Other {
            return listing.entry.category;
        }
        self.plugin_summaries
            .iter()
            .find(|summary| {
                summary.id == listing.entry.id
                    || summary
                        .id
                        .strip_prefix(listing.entry.id.as_str())
                        .is_some_and(|rest| rest.starts_with('#'))
            })
            .and_then(|summary| summary.manifest.as_ref())
            .map(|manifest| manifest.category)
            .filter(|category| *category != PluginCategory::Other)
            .unwrap_or(listing.entry.category)
    }

    /// 启用天气插件时停用其他天气插件，保证同组仅一个启用。
    fn exclusive_enable_weather(&mut self, id: &str) {
        let store = PluginStore::new(self.paths.plugins_dir.clone());
        let mut registry = match store.load_registry() {
            Ok(registry) => registry,
            Err(error) => {
                warn!(%error, "读取插件注册表失败，无法切换天气数据源");
                return;
            }
        };
        let mut changed = false;
        for entry in registry.plugins.iter_mut() {
            if entry.id == id {
                if !entry.enabled {
                    entry.enabled = true;
                    changed = true;
                }
            } else if entry.enabled
                && store
                    .load_manifest(&entry.id)
                    .map(|manifest| manifest.category)
                    == Ok(PluginCategory::Weather)
            {
                entry.enabled = false;
                changed = true;
            }
        }
        if !changed {
            return;
        }
        if let Err(error) = store.save_registry(&registry) {
            warn!(%error, "保存天气数据源切换失败");
            return;
        }
        info!(plugin = %id, "已切换天气数据源");
        self.plugins.reload();
        self.quickjs.reload();
        self.refresh_plugin_summaries();
    }

    fn set_plugin_enabled(&mut self, id: String, enabled: bool) {
        if enabled && self.plugin_category(&id) == Some(PluginCategory::Weather) {
            self.exclusive_enable_weather(&id);
            self.status = Some(Status::success(t("settings.plugins.weather_switched")));
            return;
        }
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

    /// 为插件新增实例：默认名「插件名 #N」，默认停用，需用户配置后启用。
    fn add_plugin_instance(&mut self, plugin_id: String) {
        let store = PluginStore::new(self.paths.plugins_dir.clone());
        let base_name = self
            .plugin_summaries
            .iter()
            .find(|summary| summary.plugin_id() == plugin_id)
            .map(|summary| summary.name().to_owned())
            .unwrap_or_else(|| plugin_id.clone());
        let next = store
            .load_registry()
            .map(|registry| registry.next_instance_id(&plugin_id))
            .unwrap_or_else(|_| format!("{plugin_id}#2"));
        let suffix = next
            .split_once('#')
            .map(|(_, suffix)| suffix)
            .unwrap_or("2");
        let name = format!("{base_name} #{suffix}");
        match store.add_instance(&plugin_id, Some(name)) {
            Ok(entry) => {
                info!(instance = %entry.id, "已新增插件实例");
                self.plugins.reload();
                self.quickjs.reload();
                self.refresh_plugin_summaries();
                self.status = Some(Status::success(format!(
                    "{}：{}",
                    t("settings.plugins.instance_added"),
                    entry.id
                )));
            }
            Err(error) => {
                error!(%error, plugin = %plugin_id, "新增插件实例失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.plugins.instance_add_failed")
                )));
            }
        }
    }

    fn delete_plugin_instance(&mut self, id: String) {
        let store = PluginStore::new(self.paths.plugins_dir.clone());
        match store.delete_instance(&id) {
            Ok(()) => {
                crate::ui::plugin_icon::forget(&id);
                info!(instance = %id, "已删除插件实例");
                self.plugins.reload();
                self.quickjs.reload();
                self.refresh_plugin_summaries();
                self.status = Some(Status::success(t("settings.plugins.instance_deleted")));
            }
            Err(error) => {
                error!(%error, instance = %id, "删除插件实例失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.plugins.instance_delete_failed")
                )));
            }
        }
    }

    fn rename_plugin_instance(&mut self, id: String, name: String) {
        let store = PluginStore::new(self.paths.plugins_dir.clone());
        let name = name.trim().to_owned();
        let result = if name.is_empty() {
            store.set_instance_name(&id, None)
        } else {
            store.set_instance_name(&id, Some(name))
        };
        match result {
            Ok(()) => {
                self.refresh_plugin_summaries();
                self.status = Some(Status::success(t("settings.saved")));
            }
            Err(error) => {
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.plugins.save_failed")
                )))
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
        match repo.save_for(&store, &manifest, &id, &values) {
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

    /// 发起连通性验证：用「草稿覆盖已保存密钥」的合并配置探测，结果返回后保存。
    fn start_plugin_probe(&mut self, id: String, values: BTreeMap<String, serde_json::Value>) {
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
        let loaded = repo.load_for(&store, &manifest, &id);
        // 已解析配置（含解密密钥）为底，草稿覆盖；与保存后运行时拿到的值一致。
        let mut merged: BTreeMap<String, String> = BTreeMap::new();
        for (key, value) in &loaded.resolved {
            merged.insert(key.clone(), config::value_to_string(value));
        }
        for (key, value) in &values {
            merged.insert(key.clone(), config::value_to_string(value));
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        self.plugin_probe.receiver = Some(receiver);
        self.plugin_probe.running = Some(id.clone());
        self.plugin_probe.pending = Some((id.clone(), values));
        info!(plugin = %id, "发起插件连通性验证");
        probe::spawn(&id, merged, sender);
    }

    /// 消费验证结果：回写结果并保存配置；成功失败都保存，状态提示沿用保存结果。
    fn poll_plugin_probe(&mut self, ctx: &egui::Context) {
        let Some(receiver) = self.plugin_probe.receiver.as_ref() else {
            return;
        };
        let Ok((id, outcome)) = receiver.try_recv() else {
            return;
        };
        self.plugin_probe.receiver = None;
        self.plugin_probe.running = None;
        info!(plugin = %id, ?outcome, "插件连通性验证完成");
        self.plugin_probe.results.insert(id.clone(), outcome);
        if let Some((pending_id, values)) = self.plugin_probe.pending.take() {
            if pending_id == id {
                self.save_plugin_config(pending_id, values);
            }
        }
        ctx.request_repaint();
    }

    /// 保存卡片的「托盘监控预览默认展开」：内建卡写应用设置，插件卡写实例配置。
    fn set_card_expanded(&mut self, id: String, expanded: bool) {
        if crate::ui::preview::is_builtin_card(&id) {
            self.set_builtin_card_expanded(&id, expanded);
            return;
        }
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
        let mut values = repo.load_for(&store, &manifest, &id).values;
        values.insert(
            crate::ui::plugin_form::CARD_EXPANDED_KEY.to_owned(),
            serde_json::Value::Bool(expanded),
        );
        match repo.save_for(&store, &manifest, &id, &values) {
            Ok(()) => {
                info!(plugin = %id, expanded, "托盘监控预览默认展开已保存");
                if let Some(form) = self.plugin_forms.get_mut(&id) {
                    form.set_value(
                        crate::ui::plugin_form::CARD_EXPANDED_KEY,
                        serde_json::Value::Bool(expanded),
                    );
                }
                self.refresh_plugin_summaries();
                self.status = Some(Status::success(t("settings.saved")));
            }
            Err(error) => {
                error!(plugin = %id, %error, "保存默认展开失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.plugins.save_failed")
                )));
            }
        }
    }

    /// 保存内建卡片（性能/电量）的默认展开状态：写入应用设置，下次打开预览面板生效。
    fn set_builtin_card_expanded(&mut self, id: &str, expanded: bool) {
        let mut map = self.store.settings().preview_card_expanded.clone();
        if expanded {
            map.insert(id.to_owned(), true);
        } else {
            map.remove(id);
        }
        match self.store.set_preview_card_expanded(map) {
            Ok(()) => {
                info!(card = %id, expanded, "内建卡片默认展开已保存");
                self.status = Some(Status::success(t("settings.saved")));
            }
            Err(error) => {
                error!(card = %id, %error, "保存内建卡片默认展开失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.persist_failed")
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

    /// 指定插件当前生效的配置（摘要里的已保存值）。
    fn plugin_config(&self, id: &str) -> Option<&BTreeMap<String, serde_json::Value>> {
        self.plugin_summaries
            .iter()
            .find(|summary| summary.id == id)
            .map(|summary| &summary.config)
    }

    /// Jenkins 快捷区配置：触发开关、后端清单与前端清单。
    fn jenkins_quick_config(&self) -> JenkinsQuickConfig {
        let Some(config) = self.plugin_config(preview::JENKINS_PLUGIN_ID) else {
            return JenkinsQuickConfig {
                allow_trigger: true,
                ..JenkinsQuickConfig::default()
            };
        };
        let allow_trigger = config::allow_trigger(config);
        let backend = config
            .get(config::QUICK_SERVICES_FIELD)
            .and_then(serde_json::Value::as_str)
            .map(config::quick_services)
            .unwrap_or_default();
        // 1. 旧插件不识别前端清单字段，宿主按 manifest 版本屏蔽，避免误触发后端 job。
        let frontend = if self.jenkins_plugin_supports_frontend() {
            config
                .get(config::QUICK_WEB_SERVICES_FIELD)
                .and_then(serde_json::Value::as_str)
                .map(config::quick_web_services)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        JenkinsQuickConfig {
            allow_trigger,
            backend,
            frontend,
        }
    }

    /// 已安装 Jenkins 插件是否支持前端快捷构建（manifest 版本不低于 1.3.0）。
    fn jenkins_plugin_supports_frontend(&self) -> bool {
        self.plugin_summaries
            .iter()
            .find(|summary| summary.id == preview::JENKINS_PLUGIN_ID)
            .and_then(|summary| summary.manifest.as_ref())
            .map(|manifest| version_at_least(&manifest.version, 1, 3, 0))
            .unwrap_or(false)
    }

    /// 预览面板已扫描实例的备注名，供实例行展示与就地编辑。
    fn instance_aliases(&self) -> config::InstanceAliasMap {
        self.plugin_config(preview::NACOS_PLUGIN_ID)
            .and_then(|config| config.get(config::INSTANCE_ALIAS_FIELD))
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
            &edit.plugin_id,
            &edit.ip,
            &edit.alias,
        ) {
            Ok(()) => {
                info!(
                    plugin = %edit.plugin_id,
                    ip = %edit.ip,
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

    fn nacos_allow_write(&self) -> bool {
        self.plugin_config(preview::NACOS_PLUGIN_ID)
            .map(config::allow_write)
            .unwrap_or(false)
    }

    /// 预览面板首次打开时默认展开的卡片：内建卡读应用设置，插件卡读实例配置。
    fn default_expanded_cards(&self) -> std::collections::BTreeSet<String> {
        let mut defaults: std::collections::BTreeSet<String> = self
            .store
            .settings()
            .preview_card_expanded
            .iter()
            .filter(|(_, expanded)| **expanded)
            .map(|(id, _)| id.clone())
            .collect();
        defaults.extend(
            self.plugin_summaries
                .iter()
                .filter(|summary| summary.enabled)
                .filter(|summary| {
                    summary
                        .config
                        .get(crate::ui::plugin_form::CARD_EXPANDED_KEY)
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false)
                })
                .map(|summary| summary.id.clone()),
        );
        defaults
    }

    /// 切换 Nacos 服务卡片的置顶状态并落盘。
    fn toggle_nacos_pin(&mut self, service: &str) {
        let mut pinned = self.store.settings().nacos.pinned_services.clone();
        if let Some(index) = pinned.iter().position(|name| name == service) {
            pinned.remove(index);
        } else {
            pinned.insert(0, service.to_owned());
        }
        if let Err(error) = self.store.set_nacos_pinned_services(pinned) {
            warn!(service, %error, "保存 Nacos 置顶服务失败");
        }
    }

    /// 预览卡片二次确认后的实例上下线：投递给插件 `onAction`，由插件复用登录与白名单。
    fn write_nacos_instance(&mut self, ctx: &egui::Context, write: preview::NacosInstanceWrite) {
        if !self.nacos_allow_write() {
            warn!("Nacos 上下线开关已关闭，忽略预览面板写请求");
            // 插件不会收到 action，这里直接补一条宿主气泡。
            self.push_nacos_toast(false, t("preview.operation_write_disabled").to_owned());
            return;
        }
        info!(
            service = %write.service,
            ip = %write.ip,
            port = write.port,
            enable = write.enable,
            "提交 Nacos 实例上下线操作"
        );
        let payload = serde_json::json!({
            "service": write.service,
            "ip": write.ip,
            "port": write.port,
            "enable": write.enable,
            "cluster": write.cluster,
        });
        self.quickjs
            .invoke_action(preview::NACOS_PLUGIN_ID, payload.to_string());
        // 先乐观更新共享卡片，再立即轮询：控制台、预览与迷你条读同一 store，
        // 轮询结果以服务端为准；失败时由 ActionResult 回滚乐观值。
        self.apply_nacos_optimistic(&write);
        // 记录待确认目标：在服务端确认前，抵制在途旧轮询把状态打回。
        self.nacos_pending_write = Some(NacosPendingWrite {
            service: write.service.clone(),
            endpoint: format!("{}:{}", write.ip, write.port),
            enable: write.enable,
            deadline: std::time::Instant::now() + NACOS_WRITE_CONFIRM_TIMEOUT,
        });
        // 乐观状态立即上屏，随后由插件写后刷新（全量轮询）纠正。
        self.preview.request_repaint(ctx);
        if self.nacos_console.is_open() {
            self.nacos_console.request_repaint(ctx);
        }
        self.quickjs.poll_now(preview::NACOS_PLUGIN_ID);
        // 面板打开时根窗口通常隐藏，主动安排一次轮询收取插件结果。
        ctx.request_repaint_after(std::time::Duration::from_millis(300));
    }

    /// 写成功的关键反馈立即上屏；失败警告按常规合并/冷却。
    fn push_nacos_toast(&self, ok: bool, message: String) {
        let severity = if ok {
            Severity::Reminder
        } else {
            Severity::Warning
        };
        let title = if ok {
            t("preview.operation_success")
        } else {
            t("preview.operation_failed_title")
        };
        let mut notification =
            Notification::new(severity, title, message).with_source(preview::NACOS_PLUGIN_ID);
        if ok {
            notification = notification.with_immediate(true);
        }
        if !self.notifications.send(notification) {
            warn!("Nacos 写操作提示入队失败");
        }
    }

    /// 收到 Jenkins 卡片时调和在途构建：新构建完成（号数超过基线且不在构建中）即移除在途。
    ///
    /// 先按类型/项目/分支精确匹配；匹配不到（共享 builder Job 的 lastBuild 已被其他项目顶掉）
    /// 时回退到目标 Job 的最新构建，利用号数单调：该 Job 已有更大的已完成构建，说明本次构建必已结束。
    fn reconcile_jenkins_inflight(&mut self, builds: &[crate::core::plugins::card::CardBuild]) {
        if self.jenkins_inflight.is_empty() {
            return;
        }
        let finished: Vec<String> = self
            .jenkins_inflight
            .iter()
            .filter(|(key, inflight)| jenkins_inflight_finished(builds, key, inflight.baseline))
            .map(|(key, _)| key.clone())
            .collect();
        for key in finished {
            self.jenkins_inflight.remove(&key);
            info!(key = %key, "Jenkins 构建已完成，结束在途");
        }
        if self.jenkins_inflight.is_empty() {
            self.last_jenkins_fast_poll = None;
        }
    }

    /// 在途构建超时兜底：超过配置时长仍未结束则结束在途并提醒，避免按钮永久置灰。
    fn reconcile_jenkins_inflight_timeouts(&mut self, ctx: &egui::Context) {
        if self.jenkins_inflight.is_empty() {
            return;
        }
        let timeout = self.jenkins_build_timeout();
        let now = Instant::now();
        let timed_out: Vec<String> = self
            .jenkins_inflight
            .iter()
            .filter(|(_, inflight)| jenkins_inflight_timed_out(inflight.started_at, timeout, now))
            .map(|(key, _)| key.clone())
            .collect();
        if !self.jenkins_inflight.is_empty() {
            // eframe 只在有重绘请求时跑 update：在途未清空时按时醒来检查超时。
            ctx.request_repaint_after(JENKINS_FAST_POLL_INTERVAL);
        }
        if timed_out.is_empty() {
            return;
        }
        for key in &timed_out {
            self.jenkins_inflight.remove(key);
            self.push_jenkins_timeout_notification(key, timeout);
        }
        if self.jenkins_inflight.is_empty() {
            self.last_jenkins_fast_poll = None;
        }
        info!(keys = ?timed_out, "Jenkins 在途构建超时，已结束在途并提醒");
        self.preview.request_repaint(ctx);
        if self.jenkins_console.is_open() {
            self.jenkins_console.request_repaint(ctx);
        }
    }

    /// 在途构建超时时长；缺省按插件配置缺省值。
    fn jenkins_build_timeout(&self) -> std::time::Duration {
        let minutes = self
            .plugin_config(preview::JENKINS_PLUGIN_ID)
            .map(config::build_timeout_minutes)
            .unwrap_or(config::DEFAULT_BUILD_TIMEOUT_MINUTES);
        std::time::Duration::from_secs(u64::from(minutes) * 60)
    }

    /// 在途超时提醒：紧急级常驻，主动作打开应用内 Jenkins 控制台。
    fn push_jenkins_timeout_notification(&self, key: &str, timeout: std::time::Duration) {
        let (_, project, branch) = split_quick_key(key);
        let minutes = timeout.as_secs() / 60;
        let notification = Notification::new(
            Severity::Urgent,
            t("jenkins_console.timeout_title"),
            fill(
                "jenkins_console.timeout_body",
                &[
                    ("project", &project),
                    ("branch", &branch),
                    ("minutes", &minutes.to_string()),
                ],
            ),
        )
        .with_source(preview::JENKINS_PLUGIN_ID)
        .with_dedup_key(format!("jenkins-timeout-{key}"))
        .with_actions([Action::open_jenkins_console(t(
            "jenkins_console.timeout_action",
        ))]);
        if !self.notifications.send(notification) {
            warn!(key, "Jenkins 在途超时提醒入队失败");
        }
    }

    /// 打开应用内 Jenkins 控制台：先收起预览面板，再在光标所在屏居中打开。
    fn open_jenkins_console(&mut self, ctx: &egui::Context, link: Option<String>) {
        let target = screen::target_display(true);
        info!(?link, "打开应用内 Jenkins 控制台");
        self.preview.dismiss(ctx);
        let width = self.store.settings().window.width as f32;
        self.jenkins_console
            .open(ctx, target.work, target.scale, width, link);
    }

    /// 控制台「打开网页控制台」用的链接：优先共享快照的卡片 link，回退插件配置的 server。
    fn jenkins_console_link(&self) -> Option<String> {
        if let Some(link) = shared_store()
            .snapshot(Instant::now())
            .as_ref()
            .and_then(|snapshot| {
                snapshot
                    .cards
                    .iter()
                    .find(|card| card.id == preview::JENKINS_PLUGIN_ID)
            })
            .and_then(|card| card.link.as_deref())
            .filter(|link| !link.is_empty())
        {
            return Some(link.to_owned());
        }
        self.plugin_config(preview::JENKINS_PLUGIN_ID)
            .and_then(|config| config.get("server").and_then(serde_json::Value::as_str))
            .map(str::to_owned)
    }

    /// Jenkins 动作结果：中止成功立即结束在途；失败保留并提示。
    fn handle_jenkins_action_result(&mut self, ok: bool, message: &str, ctx: &egui::Context) {
        let Some(key) = self.jenkins_pending_stop.take() else {
            // 触发成功不在这里结束在途，由随后的卡片调和。
            return;
        };
        if ok {
            self.jenkins_inflight.remove(&key);
            if self.jenkins_inflight.is_empty() {
                self.last_jenkins_fast_poll = None;
            }
        } else if !message.is_empty() {
            self.push_jenkins_toast(false, message.to_owned());
        }
        self.preview.request_repaint(ctx);
        if self.jenkins_console.is_open() {
            self.jenkins_console.request_repaint(ctx);
        }
    }

    /// 触发 Jenkins 快捷构建：记录在途基线，投递 onAction，并立即补拉一次。
    fn trigger_jenkins_build(&mut self, ctx: &egui::Context, quick: &JenkinsQuickAction) {
        if !self.jenkins_allow_trigger() {
            self.push_jenkins_toast(false, t("jenkins_console.trigger_disabled").to_owned());
            return;
        }
        let baseline = self.jenkins_build_baseline(quick);
        info!(project = %quick.project, branch = %quick.branch, baseline, "触发 Jenkins 快捷构建");
        let payload = serde_json::json!({
            "op": "trigger",
            "kind": quick.kind.as_str(),
            "project": quick.project,
            "branch": quick.branch,
        });
        self.quickjs
            .invoke_action(preview::JENKINS_PLUGIN_ID, payload.to_string());
        self.jenkins_inflight.insert(
            quick.key(),
            JenkinsInflight {
                baseline,
                started_at: Instant::now(),
            },
        );
        // 预览卡片的快捷按钮需立刻变为「构建中」，不能等下一秒定时重绘。
        self.preview.request_repaint(ctx);
        if self.jenkins_console.is_open() {
            self.jenkins_console.request_repaint(ctx);
        }
        self.quickjs.poll_now(preview::JENKINS_PLUGIN_ID);
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }

    /// 中止 Jenkins 构建：投递 onAction(op=stop)，结果由 ActionResult 结束在途。
    fn stop_jenkins_build(&mut self, ctx: &egui::Context, quick: &JenkinsQuickAction) {
        info!(project = %quick.project, branch = %quick.branch, "中止 Jenkins 构建");
        let payload = serde_json::json!({
            "op": "stop",
            "kind": quick.kind.as_str(),
            "project": quick.project,
            "branch": quick.branch,
        });
        self.quickjs
            .invoke_action(preview::JENKINS_PLUGIN_ID, payload.to_string());
        self.jenkins_pending_stop = Some(quick.key());
        self.preview.request_repaint(ctx);
        if self.jenkins_console.is_open() {
            self.jenkins_console.request_repaint(ctx);
        }
    }

    /// 在途期间每 5 秒补拉一次 Jenkins 卡片，缩短按钮恢复时间。
    fn pump_jenkins_fast_poll(&mut self, ctx: &egui::Context) {
        if self.jenkins_inflight.is_empty() {
            self.last_jenkins_fast_poll = None;
            return;
        }
        let now = std::time::Instant::now();
        let due = self
            .last_jenkins_fast_poll
            .is_none_or(|last| now.saturating_duration_since(last) >= JENKINS_FAST_POLL_INTERVAL);
        if due {
            self.last_jenkins_fast_poll = Some(now);
            self.quickjs.poll_now(preview::JENKINS_PLUGIN_ID);
            ctx.request_repaint_after(JENKINS_FAST_POLL_INTERVAL);
        }
    }

    /// Jenkins 快捷触发开关；缺省按开启处理。
    fn jenkins_allow_trigger(&self) -> bool {
        self.plugin_config(preview::JENKINS_PLUGIN_ID)
            .map(config::allow_trigger)
            .unwrap_or(true)
    }

    /// 触发时该构建的最新号数，作为在途基线。
    fn jenkins_build_baseline(&self, quick: &JenkinsQuickAction) -> u32 {
        let store = shared_store();
        let now = Instant::now();
        let Some(snapshot) = store.snapshot(now) else {
            return 0;
        };
        snapshot
            .cards
            .iter()
            .find(|card| card.id == preview::JENKINS_PLUGIN_ID)
            .and_then(|card| {
                latest_quick_build(&card.builds, quick.kind, &quick.project, &quick.branch)
            })
            .map(|build| build.number())
            .unwrap_or(0)
    }

    /// 写失败的警告气泡。
    fn push_jenkins_toast(&self, _ok: bool, message: String) {
        let notification = Notification::new(
            Severity::Warning,
            t("jenkins_console.action_failed_title"),
            message,
        )
        .with_source(preview::JENKINS_PLUGIN_ID);
        if !self.notifications.send(notification) {
            warn!("Jenkins 写操作提示入队失败");
        }
    }

    /// 乐观更新：把该实例的 online/healthy 改成写操作目标值并 upsert 共享卡片。
    fn apply_nacos_optimistic(&mut self, write: &preview::NacosInstanceWrite) {
        let store = shared_store();
        let now = Instant::now();
        let Some(snapshot) = store.snapshot(now) else {
            return;
        };
        let Some(mut card) = snapshot
            .cards
            .iter()
            .find(|card| card.id == preview::NACOS_PLUGIN_ID)
            .cloned()
        else {
            return;
        };
        let endpoint = format!("{}:{}", write.ip, write.port);
        let mut changed = false;
        for service in &mut card.services {
            if service.name != write.service {
                continue;
            }
            for instance in &mut service.instances {
                if instance.name != endpoint {
                    continue;
                }
                self.nacos_optimistic = Some(NacosOptimisticEdit {
                    service: write.service.clone(),
                    endpoint: endpoint.clone(),
                    prev_online: instance.online,
                    prev_healthy: instance.healthy,
                });
                instance.online = write.enable;
                instance.healthy = write.enable;
                changed = true;
                break;
            }
        }
        if changed {
            recount_service_online(&mut card);
            store.upsert(vec![card], now);
        }
    }

    /// 回滚乐观更新：把实例恢复为写操作前的 online/healthy。
    fn rollback_nacos_optimistic(&mut self) {
        let Some(edit) = self.nacos_optimistic.take() else {
            return;
        };
        let store = shared_store();
        let now = Instant::now();
        let Some(snapshot) = store.snapshot(now) else {
            return;
        };
        let Some(mut card) = snapshot
            .cards
            .iter()
            .find(|card| card.id == preview::NACOS_PLUGIN_ID)
            .cloned()
        else {
            return;
        };
        for service in &mut card.services {
            if service.name != edit.service {
                continue;
            }
            for instance in &mut service.instances {
                if instance.name == edit.endpoint {
                    instance.online = edit.prev_online;
                    instance.healthy = edit.prev_healthy;
                }
            }
        }
        recount_service_online(&mut card);
        store.upsert(vec![card], now);
    }

    /// 收到 Nacos 卡片后对账待确认写：服务端已确认则清除；仍是旧状态则写回目标值。
    fn reconcile_nacos_pending_write(&mut self) {
        let Some(pending) = self.nacos_pending_write.as_ref() else {
            return;
        };
        if Instant::now() >= pending.deadline {
            self.nacos_pending_write = None;
            return;
        }
        let store = shared_store();
        let now = Instant::now();
        let Some(snapshot) = store.snapshot(now) else {
            return;
        };
        let Some(card) = snapshot
            .cards
            .iter()
            .find(|card| card.id == preview::NACOS_PLUGIN_ID)
        else {
            return;
        };
        match reconcile_pending_nacos_card(card, pending) {
            PendingReconcile::Confirmed => {
                self.nacos_pending_write = None;
            }
            PendingReconcile::NotFound => {}
            // 卡片仍是写前状态：把刚写入的目标状态写回共享卡片。
            PendingReconcile::Corrected(card) => {
                store.upsert(vec![card], now);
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
        // 1. 已就绪时后台检查会被短路，这里直接补发就绪气泡，保证用户拿到重启入口。
        if let Some(ready) = self.updater.status().ready {
            let version = ready.version.clone();
            if let Some(notification) = update_notification(&UpdateEvent::Ready {
                version: ready.version,
                notes: ready.notes,
                staged_exe: ready.staged_exe,
            }) {
                if self.notifications.send(notification) {
                    debug!(%version, "已就绪更新提示已补发");
                } else {
                    warn!(%version, "已就绪更新提示入队失败");
                }
            }
        }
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
                    let listings: Vec<MarketplaceListing> = listings
                        .into_iter()
                        .map(|mut listing| {
                            listing.entry.category = self.listing_category(&listing);
                            listing
                        })
                        .collect();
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
                    let store = PluginStore::new(self.paths.plugins_dir.clone());
                    if !converge_weather_plugins(&store).is_empty() {
                        self.plugins.reload();
                        self.quickjs.reload();
                        self.refresh_plugin_summaries();
                    }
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
                    crate::ui::plugin_icon::forget(&id);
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
        self.sync_motion(ctx, true);
        let now = Instant::now();
        // 图标被折叠或任务栏未就绪时拿不到矩形，回退主屏右下（纯逻辑在 ui::preview）。
        let icon = self.tray.as_ref().and_then(Tray::icon_rect);
        // 图标存在时跟随光标所在屏，取得与托盘一致的 DPI 缩放与工作区。
        let target = screen::target_display(icon.is_some());
        let snapshot = shared_store().snapshot(now);
        let visibility = self.store.settings().preview_card_visibility.as_ref();
        // 首次打开按各插件实例配置决定卡片默认展开；之后保留用户的手动开合。
        preview::ensure_card_state(ctx, &self.default_expanded_cards());
        let expanded = preview::expanded_cards(ctx);
        // 高度自适应内容，但不超过工作区（屏幕高减去任务栏）。
        let max_height = (target.work.bottom - target.work.top) as f32 / target.scale;
        let jenkins_quick = self.jenkins_quick_config();
        let height = preview::panel_height_pts(
            snapshot.as_ref(),
            visibility,
            &self.store.settings().card_order,
            &expanded,
            history::shared_recent(),
            &jenkins_quick.backend,
            &jenkins_quick.frontend,
            max_height,
        );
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
            PreviewAction::OpenNacosConsole(link) => {
                let target = screen::target_display(true);
                info!(%link, "打开应用内 Nacos 控制台");
                // 弹窗与预览面板互斥：先收起面板，再在光标所在屏居中打开控制台。
                self.preview.dismiss(ctx);
                // 控制台与设置窗口同宽（设置窗口可自由缩放，取当前记忆宽度）。
                let width = self.store.settings().window.width as f32;
                self.nacos_console
                    .open(ctx, target.work, target.scale, width, Some(link));
            }
            PreviewAction::OpenJenkinsConsole(link) => {
                info!(%link, "打开应用内 Jenkins 控制台");
                self.open_jenkins_console(ctx, Some(link));
            }
            PreviewAction::OpenPerformanceConsole => {
                let target = screen::target_display(true);
                info!("打开应用内性能控制台");
                // 与 Nacos 控制台同范式：先收起预览面板，再在光标所在屏居中打开。
                self.preview.dismiss(ctx);
                let width = self.store.settings().window.width as f32;
                self.performance_console
                    .open(ctx, target.work, target.scale, width, &self.metrics);
            }
            PreviewAction::NacosInstanceWrite(write) => self.write_nacos_instance(ctx, write),
            PreviewAction::ToggleNacosPin(service) => {
                self.toggle_nacos_pin(&service);
                ctx.request_repaint();
            }
            PreviewAction::JenkinsQuick {
                kind,
                project,
                branch,
            } => {
                let quick = JenkinsQuickAction {
                    kind,
                    project,
                    branch,
                };
                // 在途则中止，否则触发；与 Jenkins 控制台同一判定。
                if self.jenkins_inflight.contains_key(&quick.key()) {
                    self.stop_jenkins_build(ctx, &quick);
                } else {
                    self.trigger_jenkins_build(ctx, &quick);
                }
            }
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
                info!(target: "keyhint", rule = %rule_id, "按键提示已提交通知策略");
            } else {
                error!(target: "keyhint", rule = %rule_id, "按键提示入队失败：通知通道已断开");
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
        self.sync_motion(ctx, true);
        // 从隐藏到唤出时记录首帧淡入起点（约 150ms 内内容淡入，不延迟显示时机）。
        if !self.window_visible {
            self.settings_intro_started = Some(std::time::Instant::now());
        }
        self.window_visible = true;
        self.window_visible_flag
            .store(true, std::sync::atomic::Ordering::SeqCst);
        // 从预览卡片跳设置时根窗口可能仍在屏幕外：原生显示会按需居中并置前。
        self.ui.show();
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.native_hidden = false;
    }

    fn hide_settings(&mut self, ctx: &egui::Context) {
        self.record_window_memory();
        self.window_visible = false;
        self.window_visible_flag
            .store(false, std::sync::atomic::Ordering::SeqCst);
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        self.native_hidden = true;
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

    /// 同步动效偏好与生效档位；`refresh_system` 为真时重新读取系统「显示动画」开关。
    ///
    /// 系统开关变化没有回调，因此在启动、切换偏好与唤出设置 / 预览窗口时各读一次。
    fn sync_motion(&mut self, ctx: &egui::Context, refresh_system: bool) {
        let preference = self.store.settings().motion;
        if refresh_system || self.motion_pref_applied != Some(preference) {
            let system_enabled = crate::platform::win::win_util::animations_enabled();
            self.motion_effective = effective_motion(preference, system_enabled);
            self.motion_pref_applied = Some(preference);
        }
        crate::ui::motion::set_effective(ctx, self.motion_effective);
        self.bubbles
            .set_reduced_motion(matches!(self.motion_effective, EffectiveMotion::Reduced));
    }

    /// 修改动效偏好并立即落盘；成功后刷新生效档位。
    fn set_motion_preference(&mut self, ctx: &egui::Context, motion: MotionPreference) {
        let result = self.store.set_motion(motion);
        self.report_persist("动效偏好", result);
        if self.store.settings().motion == motion {
            self.sync_motion(ctx, true);
        }
        ctx.request_repaint();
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

    fn set_bubble_capacity(&mut self, capacity: u8) {
        let result = self.store.set_bubble_capacity(capacity);
        self.report_persist("同屏气泡数量", result);
    }

    fn set_bubble_style(&mut self, id: &str) {
        let result = self.store.set_bubble_style(id);
        self.report_persist("气泡样式", result);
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

    fn set_reminder_seconds(&mut self, seconds: u8) {
        let result = self.store.set_reminder_seconds(seconds);
        self.report_persist("提醒气泡时长", result);
    }

    fn set_warning_seconds(&mut self, seconds: u8) {
        let result = self.store.set_warning_seconds(seconds);
        self.report_persist("警告气泡时长", result);
    }

    fn set_bubble_font(&mut self, ctx: &egui::Context, family: &str, size: u8) {
        let result = self.store.set_bubble_font(family, size);
        self.report_persist("气泡字体", result);
        // 立即重装根窗口字体，外观预览样例下一帧即用新字族。
        theme::install_bubble_fonts(ctx, family);
        self.bubbles.set_font_family(family.to_owned());
    }

    /// 保存预览卡片可见性；只影响预览渲染，采集与通知链路保持原样。
    fn set_preview_card_visibility(&mut self, cards: BTreeMap<String, bool>) {
        let result = self.store.set_preview_card_visibility(cards);
        self.report_persist("预览卡片可见性", result);
    }

    /// 保存预览卡片顺序；空顺序恢复默认排序。
    fn set_card_order(&mut self, order: Vec<String>) {
        let result = self.store.set_card_order(order);
        self.report_persist("预览卡片排序", result);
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
        let refresh_interval = minibar.refresh_interval();
        let result = self.store.set_minibar(minibar);
        if result.is_ok() {
            self.metrics.set_sample_interval(refresh_interval);
        }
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

    fn set_burst_enabled(&mut self, enabled: bool) {
        let result = self.store.set_burst_enabled(enabled);
        self.report_persist("鬼畜模式", result);
    }

    fn toggle_burst_kind(&mut self, kind: String) {
        let mut kinds = self.store.settings().experimental.burst_kinds.clone();
        if !kinds.remove(&kind) {
            kinds.insert(kind);
        }
        let result = self.store.set_burst_kinds(kinds);
        self.report_persist("鬼畜提醒项", result);
    }

    fn toggle_muted_kind(&mut self, kind: String) {
        let mut kinds = self.store.settings().experimental.muted_kinds.clone();
        if !kinds.remove(&kind) {
            kinds.insert(kind);
        }
        let result = self.store.set_muted_kinds(kinds);
        self.report_persist("提醒免打扰", result);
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

    /// 到期待办 → 警告级通知。认领后立即落盘并自动标记完成，保证每条待办只提醒一次；
    /// 启动后的首帧轮询会把停机期间错过的到期项补提醒一次。
    fn poll_todo_reminders(&mut self, now: i64) {
        match self.todos.claim_due(now) {
            Ok(due) => {
                if due.is_empty() {
                    return;
                }
                for todo in due {
                    debug!(
                        id = todo.id,
                        title = %todo.title,
                        alert = ?todo.alert,
                        "待办到期，发送提醒"
                    );
                    if !self.notifications.send(todo_reminder_notification(&todo)) {
                        warn!(id = todo.id, "待办提醒入队失败");
                    }
                }
                // 自动完成后未完成数变化，同步给迷你条。
                self.publish_todos_pending();
            }
            Err(error) => warn!(%error, "检查待办到期失败"),
        }
    }

    /// 新增待办并即时落盘；成功后清空表单由界面负责。
    fn add_todo(&mut self, title: String, due: i64, alert: TodoAlert) {
        match self.todos.add(&title, due, alert) {
            Ok(id) => {
                info!(id, %title, due, ?alert, "待办已添加");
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

    /// 编辑待办（标题/到期/类型）并即时落盘。
    fn update_todo(&mut self, id: u64, title: String, due: i64, alert: TodoAlert) {
        match self.todos.update(id, &title, due, alert) {
            Ok(true) => {
                info!(id, %title, due, ?alert, "待办已更新");
                self.status = Some(Status::success(t("settings.saved")));
            }
            Ok(false) => warn!(id, "待办不存在，忽略更新"),
            Err(error) => {
                error!(%error, id, "更新待办失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.todos.update_failed")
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

    fn send_burst_test(&mut self) {
        let sent = self.notifications.send(burst_test_notification());
        if sent {
            info!("设置页触发鬼畜测试通知");
            self.status = Some(Status::success(t("settings.experimental.burst_test_sent")));
        } else {
            error!("鬼畜测试通知入队失败：通知通道已断开");
        }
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
            SettingsAction::SetMotionPreference(motion) => self.set_motion_preference(ctx, motion),
            SettingsAction::SetFollowCursorMonitor(enabled) => {
                self.set_follow_cursor_monitor(enabled)
            }
            SettingsAction::SetOpacity(percent) => self.set_opacity(percent),
            SettingsAction::SetBubbleScale(percent) => self.set_bubble_scale(percent),
            SettingsAction::SetBubbleCapacity(capacity) => self.set_bubble_capacity(capacity),
            SettingsAction::SetBubbleStyle(id) => self.set_bubble_style(&id),
            SettingsAction::SetReminderSeconds(seconds) => self.set_reminder_seconds(seconds),
            SettingsAction::SetWarningSeconds(seconds) => self.set_warning_seconds(seconds),
            SettingsAction::SetBubbleFont { family, size } => {
                self.set_bubble_font(ctx, &family, size)
            }
            SettingsAction::SetPreviewCardVisibility(cards) => {
                self.set_preview_card_visibility(cards)
            }
            SettingsAction::SetPreviewCardOrder(order) => self.set_card_order(order),
            SettingsAction::SetCardExpanded { id, expanded } => {
                self.set_card_expanded(id, expanded)
            }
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
            SettingsAction::SelectPlugin(id) => {
                self.settings_focus_plugin = id;
                self.settings_focus_scroll = false;
            }
            SettingsAction::SavePluginConfig { id, values } => self.save_plugin_config(id, values),
            SettingsAction::ProbePluginConfig { id, values } => self.start_plugin_probe(id, values),
            SettingsAction::ClearPluginProbe(id) => {
                self.plugin_probe.results.remove(&id);
            }
            SettingsAction::ReloadPlugins => self.reload_plugins(),
            SettingsAction::AddPluginInstance(plugin_id) => self.add_plugin_instance(plugin_id),
            SettingsAction::DeletePluginInstance(id) => self.delete_plugin_instance(id),
            SettingsAction::RenamePluginInstance { id, name } => {
                self.rename_plugin_instance(id, name)
            }
            SettingsAction::RefreshMarketplace => self.refresh_marketplace(),
            SettingsAction::SetMarketplaceAutoUpdate(enabled) => {
                self.set_marketplace_auto_update(enabled)
            }
            SettingsAction::SetMarketplaceFilter(filter) => {
                self.marketplace_filter = filter;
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
            SettingsAction::AddTodo { title, due, alert } => self.add_todo(title, due, alert),
            SettingsAction::UpdateTodo {
                id,
                title,
                due,
                alert,
            } => self.update_todo(id, title, due, alert),
            SettingsAction::SetTodoDone { id, done } => self.set_todo_done(id, done),
            SettingsAction::DeleteTodo(id) => self.delete_todo(id),
            SettingsAction::SendTestNotification => self.send_test_notification(),
            SettingsAction::SetBurstEnabled(enabled) => self.set_burst_enabled(enabled),
            SettingsAction::SendBurstTest => self.send_burst_test(),
            SettingsAction::ToggleBurstKind(kind) => self.toggle_burst_kind(kind),
            SettingsAction::ToggleMutedKind(kind) => self.toggle_muted_kind(kind),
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
            SettingsAction::OpenMailto(address) => {
                if let Err(error) = crate::platform::win::win_util::open_mailto(&address) {
                    warn!(%error, "打开邮件客户端失败");
                }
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
        self.ensure_plugin_icons(ctx);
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
        self.sync_motion(ctx, false);
        self.tick_status(ctx);
        self.refresh_window_memory(ctx);
        self.poll_sound_events();
        self.poll_plugin_events(ctx);
        // 在途超时兜底独立于控制台开关：即使控制台关闭也要按时结束并提醒。
        self.reconcile_jenkins_inflight_timeouts(ctx);
        self.poll_marketplace_events();
        self.poll_plugin_probe(ctx);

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

        // eframe 会在首帧渲染后强制显示窗口；逻辑上应隐藏时压回一次即可。
        // 每帧重复下发会让 egui 产生零延迟重绘请求，使隐藏态事件循环忙等（CPU 满载）。
        if !self.window_visible && !self.quitting && !self.native_hidden {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.native_hidden = true;
        }

        // 外观设置每帧下发，改动在下一帧作用到新气泡与已显示的气泡。
        // 必须先于通知处理：启动时的 --test-bubble 气泡要在首帧就用上配置。
        let appearance = self.store.settings().appearance.clone();
        self.bubbles.configure(BubbleSettings {
            anchor: appearance.anchor,
            follow_cursor_monitor: appearance.follow_cursor_monitor,
            opacity: f32::from(appearance.opacity_percent) / 100.0,
            scale: f32::from(appearance.bubble_scale) / 100.0,
            capacity: usize::from(appearance.bubble_capacity),
            skin: crate::ui::bubble::skin::BubbleSkin::by_id(&appearance.bubble_style),
            reminder_visible: std::time::Duration::from_secs(appearance.reminder_seconds.into()),
            warning_visible: std::time::Duration::from_secs(appearance.warning_seconds.into()),
            font_size: appearance.bubble_font_size as f32,
        });
        self.bubbles
            .set_font_family(appearance.bubble_font_family.clone());
        let experimental = self.store.settings().experimental.clone();
        self.bubbles.configure_filter(ReminderFilter {
            burst_enabled: experimental.burst,
            burst_kinds: experimental.burst_kinds,
            muted_kinds: experimental.muted_kinds,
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
        let preview_allow_write = self.nacos_allow_write();
        let preview_pinned = self.store.settings().nacos.pinned_services.clone();
        let preview_jenkins_quick = self.jenkins_quick_config();
        let preview_jenkins_inflight = self
            .jenkins_inflight
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        if let Some(action) = self.preview.show(
            ctx,
            &PreviewView {
                snapshot: preview_snapshot.as_ref(),
                paused: dnd_state.paused_manual || dnd_state.in_schedule,
                card_visibility: self.store.settings().preview_card_visibility.as_ref(),
                card_order: &self.store.settings().card_order,
                aliases: &preview_aliases,
                allow_write: preview_allow_write,
                action_finished: false,
                pinned: &preview_pinned,
                recent: history::shared_recent(),
                jenkins: preview::JenkinsQuickView {
                    allow_trigger: preview_jenkins_quick.allow_trigger,
                    services: &preview_jenkins_quick.backend,
                    web_services: &preview_jenkins_quick.frontend,
                    inflight: &preview_jenkins_inflight,
                },
            },
        ) {
            self.handle_preview_action(ctx, action);
        }
        // Nacos 控制台弹窗：备注名写回插件配置，网页控制台交给系统浏览器。
        if self.nacos_console.is_open() {
            let aliases = self.instance_aliases();
            let allow_write = self.nacos_allow_write();
            let pinned = self.store.settings().nacos.pinned_services.clone();
            match self.nacos_console.show(ctx, &aliases, allow_write, &pinned) {
                Some(NacosConsoleAction::OpenUrl(url)) => {
                    if let Err(error) = crate::platform::win::win_util::open_url(&url) {
                        warn!(%url, %error, "打开网页控制台失败");
                    }
                }
                Some(NacosConsoleAction::SetInstanceAlias(edit)) => {
                    self.set_instance_alias(edit);
                    // 备注名落盘后立刻再跑一帧，把新备注同步给仍在打开的弹窗。
                    ctx.request_repaint();
                }
                Some(NacosConsoleAction::NacosInstanceWrite(write)) => {
                    self.write_nacos_instance(ctx, write);
                }
                Some(NacosConsoleAction::Refresh) => {
                    // F5：立即刷新 Nacos 服务状态；随后安排一帧接收插件回传的卡片。
                    self.quickjs.poll_now(preview::NACOS_PLUGIN_ID);
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                }
                Some(NacosConsoleAction::TogglePin(service)) => {
                    self.toggle_nacos_pin(&service);
                }
                Some(NacosConsoleAction::OpenSettings) => {
                    // 跳转到设置窗口的「插件 → Nacos 监控」配置（展开 + 滚动定位）。
                    self.handle_preview_action(
                        ctx,
                        PreviewAction::OpenSettings(crate::ui::preview::SettingsTarget {
                            page: SettingsPage::Plugins,
                            plugin: Some(preview::NACOS_PLUGIN_ID.to_owned()),
                        }),
                    );
                }
                Some(NacosConsoleAction::Close) => self.nacos_console.close(ctx),
                None => {}
            }
        }
        // Jenkins 控制台弹窗：快捷触发/中止构建，网页控制台交给系统浏览器。
        if self.jenkins_console.is_open() {
            let jenkins_quick = self.jenkins_quick_config();
            let inflight = self
                .jenkins_inflight
                .keys()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>();
            match self.jenkins_console.show(
                ctx,
                &inflight,
                jenkins_quick.allow_trigger,
                &jenkins_quick.backend,
                &jenkins_quick.frontend,
            ) {
                Some(JenkinsConsoleAction::OpenUrl(url)) => {
                    if let Err(error) = crate::platform::win::win_util::open_url(&url) {
                        warn!(%url, %error, "打开 Jenkins 网页控制台失败");
                    }
                }
                Some(JenkinsConsoleAction::Refresh) => {
                    // 立即刷新 Jenkins 构建明细；随后安排一帧接收插件回传的卡片。
                    self.quickjs.poll_now(preview::JENKINS_PLUGIN_ID);
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                }
                Some(JenkinsConsoleAction::Trigger(quick)) => {
                    self.trigger_jenkins_build(ctx, &quick);
                }
                Some(JenkinsConsoleAction::Stop(quick)) => {
                    self.stop_jenkins_build(ctx, &quick);
                }
                Some(JenkinsConsoleAction::OpenSettings) => {
                    // 跳转到设置窗口的「插件 → Jenkins 监控」配置（展开 + 滚动定位）。
                    self.handle_preview_action(
                        ctx,
                        PreviewAction::OpenSettings(crate::ui::preview::SettingsTarget {
                            page: SettingsPage::Plugins,
                            plugin: Some(preview::JENKINS_PLUGIN_ID.to_owned()),
                        }),
                    );
                }
                Some(JenkinsConsoleAction::Close) => self.jenkins_console.close(ctx),
                None => {}
            }
            self.pump_jenkins_fast_poll(ctx);
        }
        // 性能控制台弹窗：订阅实时样本，开关随设置即时生效，关闭即退订。
        if self.performance_console.is_open() {
            let performance = self.store.settings().performance.clone();
            match self.performance_console.show(
                ctx,
                performance.process_ranking,
                performance.temperature_monitoring,
            ) {
                Some(PerformanceConsoleAction::OpenSettings) => {
                    self.handle_preview_action(
                        ctx,
                        PreviewAction::OpenSettings(crate::ui::preview::SettingsTarget {
                            page: SettingsPage::Performance,
                            plugin: None,
                        }),
                    );
                }
                Some(PerformanceConsoleAction::Close) => self.performance_console.close(ctx),
                None => {}
            }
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
            // 减少动效：爆发降级为单条紧急气泡，历史与声音仍按（升级后的）紧急级别执行。
            // 与策略引擎的爆发判定保持一致：可丢弃 / immediate / 仅系统通道不参与爆发。
            let would_burst = !notification.droppable
                && !notification.immediate
                && notification.channel != ChannelPreference::System
                && self.bubbles.filter_wants_burst(&notification);
            let notification = downgrade_burst_for_reduced_motion(
                notification,
                self.bubbles.reduced_motion(),
                would_burst,
            );
            let source = notification.source.clone();
            let title = notification.title.clone();
            let outcome = self
                .policy
                .submit(notification.clone(), now, &mut self.bubbles);
            debug!(target: "notify", %source, %title, ?outcome, "通知策略处理完成");
            if source == KEYHINT_SOURCE {
                info!(target: "keyhint", ?outcome, "按键提示策略结果");
            }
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
        let bubble_update = self.bubbles.update(ctx);
        // 气泡窗口创建失败时按 plan.md §2.3 回退系统通知；失败也写历史。
        for notification in bubble_update.fallbacks {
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
        // 回传的回调动作：更新来源走重启安装，待办来源按去重键关联执行。
        for event in bubble_update.actions {
            debug!(
                source = %event.notification.source,
                kind = event.notification.reminder_key(),
                dedup_key = %event.notification.resolved_dedup_key(),
                action = %event.action.label,
                "收到气泡动作回调"
            );
            // 1. 「重启软件」直接启动更新助手，随后由应用退出流程接管。
            if event.notification.source == UPDATE_SOURCE
                && event.action.kind == ActionKind::RestartApp
            {
                info!("气泡请求重启安装更新");
                self.restart_and_install(ctx);
                continue;
            }
            // Jenkins 在途超时提醒的主动作：打开应用内控制台，便于刷新查看最新构建。
            if event.notification.source == preview::JENKINS_PLUGIN_ID
                && event.action.kind == ActionKind::OpenJenkinsConsole
            {
                info!("气泡请求打开 Jenkins 控制台");
                self.open_jenkins_console(ctx, self.jenkins_console_link());
                continue;
            }
            if apply_todo_action(
                &mut self.todos,
                &event.notification,
                &event.action,
                now_unix,
            ) {
                self.publish_todos_pending();
            }
        }

        let mut action = None;
        // 隐藏态窗口 inner size 为 0，渲染设置页会让 egui 反复 sizing pass 并产生
        // 零延迟重绘，导致后台事件循环满载；内容不可见，跳过不影响任何状态推进。
        if self.window_visible {
            // 唤出首帧淡入：约 150ms 内 opacity 0→1（减少动效 120ms、无位移）。
            let settings_intro = self
                .settings_intro_started
                .map(|started| {
                    crate::ui::motion::intro_at(
                        started,
                        std::time::Instant::now(),
                        crate::ui::motion::SETTINGS_INTRO_SECONDS,
                        crate::ui::motion::reduced(ctx),
                        0.0,
                    )
                })
                .unwrap_or(crate::ui::motion::IntroVisual {
                    opacity: 1.0,
                    offset_y: 0.0,
                    active: false,
                });
            if settings_intro.active {
                ctx.request_repaint();
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    ui.set_opacity(settings_intro.opacity);
                    let mut view = settings::SettingsView {
                        page: self.settings_page,
                        settings: self.store.settings(),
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
                            probe: settings::PluginProbeView {
                                running: self.plugin_probe.running.as_deref(),
                                results: Some(&self.plugin_probe.results),
                            },
                        },
                        marketplace: settings::MarketplaceView {
                            listings: &self.marketplace_listings,
                            auto_update: self.store.settings().marketplace.auto_update,
                            busy: self.marketplace_busy,
                            error: self.marketplace_error.as_ref(),
                            pending: self.marketplace_pending.as_ref(),
                            confirm_uninstall: self.marketplace_confirm_uninstall.as_deref(),
                            filter: self.marketplace_filter,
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
        }
        // 定位滚动只在跳转后的首次绘制生效，之后允许用户自由滚动。
        self.settings_focus_scroll = false;
        if let Some(action) = action {
            self.handle_action(ctx, action);
        }

        // 隐藏窗口收不到 WM_PAINT，`request_repaint_after` 无法驱动帧循环；且它会把
        // eframe 的重绘时间表清空，控制流停在 Poll 忙等。隐藏态由心跳 nudge 兜底，
        // 可见态保留低频唤醒，保证锁屏/全屏检测、暂停到期与计划时段边界及时生效。
        if self.window_visible {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    use crate::core::history::Delivery;
    use crate::core::notify::policy::BubbleHost;
    use crate::core::notify::Severity;
    use crate::core::plugins::card::CardBuild;
    use crate::core::sources::status_card::{InstanceCard, ServiceCard, StatusCard, StatusTone};
    use crate::test_support::TempDir;

    fn nacos_card(instance_online: bool) -> StatusCard {
        StatusCard {
            id: preview::NACOS_PLUGIN_ID.to_owned(),
            title: "Nacos".to_owned(),
            items: Vec::new(),
            tone: StatusTone::Neutral,
            category: None,
            services: vec![ServiceCard {
                name: "svc-a".to_owned(),
                port: "8080".to_owned(),
                online: usize::from(instance_online),
                total: 1,
                instances: vec![InstanceCard {
                    name: "10.0.0.1:8080".to_owned(),
                    online: instance_online,
                    healthy: instance_online,
                    weight: "1".to_owned(),
                    cluster: "ShenZhen".to_owned(),
                    last_online: String::new(),
                }],
            }],
            builds: Vec::new(),
            link: None,
            refreshed_at_unix: None,
        }
    }

    fn pending_write(enable: bool) -> NacosPendingWrite {
        NacosPendingWrite {
            service: "svc-a".to_owned(),
            endpoint: "10.0.0.1:8080".to_owned(),
            enable,
            deadline: Instant::now() + Duration::from_secs(30),
        }
    }

    #[test]
    fn pending_write_corrects_stale_card_back_to_target() {
        // 写前卡片（在线）在写操作后到达：应被纠正为下线目标。
        let card = nacos_card(true);
        match reconcile_pending_nacos_card(&card, &pending_write(false)) {
            PendingReconcile::Corrected(corrected) => {
                let instance = &corrected.services[0].instances[0];
                assert!(!instance.online);
                assert!(!instance.healthy);
                assert_eq!(corrected.services[0].online, 0);
            }
            other => panic!("应纠正旧状态，得到 {other:?}"),
        }
    }

    #[test]
    fn pending_write_confirms_when_server_matches() {
        let card = nacos_card(false);
        assert!(matches!(
            reconcile_pending_nacos_card(&card, &pending_write(false)),
            PendingReconcile::Confirmed
        ));
    }

    #[test]
    fn pending_write_keeps_waiting_when_instance_missing() {
        let mut card = nacos_card(true);
        card.services.clear();
        assert!(matches!(
            reconcile_pending_nacos_card(&card, &pending_write(false)),
            PendingReconcile::NotFound
        ));
    }

    fn write_category_package(root: &std::path::Path, id: &str, category: &str) {
        let dir = root.join(id);
        std::fs::create_dir_all(&dir).expect("创建包目录");
        let manifest = format!(
            r#"{{"id":"{id}","kind":"declarative","apiVersion":1,"name":"{id}",
                "category":"{category}","interval":60,
                "permissions":{{"http":{{"hosts":["api.example.com"]}}}},"pipeline":{{"steps":[]}}}}"#
        );
        std::fs::write(dir.join("manifest.json"), manifest).expect("写入 manifest");
    }

    #[test]
    fn converge_weather_plugins_keeps_preferred_and_preserves_other_categories() {
        let dir = TempDir::new("converge-weather");
        let store = PluginStore::new(dir.path().join("plugins"));
        for (id, category) in [
            ("official.weather-open-meteo", "weather"),
            ("official.weather-qweather", "weather"),
            ("ai.deepseek-balance", "ai-balance"),
        ] {
            write_category_package(dir.path(), id, category);
            store.install_from_dir(&dir.path().join(id)).expect("安装");
        }

        let disabled = converge_weather_plugins(&store);
        assert_eq!(disabled, vec!["official.weather-qweather".to_owned()]);

        let registry = store.load_registry().expect("注册表");
        let enabled = |id: &str| {
            registry
                .plugins
                .iter()
                .find(|plugin| plugin.id == id)
                .map(|plugin| plugin.enabled)
        };
        assert_eq!(
            enabled("official.weather-open-meteo"),
            Some(true),
            "保留默认数据源"
        );
        assert_eq!(enabled("official.weather-qweather"), Some(false));
        assert_eq!(enabled("ai.deepseek-balance"), Some(true), "非天气不受影响");
    }

    /// 内存版气泡宿主，容量可调，用于验证「策略 → 历史」写入路径。
    struct StubBubbles {
        capacity: usize,
        visible: Vec<Notification>,
        burst_enabled: bool,
        burst_kinds: std::collections::BTreeSet<String>,
        bursts: Vec<Notification>,
        muted_kinds: std::collections::BTreeSet<String>,
    }

    impl StubBubbles {
        fn new(capacity: usize) -> Self {
            Self {
                capacity,
                visible: Vec::new(),
                burst_enabled: false,
                burst_kinds: std::collections::BTreeSet::new(),
                bursts: Vec::new(),
                muted_kinds: std::collections::BTreeSet::new(),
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

        fn wants_burst(&self, notification: &Notification) -> bool {
            self.burst_enabled && self.burst_kinds.contains(notification.reminder_key())
        }

        fn is_muted(&self, notification: &Notification) -> bool {
            self.muted_kinds.contains(notification.reminder_key())
        }

        fn burst(&mut self, notification: Notification) {
            self.bursts.push(notification);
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
        assert_eq!(outcome, Outcome::Shown, "移除冷却后重复触发应再次上屏");
        record_outcome(&mut history, &first, &outcome, 104);

        let key_hint = Notification::reminder("按键提示", "正文")
            .with_source("key-hint")
            .with_droppable(true);
        record_delivered(&mut history, &[key_hint], 105);
        assert_eq!(history.len(), 3, "droppable 通知不入历史");

        let entries = history.filtered(None);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].title, "CPU 过高");
        assert_eq!(entries[0].delivery, Delivery::Bubble);
        assert_eq!(entries[0].timestamp, 104);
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
            Outcome::MutedReminder,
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
    fn reduced_motion_downgrades_burst_to_single_urgent_bubble_for_history_and_sound() {
        use crate::core::history;

        let test = burst_test_notification();
        assert_eq!(test.severity, Severity::Reminder);

        // 完整动效：保持原级别与爆发标记。
        let full = downgrade_burst_for_reduced_motion(test.clone(), false, true);
        assert_eq!(full.severity, Severity::Reminder);
        assert_eq!(
            sound_severity_for_outcome(&full, &Outcome::Shown),
            Some(Severity::Reminder),
            "完整动效鬼畜测试按原级别发声"
        );

        // 减少动效：升级为紧急级、清除爆发标记；历史与声音均按紧急级执行。
        let downgraded = downgrade_burst_for_reduced_motion(test, true, true);
        assert_eq!(downgraded.severity, Severity::Urgent, "降级为紧急气泡");
        assert!(!downgraded.burst, "不再走爆发路径");
        assert_eq!(
            sound_severity_for_outcome(&downgraded, &Outcome::Shown),
            Some(Severity::Urgent),
            "减少动效下声音按紧急级别执行"
        );
        let entries = history::entries_for_outcome(&Outcome::Shown, &downgraded, 42);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].severity, Severity::Urgent, "历史按紧急级别记录");
        assert_eq!(
            entries[0].title,
            t("settings.experimental.burst_test_title")
        );

        // 未命中爆发的普通通知与减少动效无关。
        let ordinary = Notification::reminder("普通", "正文");
        let unchanged = downgrade_burst_for_reduced_motion(ordinary, true, false);
        assert_eq!(unchanged.severity, Severity::Reminder);
        assert!(!unchanged.burst);
    }

    #[test]
    fn update_events_produce_urgent_notifications_keyed_per_version() {
        use crate::core::updater::UpdateEvent;

        let ready = update_notification(&UpdateEvent::Ready {
            version: "1.0.1".to_owned(),
            notes: String::new(),
            staged_exe: PathBuf::from(r"D:\staging\BubbleTool-1.0.1.exe"),
        })
        .expect("就绪事件应产生提示");
        assert_eq!(ready.severity, Severity::Urgent, "更新提醒必须常驻");
        assert_eq!(ready.source, UPDATE_SOURCE);
        assert_eq!(ready.resolved_dedup_key(), "app-update.ready.1.0.1");
        assert_eq!(ready.reminder_key(), "app-update");
        assert!(ready.body.contains("1.0.1"));
        // 就绪气泡带「重启软件」主动作，点击直接触发重启安装。
        assert_eq!(ready.actions.len(), 1);
        assert_eq!(ready.actions[0].kind, ActionKind::RestartApp);
        assert_eq!(ready.actions[0].label, t("update.notify.action.restart"));
        assert!(ready.primary_action().is_some(), "主动作即整卡点击行为");

        let available = update_notification(&UpdateEvent::Available {
            version: "2.0.0".to_owned(),
            notes: String::new(),
        })
        .expect("可下载事件应产生提示");
        assert_eq!(available.severity, Severity::Urgent);
        assert_eq!(available.resolved_dedup_key(), "app-update.available.2.0.0");
        assert!(available.actions.is_empty(), "可下载气泡不提供动作");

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
            state: None,
        };
        let notification = keyhint_notification(&hint);
        assert_eq!(notification.severity, Severity::Reminder);
        assert_eq!(notification.source, KEYHINT_SOURCE);
        assert_eq!(notification.body, "", "按键提示只有标题");
        assert!(notification.droppable, "队列满时优先丢弃");
        assert_eq!(notification.resolved_dedup_key(), "keyhint:copy");
        assert_eq!(notification.reminder_key(), "keyhint.copy");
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
    fn key_hint_tints_the_state_word_with_the_unified_tone() {
        use crate::core::config::KeyHintSettings;
        use crate::core::keyhint::{KeyEvent, KeyHintMachine};
        use crate::core::notify::{TitleTint, Tone};

        let mut machine = KeyHintMachine::new(KeyHintSettings {
            enabled: true,
            ..KeyHintSettings::default()
        });
        // Caps Lock 关闭 → 状态词「开」用失败色（红）。
        let hint = machine
            .handle_event(
                KeyEvent {
                    vk: 0x14,
                    down: true,
                    injected: false,
                    toggle_on: Some(true),
                },
                std::time::Instant::now(),
            )
            .expect("应命中");
        let notification = keyhint_notification(&hint);
        let tint = notification.title_tint.expect("切换类提示应有着色");
        assert_eq!(&notification.title[tint.start..tint.end], "开");
        assert_eq!(
            tint,
            TitleTint {
                start: 15,
                end: 18,
                tone: Tone::Failure
            }
        );
        // 非切换类提示不着色。
        let plain = Hint {
            rule_id: "copy".to_owned(),
            text: "复制成功".to_owned(),
            state: None,
        };
        assert!(keyhint_notification(&plain).title_tint.is_none());

        let custom = Hint {
            rule_id: "custom:ctrl+alt+p".to_owned(),
            text: "命令面板".to_owned(),
            state: None,
        };
        assert_eq!(
            keyhint_notification(&custom).reminder_key(),
            "keyhint.custom",
            "自定义规则统一归到 keyhint.custom，避免规则增删导致 id 漂移"
        );
    }

    #[test]
    fn todo_reminders_map_alert_to_severity_and_burst() {
        let first = Todo {
            id: 3,
            title: "交房租".to_owned(),
            due: 1_767_000_000,
            done: false,
            reminded: false,
            alert: TodoAlert::Reminder,
        };
        let notification = todo_reminder_notification(&first);
        assert_eq!(notification.reminder_key(), "todo");
        assert_eq!(notification.severity, Severity::Reminder);
        assert!(!notification.burst);
        assert_eq!(notification.source, "todo");
        assert_eq!(notification.resolved_dedup_key(), "todo.remind.3");
        assert_eq!(notification.title, "交房租");
        assert!(
            notification.body.starts_with(t("bubble.todo.body")),
            "正文应说明待办到期：{}",
            notification.body
        );

        let intense = Todo {
            id: 4,
            alert: TodoAlert::Intense,
            ..first.clone()
        };
        let intense_notification = todo_reminder_notification(&intense);
        assert_eq!(intense_notification.severity, Severity::Urgent);
        assert!(intense_notification.burst, "强烈应强制爆发");

        assert_ne!(
            todo_reminder_notification(&Todo { id: 5, ..first }).resolved_dedup_key(),
            intense_notification.resolved_dedup_key(),
            "不同待办必须使用不同的冷却去重键"
        );
    }

    #[test]
    fn todo_reminder_notification_offers_later_5_later_30_and_done() {
        let todo = Todo {
            id: 3,
            title: "交房租".to_owned(),
            due: 1_767_000_000,
            done: false,
            reminded: false,
            alert: TodoAlert::Reminder,
        };
        let notification = todo_reminder_notification(&todo);
        let labels: Vec<&str> = notification
            .actions
            .iter()
            .map(|action| action.label.as_str())
            .collect();
        assert_eq!(labels, ["稍后 5 分钟", "稍后 30 分钟", "已完成"]);
        assert_eq!(notification.actions[0].kind, ActionKind::Later);
        assert_eq!(notification.actions[0].delay_minutes, 5);
        assert_eq!(notification.actions[1].kind, ActionKind::Later);
        assert_eq!(notification.actions[1].delay_minutes, 30);
        assert_eq!(notification.actions[2].kind, ActionKind::Done);
    }

    #[test]
    fn bubble_later_and_done_actions_apply_to_the_linked_todo() {
        let dir = TempDir::new("app-todo-action");
        let path = dir.path().join("todos.json");
        let (mut todos, _) = TodoStore::load(&path);
        todos
            .add("写周报", 1_000, TodoAlert::Reminder)
            .expect("添加待办");
        let notification = todo_reminder_notification(&todos.todos()[0]);

        assert!(apply_todo_action(
            &mut todos,
            &notification,
            &notification.actions[0].clone(),
            2_000
        ));
        assert_eq!(todos.todos()[0].due, 2_000 + 5 * 60);
        assert!(!todos.todos()[0].done);
        assert!(!todos.todos()[0].reminded);

        assert!(apply_todo_action(
            &mut todos,
            &notification,
            &notification.actions[2].clone(),
            2_000
        ));
        assert!(todos.todos()[0].done, "已完成应标记完成");
    }

    #[test]
    fn bubble_later_restores_an_auto_completed_todo() {
        let dir = TempDir::new("app-todo-action-reopen");
        let path = dir.path().join("todos.json");
        let (mut todos, _) = TodoStore::load(&path);
        let id = todos
            .add("写周报", 1_000, TodoAlert::Reminder)
            .expect("添加待办");
        todos.set_done(id, true).expect("自动完成");
        let notification = todo_reminder_notification(&todos.todos()[0]);

        assert!(apply_todo_action(
            &mut todos,
            &notification,
            &notification.actions[1].clone(),
            2_000
        ));
        let todo = &todos.todos()[0];
        assert!(!todo.done, "已自动完成的待办点稍后应恢复未完成");
        assert_eq!(todo.due, 2_000 + 30 * 60);
        assert!(!todo.reminded);
    }

    #[test]
    fn bubble_actions_ignore_foreign_sources_broken_keys_and_urls() {
        let dir = TempDir::new("app-todo-action-ignore");
        let path = dir.path().join("todos.json");
        let (mut todos, _) = TodoStore::load(&path);
        todos
            .add("写周报", 1_000, TodoAlert::Reminder)
            .expect("添加待办");
        let notification = todo_reminder_notification(&todos.todos()[0]);

        let foreign = Notification::reminder("性能", "正文").with_source("performance");
        assert!(!apply_todo_action(
            &mut todos,
            &foreign,
            &notification.actions[2].clone(),
            2_000
        ));

        let broken = Notification::reminder("待办", "正文")
            .with_source(todos::TODO_SOURCE)
            .with_dedup_key("todo.remind.not-a-number");
        assert!(!apply_todo_action(
            &mut todos,
            &broken,
            &notification.actions[2].clone(),
            2_000
        ));

        assert!(!apply_todo_action(
            &mut todos,
            &notification,
            &Action::new("打开", "https://example.com"),
            2_000
        ));
        assert!(!apply_todo_action(
            &mut todos,
            &notification,
            &Action::restart_app("重启软件"),
            2_000
        ));
        assert!(!todos.todos()[0].done, "无关动作不应改变待办");
    }

    #[test]
    fn due_todos_are_claimed_once_and_enqueued_as_reminders() {
        let dir = TempDir::new("app-todo-reminder");
        let (mut todos, _) = TodoStore::load(&dir.path().join("todos.json"));
        todos
            .add("停机期间到期", 1_000, TodoAlert::Reminder)
            .expect("添加待办");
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
        assert_eq!(drained[0].severity, Severity::Reminder);
        assert!(todos.todos()[0].done, "认领后应自动标记完成");
        assert_eq!(todos.pending_count(), 0, "未完成数随之归零");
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

    fn quick_build(name: &str, project: &str, branch: &str, number: u32) -> CardBuild {
        CardBuild {
            job: format!("job/{name}"),
            name: name.to_owned(),
            folder: String::new(),
            number,
            building: false,
            result: "SUCCESS".to_owned(),
            branch: branch.to_owned(),
            project: project.to_owned(),
            timestamp: number as i64,
            duration: 0,
            url: String::new(),
        }
    }

    #[test]
    fn jenkins_build_kind_key_and_parse() {
        assert_eq!(JenkinsBuildKind::Backend.as_str(), "backend");
        assert_eq!(JenkinsBuildKind::Frontend.as_str(), "frontend");
        assert_eq!(
            JenkinsBuildKind::parse("frontend"),
            JenkinsBuildKind::Frontend
        );
        assert_eq!(
            JenkinsBuildKind::parse("backend"),
            JenkinsBuildKind::Backend
        );
        assert_eq!(JenkinsBuildKind::parse(""), JenkinsBuildKind::Backend);
        let action = JenkinsQuickAction {
            kind: JenkinsBuildKind::Frontend,
            project: "om-web".to_owned(),
            branch: "test".to_owned(),
        };
        assert_eq!(action.key(), "frontend:om-web:test");
    }

    #[test]
    fn split_quick_key_reads_kind_and_legacy_format() {
        assert_eq!(
            split_quick_key("frontend:om-web:main"),
            (
                JenkinsBuildKind::Frontend,
                "om-web".to_owned(),
                "main".to_owned()
            )
        );
        assert_eq!(
            split_quick_key("backend:om:test"),
            (
                JenkinsBuildKind::Backend,
                "om".to_owned(),
                "test".to_owned()
            )
        );
        // 旧格式 project:branch 统一按后端解析，保证升级后旧在途记录仍可用。
        assert_eq!(
            split_quick_key("om:test"),
            (
                JenkinsBuildKind::Backend,
                "om".to_owned(),
                "test".to_owned()
            )
        );
    }

    #[test]
    fn version_at_least_compares_semver_prefix() {
        assert!(version_at_least("1.3.0", 1, 3, 0));
        assert!(version_at_least("1.3.1", 1, 3, 0));
        assert!(version_at_least("1.10.0", 1, 3, 0));
        assert!(version_at_least("2.0.0", 1, 3, 0));
        assert!(version_at_least("1.3", 1, 3, 0), "缺失段按 0");
        assert!(!version_at_least("1.2.2", 1, 3, 0));
        assert!(!version_at_least("1.2.9", 1, 3, 0));
        assert!(!version_at_least("0.9.9", 1, 3, 0));
    }

    #[test]
    fn build_matches_quick_selects_field_by_kind() {
        let backend = quick_build("server-builder-image", "om", "test", 41);
        let frontend_test = quick_build("om-web", "", "test", 5);
        let frontend_main = quick_build("client-prod", "om-web", "main", 9);

        assert!(build_matches_quick(
            &backend,
            JenkinsBuildKind::Backend,
            "om",
            "test"
        ));
        assert!(!build_matches_quick(
            &backend,
            JenkinsBuildKind::Backend,
            "wm",
            "test"
        ));
        // 前端测试 Job 无项目名参数，只能按 Job 短名匹配。
        assert!(build_matches_quick(
            &frontend_test,
            JenkinsBuildKind::Frontend,
            "om-web",
            "test"
        ));
        assert!(!build_matches_quick(
            &frontend_test,
            JenkinsBuildKind::Frontend,
            "wm-web",
            "test"
        ));
        // 前端生产参数 PROJECT_NAME 已进入 project 字段，可精确匹配。
        assert!(build_matches_quick(
            &frontend_main,
            JenkinsBuildKind::Frontend,
            "om-web",
            "main"
        ));
        assert!(!build_matches_quick(
            &frontend_main,
            JenkinsBuildKind::Frontend,
            "om-web",
            "test"
        ));
    }

    #[test]
    fn latest_quick_build_picks_newest_match() {
        let older = quick_build("client-prod", "om-web", "main", 8);
        let newer = quick_build("client-prod", "om-web", "main", 9);
        let other = quick_build("client-prod", "wm-web", "main", 10);
        let builds = vec![older, newer.clone(), other];
        let latest = latest_quick_build(&builds, JenkinsBuildKind::Frontend, "om-web", "main")
            .expect("应匹配到构建");
        assert_eq!(latest.number(), newer.number());
    }

    #[test]
    fn quick_target_job_name_maps_kind_to_shared_or_named_job() {
        assert_eq!(
            quick_target_job_name(JenkinsBuildKind::Backend, "wm", "test"),
            "server-builder-image"
        );
        assert_eq!(
            quick_target_job_name(JenkinsBuildKind::Frontend, "wm-web", "test"),
            "wm-web"
        );
        assert_eq!(
            quick_target_job_name(JenkinsBuildKind::Frontend, "wm-web", "main"),
            "client-prod"
        );
    }

    #[test]
    fn latest_job_build_picks_newest_by_short_name() {
        let older = quick_build("server-builder-image", "om", "test", 50);
        let newer = quick_build("server-builder-image", "wm", "test", 52);
        let other = quick_build("client-prod", "wm-web", "main", 99);
        let builds = vec![older, newer.clone(), other];
        let latest = latest_job_build(&builds, "server-builder-image").expect("应匹配到 Job");
        assert_eq!(latest.number(), newer.number());
        assert!(latest_job_build(&builds, "missing-job").is_none());
    }

    #[test]
    fn jenkins_inflight_finished_falls_back_to_shared_builder_job() {
        // 共享 builder Job 的 lastBuild 已被 om 的新构建顶掉，wm 的精确匹配为空。
        let builds = vec![quick_build("server-builder-image", "om", "test", 52)];
        // 号数单调：该 Job 已有 52 的已完成构建，说明 51 的 wm 构建必已结束。
        assert!(jenkins_inflight_finished(&builds, "backend:wm:test", 50));
        assert!(
            !jenkins_inflight_finished(&builds, "backend:wm:test", 52),
            "号数未超过基线不能判定完成"
        );
    }

    #[test]
    fn jenkins_inflight_finished_requires_completed_build() {
        let building = CardBuild {
            building: true,
            ..quick_build("server-builder-image", "om", "test", 52)
        };
        assert!(!jenkins_inflight_finished(
            &[building],
            "backend:wm:test",
            50
        ));
    }

    #[test]
    fn jenkins_inflight_timed_out_uses_elapsed_wall_time() {
        let started = Instant::now();
        assert!(!jenkins_inflight_timed_out(
            started,
            Duration::from_secs(60),
            started
        ));
        assert!(jenkins_inflight_timed_out(
            started,
            Duration::from_secs(60),
            started + Duration::from_secs(60)
        ));
    }
}
