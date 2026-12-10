//! 声明式插件运行时：共享调度线程、状态持久化与卡片缓存。
//!
//! 线程只做调度与 IO，触发/模板逻辑都在 [`super::engine`]；UI 通过
//! [`PluginRuntime::poll_events`] 收取通知/卡片/状态事件，通过 [`CardCache`]
//! 读取最近卡片（#14 预览面板与 #20 卡片消费方共用）。

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Receiver, Sender};
use tracing::{debug, info, warn};

use super::card::StatusCard;
use super::config::ConfigRepository;
use super::engine::{PluginEngine, PluginState, PollStatus};
use super::http::{HttpTransport, UreqTransport};
use super::install::{plugin_id_of, PluginStore};
use super::manifest::{Manifest, PluginKind};
use crate::core::config::atomic_write;
use crate::core::notify::Notification;
use crate::core::sources::status_card::{
    self, StatusCard as SharedStatusCard, StatusItem, StatusTone,
};

/// 调度线程的检查周期。
const TICK: Duration = Duration::from_millis(200);

/// 一次运行事件，由 UI 线程消费。
#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeEvent {
    Notification(Notification),
    Card {
        plugin_id: String,
        card: StatusCard,
    },
    Status {
        plugin_id: String,
        last_poll_unix: Option<i64>,
        last_error: Option<String>,
        next_delay_secs: u64,
        baseline: bool,
    },
    /// 插件包/manifest/配置加载失败（启用状态下）。
    LoadError {
        plugin_id: String,
        message: String,
    },
    /// QuickJS `onAction` 上报的写操作结果；用于预览卡片内联展示。
    ActionResult {
        plugin_id: String,
        ok: bool,
        message: String,
    },
}

/// 各插件最近一次成功采集的卡片缓存。
#[derive(Debug, Clone, Default)]
pub struct CardCache {
    inner: Arc<Mutex<BTreeMap<String, StatusCard>>>,
}

impl CardCache {
    pub fn insert(&self, plugin_id: impl Into<String>, card: StatusCard) {
        if let Ok(mut cards) = self.inner.lock() {
            cards.insert(plugin_id.into(), card);
        }
    }

    #[allow(dead_code)] // 预览面板（#14）按插件读取卡片
    pub fn get(&self, plugin_id: &str) -> Option<StatusCard> {
        self.inner
            .lock()
            .ok()
            .and_then(|cards| cards.get(plugin_id).cloned())
    }

    /// 当前所有卡片快照（按插件 id 排序），供 #14 预览面板与 #20 卡片消费方使用。
    #[allow(dead_code)]
    pub fn snapshot(&self) -> BTreeMap<String, StatusCard> {
        self.inner
            .lock()
            .map(|cards| cards.clone())
            .unwrap_or_default()
    }

    fn retain(&self, ids: &std::collections::BTreeSet<String>) {
        if let Ok(mut cards) = self.inner.lock() {
            let removed: Vec<String> = cards
                .keys()
                .filter(|id| !ids.contains(*id))
                .cloned()
                .collect();
            cards.retain(|id, _| ids.contains(id));
            drop(cards);
            if !removed.is_empty() {
                status_card::shared_store().remove_ids(&removed);
            }
        }
    }
}

enum Command {
    Reload,
    Stop,
}

struct ActivePlugin {
    id: String,
    category: crate::core::plugins::manifest::PluginCategory,
    engine: PluginEngine,
    state_file: PathBuf,
    next_at: Instant,
}

/// 运行时句柄；Drop 时停止并回收线程。
pub struct PluginRuntime {
    commands: Sender<Command>,
    events: Receiver<RuntimeEvent>,
    #[allow(dead_code)]
    cards: CardCache,
    join: Option<JoinHandle<()>>,
}

impl PluginRuntime {
    /// 生产入口：ureq 传输层。
    pub fn spawn(store: PluginStore, secrets_path: PathBuf) -> Self {
        Self::spawn_with(store, secrets_path, Arc::new(UreqTransport::new()))
    }

