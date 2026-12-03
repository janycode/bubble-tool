//! QuickJS 插件运行时。
//!
//! 每个插件实例独占一个线程与一个 QuickJS 运行时，宿主通过 crossbeam channel
//! 下发命令并接收事件；宿主能力（HTTP 代理、内存 KV、通知、卡片、外链、日志）
//! 以同步函数绑定到脚本的 `ctx` 对象上。生产调度、退避与插件管理见
//! `manager.rs`，集成结论见 `docs/spikes/quickjs.md`。

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::Receiver;
use serde::{Deserialize, Serialize};

/// 单次生命周期调用的默认超时（协议：单次 poll ≤ 30 秒）。
pub const DEFAULT_POLL_TIMEOUT: Duration = Duration::from_secs(30);
/// 运行时默认内存上限（协议：64MB）。
pub const DEFAULT_MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
/// 插件级 KV 的默认上限（协议：1MB）。
pub const DEFAULT_STORAGE_LIMIT_BYTES: usize = 1024 * 1024;
/// `ctx.http.batch` 单次请求数量上限（协议：≤8）。
pub const MAX_BATCH_REQUESTS: usize = 8;

/// 宿主注入的 HTTP stub。生产实现是走白名单与重定向复核的宿主代理。
pub trait HttpStub: Send + Sync {
    fn request(&self, request: HttpRequest) -> HttpResponse;

    /// 带错误信息的请求；宿主代理拦截/传输失败时返回 `Err`，默认沿用 [`Self::request`]。
    fn try_request(&self, request: HttpRequest) -> Result<HttpResponse, String> {
        Ok(self.request(request))
    }
}

/// 插件级 KV 的持久化后端；默认仅内存，管理器实现写 `state.json`。
pub trait StorageBackend: Send + Sync {
    fn load(&self) -> BTreeMap<String, String>;
    fn save(&self, storage: &BTreeMap<String, String>) -> Result<(), String>;
}

/// 脚本侧 `ctx.http.request(req)` 解析后的请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpRequest {
    #[serde(default = "default_method")]
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: serde_json::Value,
    #[serde(default)]
    pub form: Option<serde_json::Value>,
    #[serde(default)]
    pub json: Option<serde_json::Value>,
    #[serde(default)]
    pub timeout: Option<u64>,
}

fn default_method() -> String {
    "GET".to_string()
}

/// 返回给脚本的 HTTP 响应；字段与协议 `{ok, status, headers, json, text}` 一致。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HttpResponse {
    pub ok: bool,
    pub status: u16,
    pub headers: serde_json::Value,
    pub json: serde_json::Value,
    pub text: String,
}

impl HttpResponse {
    /// 构造一个始终成功的空响应，供未注入 stub 的原型场景使用。
    pub fn empty_ok() -> Self {
        Self {
            ok: true,
            status: 200,
            headers: serde_json::json!({}),
            json: serde_json::Value::Null,
            text: String::new(),
        }
    }

    /// 宿主代理失败的响应形态：`ok=false`、`status=0`、错误文本放在 `text`。
    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            status: 0,
            headers: serde_json::json!({}),
            json: serde_json::Value::Null,
            text: message.into(),
        }
    }
}

/// 默认 stub：不访问网络，返回空的 200 响应。
pub struct DefaultHttpStub;

impl HttpStub for DefaultHttpStub {
    fn request(&self, _request: HttpRequest) -> HttpResponse {
        HttpResponse::empty_ok()
    }
}

/// 插件实例配置。
#[derive(Clone)]
pub struct PluginSpec {
    pub id: String,
    /// 入口 ES Module 源码（包内 `main.js`）。
    pub main_js: String,
    /// 传给生命周期函数的配置对象。
    pub config: serde_json::Value,
    /// 单次生命周期调用（onStart/onPoll/onAction/模块求值）的超时。
    pub poll_timeout: Duration,
    /// QuickJS 运行时内存上限。
    pub memory_limit_bytes: usize,
    /// 插件级 KV 上限。
    pub storage_limit_bytes: usize,
    /// 注入的 HTTP stub。
    pub http: Arc<dyn HttpStub>,
    /// 插件级 KV 持久化后端；`None` 表示仅内存（原型/测试）。
    pub storage: Option<Arc<dyn StorageBackend>>,
}

