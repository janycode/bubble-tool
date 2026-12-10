//! QuickJS 插件管理器：把原型运行时正式并入插件体系（M3-01）。
//!
//! 每个启用插件独占一条线程与一个 QuickJS 运行时；管理器按 manifest interval
//! 调度 `onPoll`，失败指数退避（上限 10 分钟、成功后重置），配置保存/启停通过
//! [`QuickJsRuntime::reload`] 重建实例。宿主能力与声明式插件共用同一套 HTTP
//! 代理（白名单、动态主机、方法、超时与逐跳重定向复核），KV 落 `state.json`，
//! 通知进入现有通知总线，卡片写入共享状态卡片，`openUrl` 交给系统浏览器。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Receiver, Sender};
use serde_json::Value;
use tracing::{debug, info, warn};

use super::{
    PluginError, PluginErrorKind, PluginEvent, PluginSpec, QuickJsPlugin, StorageBackend,
    DEFAULT_MEMORY_LIMIT_BYTES, DEFAULT_POLL_TIMEOUT, DEFAULT_STORAGE_LIMIT_BYTES,
};
use crate::core::notify::{Action, Notification as HostNotification, Severity};
use crate::core::plugins::card::{CardItem, StatusCard, Tone};
use crate::core::plugins::config::{config_strings, ConfigRepository};
use crate::core::plugins::engine::{PluginEngine, PluginState, MAX_BACKOFF_SECS};
use crate::core::plugins::http::{
    HttpFetcher, HttpPolicy, HttpRequest as HostHttpRequest, HttpResponse as HostHttpResponse,
    HttpTransport, UreqTransport,
};
use crate::core::plugins::install::{plugin_id_of, PluginStore};
use crate::core::plugins::manifest::{
    PluginKind, DEFAULT_REQUEST_TIMEOUT_SECS, MAX_REQUEST_TIMEOUT_SECS,
};
use crate::core::plugins::runtime::{load_state, save_state, RuntimeEvent};
use crate::core::sources::status_card::{self};

/// 管理器调度周期：决定轮询/事件处理的响应粒度。
const TICK: Duration = Duration::from_millis(100);
/// 失败退避上限（协议：10 分钟）。
pub const MAX_BACKOFF: Duration = Duration::from_secs(MAX_BACKOFF_SECS);

/// 打开外链的宿主实现；测试注入记录器，避免真的唤起浏览器。
pub trait UrlOpener: Send + Sync {
    fn open(&self, url: &str) -> Result<(), String>;
}

/// 生产实现：系统默认浏览器（仅 http/https）。
pub struct SystemUrlOpener;

impl UrlOpener for SystemUrlOpener {
    fn open(&self, url: &str) -> Result<(), String> {
        crate::platform::win::win_util::open_url(url)
    }
}

/// 管理器可注入项：生产默认 ureq + 系统浏览器；测试注入假传输/短间隔。
pub struct QuickJsRuntimeOptions {
    pub transport: Arc<dyn HttpTransport>,
    pub opener: Arc<dyn UrlOpener>,
    /// 测试用统一间隔；`None` 时按 manifest interval（≥5 秒）。
    pub interval_override: Option<Duration>,
    pub poll_timeout: Duration,
    pub memory_limit_bytes: usize,
    pub storage_limit_bytes: usize,
    pub backoff_cap: Duration,
}

impl Default for QuickJsRuntimeOptions {
    fn default() -> Self {
        Self {
            transport: Arc::new(UreqTransport::new()),
            opener: Arc::new(SystemUrlOpener),
            interval_override: None,
            poll_timeout: DEFAULT_POLL_TIMEOUT,
            memory_limit_bytes: DEFAULT_MEMORY_LIMIT_BYTES,
            storage_limit_bytes: DEFAULT_STORAGE_LIMIT_BYTES,
            backoff_cap: MAX_BACKOFF,
        }
    }
}

enum Command {
    Reload,
    Action {
        plugin_id: String,
        action_id: String,
    },
    /// 立即轮询指定插件一次（Nacos 控制台 F5 刷新）。
    PollNow {
        plugin_id: String,
    },
    Stop,
}

/// QuickJS 插件运行时句柄；Drop 时停止管理器并 join 所有插件线程。
pub struct QuickJsRuntime {
    commands: Sender<Command>,
    events: Receiver<RuntimeEvent>,
    join: Option<JoinHandle<()>>,
}

impl QuickJsRuntime {
    /// 生产入口：ureq 传输层 + 系统浏览器。
    pub fn spawn(store: PluginStore, secrets_path: PathBuf) -> Self {
        Self::spawn_with(store, secrets_path, QuickJsRuntimeOptions::default())
    }

    /// 测试入口：注入假 HTTP、外链记录器与短间隔。
    pub fn spawn_with(
        store: PluginStore,
        secrets_path: PathBuf,
        options: QuickJsRuntimeOptions,
    ) -> Self {
        let (commands, command_rx) = crossbeam_channel::unbounded();
        let (event_tx, events) = crossbeam_channel::unbounded();
        let join = thread::Builder::new()
            .name("quickjs-plugins".to_owned())
            .spawn(move || run(store, secrets_path, options, command_rx, event_tx))
            .map_err(|error| {
                tracing::error!(%error, "QuickJS 插件管理器线程启动失败");
                error
            })
            .ok();
        Self {
            commands,
            events,
            join,
        }
    }

    /// 重新读取 installed.json / 配置并重建全部 QuickJS 实例。
    pub fn reload(&self) {
        let _ = self.commands.send(Command::Reload);
    }

    /// 向指定插件投递 `onAction(actionId)` 回调；结果经事件通道回传。
    pub fn invoke_action(&self, plugin_id: impl Into<String>, action_id: impl Into<String>) {
        let _ = self.commands.send(Command::Action {
            plugin_id: plugin_id.into(),
            action_id: action_id.into(),
        });
    }

    /// 请求立即轮询指定插件一次；管理器下一 tick 生效。
    pub fn poll_now(&self, plugin_id: impl Into<String>) {
        let _ = self.commands.send(Command::PollNow {
            plugin_id: plugin_id.into(),
        });
    }

    pub fn poll_events(&self) -> Vec<RuntimeEvent> {
        self.events.try_iter().collect()
    }

    /// 等待一个事件；仅测试与工具使用。
    #[cfg(test)]
    pub fn recv_event_timeout(&self, timeout: Duration) -> Option<RuntimeEvent> {
        self.events.recv_timeout(timeout).ok()
    }