    /// 测试入口：注入假 HTTP。
    pub fn spawn_with(
        store: PluginStore,
        secrets_path: PathBuf,
        transport: Arc<dyn HttpTransport>,
    ) -> Self {
        let (command_tx, command_rx) = crossbeam_channel::unbounded();
        let (event_tx, event_rx) = crossbeam_channel::unbounded();
        let cards = CardCache::default();
        let thread_cards = cards.clone();
        let join = thread::Builder::new()
            .name("declarative-plugins".to_owned())
            .spawn(move || {
                run(
                    store,
                    secrets_path,
                    transport,
                    command_rx,
                    event_tx,
                    thread_cards,
                );
            })
            .ok();
        Self {
            commands: command_tx,
            events: event_rx,
            cards,
            join,
        }
    }

    /// 请求重新读取 installed.json / 配置并重建引擎（保存配置后调用）。
    pub fn reload(&self) {
        let _ = self.commands.send(Command::Reload);
    }

    pub fn poll_events(&self) -> Vec<RuntimeEvent> {
        self.events.try_iter().collect()
    }

    /// 等待一个事件；仅测试与工具使用。
    #[cfg(test)]
    pub fn recv_event_timeout(&self, timeout: Duration) -> Option<RuntimeEvent> {
        self.events.recv_timeout(timeout).ok()
    }

    #[allow(dead_code)] // 预览面板（#14）消费
    pub fn cards(&self) -> CardCache {
        self.cards.clone()
    }
}

impl Drop for PluginRuntime {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn run(
    store: PluginStore,
    secrets_path: PathBuf,
    transport: Arc<dyn HttpTransport>,
    commands: Receiver<Command>,
    events: Sender<RuntimeEvent>,
    cards: CardCache,
) {
    let mut active = load_active(&store, &secrets_path, transport.clone(), &events, &cards);
    info!(count = active.len(), "声明式插件运行时已启动");
    loop {
        let mut reload = false;
        loop {
            match commands.try_recv() {
                Ok(Command::Reload) => reload = true,
                Ok(Command::Stop) | Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    info!("声明式插件运行时停止");
                    return;
                }
                Err(crossbeam_channel::TryRecvError::Empty) => break,
            }
        }
        if reload {
            active = load_active(&store, &secrets_path, transport.clone(), &events, &cards);
            info!(count = active.len(), "声明式插件运行时已重建");
        }

        let now = Instant::now();
        let now_unix = unix_now();
        for plugin in &mut active {
            if plugin.next_at > now {
                continue;
            }
            let report = plugin.engine.poll(now_unix);
            let state = plugin.engine.state().clone();
            let next_delay_secs = report.next_delay_secs;
            let failed = report.is_failure();
            let baseline = matches!(report.status, PollStatus::Success { baseline: true });
            if let Err(error) = save_state(&plugin.state_file, &state) {
                warn!(plugin = %plugin.id, %error, "插件状态保存失败");
            }
            if let Some(card) = report.card {
                cards.insert(plugin.id.clone(), card.clone());
                status_card::shared_store().upsert(
                    vec![to_shared_card(&plugin.id, plugin.category, &card)],
                    Instant::now(),
                );
                let _ = events.send(RuntimeEvent::Card {
                    plugin_id: plugin.id.clone(),
                    card,
                });
            }
            for notification in report.notifications {
                let _ = events.send(RuntimeEvent::Notification(notification));
            }
            let _ = events.send(RuntimeEvent::Status {
                plugin_id: plugin.id.clone(),
                last_poll_unix: state.last_poll_unix,
                last_error: state.last_error,
                next_delay_secs,
                baseline,
            });
            debug!(
                plugin = %plugin.id,
                failed,
                next_delay_secs,
                "插件轮询完成"
            );
            plugin.next_at = Instant::now() + Duration::from_secs(next_delay_secs);
        }

        match commands.recv_timeout(TICK) {
            Ok(Command::Reload) => continue,
            Ok(Command::Stop) | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                info!("声明式插件运行时停止");
                return;
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
        }
    }
}

/// 读取实例配置：首实例顺带迁移旧版布局，附加实例严格只读自己的目录。
fn load_instance_config(
    repo: &ConfigRepository,
    store: &PluginStore,
    manifest: &Manifest,
    instance_id: &str,
) -> crate::core::plugins::config::ConfigLoad {
    if instance_id == plugin_id_of(instance_id) {
        if let Err(error) = repo.migrate_legacy(store, manifest, instance_id) {
            warn!(plugin = %instance_id, %error, "旧版插件配置迁移失败");
        }
    }
    repo.load_for(store, manifest, instance_id)
}