impl PluginSpec {
    /// 以默认限额创建配置；`main_js` 为 ES Module 源码。
    pub fn new(id: impl Into<String>, main_js: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            main_js: main_js.into(),
            config: serde_json::Value::Object(serde_json::Map::new()),
            poll_timeout: DEFAULT_POLL_TIMEOUT,
            memory_limit_bytes: DEFAULT_MEMORY_LIMIT_BYTES,
            storage_limit_bytes: DEFAULT_STORAGE_LIMIT_BYTES,
            http: Arc::new(DefaultHttpStub),
            storage: None,
        }
    }

    /// 从插件包目录读取 `main.js`。
    pub fn from_package_dir(id: impl Into<String>, package_dir: &Path) -> std::io::Result<Self> {
        let source = std::fs::read_to_string(package_dir.join("main.js"))?;
        Ok(Self::new(id, source))
    }

    pub fn with_config(mut self, config: serde_json::Value) -> Self {
        self.config = config;
        self
    }

    pub fn with_poll_timeout(mut self, timeout: Duration) -> Self {
        self.poll_timeout = timeout;
        self
    }

    pub fn with_memory_limit(mut self, bytes: usize) -> Self {
        self.memory_limit_bytes = bytes;
        self
    }

    pub fn with_storage_limit(mut self, bytes: usize) -> Self {
        self.storage_limit_bytes = bytes;
        self
    }

    pub fn with_http(mut self, http: Arc<dyn HttpStub>) -> Self {
        self.http = http;
        self
    }

    pub fn with_storage(mut self, storage: Arc<dyn StorageBackend>) -> Self {
        self.storage = Some(storage);
        self
    }
}

/// 通知（协议第 6 节）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    #[serde(default = "default_severity")]
    pub severity: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub dedup_key: Option<String>,
    #[serde(default)]
    pub actions: Vec<NotificationAction>,
}

fn default_severity() -> String {
    "info".to_string()
}

/// 通知动作：`openUrl` 直接打开链接，或 `actionId` 回调 `onAction`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationAction {
    pub label: String,
    #[serde(default)]
    pub open_url: Option<String>,
    #[serde(default)]
    pub action_id: Option<String>,
}

/// 状态卡片（协议第 7 节）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardUpdate {
    pub title: String,
    #[serde(default = "default_tone")]
    pub status: String,
    #[serde(default)]
    pub items: Vec<CardItem>,
    /// 结构化明细（服务→实例）；为空时按普通摘要卡渲染。
    #[serde(default)]
    pub services: Vec<CardService>,
    /// 卡片附带的打开链接（如 Nacos 控制台），仅 http(s)。
    #[serde(default)]
    pub link: Option<String>,
}

/// 卡片服务明细。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardService {
    pub name: String,
    #[serde(default)]
    pub port: String,
    #[serde(default)]
    pub online: usize,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub instances: Vec<CardInstance>,
}

/// 卡片实例明细。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardInstance {
    pub name: String,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub healthy: bool,
    #[serde(default)]
    pub weight: String,
    #[serde(default)]
    pub cluster: String,
    #[serde(default)]
    pub last_online: String,
}