    /// 停止管理器并 join 所有插件线程；可重复调用。
    pub fn shutdown(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for QuickJsRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// 调度阶段：模块加载 → onStart → 空闲 → 轮询中。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Loading,
    Starting,
    Idle,
    Polling,
}

struct PluginSlot {
    id: String,
    category: crate::core::plugins::manifest::PluginCategory,
    config: Value,
    main_js: String,
    interval: Duration,
    policy: HttpPolicy,
    state: Arc<StateStore>,
    instance: Option<QuickJsPlugin>,
    phase: Phase,
    failures: u32,
    next_at: Instant,
    errored_since_spawn: bool,
}

impl PluginSlot {
    /// 创建并启动一个运行时实例；启动失败转成退避错误，槽位保留待重试。
    fn spawn_instance(&mut self, options: &QuickJsRuntimeOptions, events: &Sender<RuntimeEvent>) {
        let spec = PluginSpec::new(self.id.clone(), self.main_js.clone())
            .with_config(self.config.clone())
            .with_poll_timeout(options.poll_timeout)
            .with_memory_limit(options.memory_limit_bytes)
            .with_storage_limit(options.storage_limit_bytes)
            .with_http(Arc::new(HostHttp::new(
                options.transport.clone(),
                self.policy.clone(),
            )))
            .with_storage(self.state.clone());
        match QuickJsPlugin::spawn(spec) {
            Ok(plugin) => {
                self.instance = Some(plugin);
                self.phase = Phase::Loading;
                self.errored_since_spawn = false;
            }
            Err(error) => {
                let message = format!("启动 QuickJS 运行时线程失败：{error}");
                self.failures = self.failures.saturating_add(1);
                let delay = backoff_delay(self.interval, self.failures, options.backoff_cap);
                self.next_at = Instant::now() + delay;
                self.state
                    .record_failure(&message, unix_now(), self.failures);
                self.send_status(events, delay, Some(message));
            }
        }
    }

    fn handle_event(
        &mut self,
        event: PluginEvent,
        options: &QuickJsRuntimeOptions,
        events: &Sender<RuntimeEvent>,
    ) {
        match event {
            PluginEvent::Ready {
                has_on_start,
                has_on_poll,
                has_on_action,
            } => {
                debug!(
                    plugin = %self.id,
                    has_on_start,
                    has_on_poll,
                    has_on_action,
                    "QuickJS 插件模块已加载"
                );
                if self.phase == Phase::Loading {
                    if let Some(instance) = &self.instance {
                        instance.start();
                        self.phase = Phase::Starting;
                    }
                }
            }
            PluginEvent::Started => {
                if self.phase == Phase::Starting {
                    self.phase = Phase::Idle;
                    // 下一 tick 立即轮询（与声明式插件一致：启动后先采一轮）。
                    self.next_at = Instant::now();
                }
            }
            PluginEvent::ActionFinished { action_id } => {
                debug!(plugin = %self.id, %action_id, "QuickJS 动作回调完成");
            }
            PluginEvent::ActionResult { ok, message } => {
                let _ = events.send(RuntimeEvent::ActionResult {
                    plugin_id: self.id.clone(),
                    ok,
                    message,
                });
            }
            PluginEvent::PollFinished { duration } => {
                if self.phase != Phase::Polling {
                    debug!(
                        plugin = %self.id,
                        ?duration,
                        "忽略非轮询阶段的 PollFinished"
                    );
                    return;
                }
                let recovered = self.failures > 0;
                self.phase = Phase::Idle;
                self.failures = 0;
                self.errored_since_spawn = false;
                let now = unix_now();
                self.state.record_success(now);
                // 刚从前面的失败恢复时立即补拉一次，缩短网络恢复空窗。
                let delay = if recovered {
                    Duration::ZERO
                } else {
                    self.interval
                };
                self.next_at = Instant::now() + delay;
                self.send_status(events, delay, None);
                debug!(target: "quickjs", plugin = %self.id, ?duration, recovered, "QuickJS 插件轮询完成");
            }
            PluginEvent::Notification(notification) => {
                let notification = map_notification(&self.id, notification);
                let _ = events.send(RuntimeEvent::Notification(notification));
            }
            PluginEvent::Card(card) => {
                publish_card(&self.id, self.category, card, events);
            }
            PluginEvent::OpenUrl(url) => {
                if let Err(error) = options.opener.open(&url) {
                    warn!(plugin = %self.id, %url, %error, "打开插件外链失败");
                }
            }
            PluginEvent::Log { .. } => {
                // HostBridge 已按 level 写入 tracing；这里不重复落日志。
            }
            PluginEvent::Error(error) => {
                self.record_error(error, options, events);
            }
            PluginEvent::Stopped => {
                if let Some(instance) = self.instance.take() {
                    instance.shutdown();
                }
                self.phase = Phase::Loading;
                if !self.errored_since_spawn {
                    let message = "QuickJS 运行时线程意外退出".to_owned();
                    self.failures = self.failures.saturating_add(1);
                    let delay = backoff_delay(self.interval, self.failures, options.backoff_cap);
                    self.next_at = Instant::now() + delay;
                    self.state
                        .record_failure(&message, unix_now(), self.failures);
                    self.send_status(events, delay, Some(message));
                }
                debug!(plugin = %self.id, "QuickJS 插件线程已退出，等待退避后重建");
            }
        }
    }

    fn record_error(
        &mut self,
        error: PluginError,
        options: &QuickJsRuntimeOptions,
        events: &Sender<RuntimeEvent>,
    ) {
        self.errored_since_spawn = true;
        if matches!(self.phase, Phase::Polling | Phase::Starting) {
            self.phase = Phase::Idle;
        }
        self.failures = self.failures.saturating_add(1);
        let delay = backoff_delay(self.interval, self.failures, options.backoff_cap);
        self.next_at = Instant::now() + delay;
        let message = PluginEngine::redact_error(&display_error(&error));
        self.state
            .record_failure(&message, unix_now(), self.failures);
        self.send_status(events, delay, Some(message.clone()));
        warn!(
            target: "quickjs",
            plugin = %self.id,
            kind = ?error.kind,
            message = %message,
            "QuickJS 插件调用失败"
        );
        // 内存超限后运行时可能不一致；panic 线程已不可用。统一销毁，退避后重建。
        if matches!(
            error.kind,
            PluginErrorKind::MemoryLimit | PluginErrorKind::Panic
        ) {
            if let Some(instance) = self.instance.take() {
                instance.shutdown();
            }
            self.phase = Phase::Loading;
        }
    }