fn load_active(
    store: &PluginStore,
    secrets_path: &Path,
    transport: Arc<dyn HttpTransport>,
    events: &Sender<RuntimeEvent>,
    cards: &CardCache,
) -> Vec<ActivePlugin> {
    let registry = match store.load_registry() {
        Ok(registry) => registry,
        Err(error) => {
            warn!(%error, "读取 installed.json 失败，声明式插件不启动");
            let _ = events.send(RuntimeEvent::LoadError {
                plugin_id: "*".to_owned(),
                message: format!("读取 installed.json 失败：{error}"),
            });
            cards.retain(&std::collections::BTreeSet::new());
            return Vec::new();
        }
    };
    let repo = ConfigRepository::new(secrets_path);
    let mut active = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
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
        if manifest.kind != PluginKind::Declarative {
            debug!(plugin = %installed.id, "非声明式插件由其他运行时处理");
            continue;
        }
        let loaded = load_instance_config(&repo, store, &manifest, &installed.id);
        if let Some(warning) = &loaded.warning {
            warn!(plugin = %installed.id, %warning, "插件配置加载有问题，使用可用值");
        }
        let state_path = store.state_file(&installed.id);
        let state = load_state(&state_path);
        let category = manifest.category;
        let source = installed.id.clone();
        match PluginEngine::new(manifest, &loaded.resolved, state, transport.clone())
            .map(|engine| engine.with_source(source))
        {
            Ok(engine) => {
                ids.insert(installed.id.clone());
                active.push(ActivePlugin {
                    id: installed.id.clone(),
                    category,
                    engine,
                    state_file: state_path,
                    next_at: Instant::now(),
                });
            }
            Err(error) => {
                let _ = events.send(RuntimeEvent::LoadError {
                    plugin_id: installed.id.clone(),
                    message: error.to_string(),
                });
            }
        }
    }
    cards.retain(&ids);
    active
}