fn default_tone() -> String {
    "neutral".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardItem {
    pub label: String,
    pub value: String,
    #[serde(default = "default_tone")]
    pub tone: String,
}

/// 运行时回传给宿主的事件。
#[derive(Debug, Clone, PartialEq)]
pub enum PluginEvent {
    /// 模块加载完成，报告导出了哪些生命周期函数。
    Ready {
        has_on_start: bool,
        has_on_poll: bool,
        has_on_action: bool,
    },
    /// `onStart` 执行完成（未导出也算成功）。
    Started,
    /// `onAction` 执行完成。
    ActionFinished {
        action_id: String,
    },
    /// 一轮 `onPoll` 执行完成。
    PollFinished {
        duration: Duration,
    },
    Notification(Notification),
    Card(CardUpdate),
    OpenUrl(String),
    Log {
        level: String,
        message: String,
    },
    /// 单次调用失败；错误被隔离，实例仍可继续接收命令。
    Error(PluginError),
    /// 运行时线程退出。
    Stopped,
}

/// 错误类别，便于宿主决定退避或禁用插件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginErrorKind {
    /// 加载模块、绑定宿主 API 或缺少必需导出。
    Startup,
    /// 脚本抛出异常或宿主 API 参数非法。
    Script,
    /// 单次调用超时被中断。
    Timeout,
    /// 超出运行时内存上限。
    MemoryLimit,
    /// 运行时线程内部 panic。
    Panic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginError {
    pub kind: PluginErrorKind,
    pub message: String,
}

impl PluginError {
    pub fn new(kind: PluginErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

/// 宿主持有的插件实例句柄。
///
/// `spawn` 立即返回；运行时在独立线程中加载模块，结果通过 [`PluginEvent`] 上报。
pub struct QuickJsPlugin {
    id: String,
    commands: crossbeam_channel::Sender<thread::Command>,
    events: Receiver<PluginEvent>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl QuickJsPlugin {
    /// 启动插件线程；线程随后通过 [`PluginEvent::Ready`] 或 [`PluginEvent::Error`]
    /// 上报模块加载结果。
    pub fn spawn(spec: PluginSpec) -> std::io::Result<Self> {
        let (commands, command_rx) = crossbeam_channel::unbounded();
        let (event_tx, events) = crossbeam_channel::unbounded();
        let id = spec.id.clone();
        let handle = std::thread::Builder::new()
            .name(format!("quickjs-{id}"))
            .spawn(move || thread::run(spec, command_rx, event_tx))?;
        Ok(Self {
            id,
            commands,
            events,
            handle: Some(handle),
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn events(&self) -> &Receiver<PluginEvent> {
        &self.events
    }

    pub fn start(&self) {
        let _ = self.commands.send(thread::Command::Start);
    }

    pub fn poll(&self) {
        let _ = self.commands.send(thread::Command::Poll);
    }

    pub fn action(&self, action_id: impl Into<String>) {
        let _ = self
            .commands
            .send(thread::Command::Action(action_id.into()));
    }

    /// 请求运行时退出；不阻塞等待。
    pub fn stop(&self) {
        let _ = self.commands.send(thread::Command::Stop);
    }

    /// 请求退出并等待线程结束。
    pub fn shutdown(mut self) {
        self.stop();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for QuickJsPlugin {
    fn drop(&mut self) {
        // Drop 不 join：若脚本正在执行，最多阻塞一个超时周期，交给超时中断收尾。
        if self.handle.is_some() {
            let _ = self.commands.send(thread::Command::Stop);
        }
    }
}

mod host;
pub mod manager;
mod memory;
mod thread;

#[cfg(test)]
mod official_jenkins_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::Receiver;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    use std::time::Instant;

    /// 记录请求并按固定 JSON 响应的 stub。
    struct RecordingHttp {
        requests: Mutex<Vec<HttpRequest>>,
        json: serde_json::Value,
    }

    impl RecordingHttp {
        fn new(json: serde_json::Value) -> Arc<Self> {
            Arc::new(Self {
                requests: Mutex::new(Vec::new()),
                json,
            })
        }

        fn requests(&self) -> Vec<HttpRequest> {
            self.requests.lock().expect("请求记录加锁").clone()
        }
    }

    impl HttpStub for RecordingHttp {
        fn request(&self, request: HttpRequest) -> HttpResponse {
            self.requests.lock().expect("请求记录加锁").push(request);
            HttpResponse {
                ok: true,
                status: 200,
                headers: json!({ "x-mock": "1" }),
                json: self.json.clone(),
                text: String::new(),
            }
        }
    }

    fn recv_until(
        events: &Receiver<PluginEvent>,
        deadline: Duration,
        mut stop: impl FnMut(&PluginEvent) -> bool,
    ) -> Vec<PluginEvent> {
        let start = Instant::now();
        let mut collected = Vec::new();
        loop {
            let remaining = deadline
                .checked_sub(start.elapsed())
                .unwrap_or_else(|| panic!("等待事件超时，已收到：{collected:?}"));
            match events.recv_timeout(remaining) {
                Ok(event) => {
                    let done = stop(&event);
                    collected.push(event);
                    if done {
                        return collected;
                    }
                }
                Err(error) => panic!("等待事件失败（{error}），已收到：{collected:?}"),
            }
        }
    }

    fn normal_spec(http: Arc<RecordingHttp>) -> PluginSpec {
        PluginSpec::new("test.normal", include_str!("fixtures/normal.js"))
            .with_config(json!({
                "name": "测试源",
                "greeting": "hello",
                "url": "mock://balance"
            }))
            .with_poll_timeout(Duration::from_secs(10))
            .with_http(http)
    }

    #[test]
    fn normal_poll_emits_notification_and_card() {
        let http = RecordingHttp::new(json!({ "value": 42 }));
        let plugin = QuickJsPlugin::spawn(normal_spec(http.clone())).expect("启动插件");
        assert_eq!(plugin.id(), "test.normal");

        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Ready { .. })
        });
        assert_eq!(
            events,
            vec![PluginEvent::Ready {
                has_on_start: true,
                has_on_poll: true,
                has_on_action: true,
            }]
        );

        plugin.start();
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Started)
        });
        assert!(events.contains(&PluginEvent::Log {
            level: "info".into(),
            message: "started:测试源".into(),
        }));
        assert_eq!(events.last(), Some(&PluginEvent::Started));

        plugin.poll();
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::PollFinished { .. })
        });

        let notification = events
            .iter()
            .find_map(|event| match event {
                PluginEvent::Notification(notification) => Some(notification.clone()),
                _ => None,
            })
            .expect("应收到通知");
        assert_eq!(notification.severity, "info");
        assert_eq!(notification.title, "测试源");
        assert_eq!(
            notification.body,
            "value=42 previous=undefined greeting=hello round=1"
        );
        assert_eq!(notification.dedup_key.as_deref(), Some("normal-poll"));
        assert_eq!(
            notification.actions,
            vec![NotificationAction {
                label: "详情".into(),
                open_url: None,
                action_id: Some("show-details".into()),
            }]
        );

        let card = events
            .iter()
            .find_map(|event| match event {
                PluginEvent::Card(card) => Some(card.clone()),
                _ => None,
            })
            .expect("应收到卡片");
        assert_eq!(card.title, "测试源");
        assert_eq!(card.status, "ok");
        assert_eq!(card.items.len(), 1);
        assert_eq!(card.items[0].value, "42");

        assert!(events.contains(&PluginEvent::OpenUrl("https://example.test/details".into())));
        assert!(events.contains(&PluginEvent::Log {
            level: "warn".into(),
            message: "polled round 1".into(),
        }));

        let requests = http.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "GET");
        assert_eq!(requests[0].url, "mock://balance");

        // 第二轮验证 KV 在同一运行时内跨 poll 持久化。
        plugin.poll();
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::PollFinished { .. })
        });
        assert!(events.iter().any(|event| matches!(
            event,
            PluginEvent::Notification(Notification { body, .. })
                if body == "value=42 previous=42 greeting=hello round=2"
        )));

        // 动作回调：onAction 收到 actionId 并可继续使用宿主 API。
        plugin.action("show-details");
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::ActionFinished { .. })
        });
        assert!(events.iter().any(|event| matches!(
            event,
            PluginEvent::Notification(Notification { body, .. })
                if body == "action: show-details"
        )));

        plugin.shutdown();
    }

    #[test]
    fn startup_timeout_interrupts_top_level_loop() {
        let plugin = QuickJsPlugin::spawn(
            PluginSpec::new("test.top-loop", include_str!("fixtures/top_loop.js"))
                .with_poll_timeout(Duration::from_millis(100)),
        )
        .expect("启动插件");

        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Error(_))
        });
        match events.last().expect("应有启动超时错误") {
            PluginEvent::Error(error) => {
                assert_eq!(error.kind, PluginErrorKind::Timeout, "{error:?}");
            }
            other => panic!("期望启动超时错误，收到 {other:?}"),
        }
        recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Stopped)
        });
    }

    #[test]
    fn missing_on_poll_is_rejected_at_startup() {
        let plugin = QuickJsPlugin::spawn(PluginSpec::new(
            "test.no-poll",
            include_str!("fixtures/no_poll.js"),
        ))
        .expect("启动插件");

        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Error(_))
        });
        match events.last().expect("应有启动错误") {
            PluginEvent::Error(error) => {
                assert_eq!(error.kind, PluginErrorKind::Startup, "{error:?}");
                assert!(error.message.contains("onPoll"), "{error:?}");
            }
            other => panic!("期望启动错误，收到 {other:?}"),
        }
        recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Stopped)
        });
    }

    #[test]
    fn script_error_is_isolated_and_runtime_recovers() {
        let plugin = QuickJsPlugin::spawn(PluginSpec::new(
            "test.boom",
            include_str!("fixtures/boom.js"),
        ))
        .expect("启动插件");
        recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Ready { .. })
        });

        plugin.poll();
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Error(_))
        });
        match events.last().expect("应有脚本错误") {
            PluginEvent::Error(error) => {
                assert_eq!(error.kind, PluginErrorKind::Script, "{error:?}");
                assert!(error.message.contains("boom on first poll"), "{error:?}");
                assert!(
                    error.message.contains("main.js"),
                    "错误应带脚本堆栈：{error:?}"
                );
            }
            other => panic!("期望脚本错误，收到 {other:?}"),
        }

        // 异常被隔离后实例继续工作：第二轮成功发通知。
        plugin.poll();
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::PollFinished { .. })
        });
        assert!(events.iter().any(|event| matches!(
            event,
            PluginEvent::Notification(Notification { body, .. }) if body == "call=2"
        )));
        plugin.shutdown();
    }

    #[test]
    fn http_batch_preserves_request_order() {
        struct EchoUrlHttp {
            requests: Mutex<Vec<HttpRequest>>,
        }
        impl HttpStub for EchoUrlHttp {
            fn request(&self, request: HttpRequest) -> HttpResponse {
                let url = request.url.clone();
                self.requests.lock().expect("请求记录加锁").push(request);
                HttpResponse {
                    ok: true,
                    status: 200,
                    headers: json!({}),
                    json: json!({ "url": url }),
                    text: String::new(),
                }
            }
        }

        let http = Arc::new(EchoUrlHttp {
            requests: Mutex::new(Vec::new()),
        });
        let plugin = QuickJsPlugin::spawn(
            PluginSpec::new("test.batch", include_str!("fixtures/batch.js"))
                .with_http(http.clone()),
        )
        .expect("启动插件");
        recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Ready { .. })
        });

        plugin.poll();
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::PollFinished { .. })
        });
        assert!(events.iter().any(|event| matches!(
            event,
            PluginEvent::Notification(Notification { body, .. }) if body == "mock://a,mock://b"
        )));
        assert_eq!(http.requests.lock().expect("请求记录加锁").len(), 2);
        plugin.shutdown();
    }

    #[test]
    fn storage_limit_blocks_oversized_writes() {
        let plugin = QuickJsPlugin::spawn(
            PluginSpec::new(
                "test.storage-limit",
                include_str!("fixtures/storage_limited.js"),
            )
            .with_storage_limit(1024),
        )
        .expect("启动插件");
        recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Ready { .. })
        });

        plugin.poll();
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Error(_))
        });
        match events.last().expect("应收到存储上限错误") {
            PluginEvent::Error(error) => {
                assert_eq!(error.kind, PluginErrorKind::Script, "{error:?}");
                assert!(error.message.contains("上限"), "{error:?}");
            }
            other => panic!("期望存储上限错误，收到 {other:?}"),
        }
        plugin.shutdown();
    }

    #[test]
    fn dead_loop_is_interrupted_by_timeout() {
        let plugin = QuickJsPlugin::spawn(
            PluginSpec::new("test.loop", include_str!("fixtures/loop.js"))
                .with_poll_timeout(Duration::from_millis(150)),
        )
        .expect("启动插件");

        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Ready { .. })
        });
        assert_eq!(
            events,
            vec![PluginEvent::Ready {
                has_on_start: false,
                has_on_poll: true,
                has_on_action: false,
            }]
        );

        // onStart 未导出：start() 仍应成功，且不产生脚本错误。
        plugin.start();
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Started)
        });
        assert_eq!(events, vec![PluginEvent::Started]);

        let started = Instant::now();
        plugin.poll();
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Error(_))
        });
        match events.last().expect("应有错误事件") {
            PluginEvent::Error(error) => {
                assert_eq!(error.kind, PluginErrorKind::Timeout, "{error:?}");
            }
            other => panic!("期望超时错误，收到 {other:?}"),
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "超时应在配置的 150ms 附近触发，实际 {:?}",
            started.elapsed()
        );

        // 中断后同一运行时仍可复用：再 poll 一次依然超时，而不是崩溃或卡死。
        plugin.poll();
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Error(_))
        });
        assert!(matches!(
            events.last(),
            Some(PluginEvent::Error(PluginError {
                kind: PluginErrorKind::Timeout,
                ..
            }))
        ));

        plugin.shutdown();
    }

    #[test]
    fn two_instances_run_independently() {
        let http = RecordingHttp::new(json!({ "value": 7 }));
        let good = QuickJsPlugin::spawn(normal_spec(http.clone())).expect("启动正常插件");
        let bad = QuickJsPlugin::spawn(
            PluginSpec::new("test.bad", include_str!("fixtures/loop.js"))
                .with_poll_timeout(Duration::from_millis(100)),
        )
        .expect("启动死循环插件");

        recv_until(good.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Ready { .. })
        });
        recv_until(bad.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Ready { .. })
        });

        good.start();
        bad.start();
        recv_until(good.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Started)
        });
        recv_until(bad.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Started)
        });

        // 两个实例同时跑一轮：正常实例完成，死循环实例超时。
        good.poll();
        bad.poll();
        let good_events = recv_until(good.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::PollFinished { .. })
        });
        let bad_events = recv_until(bad.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Error(_))
        });

        assert!(good_events.iter().any(|event| matches!(
            event,
            PluginEvent::Notification(Notification { body, .. }) if body.contains("value=7")
        )));
        assert!(bad_events.iter().any(|event| matches!(
            event,
            PluginEvent::Error(PluginError {
                kind: PluginErrorKind::Timeout,
                ..
            })
        )));

        // 正常实例的后续轮询不受另一个实例超时影响。
        good.poll();
        let good_events = recv_until(good.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::PollFinished { .. })
        });
        assert!(good_events.iter().any(|event| matches!(
            event,
            PluginEvent::Notification(Notification { body, .. }) if body.contains("value=7")
        )));

        bad.shutdown();
        good.shutdown();
    }

    #[test]
    fn memory_limit_terminates_script_without_crashing_host() {
        let spec = PluginSpec::new("test.memory", include_str!("fixtures/memory.js"))
            .with_poll_timeout(Duration::from_secs(10));
        assert_eq!(spec.memory_limit_bytes, DEFAULT_MEMORY_LIMIT_BYTES);
        let plugin = QuickJsPlugin::spawn(spec).expect("启动插件");
        recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Ready { .. })
        });

        let started = Instant::now();
        plugin.poll();
        let events = recv_until(plugin.events(), Duration::from_secs(20), |event| {
            matches!(event, PluginEvent::Error(_))
        });
        let error = events
            .iter()
            .find_map(|event| match event {
                PluginEvent::Error(error) => Some(error.clone()),
                _ => None,
            })
            .expect("应收到内存限额错误");
        assert_eq!(error.kind, PluginErrorKind::MemoryLimit, "{error:?}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "内存限额应在 poll 超时前触发"
        );

        plugin.shutdown();
    }

    /// 宿主代理错误（白名单/传输失败）应转成 ok=false、status=0 的响应。
    struct FailingHttp;

    impl HttpStub for FailingHttp {
        fn request(&self, _request: HttpRequest) -> HttpResponse {
            panic!("宿主错误路径应走 try_request");
        }

        fn try_request(&self, _request: HttpRequest) -> Result<HttpResponse, String> {
            Err("域名不在权限声明内：evil.example.com".to_owned())
        }
    }

    #[test]
    fn host_http_errors_become_failed_responses_for_single_and_batch() {
        let plugin = QuickJsPlugin::spawn(
            PluginSpec::new("test.http-error", include_str!("fixtures/http_error.js"))
                .with_http(Arc::new(FailingHttp)),
        )
        .expect("启动插件");
        recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Ready { .. })
        });

        plugin.poll();
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::PollFinished { .. })
        });
        let body = events
            .iter()
            .find_map(|event| match event {
                PluginEvent::Notification(notification) => Some(notification.body.clone()),
                _ => None,
            })
            .expect("应收到通知");
        assert!(body.contains("single=false/0/域名不在权限声明内"), "{body}");
        assert!(body.contains("batch=false:0,false:0"), "{body}");
        plugin.shutdown();
    }

    /// 记录 batch 并发峰值的 stub；响应里带 URL 末段，便于校验顺序。
    struct ConcurrentHttp {
        active: AtomicUsize,
        max_active: AtomicUsize,
    }

    impl HttpStub for ConcurrentHttp {
        fn request(&self, request: HttpRequest) -> HttpResponse {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(150));
            self.active.fetch_sub(1, Ordering::SeqCst);
            let index = request
                .url
                .rsplit('/')
                .next()
                .and_then(|text| text.parse::<u32>().ok())
                .unwrap_or(999);
            HttpResponse {
                ok: true,
                status: 200,
                headers: json!({}),
                json: json!({ "index": index }),
                text: String::new(),
            }
        }
    }

    #[test]
    fn http_batch_runs_requests_concurrently_and_keeps_order() {
        let http = Arc::new(ConcurrentHttp {
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
        });
        let plugin = QuickJsPlugin::spawn(
            PluginSpec::new(
                "test.batch-concurrent",
                include_str!("fixtures/batch_concurrent.js"),
            )
            .with_http(http.clone()),
        )
        .expect("启动插件");
        recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Ready { .. })
        });

        let started = Instant::now();
        plugin.poll();
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::PollFinished { .. })
        });
        assert!(
            started.elapsed() < Duration::from_millis(600),
            "8 个 150ms 请求应并发完成，实际 {:?}",
            started.elapsed()
        );
        assert_eq!(
            http.max_active.load(Ordering::SeqCst),
            8,
            "batch 应并发 8 个请求"
        );

        let body = events
            .iter()
            .find_map(|event| match event {
                PluginEvent::Notification(notification) => Some(notification.body.clone()),
                _ => None,
            })
            .expect("应收到通知");
        assert_eq!(body, "0,1,2,3,4,5,6,7");
        plugin.shutdown();
    }

    #[test]
    fn log_redacts_url_credentials_before_events_and_tracing() {
        let plugin = QuickJsPlugin::spawn(PluginSpec::new(
            "test.log-secret",
            include_str!("fixtures/log_secret.js"),
        ))
        .expect("启动插件");
        recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::Ready { .. })
        });

        plugin.poll();
        let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
            matches!(event, PluginEvent::PollFinished { .. })
        });
        let log = events
            .iter()
            .find_map(|event| match event {
                PluginEvent::Log { message, .. } => Some(message.clone()),
                _ => None,
            })
            .expect("应收到日志事件");
        assert!(!log.contains("pass"), "{log}");
        assert!(!log.contains("SECRET"), "{log}");
        assert!(!log.contains("frag"), "{log}");
        assert!(log.contains("api.example.com/x?<redacted>"), "{log}");
        plugin.shutdown();
    }

    #[derive(Default)]
    struct MemoryStorage {
        inner: Mutex<std::collections::BTreeMap<String, String>>,
    }

    impl StorageBackend for MemoryStorage {
        fn load(&self) -> std::collections::BTreeMap<String, String> {
            self.inner.lock().expect("存储锁").clone()
        }

        fn save(&self, storage: &std::collections::BTreeMap<String, String>) -> Result<(), String> {
            *self.inner.lock().expect("存储锁") = storage.clone();
            Ok(())
        }
    }

    #[test]
    fn storage_backend_survives_runtime_restart() {
        let storage = Arc::new(MemoryStorage::default());
        for expected in ["round=1", "round=2"] {
            let plugin = QuickJsPlugin::spawn(
                PluginSpec::new("test.storage-restart", include_str!("fixtures/storage.js"))
                    .with_storage(storage.clone()),
            )
            .expect("启动插件");
            recv_until(plugin.events(), Duration::from_secs(10), |event| {
                matches!(event, PluginEvent::Ready { .. })
            });
            plugin.poll();
            let events = recv_until(plugin.events(), Duration::from_secs(10), |event| {
                matches!(event, PluginEvent::PollFinished { .. })
            });
            assert!(events.iter().any(|event| matches!(
                event,
                PluginEvent::Notification(Notification { body, .. }) if body == expected
            )));
            plugin.shutdown();
        }
        assert_eq!(
            storage.load().get("round").map(String::as_str),
            Some("2"),
            "KV 应写入持久化后端"
        );
    }
}