    fn send_status(
        &self,
        events: &Sender<RuntimeEvent>,
        delay: Duration,
        last_error: Option<String>,
    ) {
        let _ = events.send(RuntimeEvent::Status {
            plugin_id: self.id.clone(),
            last_poll_unix: self.state.last_poll_unix(),
            last_error,
            next_delay_secs: delay.as_secs(),
            baseline: false,
        });
    }
}

/// 一次调度：重建缺失实例、在 interval 到期时投递 onPoll。
fn dispatch(
    slots: &mut [PluginSlot],
    options: &QuickJsRuntimeOptions,
    events: &Sender<RuntimeEvent>,
) {
    let now = Instant::now();
    for slot in slots.iter_mut() {
        if slot.instance.is_none() && now >= slot.next_at {
            slot.spawn_instance(options, events);
        }
        if slot.phase == Phase::Idle && now >= slot.next_at {
            if let Some(instance) = &slot.instance {
                instance.poll();
                slot.phase = Phase::Polling;
                // 先按正常间隔占位；失败事件会把它改写成退避时长。
                slot.next_at = now + slot.interval;
            }
        }
    }
}

fn process_events(
    slots: &mut [PluginSlot],
    options: &QuickJsRuntimeOptions,
    events: &Sender<RuntimeEvent>,
) {
    for slot in slots.iter_mut() {
        let batch: Vec<PluginEvent> = match &slot.instance {
            Some(instance) => instance.events().try_iter().collect(),
            None => continue,
        };
        for event in batch {
            slot.handle_event(event, options, events);
        }
    }
}

/// 把动作投递给对应插件；运行时未就绪时直接回传失败结果，避免 UI 一直等待。
fn dispatch_action(
    slots: &mut [PluginSlot],
    plugin_id: &str,
    action_id: &str,
    events: &Sender<RuntimeEvent>,
) {
    if let Some(instance) = slots
        .iter()
        .find(|slot| slot.id == plugin_id)
        .and_then(|slot| slot.instance.as_ref())
    {
        instance.action(action_id.to_owned());
        return;
    }
    let _ = events.send(RuntimeEvent::ActionResult {
        plugin_id: plugin_id.to_owned(),
        ok: false,
        message: "插件运行时尚未就绪，请稍后重试".to_owned(),
    });
}

/// 让指定插件的下一个 tick 立即到期，从而马上轮询一次（F5 刷新）。
fn wake_slot(slots: &mut [PluginSlot], plugin_id: &str) {
    if let Some(slot) = slots.iter_mut().find(|slot| slot.id == plugin_id) {
        slot.next_at = Instant::now();
    }
}

fn stop_slots(slots: &mut [PluginSlot]) {
    for slot in slots.iter_mut() {
        if let Some(instance) = slot.instance.take() {
            instance.shutdown();
        }
        slot.phase = Phase::Loading;
    }
}

fn run(
    store: PluginStore,
    secrets_path: PathBuf,
    options: QuickJsRuntimeOptions,
    commands: Receiver<Command>,
    events: Sender<RuntimeEvent>,
) {
    let mut slots = load_slots(&store, &secrets_path, &options, &events);
    let mut active_ids = slot_ids(&slots);
    info!(count = slots.len(), "QuickJS 插件运行时已启动");
    let mut reload = false;
    loop {
        loop {
            match commands.try_recv() {
                Ok(Command::Reload) => reload = true,
                Ok(Command::Action {
                    plugin_id,
                    action_id,
                }) => dispatch_action(&mut slots, &plugin_id, &action_id, &events),
                Ok(Command::PollNow { plugin_id }) => wake_slot(&mut slots, &plugin_id),
                Ok(Command::Stop) | Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    stop_slots(&mut slots);
                    info!("QuickJS 插件运行时停止");
                    return;
                }
                Err(crossbeam_channel::TryRecvError::Empty) => break,
            }
        }
        if reload {
            reload = false;
            stop_slots(&mut slots);
            slots = load_slots(&store, &secrets_path, &options, &events);
            let new_ids = slot_ids(&slots);
            let removed: Vec<String> = active_ids.difference(&new_ids).cloned().collect();
            if !removed.is_empty() {
                status_card::shared_store().remove_ids(&removed);
            }
            active_ids = new_ids;
            info!(count = slots.len(), "QuickJS 插件运行时已重建");
        }

        dispatch(&mut slots, &options, &events);
        process_events(&mut slots, &options, &events);

        match commands.recv_timeout(TICK) {
            Ok(Command::Reload) => reload = true,
            Ok(Command::Action {
                plugin_id,
                action_id,
            }) => dispatch_action(&mut slots, &plugin_id, &action_id, &events),
            Ok(Command::PollNow { plugin_id }) => wake_slot(&mut slots, &plugin_id),
            Ok(Command::Stop) | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                stop_slots(&mut slots);
                info!("QuickJS 插件运行时停止");
                return;
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
        }
    }
}

fn load_slots(
    store: &PluginStore,
    secrets_path: &std::path::Path,
    options: &QuickJsRuntimeOptions,
    events: &Sender<RuntimeEvent>,
) -> Vec<PluginSlot> {
    let registry = match store.load_registry() {
        Ok(registry) => registry,
        Err(error) => {
            warn!(%error, "读取 installed.json 失败，QuickJS 插件不启动");
            let _ = events.send(RuntimeEvent::LoadError {
                plugin_id: "*".to_owned(),
                message: format!("读取 installed.json 失败：{error}"),
            });
            return Vec::new();
        }
    };
    let repo = ConfigRepository::new(secrets_path);
    let mut slots = Vec::new();
    for installed in registry.plugins.iter().filter(|plugin| plugin.enabled) {
        let manifest = match store.load_manifest(&installed.id) {
            Ok(manifest) => manifest,
            Err(error) => {
                let _ = events.send(RuntimeEvent::LoadError {
                    plugin_id: installed.id.clone(),
                    message: format!("插件包加载失败：{error}"),
                });
                continue;
            }
        };
        if manifest.kind != PluginKind::Quickjs {
            continue;
        }
        // 首实例首次加载时迁移旧版配置布局；附加实例保持隔离，不继承旧数据。
        if installed.id == plugin_id_of(&installed.id) {
            if let Err(error) = repo.migrate_legacy(store, &manifest, &installed.id) {
                warn!(plugin = %installed.id, %error, "旧版插件配置迁移失败");
            }
        }
        let loaded = repo.load_for(store, &manifest, &installed.id);
        if let Some(warning) = &loaded.warning {
            warn!(plugin = %installed.id, %warning, "QuickJS 插件配置加载有问题，使用可用值");
        }
        let config_strings_map = config_strings(&manifest.config, &loaded.resolved);
        let policy =
            match HttpPolicy::from_permissions(&manifest.permissions.http, &config_strings_map) {
                Ok(policy) => policy,
                Err(error) => {
                    let _ = events.send(RuntimeEvent::LoadError {
                        plugin_id: installed.id.clone(),
                        message: format!("HTTP 权限解析失败：{error}"),
                    });
                    continue;
                }
            };
        let entry_path = store.package_dir(&installed.id).join(&manifest.entry);
        let main_js = match fs::read_to_string(&entry_path) {
            Ok(source) => source,
            Err(error) => {
                let _ = events.send(RuntimeEvent::LoadError {
                    plugin_id: installed.id.clone(),
                    message: format!("读取入口 {} 失败：{error}", manifest.entry),
                });
                continue;
            }
        };
        let config = match serde_json::to_value(&loaded.resolved) {
            Ok(config) => config,
            Err(error) => {
                let _ = events.send(RuntimeEvent::LoadError {
                    plugin_id: installed.id.clone(),
                    message: format!("插件配置序列化失败：{error}"),
                });
                continue;
            }
        };
        let interval = options
            .interval_override
            .or_else(|| config_interval(&config))
            .unwrap_or_else(|| Duration::from_secs(manifest.effective_interval()));
        let state = StateStore::load(store.state_file(&installed.id));
        let mut slot = PluginSlot {
            id: installed.id.clone(),
            category: manifest.category,
            config,
            main_js,
            interval,
            policy,
            state,
            instance: None,
            phase: Phase::Loading,
            failures: 0,
            next_at: Instant::now(),
            errored_since_spawn: false,
        };
        slot.spawn_instance(options, events);
        slots.push(slot);
    }
    slots
}