/// 插件卡片映射到共享卡片模型（#14 预览面板读取）。
pub(crate) fn to_shared_card(
    plugin_id: &str,
    category: crate::core::plugins::manifest::PluginCategory,
    card: &StatusCard,
) -> SharedStatusCard {
    let mut builds: Vec<status_card::BuildCard> = card
        .builds
        .iter()
        .map(|build| status_card::BuildCard {
            job: build.job.clone(),
            name: build.name.clone(),
            folder: build.folder.clone(),
            number: build.number,
            building: build.building,
            result: build.result.clone(),
            branch: build.branch.clone(),
            project: build.project.clone(),
            timestamp: build.timestamp,
            duration: build.duration,
            url: build.url.clone(),
        })
        .collect();
    // 1. 统一在入口排序，预览与控制台读到的明细即已有序。
    status_card::order_builds_by_recency(&mut builds);
    SharedStatusCard {
        id: plugin_id.to_owned(),
        category: Some(category),
        title: card.title.clone(),
        items: card
            .items
            .iter()
            .map(|item| StatusItem {
                label: item.label.clone(),
                value: item.value.clone(),
            })
            .collect(),
        services: card
            .services
            .iter()
            .map(|service| status_card::ServiceCard {
                name: service.name.clone(),
                port: service.port.clone(),
                online: service.online,
                total: service.total,
                instances: service
                    .instances
                    .iter()
                    .map(|instance| status_card::InstanceCard {
                        name: instance.name.clone(),
                        online: instance.online,
                        healthy: instance.healthy,
                        weight: instance.weight.clone(),
                        cluster: instance.cluster.clone(),
                        last_online: instance.last_online.clone(),
                    })
                    .collect(),
            })
            .collect(),
        builds,
        link: card.link.clone(),
        tone: match card.status {
            super::card::Tone::Neutral => StatusTone::Neutral,
            super::card::Tone::Ok => StatusTone::Good,
            super::card::Tone::Warn => StatusTone::Warning,
            super::card::Tone::Critical => StatusTone::Critical,
        },
        refreshed_at_unix: None,
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

/// 读取 `state.json`；缺失或损坏时从空状态开始。
pub fn load_state(path: &Path) -> PluginState {
    match fs::read(path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(state) => state,
            Err(error) => {
                warn!(path = %path.display(), %error, "插件状态文件损坏，重新建立基线");
                PluginState::default()
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => PluginState::default(),
        Err(error) => {
            warn!(path = %path.display(), %error, "插件状态文件不可读，重新建立基线");
            PluginState::default()
        }
    }
}

/// 原子写入 `state.json`。
pub fn save_state(path: &Path, state: &PluginState) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut body = serde_json::to_vec_pretty(state).map_err(io::Error::other)?;
    body.push(b'\n');
    atomic_write(path, &body)
}

/// UI 展示所需的插件摘要。
#[derive(Debug, Clone, PartialEq)]
pub struct PluginSummary {
    /// 实例 id（首个实例即插件 id，附加实例带 `#N`）。
    pub id: String,
    /// 实例显示名（用户命名）；`None` 用清单名。
    pub instance_name: Option<String>,
    pub manifest: Option<Manifest>,
    pub enabled: bool,
    pub config: BTreeMap<String, serde_json::Value>,
    pub secret_present: std::collections::BTreeSet<String>,
    pub last_error: Option<String>,
    pub last_poll_unix: Option<i64>,
    pub config_warning: Option<String>,
    /// 包/manifest 加载失败时的错误；此时 `manifest` 为 None。
    pub load_error: Option<String>,
}

impl PluginSummary {
    /// 显示名：实例名优先，其次清单名，最后实例 id。
    pub fn name(&self) -> &str {
        if let Some(name) = self.instance_name.as_deref() {
            if !name.trim().is_empty() {
                return name;
            }
        }
        self.manifest
            .as_ref()
            .map(|manifest| manifest.name.as_str())
            .unwrap_or(&self.id)
    }

    /// 插件 id（去掉实例序号）。
    pub fn plugin_id(&self) -> &str {
        crate::core::plugins::install::plugin_id_of(&self.id)
    }
}

/// 读取已安装插件摘要（设置页使用）；不启动运行时。
pub fn load_summaries(store: &PluginStore, secrets_path: &Path) -> Vec<PluginSummary> {
    let registry = match store.load_registry() {
        Ok(registry) => registry,
        Err(error) => {
            warn!(%error, "读取 installed.json 失败");
            return Vec::new();
        }
    };
    let repo = ConfigRepository::new(secrets_path);
    registry
        .plugins
        .iter()
        .map(|installed| {
            let mut summary = PluginSummary {
                id: installed.id.clone(),
                instance_name: installed.name.clone(),
                manifest: None,
                enabled: installed.enabled,
                config: BTreeMap::new(),
                secret_present: Default::default(),
                last_error: None,
                last_poll_unix: None,
                config_warning: None,
                load_error: None,
            };
            match store.load_manifest(&installed.id) {
                Ok(manifest) => {
                    let loaded = load_instance_config(&repo, store, &manifest, &installed.id);
                    let state = load_state(&store.state_file(&installed.id));
                    summary.last_error = state.last_error;
                    summary.last_poll_unix = state.last_poll_unix;
                    summary.config = loaded.values;
                    summary.secret_present = loaded.secret_present;
                    summary.config_warning = loaded.warning;
                    summary.manifest = Some(manifest);
                }
                Err(error) => summary.load_error = Some(error.to_string()),
            }
            summary
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plugins::http::tests::{response, FakeTransport};
    use crate::test_support::TempDir;
    use serde_json::json;

    fn install_demo(dir: &TempDir) -> PluginStore {
        let source = dir.path().join("source");
        fs::create_dir_all(&source).expect("包目录");
        fs::write(
            source.join("manifest.json"),
            r#"{
              "id":"demo.runtime","kind":"declarative","apiVersion":1,
              "name":"运行时演示","version":"1.0.0","interval":5,
              "permissions":{"http":{"hosts":["api.example.com"]}},
              "config":{"fields":[{"key":"threshold","type":"number","default":10}]},
              "card":{"items":[{"label":"余额","value":"{{balance}}","tone":"ok"}]},
              "pipeline":{
                "steps":[{"request":{"url":"https://api.example.com/balance"},
                  "capture":{"balance":"$.balance"}}],
                "triggers":[{"id":"low","type":"threshold","value":"{{balance}}",
                  "op":"<","threshold":"{{config.threshold}}","title":"低余额"}]}}"#
                .as_bytes(),
        )
        .expect("manifest");
        let store = PluginStore::new(dir.path().join("plugins"));
        store.install_from_dir(&source).expect("安装");
        store
    }

    #[test]
    fn runtime_polls_immediately_publishes_card_and_status() {
        let dir = TempDir::new("plugin-runtime");
        let store = install_demo(&dir);
        let transport = Arc::new(FakeTransport::new(vec![Ok(response(
            200,
            r#"{"balance":"8"}"#,
        ))]));
        let runtime =
            PluginRuntime::spawn_with(store.clone(), dir.path().join("secrets.bin"), transport);

        let mut status = None;
        let mut card = None;
        for _ in 0..10 {
            match runtime.recv_event_timeout(Duration::from_secs(2)) {
                Some(RuntimeEvent::Status {
                    plugin_id,
                    baseline,
                    last_error,
                    ..
                }) => {
                    assert_eq!(plugin_id, "demo.runtime");
                    assert!(baseline);
                    assert!(last_error.is_none());
                    status = Some(());
                }
                Some(RuntimeEvent::Card {
                    plugin_id,
                    card: value,
                }) => {
                    assert_eq!(plugin_id, "demo.runtime");
                    card = Some(value);
                }
                Some(other) => panic!("意外事件：{other:?}"),
                None => break,
            }
            if status.is_some() && card.is_some() {
                break;
            }
        }
        assert!(status.is_some(), "应收到状态事件");
        assert_eq!(card.expect("卡片事件").items[0].value, "8");
        assert_eq!(
            runtime.cards().get("demo.runtime").expect("卡片缓存").title,
            "运行时演示"
        );

        // 第一轮成功会持久化 state.json。
        let state = load_state(&store.state_file("demo.runtime"));
        assert!(state.baseline);
        assert_eq!(state.values["balance"], "8");
    }

    #[test]
    fn runtime_uses_saved_secret_and_dynamic_permission_host() {
        let dir = TempDir::new("plugin-runtime-dynamic");
        let source = dir.path().join("source");
        fs::create_dir_all(&source).expect("包目录");
        fs::write(
            source.join("manifest.json"),
            r#"{
              "id":"demo.dynamic","kind":"declarative","apiVersion":1,
              "name":"动态域名演示","version":"1.0.0","interval":5,
              "permissions":{"http":{"hosts":["{{config.server}}"]}},
              "config":{"fields":[
                {"key":"server","label":"服务器","type":"text","format":"url","required":true},
                {"key":"token","label":"Token","type":"password","required":true}
              ]},
              "card":{"items":[{"label":"Token 长度","value":"{{balance}}","tone":"ok"}]},
              "pipeline":{
                "steps":[{"request":{"url":"{{config.server}}/balance",
                  "headers":{"Authorization":"Bearer {{config.token}}"}},
                  "capture":{"balance":"$.balance"}}],
                "triggers":[]}}"#
                .as_bytes(),
        )
        .expect("manifest");
        let store = PluginStore::new(dir.path().join("plugins"));
        store.install_from_dir(&source).expect("安装");
        let secrets = dir.path().join("secrets.bin");
        let manifest = store.load_manifest("demo.dynamic").expect("manifest");
        let repo = ConfigRepository::new(&secrets);
        let mut values = BTreeMap::new();
        values.insert(
            "server".to_owned(),
            json!("https://api.example.com:8443/base"),
        );
        values.insert("token".to_owned(), json!("s3cret"));
        repo.save_for(&store, &manifest, "demo.dynamic", &values)
            .expect("保存配置");

        let transport = Arc::new(FakeTransport::new(vec![Ok(response(
            200,
            r#"{"balance":"16"}"#,
        ))]));
        let runtime = PluginRuntime::spawn_with(store.clone(), secrets, transport.clone());
        let mut got_status = false;
        for _ in 0..10 {
            match runtime.recv_event_timeout(Duration::from_secs(2)) {
                Some(RuntimeEvent::Status { plugin_id, .. }) => {
                    assert_eq!(plugin_id, "demo.dynamic");
                    got_status = true;
                    break;
                }
                Some(RuntimeEvent::Card { .. }) => {}
                Some(other) => panic!("意外事件：{other:?}"),
                None => break,
            }
        }
        assert!(got_status, "应收到状态事件");

        let requests = transport.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url, "https://api.example.com:8443/base/balance");
        assert_eq!(requests[0].headers["Authorization"], "Bearer s3cret");
        let card = runtime.cards().get("demo.dynamic").expect("卡片缓存");
        assert_eq!(card.items[0].value, "16");
    }

    #[test]
    fn summaries_include_config_secrets_and_state() {
        let dir = TempDir::new("plugin-summary");
        let store = install_demo(&dir);
        let secrets = dir.path().join("secrets.bin");
        let manifest = store.load_manifest("demo.runtime").expect("manifest");
        let repo = ConfigRepository::new(&secrets);
        let mut values = BTreeMap::new();
        values.insert("threshold".to_owned(), json!(7));
        repo.save_for(&store, &manifest, "demo.runtime", &values)
            .expect("保存配置");

        let summaries = load_summaries(&store, &secrets);
        assert_eq!(summaries.len(), 1);
        let summary = &summaries[0];
        assert_eq!(summary.name(), "运行时演示");
        assert!(summary.enabled);
        assert_eq!(summary.config["threshold"], json!(7));
        assert!(summary.load_error.is_none());
    }

    #[test]
    fn summaries_cover_quickjs_packages_and_config() {
        let dir = TempDir::new("plugin-summary-quickjs");
        let source = dir.path().join("source");
        fs::create_dir_all(&source).expect("包目录");
        fs::write(
            source.join("manifest.json"),
            r#"{
              "id":"demo.quickjs-summary","kind":"quickjs","apiVersion":1,
              "name":"脚本摘要","version":"2.0.0","interval":15,
              "permissions":{"http":{"hosts":["api.example.com"]}},
              "config":{"fields":[{"key":"threshold","type":"number","default":10}]}}"#
                .as_bytes(),
        )
        .expect("manifest");
        fs::write(source.join("main.js"), "export function onPoll() {}").expect("入口");
        let store = PluginStore::new(dir.path().join("plugins"));
        store.install_from_dir(&source).expect("安装 QuickJS 包");
        let secrets = dir.path().join("secrets.bin");
        let manifest = store
            .load_manifest("demo.quickjs-summary")
            .expect("manifest");
        let repo = ConfigRepository::new(&secrets);
        let mut values = BTreeMap::new();
        values.insert("threshold".to_owned(), json!(25));
        repo.save_for(&store, &manifest, "demo.quickjs-summary", &values)
            .expect("保存配置");
        store
            .set_enabled("demo.quickjs-summary", false)
            .expect("停用");

        let summaries = load_summaries(&store, &secrets);
        let summary = summaries
            .iter()
            .find(|summary| summary.id == "demo.quickjs-summary")
            .expect("QuickJS 摘要");
        assert_eq!(summary.name(), "脚本摘要");
        assert_eq!(
            summary.manifest.as_ref().expect("manifest").kind,
            PluginKind::Quickjs
        );
        assert_eq!(summary.config["threshold"], json!(25));
        assert!(!summary.enabled, "设置页应展示注册表启停状态");
        assert!(summary.load_error.is_none());
    }

    #[test]
    fn disabled_plugins_are_not_started() {
        let dir = TempDir::new("plugin-disabled");
        let store = install_demo(&dir);
        store.set_enabled("demo.runtime", false).expect("停用");
        let runtime = PluginRuntime::spawn_with(
            store.clone(),
            dir.path().join("secrets.bin"),
            Arc::new(FakeTransport::new(vec![])),
        );
        assert!(runtime
            .recv_event_timeout(Duration::from_millis(600))
            .is_none());
        let summaries = load_summaries(&store, &dir.path().join("secrets.bin"));
        assert!(!summaries[0].enabled);
    }
}