fn slot_ids(slots: &[PluginSlot]) -> BTreeSet<String> {
    slots.iter().map(|slot| slot.id.clone()).collect()
}

fn backoff_delay(interval: Duration, failures: u32, cap: Duration) -> Duration {
    if failures == 0 {
        return interval.min(cap);
    }
    let exponent = failures.min(16);
    interval.saturating_mul(1u32 << exponent).min(cap)
}

/// 插件配置中的 `interval`（秒，5–3600）作为运行时间隔，覆盖 manifest。
fn config_interval(config: &serde_json::Value) -> Option<Duration> {
    let seconds = config.get("interval")?.as_u64()?;
    (5..=3600)
        .contains(&seconds)
        .then(|| Duration::from_secs(seconds))
}

fn display_error(error: &PluginError) -> String {
    let detail = error.message.trim();
    match error.kind {
        PluginErrorKind::Startup if detail.is_empty() => "QuickJS 运行时启动失败".to_owned(),
        PluginErrorKind::Script if detail.is_empty() => "脚本执行失败".to_owned(),
        PluginErrorKind::Timeout if detail.is_empty() => "生命周期调用超时".to_owned(),
        PluginErrorKind::MemoryLimit if detail.is_empty() => "运行时内存超出限额".to_owned(),
        PluginErrorKind::MemoryLimit => format!("运行时内存超出限额：{detail}"),
        PluginErrorKind::Panic if detail.is_empty() => "运行时线程 panic".to_owned(),
        _ => detail.to_owned(),
    }
}

/// QuickJS 通知 → 宿主通知模型（source = 插件 id）。
fn map_notification(plugin_id: &str, notification: super::Notification) -> HostNotification {
    let severity = match notification.severity.as_str() {
        "warn" => Severity::Warning,
        "critical" => Severity::Urgent,
        _ => Severity::Reminder,
    };
    let mut mapped = HostNotification::new(severity, notification.title, notification.body)
        .with_source(plugin_id);
    if let Some(dedup_key) = notification.dedup_key {
        mapped = mapped.with_dedup_key(dedup_key);
    }
    if notification.immediate {
        mapped = mapped.with_immediate(true);
    }
    let mut actions = Vec::new();
    for action in notification.actions {
        if let Some(url) = action.open_url {
            actions.push(Action::new(action.label, url));
        } else if action.action_id.is_some() {
            // #22 只接入通知送达；onAction 按钮回调待后续工单接线。
            debug!(
                plugin = plugin_id,
                "QuickJS actionId 动作暂未接入通知按钮，已忽略"
            );
        }
    }
    mapped.actions = actions;
    mapped
}

/// QuickJS 卡片 → 插件卡片模型，并写入共享状态卡片（预览面板读取）。
fn publish_card(
    plugin_id: &str,
    category: crate::core::plugins::manifest::PluginCategory,
    card: super::CardUpdate,
    events: &Sender<RuntimeEvent>,
) {
    let card = StatusCard {
        title: card.title,
        status: tone_of(&card.status),
        items: card
            .items
            .into_iter()
            .map(|item| CardItem {
                label: item.label,
                value: item.value,
                tone: tone_of(&item.tone),
            })
            .collect(),
        services: card.services,
        builds: card.builds,
        link: card.link,
    };
    let mut shared = crate::core::plugins::runtime::to_shared_card(plugin_id, category, &card);
    shared.refreshed_at_unix = Some(crate::core::history::now_unix_seconds());
    status_card::shared_store().upsert(vec![shared], Instant::now());
    let _ = events.send(RuntimeEvent::Card {
        plugin_id: plugin_id.to_owned(),
        card,
    });
}

fn tone_of(value: &str) -> Tone {
    match value {
        "ok" => Tone::Ok,
        "warn" => Tone::Warn,
        "critical" => Tone::Critical,
        _ => Tone::Neutral,
    }
}

/// 复用声明式 HTTP 代理的 QuickJS 适配器：白名单/动态主机/方法/超时/重定向复核。
struct HostHttp {
    fetcher: HttpFetcher,
}

impl HostHttp {
    fn new(transport: Arc<dyn HttpTransport>, policy: HttpPolicy) -> Self {
        Self {
            fetcher: HttpFetcher::new(transport, policy),
        }
    }
}

impl super::HttpStub for HostHttp {
    fn request(&self, request: super::HttpRequest) -> super::HttpResponse {
        self.try_request(request)
            .unwrap_or_else(super::HttpResponse::failed)
    }

    fn try_request(&self, request: super::HttpRequest) -> Result<super::HttpResponse, String> {
        let host_request = to_host_request(request)?;
        let response = self
            .fetcher
            .execute(host_request)
            .map_err(|error| error.to_string())?;
        Ok(from_host_response(response))
    }
}

fn to_host_request(request: super::HttpRequest) -> Result<HostHttpRequest, String> {
    let headers = string_map(&request.headers, "headers")?;
    let form = match request.form {
        Some(form) => Some(string_map(&form, "form")?),
        None => None,
    };
    let timeout = Duration::from_secs(
        request
            .timeout
            .unwrap_or(DEFAULT_REQUEST_TIMEOUT_SECS)
            .clamp(1, MAX_REQUEST_TIMEOUT_SECS),
    );
    Ok(HostHttpRequest {
        method: request.method,
        url: request.url,
        headers,
        form,
        json: request.json,
        timeout,
    })
}

fn string_map(value: &Value, field: &str) -> Result<BTreeMap<String, String>, String> {
    if value.is_null() {
        return Ok(BTreeMap::new());
    }
    let object = value
        .as_object()
        .ok_or_else(|| format!("ctx.http 的 {field} 必须是字符串对象"))?;
    let mut map = BTreeMap::new();
    for (key, value) in object {
        let Some(text) = value.as_str() else {
            return Err(format!("ctx.http 的 {field}.{key} 必须是字符串"));
        };
        map.insert(key.clone(), text.to_owned());
    }
    Ok(map)
}

fn from_host_response(response: HostHttpResponse) -> super::HttpResponse {
    let ok = response.is_success();
    let json = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    let headers = serde_json::to_value(&response.headers)
        .unwrap_or_else(|_| Value::Object(serde_json::Map::new()));
    super::HttpResponse {
        ok,
        status: response.status,
        headers,
        json,
        text: response.body,
    }
}

/// `state.json` 的共享句柄：管理器写运行状态，HostBridge 写 KV，互不覆盖。
struct StateStore {
    path: PathBuf,
    state: Mutex<PluginState>,
}

impl StateStore {
    fn load(path: PathBuf) -> Arc<Self> {
        let state = load_state(&path);
        Arc::new(Self {
            path,
            state: Mutex::new(state),
        })
    }

    fn update(&self, update: impl FnOnce(&mut PluginState)) {
        let snapshot = {
            let mut state = self.state.lock().expect("QuickJS 插件状态锁");
            update(&mut state);
            state.clone()
        };
        if let Err(error) = save_state(&self.path, &snapshot) {
            warn!(path = %self.path.display(), %error, "QuickJS 插件状态保存失败");
        }
    }

    fn record_success(&self, now_unix: i64) {
        self.update(|state| {
            state.failing = false;
            state.consecutive_failures = 0;
            state.last_error = None;
            state.last_poll_unix = Some(now_unix);
            state.last_success_unix = Some(now_unix);
        });
    }

    fn record_failure(&self, message: &str, now_unix: i64, failures: u32) {
        self.update(|state| {
            state.failing = true;
            state.consecutive_failures = failures;
            state.last_error = Some(message.to_owned());
            state.last_poll_unix = Some(now_unix);
        });
    }

    fn last_poll_unix(&self) -> Option<i64> {
        self.state
            .lock()
            .ok()
            .and_then(|state| state.last_poll_unix)
    }
}

impl StorageBackend for StateStore {
    fn load(&self) -> BTreeMap<String, String> {
        self.state
            .lock()
            .map(|state| state.storage.clone())
            .unwrap_or_default()
    }

    fn save(&self, storage: &BTreeMap<String, String>) -> Result<(), String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "QuickJS 插件状态锁不可用".to_owned())?;
        state.storage = storage.clone();
        let snapshot = state.clone();
        drop(state);
        save_state(&self.path, &snapshot).map_err(|error| error.to_string())
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plugins::http::tests::{response, FakeTransport};
    use crate::core::sources::status_card::StatusTone;
    use crate::test_support::TempDir;
    use serde_json::json;

    struct RecordingOpener {
        urls: Mutex<Vec<String>>,
    }

    impl RecordingOpener {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                urls: Mutex::new(Vec::new()),
            })
        }

        fn urls(&self) -> Vec<String> {
            self.urls.lock().expect("外链记录锁").clone()
        }
    }

    impl UrlOpener for RecordingOpener {
        fn open(&self, url: &str) -> Result<(), String> {
            self.urls.lock().expect("外链记录锁").push(url.to_owned());
            Ok(())
        }
    }

    /// 按 URL 末段回显 index 的假传输，便于校验 batch 顺序。
    #[derive(Default)]
    struct EchoIndexTransport {
        requests: Mutex<Vec<HostHttpRequest>>,
    }

    impl EchoIndexTransport {
        fn requests(&self) -> Vec<HostHttpRequest> {
            self.requests.lock().expect("请求记录锁").clone()
        }
    }

    impl HttpTransport for EchoIndexTransport {
        fn send(
            &self,
            request: &HostHttpRequest,
        ) -> Result<HostHttpResponse, crate::core::plugins::http::HttpError> {
            self.requests
                .lock()
                .expect("请求记录锁")
                .push(request.clone());
            let index = request
                .url
                .rsplit('/')
                .next()
                .and_then(|text| text.parse::<u32>().ok())
                .unwrap_or(999);
            Ok(HostHttpResponse {
                status: 200,
                headers: BTreeMap::new(),
                body: json!({ "index": index }).to_string(),
            })
        }
    }

    fn install_package(
        dir: &TempDir,
        id: &str,
        main_js: &str,
        extra_manifest: &str,
    ) -> PluginStore {
        let source = dir.path().join(format!("source-{id}"));
        std::fs::create_dir_all(&source).expect("创建包目录");
        let manifest = format!(
            r#"{{"id":"{id}","kind":"quickjs","apiVersion":1,"name":"{id}","version":"1.0.0","interval":5{extra_manifest}}}"#
        );
        std::fs::write(source.join("manifest.json"), manifest).expect("写 manifest");
        std::fs::write(source.join("main.js"), main_js).expect("写入口");
        let store = PluginStore::new(dir.path().join("plugins"));
        store.install_from_dir(&source).expect("安装 QuickJS 包");
        store
    }

    fn wait_for(
        runtime: &QuickJsRuntime,
        timeout: Duration,
        mut predicate: impl FnMut(&RuntimeEvent) -> bool,
    ) -> Vec<RuntimeEvent> {
        let started = Instant::now();
        let mut collected = Vec::new();
        loop {
            let remaining = timeout
                .checked_sub(started.elapsed())
                .unwrap_or_else(|| panic!("等待事件超时，已收到：{collected:?}"));
            match runtime.recv_event_timeout(remaining) {
                Some(event) => {
                    let done = predicate(&event);
                    collected.push(event);
                    if done {
                        return collected;
                    }
                }
                None => panic!("等待事件超时，已收到：{collected:?}"),
            }
        }
    }

    fn notification_body(events: &[RuntimeEvent], source: &str) -> Option<String> {
        events.iter().find_map(|event| match event {
            RuntimeEvent::Notification(notification) if notification.source == source => {
                Some(notification.body.clone())
            }
            _ => None,
        })
    }

    fn status_error(events: &[RuntimeEvent], plugin_id: &str) -> Option<(Option<String>, u64)> {
        events.iter().rev().find_map(|event| match event {
            RuntimeEvent::Status {
                plugin_id: id,
                last_error,
                next_delay_secs,
                ..
            } if id == plugin_id => Some((last_error.clone(), *next_delay_secs)),
            _ => None,
        })
    }

    #[test]
    fn backoff_delay_grows_exponentially_up_to_ten_minutes() {
        let base = Duration::from_secs(5);
        assert_eq!(backoff_delay(base, 0, MAX_BACKOFF), base);
        assert_eq!(backoff_delay(base, 1, MAX_BACKOFF), Duration::from_secs(10));
        assert_eq!(backoff_delay(base, 2, MAX_BACKOFF), Duration::from_secs(20));
        assert_eq!(
            backoff_delay(base, 7, MAX_BACKOFF),
            Duration::from_secs(600)
        );
        assert_eq!(backoff_delay(base, 100, MAX_BACKOFF), MAX_BACKOFF);
    }

    #[test]
    fn config_interval_overrides_manifest_within_bounds() {
        assert_eq!(
            config_interval(&serde_json::json!({"interval": 120})),
            Some(Duration::from_secs(120))
        );
        assert_eq!(config_interval(&serde_json::json!({"interval": 3})), None);
        assert_eq!(
            config_interval(&serde_json::json!({"interval": 4000})),
            None
        );
        assert_eq!(config_interval(&serde_json::json!({})), None);
    }

    #[test]
    fn notifications_map_severity_dedup_and_open_url_actions() {
        let mapped = map_notification(
            "demo.notify",
            super::super::Notification {
                severity: "critical".to_owned(),
                title: "标题".to_owned(),
                body: "正文".to_owned(),
                dedup_key: Some("dedup".to_owned()),
                immediate: true,
                actions: vec![
                    super::super::NotificationAction {
                        label: "打开".to_owned(),
                        open_url: Some("https://example.test".to_owned()),
                        action_id: None,
                    },
                    super::super::NotificationAction {
                        label: "回调".to_owned(),
                        open_url: None,
                        action_id: Some("refresh".to_owned()),
                    },
                ],
            },
        );
        assert_eq!(mapped.source, "demo.notify");
        assert_eq!(mapped.severity, Severity::Urgent);
        assert_eq!(mapped.dedup_key.as_deref(), Some("dedup"));
        assert!(mapped.immediate, "immediate 应映射到宿主通知");
        assert_eq!(
            mapped.actions,
            vec![Action::new("打开", "https://example.test")],
            "actionId 动作暂不进入通知按钮"
        );

        let warn = map_notification(
            "demo.notify",
            super::super::Notification {
                severity: "warn".to_owned(),
                title: "t".to_owned(),
                body: "b".to_owned(),
                dedup_key: None,
                immediate: false,
                actions: Vec::new(),
            },
        );
        assert_eq!(warn.severity, Severity::Warning);
    }

    #[test]
    fn host_request_conversion_clamps_timeout_and_rejects_non_string_headers() {
        let converted = to_host_request(super::super::HttpRequest {
            method: "get".to_owned(),
            url: "https://api.example.com/x".to_owned(),
            headers: json!({ "X-Test": "1" }),
            form: None,
            json: Some(json!({ "a": 1 })),
            timeout: Some(90),
        })
        .expect("合法请求");
        assert_eq!(converted.timeout, Duration::from_secs(30));
        assert_eq!(converted.headers["X-Test"], "1");

        let bad = to_host_request(super::super::HttpRequest {
            method: "GET".to_owned(),
            url: "https://api.example.com/x".to_owned(),
            headers: json!({ "X-Test": 1 }),
            form: None,
            json: None,
            timeout: None,
        });
        assert!(bad.is_err(), "非字符串请求头应拒绝");
    }

    #[test]
    fn manager_polls_quickjs_and_publishes_notification_and_card() {
        let dir = TempDir::new("quickjs-manager-normal");
        let store = install_package(
            &dir,
            "demo.quickjs-normal",
            include_str!("fixtures/normal.js"),
            r#",
              "permissions":{"http":{"hosts":["api.example.com"],"methods":["GET"]}},
              "config":{"fields":[
                {"key":"name","type":"text","default":"测试源"},
                {"key":"greeting","type":"text","default":"hello"},
                {"key":"url","type":"text","format":"url","default":"https://api.example.com/balance"}
              ]}"#,
        );
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(response(200, r#"{"value":42}"#)),
            Ok(response(200, r#"{"value":42}"#)),
        ]));
        let opener = RecordingOpener::new();
        let runtime = QuickJsRuntime::spawn_with(
            store,
            dir.path().join("secrets.bin"),
            QuickJsRuntimeOptions {
                transport,
                opener: opener.clone(),
                interval_override: Some(Duration::from_millis(200)),
                ..Default::default()
            },
        );

        let events = wait_for(&runtime, Duration::from_secs(10), |event| {
            matches!(event, RuntimeEvent::Notification(_))
        });
        let notification = events
            .iter()
            .find_map(|event| match event {
                RuntimeEvent::Notification(notification) => Some(notification.clone()),
                _ => None,
            })
            .expect("应收到插件通知");
        assert_eq!(notification.source, "demo.quickjs-normal");
        assert_eq!(notification.severity, Severity::Reminder);
        assert!(
            notification.body.contains("value=42"),
            "{}",
            notification.body
        );
        assert_eq!(notification.dedup_key.as_deref(), Some("normal-poll"));
        assert!(
            notification.actions.is_empty(),
            "actionId 动作暂不进入通知按钮"
        );

        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(event, RuntimeEvent::Card { .. })
        });
        let card = events
            .iter()
            .find_map(|event| match event {
                RuntimeEvent::Card { card, .. } => Some(card.clone()),
                _ => None,
            })
            .expect("应收到卡片事件");
        assert_eq!(card.title, "测试源");
        assert_eq!(card.status, Tone::Ok);

        let snapshot = status_card::shared_store()
            .snapshot(Instant::now())
            .expect("共享卡片快照");
        let shared = snapshot
            .cards
            .iter()
            .find(|card| card.id == "demo.quickjs-normal")
            .expect("共享状态卡片应包含插件卡片");
        assert_eq!(shared.title, "测试源");
        assert_eq!(shared.items[0].value, "42");
        assert_eq!(shared.tone, StatusTone::Good);

        // openUrl 事件在通知之后入队，断言前稍等其被消费，避免竞态偶发为空。
        let deadline = Instant::now() + Duration::from_secs(2);
        while opener.urls().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            opener.urls(),
            vec!["https://example.test/details".to_owned()]
        );
    }

    #[test]
    fn manager_backs_off_on_failure_and_resets_after_success() {
        let dir = TempDir::new("quickjs-manager-backoff");
        let store = install_package(
            &dir,
            "demo.quickjs-boom",
            include_str!("fixtures/boom.js"),
            "",
        );
        let runtime = QuickJsRuntime::spawn_with(
            store,
            dir.path().join("secrets.bin"),
            QuickJsRuntimeOptions {
                transport: Arc::new(FakeTransport::new(vec![])),
                opener: RecordingOpener::new(),
                interval_override: Some(Duration::from_secs(1)),
                poll_timeout: Duration::from_secs(2),
                ..Default::default()
            },
        );

        let events = wait_for(&runtime, Duration::from_secs(10), |event| {
            matches!(
                event,
                RuntimeEvent::Status {
                    last_error: Some(_),
                    ..
                }
            )
        });
        let (error, delay) = status_error(&events, "demo.quickjs-boom").expect("失败状态");
        let error = error.expect("应带最近错误");
        assert!(error.contains("boom on first poll"), "{error}");
        assert_eq!(delay, 2, "首次失败退避应为 interval 的 2 倍");

        let events = wait_for(&runtime, Duration::from_secs(10), |event| {
            matches!(
                event,
                RuntimeEvent::Status {
                    last_error: None,
                    ..
                }
            )
        });
        let (error, delay) = status_error(&events, "demo.quickjs-boom").expect("成功状态");
        assert!(error.is_none());
        assert_eq!(delay, 0, "失败后首次成功应立即补拉（delay 为 0）");
    }

    #[test]
    fn manager_reports_startup_error_and_retries_with_backoff() {
        let dir = TempDir::new("quickjs-manager-startup");
        let store = install_package(
            &dir,
            "demo.quickjs-no-poll",
            include_str!("fixtures/no_poll.js"),
            "",
        );
        let runtime = QuickJsRuntime::spawn_with(
            store,
            dir.path().join("secrets.bin"),
            QuickJsRuntimeOptions {
                transport: Arc::new(FakeTransport::new(vec![])),
                opener: RecordingOpener::new(),
                interval_override: Some(Duration::from_millis(500)),
                poll_timeout: Duration::from_secs(2),
                ..Default::default()
            },
        );

        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(
                event,
                RuntimeEvent::Status {
                    last_error: Some(_),
                    ..
                }
            )
        });
        let (error, delay) = status_error(&events, "demo.quickjs-no-poll").expect("启动状态");
        let error = error.expect("应带最近错误");
        assert!(error.contains("onPoll"), "{error}");
        assert_eq!(delay, 1, "启动失败后按 interval 的 2 倍退避");

        // 线程已退出：管理器应在退避后重建实例并再次上报（而非静默停摆）。
        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(
                event,
                RuntimeEvent::Status {
                    last_error: Some(_),
                    ..
                }
            )
        });
        assert!(status_error(&events, "demo.quickjs-no-poll").is_some());
    }

    #[test]
    fn manager_reports_timeout_and_keeps_runtime_reusable() {
        let dir = TempDir::new("quickjs-manager-timeout");
        let store = install_package(
            &dir,
            "demo.quickjs-loop",
            include_str!("fixtures/loop.js"),
            "",
        );
        let runtime = QuickJsRuntime::spawn_with(
            store.clone(),
            dir.path().join("secrets.bin"),
            QuickJsRuntimeOptions {
                transport: Arc::new(FakeTransport::new(vec![])),
                opener: RecordingOpener::new(),
                interval_override: Some(Duration::from_millis(200)),
                poll_timeout: Duration::from_millis(100),
                ..Default::default()
            },
        );

        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(
                event,
                RuntimeEvent::Status {
                    last_error: Some(_),
                    ..
                }
            )
        });
        let (error, _) = status_error(&events, "demo.quickjs-loop").expect("超时状态");
        let error = error.expect("应带最近错误");
        assert!(error.contains("中断"), "{error}");

        // 超时后实例仍可复用：继续按退避再次轮询并再次超时。
        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(
                event,
                RuntimeEvent::Status {
                    last_error: Some(_),
                    ..
                }
            )
        });
        assert!(status_error(&events, "demo.quickjs-loop").is_some());

        // 最近错误写入 state.json，设置页重启后仍能展示。
        let state = load_state(&store.state_file("demo.quickjs-loop"));
        let last_error = state.last_error.clone().expect("最近错误应持久化");
        assert!(last_error.contains("中断"), "{last_error}");
        assert!(state.consecutive_failures >= 2, "{state:?}");
    }

    #[test]
    fn manager_restarts_runtime_after_memory_limit() {
        let dir = TempDir::new("quickjs-manager-memory");
        let store = install_package(
            &dir,
            "demo.quickjs-memory",
            include_str!("fixtures/memory.js"),
            "",
        );
        let runtime = QuickJsRuntime::spawn_with(
            store,
            dir.path().join("secrets.bin"),
            QuickJsRuntimeOptions {
                transport: Arc::new(FakeTransport::new(vec![])),
                opener: RecordingOpener::new(),
                interval_override: Some(Duration::from_millis(100)),
                poll_timeout: Duration::from_secs(10),
                ..Default::default()
            },
        );

        let events = wait_for(&runtime, Duration::from_secs(15), |event| {
            matches!(
                event,
                RuntimeEvent::Status {
                    last_error: Some(_),
                    ..
                }
            )
        });
        let (error, _) = status_error(&events, "demo.quickjs-memory").expect("内存状态");
        let error = error.expect("应带最近错误");
        assert!(error.contains("内存"), "{error}");

        // 内存超限后管理器销毁并重建运行时：退避后应再次收到错误状态。
        let events = wait_for(&runtime, Duration::from_secs(15), |event| {
            matches!(
                event,
                RuntimeEvent::Status {
                    last_error: Some(_),
                    ..
                }
            )
        });
        assert!(
            status_error(&events, "demo.quickjs-memory").is_some(),
            "重建后的实例应再次上报内存错误"
        );
    }

    #[test]
    fn manager_persists_kv_across_restart() {
        let dir = TempDir::new("quickjs-manager-kv");
        let store = install_package(
            &dir,
            "demo.quickjs-kv",
            include_str!("fixtures/storage.js"),
            "",
        );
        let secrets = dir.path().join("secrets.bin");
        let options = QuickJsRuntimeOptions {
            transport: Arc::new(FakeTransport::new(vec![])),
            opener: RecordingOpener::new(),
            interval_override: Some(Duration::from_secs(1)),
            ..Default::default()
        };
        let runtime = QuickJsRuntime::spawn_with(store.clone(), secrets.clone(), options);
        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(event, RuntimeEvent::Notification(_))
        });
        assert_eq!(
            notification_body(&events, "demo.quickjs-kv").as_deref(),
            Some("round=1")
        );
        drop(runtime);

        let state = load_state(&store.state_file("demo.quickjs-kv"));
        assert_eq!(
            state.storage.get("round").map(String::as_str),
            Some("1"),
            "KV 应写入 state.json"
        );

        let runtime = QuickJsRuntime::spawn_with(
            store,
            secrets,
            QuickJsRuntimeOptions {
                transport: Arc::new(FakeTransport::new(vec![])),
                opener: RecordingOpener::new(),
                interval_override: Some(Duration::from_secs(1)),
                ..Default::default()
            },
        );
        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(event, RuntimeEvent::Notification(_))
        });
        assert_eq!(
            notification_body(&events, "demo.quickjs-kv").as_deref(),
            Some("round=2"),
            "重启后应继续使用已持久化的 KV"
        );
    }

    #[test]
    fn manager_restarts_runtime_after_config_save() {
        let dir = TempDir::new("quickjs-manager-config");
        let store = install_package(
            &dir,
            "demo.quickjs-config",
            include_str!("fixtures/config_echo.js"),
            r#",
              "config":{"fields":[{"key":"greeting","type":"text","default":"hello"}]}"#,
        );
        let secrets = dir.path().join("secrets.bin");
        let runtime = QuickJsRuntime::spawn_with(
            store.clone(),
            secrets.clone(),
            QuickJsRuntimeOptions {
                transport: Arc::new(FakeTransport::new(vec![])),
                opener: RecordingOpener::new(),
                interval_override: Some(Duration::from_millis(500)),
                ..Default::default()
            },
        );
        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(event, RuntimeEvent::Notification(_))
        });
        assert_eq!(
            notification_body(&events, "demo.quickjs-config").as_deref(),
            Some("greeting=hello boots=1")
        );

        let manifest = store
            .load_manifest("demo.quickjs-config")
            .expect("manifest");
        let repo = ConfigRepository::new(&secrets);
        let mut values = BTreeMap::new();
        values.insert("greeting".to_owned(), json!("bye"));
        repo.save_for(&store, &manifest, "demo.quickjs-config", &values)
            .expect("保存配置");
        runtime.reload();

        let events = wait_for(&runtime, Duration::from_secs(10), |event| {
            matches!(
                event,
                RuntimeEvent::Notification(notification)
                    if notification.body.contains("greeting=bye")
            )
        });
        assert_eq!(
            notification_body(&events, "demo.quickjs-config").as_deref(),
            Some("greeting=bye boots=2"),
            "配置保存后应重建运行时并重新执行 onStart"
        );
        let state = load_state(&store.state_file("demo.quickjs-config"));
        assert_eq!(state.storage.get("boots").map(String::as_str), Some("2"));
    }

    #[test]
    fn manager_enforces_whitelist_and_batch_through_host_proxy() {
        let dir = TempDir::new("quickjs-manager-http");
        let store = install_package(
            &dir,
            "demo.quickjs-http",
            include_str!("fixtures/http_guard.js"),
            r#",
              "permissions":{"http":{"hosts":["api.example.com"],"methods":["GET"]}}"#,
        );
        let transport = Arc::new(EchoIndexTransport::default());
        let runtime = QuickJsRuntime::spawn_with(
            store,
            dir.path().join("secrets.bin"),
            QuickJsRuntimeOptions {
                transport: transport.clone(),
                opener: RecordingOpener::new(),
                interval_override: Some(Duration::from_millis(500)),
                ..Default::default()
            },
        );

        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(event, RuntimeEvent::Notification(_))
        });
        assert_eq!(
            notification_body(&events, "demo.quickjs-http").as_deref(),
            Some("blocked=false/0;batch=0,1")
        );
        let requests = transport.requests();
        assert!(requests.len() >= 2, "允许的批量请求应发出");
        assert!(requests
            .iter()
            .all(|request| request.url.starts_with("https://api.example.com/")));

        let _ = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(event, RuntimeEvent::Card { .. })
        });
        let snapshot = status_card::shared_store()
            .snapshot(Instant::now())
            .expect("共享卡片快照");
        assert!(snapshot
            .cards
            .iter()
            .any(|card| card.id == "demo.quickjs-http" && card.title == "Guard"));
    }

    #[test]
    fn manager_resolves_dynamic_host_and_method_permissions() {
        let dir = TempDir::new("quickjs-manager-dynamic");
        let store = install_package(
            &dir,
            "demo.quickjs-dynamic",
            include_str!("fixtures/dynamic_host.js"),
            r#",
              "permissions":{"http":{"hosts":["{{config.server}}"],"methods":["GET"]}},
              "config":{"fields":[
                {"key":"server","type":"text","format":"url",
                 "default":"https://api.example.com"}
              ]}"#,
        );
        let transport = Arc::new(FakeTransport::new(vec![Ok(response(
            200,
            r#"{"ok":true}"#,
        ))]));
        let runtime = QuickJsRuntime::spawn_with(
            store,
            dir.path().join("secrets.bin"),
            QuickJsRuntimeOptions {
                transport: transport.clone(),
                opener: RecordingOpener::new(),
                interval_override: Some(Duration::from_millis(500)),
                ..Default::default()
            },
        );

        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(event, RuntimeEvent::Notification(_))
        });
        assert_eq!(
            notification_body(&events, "demo.quickjs-dynamic").as_deref(),
            Some("get=true;post=false/0")
        );
        let requests = transport.requests();
        assert_eq!(requests.len(), 1, "POST 未在权限内，不应发出");
        assert_eq!(requests[0].method, "GET");
        assert_eq!(requests[0].url, "https://api.example.com/ping");
    }

    #[test]
    fn manager_skips_disabled_plugins_and_removes_cards_on_disable() {
        let dir = TempDir::new("quickjs-manager-toggle");
        let store = install_package(
            &dir,
            "demo.quickjs-toggle",
            include_str!("fixtures/config_echo.js"),
            r#",
              "config":{"fields":[{"key":"greeting","type":"text","default":"hi"}]}"#,
        );
        store
            .set_enabled("demo.quickjs-toggle", false)
            .expect("默认停用");
        let runtime = QuickJsRuntime::spawn_with(
            store.clone(),
            dir.path().join("secrets.bin"),
            QuickJsRuntimeOptions {
                transport: Arc::new(FakeTransport::new(vec![])),
                opener: RecordingOpener::new(),
                interval_override: Some(Duration::from_millis(100)),
                ..Default::default()
            },
        );
        assert!(
            runtime
                .recv_event_timeout(Duration::from_millis(400))
                .is_none(),
            "停用插件不应启动运行时"
        );

        store
            .set_enabled("demo.quickjs-toggle", true)
            .expect("启用");
        runtime.reload();
        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(event, RuntimeEvent::Card { .. })
        });
        assert!(events
            .iter()
            .any(|event| matches!(event, RuntimeEvent::Card { plugin_id, .. } if plugin_id == "demo.quickjs-toggle")));
        assert!(status_card::shared_store()
            .snapshot(Instant::now())
            .expect("共享卡片")
            .cards
            .iter()
            .any(|card| card.id == "demo.quickjs-toggle"));

        // 清空启用期间产生的事件，再停用并等待卡片移除。
        let _ = runtime.poll_events();
        store
            .set_enabled("demo.quickjs-toggle", false)
            .expect("停用");
        runtime.reload();
        let started = Instant::now();
        let removed = loop {
            let snapshot = status_card::shared_store().snapshot(Instant::now());
            let present = snapshot
                .map(|snapshot| {
                    snapshot
                        .cards
                        .iter()
                        .any(|card| card.id == "demo.quickjs-toggle")
                })
                .unwrap_or(false);
            if !present {
                break true;
            }
            if started.elapsed() > Duration::from_secs(3) {
                break false;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(removed, "停用后应移除共享卡片");
        let _ = runtime.poll_events();
        assert!(
            runtime
                .recv_event_timeout(Duration::from_millis(400))
                .is_none(),
            "停用后不应再产生轮询事件"
        );
    }

    #[test]
    fn manager_isolates_failing_plugin_from_healthy_one() {
        let dir = TempDir::new("quickjs-manager-isolation");
        let store = install_package(
            &dir,
            "demo.quickjs-good",
            include_str!("fixtures/storage.js"),
            "",
        );
        install_package(
            &dir,
            "demo.quickjs-loop",
            include_str!("fixtures/loop.js"),
            "",
        );
        let runtime = QuickJsRuntime::spawn_with(
            store,
            dir.path().join("secrets.bin"),
            QuickJsRuntimeOptions {
                transport: Arc::new(FakeTransport::new(vec![])),
                opener: RecordingOpener::new(),
                interval_override: Some(Duration::from_millis(100)),
                poll_timeout: Duration::from_millis(100),
                ..Default::default()
            },
        );

        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(
                event,
                RuntimeEvent::Notification(notification)
                    if notification.source == "demo.quickjs-good"
            )
        });
        assert_eq!(
            notification_body(&events, "demo.quickjs-good").as_deref(),
            Some("round=1")
        );
        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(
                event,
                RuntimeEvent::Status { plugin_id, last_error: Some(_), .. }
                    if plugin_id == "demo.quickjs-loop"
            )
        });
        assert!(status_error(&events, "demo.quickjs-loop").is_some());

        // 死循环插件超时后，健康插件继续轮询。
        let events = wait_for(&runtime, Duration::from_secs(5), |event| {
            matches!(
                event,
                RuntimeEvent::Notification(notification)
                    if notification.source == "demo.quickjs-good"
            )
        });
        let body = notification_body(&events, "demo.quickjs-good").expect("健康插件通知");
        let round = body
            .strip_prefix("round=")
            .and_then(|text| text.parse::<u32>().ok())
            .unwrap_or(0);
        assert!(round >= 2, "健康插件应继续轮询：{body}");
    }
}
