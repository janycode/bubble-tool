//! 官方 Nacos QuickJS 插件夹具测试（#23）。
//!
//! 直接读取仓库内 `plugins/official/nacos.monitor/` 的真实包，用假 HTTP 驱动
//! QuickJS 运行时，覆盖登录/TTL 重登、服务→实例扇出、边沿告警、首轮静默、
//! 失败/恢复与动态主机白名单。测试不触网。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::install::PluginStore;
use super::manifest::{ConfigFieldType, Manifest, PluginKind};
use super::seed::seed_from_with_defaults;
use crate::core::notify::Severity;
use crate::core::plugins::http::{
    HttpError, HttpRequest as HostHttpRequest, HttpResponse as HostHttpResponse, HttpTransport,
};
use crate::core::plugins::runtime::RuntimeEvent;
use crate::core::quickjs::manager::{QuickJsRuntime, QuickJsRuntimeOptions};
use crate::core::quickjs::{
    CardUpdate, HttpRequest, HttpResponse, HttpStub, Notification, PluginEvent, PluginSpec,
    QuickJsPlugin, StorageBackend,
};
use crate::test_support::TempDir;

fn official_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("plugins")
        .join("official")
}

fn nacos_dir() -> PathBuf {
    official_dir().join("nacos.monitor")
}

fn manifest() -> Manifest {
    Manifest::from_package_dir(&nacos_dir()).expect("加载 nacos.monitor 包")
}

fn main_js() -> String {
    std::fs::read_to_string(nacos_dir().join("main.js")).expect("读取 main.js")
}

#[test]
fn official_nacos_package_is_loadable_and_structurally_valid() {
    let dir = nacos_dir();
    assert!(dir.join("manifest.json").is_file());
    assert!(dir.join("main.js").is_file());
    assert!(dir.join("README.md").is_file());

    let manifest = manifest();
    assert_eq!(manifest.id, "nacos.monitor");
    assert_eq!(manifest.kind, PluginKind::Quickjs);
    assert_eq!(manifest.api_version, 1);
    assert_eq!(manifest.name, "Nacos 监控");
    assert_eq!(manifest.interval, 30);
    assert_eq!(manifest.effective_interval(), 30);
    assert_eq!(manifest.entry, "main.js");
    assert_eq!(manifest.min_app_version.as_deref(), Some("0.1.0"));
    assert!(
        manifest.pipeline.steps.is_empty(),
        "QuickJS 包不用声明式管线"
    );
    assert!(manifest.pipeline.triggers.is_empty());

    assert_eq!(
        manifest.permissions.http.hosts,
        vec!["{{config.server}}".to_owned()],
        "只允许配置里的 Nacos 服务器"
    );
    assert_eq!(
        manifest.permissions.http.effective_methods(),
        vec!["GET".to_owned(), "POST".to_owned(), "PUT".to_owned()],
        "登录需要 POST，读取需要 GET，上下线需要 PUT"
    );

    let keys: Vec<&str> = manifest
        .config
        .fields
        .iter()
        .map(|field| field.key.as_str())
        .collect();
    assert_eq!(
        keys,
        [
            "server",
            "username",
            "password",
            "namespace",
            "cluster",
            "servicesFilter",
            "instanceAliases",
            "allowWrite",
            "cardExpanded",
            "interval"
        ]
    );

    let server = manifest.config.field("server").expect("server");
    assert_eq!(server.field_type, ConfigFieldType::Text);
    assert_eq!(server.format.as_deref(), Some("url"));
    assert!(server.required);

    let username = manifest.config.field("username").expect("username");
    assert_eq!(username.field_type, ConfigFieldType::Text);
    assert!(username.required);
    assert_eq!(username.default, Some(json!("nacos")));

    let password = manifest.config.field("password").expect("password");
    assert_eq!(password.field_type, ConfigFieldType::Password);
    assert!(password.required);
    assert_eq!(manifest.config.password_keys().len(), 1);

    let namespace = manifest.config.field("namespace").expect("namespace");
    assert_eq!(namespace.field_type, ConfigFieldType::Text);
    assert!(!namespace.required);

    let cluster = manifest.config.field("cluster").expect("cluster");
    assert_eq!(cluster.field_type, ConfigFieldType::Text);
    assert_eq!(cluster.default, Some(json!("ShenZhen")));

    let filter = manifest
        .config
        .field("servicesFilter")
        .expect("servicesFilter");
    assert_eq!(filter.field_type, ConfigFieldType::Textarea);
    assert!(!filter.required);

    let aliases = manifest
        .config
        .field("instanceAliases")
        .expect("instanceAliases");
    assert_eq!(aliases.field_type, ConfigFieldType::Textarea);
    assert!(!aliases.required);
    assert_eq!(aliases.default, Some(json!("")));

    let allow_write = manifest.config.field("allowWrite").expect("allowWrite");
    assert_eq!(allow_write.field_type, ConfigFieldType::Switch);
    assert!(!allow_write.required);
    assert_eq!(allow_write.default, Some(json!(false)), "写操作默认关闭");

    let card_expanded = manifest.config.field("cardExpanded").expect("cardExpanded");
    assert_eq!(card_expanded.field_type, ConfigFieldType::Switch);
    assert!(!card_expanded.required);
    assert_eq!(card_expanded.default, Some(json!(false)), "默认折叠");

    let interval = manifest.config.field("interval").expect("interval");
    assert_eq!(interval.field_type, ConfigFieldType::Number);
    assert_eq!(interval.default, Some(json!(30)));
    assert_eq!(interval.min, Some(5.0));
    assert_eq!(interval.max, Some(3600.0));

    let source = main_js();
    assert!(source.contains("export function onPoll"));
    assert!(
        source.contains("export function onAction"),
        "上下线写操作需要 onAction 回调"
    );
    assert!(
        source.contains("method: \"PUT\"") && source.contains("CONSOLE_PREFIX"),
        "写操作应使用 PUT 与控制台实例更新前缀"
    );
    assert!(
        !source.contains("/admin/ns/instance"),
        "写操作不得自动切换到 admin 路径"
    );

    let readme = std::fs::read_to_string(dir.join("README.md")).expect("读取 README");
    assert!(readme.contains("nacos.monitor"));
    assert!(readme.contains("只读"));

    // 目录本身就是可安装的插件包；README 随包复制。
    let temp = TempDir::new("nacos-pack-install");
    let store = PluginStore::new(temp.path().join("plugins"));
    let installed = store.install_from_dir(&dir).expect("安装 nacos.monitor");
    assert_eq!(installed.id, "nacos.monitor");
    assert!(installed.enabled);
    assert!(store.package_dir("nacos.monitor").join("main.js").is_file());
    assert!(store
        .package_dir("nacos.monitor")
        .join("README.md")
        .is_file());
}

#[test]
fn official_nacos_pack_is_seeded_disabled_by_default() {
    use super::seed::DEFAULT_ENABLED;

    assert!(
        !DEFAULT_ENABLED.contains(&"nacos.monitor"),
        "Nacos 包不应出现在默认启用清单"
    );
    let temp = TempDir::new("nacos-seed");
    let store = PluginStore::new(temp.path().join("plugins"));
    let installed = seed_from_with_defaults(&store, &official_dir(), DEFAULT_ENABLED);
    assert!(
        installed.contains(&"nacos.monitor".to_owned()),
        "官方播种应自动收录 QuickJS 包：{installed:?}"
    );
    let registry = store.load_registry().expect("读取注册表");
    let entry = registry
        .plugins
        .iter()
        .find(|plugin| plugin.id == "nacos.monitor")
        .expect("注册表应包含 nacos.monitor");
    assert!(!entry.enabled, "Nacos 包需要用户配置后手动启用");
    assert!(store.package_dir("nacos.monitor").join("main.js").is_file());
}

// ---------------------------------------------------------------------------
// 假 Nacos：按 URL 路由登录/服务列表/实例列表，支持失败注入与并发观测。
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Instance {
    ip: String,
    port: u16,
    enabled: Option<bool>,
    healthy: Option<bool>,
}

impl Instance {
    fn new(ip: &str, port: u16, enabled: Option<bool>, healthy: Option<bool>) -> Self {
        Self {
            ip: ip.to_owned(),
            port,
            enabled,
            healthy,
        }
    }

    fn healthy(ip: &str, port: u16) -> Self {
        Self::new(ip, port, Some(true), Some(true))
    }

    fn unhealthy(ip: &str, port: u16) -> Self {
        Self::new(ip, port, Some(true), Some(false))
    }

    fn disabled(ip: &str, port: u16) -> Self {
        Self::new(ip, port, Some(false), Some(true))
    }

    fn defaults(ip: &str, port: u16) -> Self {
        Self::new(ip, port, None, None)
    }

    fn to_json(&self) -> Value {
        let mut host = json!({ "ip": self.ip, "port": self.port });
        let object = host.as_object_mut().expect("主机对象");
        if let Some(enabled) = self.enabled {
            object.insert("enabled".to_owned(), json!(enabled));
        }
        if let Some(healthy) = self.healthy {
            object.insert("healthy".to_owned(), json!(healthy));
        }
        host
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstanceShape {
    PageItems,
    Array,
    Hosts,
}

struct StubState {
    services: Vec<String>,
    instances: BTreeMap<String, Vec<Instance>>,
    groups: BTreeMap<String, String>,
    login_ok: bool,
    token_ttl: u64,
    admin_service_status: u16,
    console_service_status: u16,
    fail_services: BTreeSet<String>,
    fail_all_instances: bool,
    unauthorized_service_list: u32,
    unauthorized_instances: u32,
    unauthorized_status: u16,
    instance_shape: InstanceShape,
    fail_plain_v3_login: bool,
    write_status: u16,
    write_calls: usize,
}

impl Default for StubState {
    fn default() -> Self {
        Self {
            services: Vec::new(),
            instances: BTreeMap::new(),
            groups: BTreeMap::new(),
            login_ok: true,
            token_ttl: 1200,
            admin_service_status: 200,
            console_service_status: 200,
            fail_services: BTreeSet::new(),
            fail_all_instances: false,
            unauthorized_service_list: 0,
            unauthorized_instances: 0,
            unauthorized_status: 401,
            instance_shape: InstanceShape::PageItems,
            fail_plain_v3_login: false,
            write_status: 200,
            write_calls: 0,
        }
    }
}

struct NacosStub {
    state: Mutex<StubState>,
    requests: Mutex<Vec<HttpRequest>>,
    login_count: AtomicUsize,
    active: AtomicUsize,
    max_active: AtomicUsize,
    delay: Mutex<Duration>,
}

impl NacosStub {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(StubState::default()),
            requests: Mutex::new(Vec::new()),
            login_count: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
            delay: Mutex::new(Duration::ZERO),
        })
    }

    fn set_services<I, S>(&self, services: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.state.lock().expect("状态锁").services =
            services.into_iter().map(Into::into).collect();
    }

    fn set_instances(&self, service: &str, instances: Vec<Instance>) {
        self.state
            .lock()
            .expect("状态锁")
            .instances
            .insert(service.to_owned(), instances);
    }

    fn set_group(&self, service: &str, group: &str) {
        self.state
            .lock()
            .expect("状态锁")
            .groups
            .insert(service.to_owned(), group.to_owned());
    }

    fn set_login_ok(&self, ok: bool) {
        self.state.lock().expect("状态锁").login_ok = ok;
    }

    fn set_token_ttl(&self, ttl: u64) {
        self.state.lock().expect("状态锁").token_ttl = ttl;
    }

    fn set_admin_service_status(&self, status: u16) {
        self.state.lock().expect("状态锁").admin_service_status = status;
    }

    fn fail_service(&self, service: &str) {
        self.state
            .lock()
            .expect("状态锁")
            .fail_services
            .insert(service.to_owned());
    }

    fn set_fail_all_instances(&self, fail: bool) {
        self.state.lock().expect("状态锁").fail_all_instances = fail;
    }

    fn set_unauthorized_service_list(&self, times: u32) {
        self.state.lock().expect("状态锁").unauthorized_service_list = times;
    }

    fn set_unauthorized_instances(&self, times: u32) {
        self.state.lock().expect("状态锁").unauthorized_instances = times;
    }

    fn set_unauthorized_status(&self, status: u16) {
        self.state.lock().expect("状态锁").unauthorized_status = status;
    }

    fn set_instance_shape(&self, shape: InstanceShape) {
        self.state.lock().expect("状态锁").instance_shape = shape;
    }

    fn set_fail_plain_v3_login(&self, fail: bool) {
        self.state.lock().expect("状态锁").fail_plain_v3_login = fail;
    }

    fn set_write_status(&self, status: u16) {
        self.state.lock().expect("状态锁").write_status = status;
    }

    fn write_calls(&self) -> usize {
        self.state.lock().expect("状态锁").write_calls
    }

    fn set_delay(&self, delay: Duration) {
        *self.delay.lock().expect("延迟锁") = delay;
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().expect("请求记录锁").clone()
    }

    fn login_count(&self) -> usize {
        self.login_count.load(Ordering::SeqCst)
    }

    fn max_active(&self) -> usize {
        self.max_active.load(Ordering::SeqCst)
    }

    fn respond(&self, request: &HttpRequest) -> HttpResponse {
        let path = request.url.split('?').next().unwrap_or("");
        let params = query_params(&request.url);

        if request.method.eq_ignore_ascii_case("POST") && path.ends_with("/auth/user/login") {
            let count = self.login_count.fetch_add(1, Ordering::SeqCst) + 1;
            let state = self.state.lock().expect("状态锁");
            if state.fail_plain_v3_login
                && path.ends_with("/v3/auth/user/login")
                && !path.contains("/nacos/v3/")
            {
                return json_response(404, json!({ "message": "no such endpoint" }));
            }
            if !state.login_ok {
                return json_response(403, json!({ "message": "bad credentials" }));
            }
            return json_response(
                200,
                json!({
                    "accessToken": format!("token-{count}"),
                    "tokenTtl": state.token_ttl
                }),
            );
        }

        let has_token = request
            .headers
            .as_object()
            .and_then(|headers| headers.get("accessToken"))
            .and_then(Value::as_str)
            .is_some_and(|token| !token.is_empty());
        if !has_token {
            return json_response(401, json!({ "message": "missing access token" }));
        }

        if request.method.eq_ignore_ascii_case("PUT") && path.ends_with("/console/ns/instance") {
            let mut state = self.state.lock().expect("状态锁");
            state.write_calls += 1;
            if state.write_status != 200 {
                return json_response(
                    state.write_status,
                    json!({ "message": "instance update failed" }),
                );
            }
            let service = params.get("serviceName").cloned().unwrap_or_default();
            let ip = params.get("ip").cloned().unwrap_or_default();
            let port = params
                .get("port")
                .and_then(|port| port.parse::<u16>().ok())
                .unwrap_or(0);
            let enabled = params.get("enabled").map(String::as_str) == Some("true");
            if let Some(instances) = state.instances.get_mut(&service) {
                for instance in instances {
                    if instance.ip == ip && instance.port == port {
                        instance.enabled = Some(enabled);
                    }
                }
            }
            return json_response(200, json!({ "code": 0, "data": true }));
        }

        if path.ends_with("/admin/ns/service/list") || path.ends_with("/console/ns/service/list") {
            let mut state = self.state.lock().expect("状态锁");
            if state.unauthorized_service_list > 0 {
                state.unauthorized_service_list -= 1;
                let status = state.unauthorized_status;
                return json_response(status, json!({ "message": "expired" }));
            }
            let status = if path.contains("/admin/ns/") {
                state.admin_service_status
            } else {
                state.console_service_status
            };
            if status != 200 {
                return json_response(status, json!({ "message": "service list failed" }));
            }
            let items: Vec<Value> = state
                .services
                .iter()
                .map(|service| {
                    json!({
                        "name": service,
                        "groupName": state
                            .groups
                            .get(service)
                            .map(String::as_str)
                            .unwrap_or("DEFAULT_GROUP")
                    })
                })
                .collect();
            drop(state);
            return json_response(
                200,
                json!({ "code": 0, "data": { "pageItems": items, "totalCount": items.len() } }),
            );
        }

        if path.ends_with("/instance/list") {
            let mut state = self.state.lock().expect("状态锁");
            if state.unauthorized_instances > 0 {
                state.unauthorized_instances -= 1;
                let status = state.unauthorized_status;
                return json_response(status, json!({ "message": "expired" }));
            }
            let service = params.get("serviceName").cloned().unwrap_or_default();
            if state.fail_all_instances || state.fail_services.contains(&service) {
                return json_response(500, json!({ "message": "instance list failed" }));
            }
            let hosts: Vec<Value> = state
                .instances
                .get(&service)
                .map(|instances| instances.iter().map(Instance::to_json).collect())
                .unwrap_or_default();
            let data = match state.instance_shape {
                InstanceShape::PageItems => {
                    json!({ "pageItems": hosts, "totalCount": hosts.len() })
                }
                InstanceShape::Array => json!(hosts),
                InstanceShape::Hosts => json!({ "hosts": hosts }),
            };
            drop(state);
            return json_response(200, json!({ "code": 0, "data": data }));
        }

        json_response(404, json!({ "message": "not found" }))
    }
}

impl HttpStub for NacosStub {
    fn request(&self, request: HttpRequest) -> HttpResponse {
        self.requests
            .lock()
            .expect("请求记录锁")
            .push(request.clone());
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(active, Ordering::SeqCst);
        let delay = *self.delay.lock().expect("延迟锁");
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        let response = self.respond(&request);
        self.active.fetch_sub(1, Ordering::SeqCst);
        response
    }
}

fn json_response(status: u16, body: Value) -> HttpResponse {
    HttpResponse {
        ok: (200..300).contains(&status),
        status,
        headers: json!({}),
        json: body.clone(),
        text: body.to_string(),
    }
}

fn query_params(url: &str) -> BTreeMap<String, String> {
    let mut params = BTreeMap::new();
    if let Some((_, query)) = url.split_once('?') {
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            params.insert(percent_decode(key), percent_decode(value));
        }
    }
    params
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    Some(byte) => {
                        decoded.push(byte);
                        index += 3;
                    }
                    None => {
                        decoded.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn request_path(request: &HttpRequest) -> &str {
    let url = request.url.split('?').next().unwrap_or("");
    match url.find("://") {
        Some(scheme) => match url[scheme + 3..].find('/') {
            Some(slash) => &url[scheme + 3 + slash..],
            None => "/",
        },
        None => url,
    }
}

fn requests_ending_with<'a>(requests: &'a [HttpRequest], suffix: &str) -> Vec<&'a HttpRequest> {
    requests
        .iter()
        .filter(|request| request_path(request).ends_with(suffix))
        .collect()
}

// ---------------------------------------------------------------------------
// QuickJS 插件夹具：直接注入假 HTTP，按轮驱动 onPoll。
// ---------------------------------------------------------------------------

fn read_main_js() -> String {
    std::fs::read_to_string(nacos_dir().join("main.js")).expect("读取 main.js")
}

fn test_config(server: &str) -> Value {
    json!({
        "server": server,
        "username": "nacos",
        "password": "secret",
        "namespace": "",
        "cluster": "ShenZhen",
        "servicesFilter": "",
        "interval": 0
    })
}

fn spawn_plugin(
    stub: Arc<NacosStub>,
    config: Value,
    storage: Option<Arc<dyn StorageBackend>>,
) -> QuickJsPlugin {
    let mut spec = PluginSpec::new("nacos.monitor", read_main_js())
        .with_config(config)
        .with_poll_timeout(Duration::from_secs(10))
        .with_http(stub);
    if let Some(storage) = storage {
        spec = spec.with_storage(storage);
    }
    let plugin = QuickJsPlugin::spawn(spec).expect("启动 Nacos QuickJS 插件");
    recv_until(plugin.events(), Duration::from_secs(10), |event| {
        matches!(event, PluginEvent::Ready { .. })
    });
    plugin.start();
    recv_until(plugin.events(), Duration::from_secs(10), |event| {
        matches!(event, PluginEvent::Started)
    });
    plugin
}

fn poll_round(plugin: &QuickJsPlugin) -> Vec<PluginEvent> {
    plugin.poll();
    recv_until(plugin.events(), Duration::from_secs(15), |event| {
        matches!(
            event,
            PluginEvent::PollFinished { .. } | PluginEvent::Error(_)
        )
    })
}

fn recv_until(
    events: &crossbeam_channel::Receiver<PluginEvent>,
    timeout: Duration,
    mut stop: impl FnMut(&PluginEvent) -> bool,
) -> Vec<PluginEvent> {
    let start = Instant::now();
    let mut collected = Vec::new();
    loop {
        let remaining = timeout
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

fn notifications(events: &[PluginEvent]) -> Vec<&Notification> {
    events
        .iter()
        .filter_map(|event| match event {
            PluginEvent::Notification(notification) => Some(notification),
            _ => None,
        })
        .collect()
}

fn last_card(events: &[PluginEvent]) -> Option<&CardUpdate> {
    events.iter().rev().find_map(|event| match event {
        PluginEvent::Card(card) => Some(card),
        _ => None,
    })
}

fn error_message(events: &[PluginEvent]) -> Option<String> {
    events.iter().find_map(|event| match event {
        PluginEvent::Error(error) => Some(error.message.clone()),
        _ => None,
    })
}

fn invoke_action(plugin: &QuickJsPlugin, payload: Value) -> Vec<PluginEvent> {
    plugin.action(payload.to_string());
    recv_until(plugin.events(), Duration::from_secs(10), |event| {
        matches!(
            event,
            PluginEvent::ActionFinished { .. } | PluginEvent::Error(_)
        )
    })
}

fn action_result(events: &[PluginEvent]) -> Option<(bool, String)> {
    events.iter().find_map(|event| match event {
        PluginEvent::ActionResult { ok, message } => Some((*ok, message.clone())),
        _ => None,
    })
}

fn write_action(service: &str, ip: &str, port: u16, enable: bool) -> Value {
    json!({
        "service": service,
        "ip": ip,
        "port": port,
        "enable": enable,
        "cluster": "ShenZhen"
    })
}

#[derive(Default)]
struct MemoryStorage {
    data: Mutex<BTreeMap<String, String>>,
}

impl MemoryStorage {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn get(&self, key: &str) -> Option<String> {
        self.data.lock().expect("KV 锁").get(key).cloned()
    }
}

impl StorageBackend for MemoryStorage {
    fn load(&self) -> BTreeMap<String, String> {
        self.data.lock().expect("KV 锁").clone()
    }

    fn save(&self, storage: &BTreeMap<String, String>) -> Result<(), String> {
        *self.data.lock().expect("KV 锁") = storage.clone();
        Ok(())
    }
}

fn one_online_service(stub: &NacosStub, service: &str, ip: &str, port: u16) {
    stub.set_services([service]);
    stub.set_instances(service, vec![Instance::healthy(ip, port)]);
}

#[test]
fn baseline_round_is_silent_and_card_reports_online_instances() {
    let stub = NacosStub::new();
    stub.set_services(["order-service"]);
    stub.set_instances(
        "order-service",
        vec![
            Instance::healthy("10.0.0.1", 8080),
            Instance::disabled("10.0.0.2", 8080),
            Instance::unhealthy("10.0.0.3", 8080),
            Instance::defaults("10.0.0.4", 8080),
        ],
    );
    let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);

    let events = poll_round(&plugin);
    assert!(
        notifications(&events).is_empty(),
        "首轮基线应静默：{events:?}"
    );
    let card = last_card(&events).expect("基线轮也应更新卡片");
    assert_eq!(card.title, "Nacos 监控");
    assert_eq!(card.status, "warn");
    assert_eq!(card.items[0].label, "在线实例");
    assert_eq!(
        card.items[0].value, "2/4",
        "在线 = enabled && healthy，缺省视为 true"
    );
    assert_eq!(card.items[0].tone, "warn");
    assert_eq!(card.items[1].label, "服务");
    assert_eq!(card.items[1].value, "1");

    let requests = stub.requests();
    let logins = requests_ending_with(&requests, "/auth/user/login");
    assert_eq!(logins.len(), 1, "首轮登录一次");
    assert_eq!(logins[0].method, "POST");
    let form = logins[0].form.as_ref().expect("登录表单");
    assert_eq!(form["username"], json!("nacos"));
    assert_eq!(form["password"], json!("secret"));

    let lists = requests_ending_with(&requests, "/admin/ns/service/list");
    assert_eq!(lists.len(), 1);
    let query = query_params(&lists[0].url);
    assert_eq!(query["pageSize"], "500");
    assert_eq!(query["ignoreEmptyService"], "true");
    assert_eq!(query["pageNo"], "1");
    assert!(!query.contains_key("namespaceId"), "空命名空间不带参数");

    let instances = requests_ending_with(&requests, "/admin/ns/instance/list");
    assert_eq!(instances.len(), 1);
    let query = query_params(&instances[0].url);
    assert_eq!(query["serviceName"], "order-service");
    assert_eq!(query["groupName"], "DEFAULT_GROUP");
    assert_eq!(query["clusterName"], "ShenZhen");
    assert_eq!(query["pageNo"], "1");
    assert_eq!(query["pageSize"], "100");

    let events = poll_round(&plugin);
    assert!(notifications(&events).is_empty(), "无变化不提醒");
    plugin.shutdown();
}

#[test]
fn fanout_uses_batches_of_at_most_eight() {
    let stub = NacosStub::new();
    let services: Vec<String> = (0..10).map(|index| format!("svc-{index}")).collect();
    stub.set_services(services.clone());
    for (index, service) in services.iter().enumerate() {
        stub.set_instances(
            service,
            vec![Instance::healthy(&format!("10.0.0.{}", index + 1), 8080)],
        );
    }
    stub.set_delay(Duration::from_millis(15));
    let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);

    let events = poll_round(&plugin);
    assert!(notifications(&events).is_empty());
    let card = last_card(&events).expect("卡片");
    assert_eq!(card.items[0].value, "10/10");
    assert_eq!(card.status, "ok");

    let requests = stub.requests();
    assert_eq!(
        requests_ending_with(&requests, "/instance/list").len(),
        10,
        "十个服务各查询一次实例"
    );
    assert!(
        (2..=8).contains(&stub.max_active()),
        "实例查询应通过 batch 并发且每批不超过 8：max={}",
        stub.max_active()
    );
    plugin.shutdown();
}

#[test]
fn namespace_cluster_and_group_are_forwarded() {
    let stub = NacosStub::new();
    one_online_service(&stub, "order-service", "10.0.0.1", 8080);
    stub.set_group("order-service", "ORDER_GROUP");
    let mut config = test_config("http://nacos.test:8848");
    config["namespace"] = json!("dev");
    let plugin = spawn_plugin(stub.clone(), config, None);
    poll_round(&plugin);

    let requests = stub.requests();
    let list_query = query_params(&requests_ending_with(&requests, "/service/list")[0].url);
    assert_eq!(list_query["namespaceId"], "dev");
    let instance_query = query_params(&requests_ending_with(&requests, "/instance/list")[0].url);
    assert_eq!(instance_query["namespaceId"], "dev");
    assert_eq!(instance_query["clusterName"], "ShenZhen");
    assert_eq!(instance_query["groupName"], "ORDER_GROUP");
    plugin.shutdown();

    // 集群留空表示全部集群，不应带 clusterName 参数。
    let stub = NacosStub::new();
    one_online_service(&stub, "order-service", "10.0.0.1", 8080);
    let mut config = test_config("http://nacos.test:8848");
    config["cluster"] = json!("");
    let plugin = spawn_plugin(stub.clone(), config, None);
    poll_round(&plugin);
    let requests = stub.requests();
    let instance_query = query_params(&requests_ending_with(&requests, "/instance/list")[0].url);
    assert!(!instance_query.contains_key("clusterName"));
    plugin.shutdown();
}

#[test]
fn login_is_reused_within_token_ttl() {
    let stub = NacosStub::new();
    one_online_service(&stub, "order-service", "10.0.0.1", 8080);
    stub.set_token_ttl(1200);
    let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);
    poll_round(&plugin);
    poll_round(&plugin);
    assert_eq!(stub.login_count(), 1, "TTL 内不应重复登录");

    let requests = stub.requests();
    for request in requests
        .iter()
        .filter(|request| !request_path(request).ends_with("/auth/user/login"))
    {
        assert_eq!(request.headers["accessToken"], json!("token-1"));
        assert_eq!(request.headers["Authorization"], json!("Bearer token-1"));
    }
    plugin.shutdown();
}

#[test]
fn expired_token_ttl_triggers_relogin() {
    let stub = NacosStub::new();
    one_online_service(&stub, "order-service", "10.0.0.1", 8080);
    // 提前 60 秒重登：TTL=1 秒时令牌立即过期，每轮（服务列表 + 实例批量）
    // 都会重新登录；这里只验证 TTL 过期确实会重登，而非计数细节。
    stub.set_token_ttl(1);
    let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);
    poll_round(&plugin);
    let logins_after_first = stub.login_count();
    assert!(logins_after_first >= 2, "TTL 过期后每轮应重新登录");
    poll_round(&plugin);
    assert!(
        stub.login_count() > logins_after_first,
        "下一轮仍应重新登录"
    );
    let requests = stub.requests();
    let latest = stub.login_count();
    let last = requests
        .iter()
        .rev()
        .find(|request| !request_path(request).ends_with("/auth/user/login"))
        .expect("请求");
    assert_eq!(
        last.headers["accessToken"],
        json!(format!("token-{latest}")),
        "重登后应使用新 token"
    );
    plugin.shutdown();
}

#[test]
fn unauthorized_service_list_relogins_and_retries_once() {
    for status in [401, 403] {
        let stub = NacosStub::new();
        one_online_service(&stub, "order-service", "10.0.0.1", 8080);
        stub.set_unauthorized_status(status);
        stub.set_unauthorized_service_list(1);
        let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);
        let events = poll_round(&plugin);
        assert!(error_message(&events).is_none(), "{status}: {events:?}");
        assert_eq!(stub.login_count(), 2, "{status} 后应重登一次");
        let requests = stub.requests();
        let lists = requests_ending_with(&requests, "/service/list");
        assert_eq!(lists.len(), 2, "{status}: 服务列表应先拒绝再重试");
        assert_eq!(lists[1].headers["accessToken"], json!("token-2"));
        let card = last_card(&events).expect("重试成功后更新卡片");
        assert_eq!(card.items[0].value, "1/1");
        plugin.shutdown();
    }
}

#[test]
fn unauthorized_instance_batch_relogins_and_retries() {
    let stub = NacosStub::new();
    one_online_service(&stub, "order-service", "10.0.0.1", 8080);
    stub.set_unauthorized_instances(1);
    let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);
    let events = poll_round(&plugin);
    assert!(error_message(&events).is_none(), "{events:?}");
    assert_eq!(stub.login_count(), 2);
    let requests = stub.requests();
    assert_eq!(
        requests_ending_with(&requests, "/instance/list").len(),
        2,
        "实例批量请求应先 401 再重试"
    );
    plugin.shutdown();
}

#[test]
fn unauthorized_retries_are_capped_at_two() {
    let stub = NacosStub::new();
    one_online_service(&stub, "order-service", "10.0.0.1", 8080);
    stub.set_unauthorized_service_list(100);
    let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);
    let events = poll_round(&plugin);
    let message = error_message(&events).expect("持续 401 应上报失败");
    assert!(message.contains("HTTP 401"), "{message}");
    assert_eq!(stub.login_count(), 3, "首次登录 + 最多 2 次重登重试");
    assert_eq!(
        requests_ending_with(&stub.requests(), "/service/list").len(),
        3
    );
    assert!(last_card(&events).is_none(), "失败轮不更新卡片");
    plugin.shutdown();
}

#[test]
fn login_falls_back_to_nacos_v3_prefix() {
    let stub = NacosStub::new();
    one_online_service(&stub, "order-service", "10.0.0.1", 8080);
    stub.set_fail_plain_v3_login(true);
    let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);
    let events = poll_round(&plugin);
    assert!(error_message(&events).is_none(), "{events:?}");
    let requests = stub.requests();
    let logins = requests_ending_with(&requests, "/auth/user/login");
    assert_eq!(logins.len(), 2, "先试 /v3 再回退 /nacos/v3");
    assert!(request_path(logins[0]).ends_with("/v3/auth/user/login"));
    assert!(request_path(logins[1]).ends_with("/nacos/v3/auth/user/login"));
    let queries = requests_ending_with(&requests, "/service/list");
    assert!(
        request_path(queries[0]).starts_with("/nacos/v3/"),
        "登录成功后沿用回退前缀：{}",
        queries[0].url
    );
    plugin.shutdown();

    // server 自带 context path 时只尝试 {server}/v3，不重复拼 /nacos。
    let stub = NacosStub::new();
    one_online_service(&stub, "order-service", "10.0.0.1", 8080);
    let plugin = spawn_plugin(
        stub.clone(),
        test_config("http://nacos.test:8848/nacos"),
        None,
    );
    let events = poll_round(&plugin);
    assert!(error_message(&events).is_none(), "{events:?}");
    let requests = stub.requests();
    let logins = requests_ending_with(&requests, "/auth/user/login");
    assert_eq!(logins.len(), 1);
    assert_eq!(request_path(logins[0]), "/nacos/v3/auth/user/login");
    plugin.shutdown();
}

#[test]
fn admin_service_list_falls_back_to_console_prefix() {
    for admin_status in [404, 500] {
        let stub = NacosStub::new();
        one_online_service(&stub, "order-service", "10.0.0.1", 8080);
        stub.set_admin_service_status(admin_status);
        let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);
        let events = poll_round(&plugin);
        assert!(
            error_message(&events).is_none(),
            "{admin_status}: {events:?}"
        );
        let card = last_card(&events).expect("回退成功后更新卡片");
        assert_eq!(card.items[0].value, "1/1");

        let requests = stub.requests();
        let lists = requests_ending_with(&requests, "/service/list");
        assert_eq!(lists.len(), 2, "{admin_status}: admin 失败后回退一次");
        assert!(request_path(lists[0]).contains("/admin/ns/"));
        assert!(request_path(lists[1]).contains("/console/ns/"));
        let instances = requests_ending_with(&requests, "/instance/list");
        assert!(
            request_path(instances[0]).contains("/console/ns/"),
            "后续实例查询沿用 console 前缀"
        );

        // 下一轮直接走 console，不再尝试 admin。
        poll_round(&plugin);
        let requests = stub.requests();
        let lists = requests_ending_with(&requests, "/service/list");
        assert_eq!(lists.len(), 3, "{admin_status}: 只应在首轮回退一次");
        assert!(request_path(lists[2]).contains("/console/ns/"));
        plugin.shutdown();
    }
}

fn notification_with_key<'a>(
    notifications: &[&'a Notification],
    dedup_key: &str,
) -> &'a Notification {
    notifications
        .iter()
        .find(|notification| notification.dedup_key.as_deref() == Some(dedup_key))
        .copied()
        .unwrap_or_else(|| {
            panic!(
                "未找到 dedupKey={dedup_key} 的通知，实际：{:?}",
                notifications
                    .iter()
                    .map(|notification| notification.dedup_key.clone())
                    .collect::<Vec<_>>()
            )
        })
}

fn assert_console_action(notification: &Notification) {
    assert_eq!(notification.actions.len(), 1, "{notification:?}");
    assert_eq!(notification.actions[0].label, "打开控制台");
    assert_eq!(
        notification.actions[0].open_url.as_deref(),
        Some("http://nacos.test:8848")
    );
    assert!(notification.actions[0].action_id.is_none());
}

#[test]
fn services_filter_limits_fanout_with_wildcards() {
    let stub = NacosStub::new();
    stub.set_services(["order-service", "user-service", "pay-service"]);
    for service in ["order-service", "user-service", "pay-service"] {
        stub.set_instances(service, vec![Instance::healthy("10.0.0.1", 8080)]);
    }
    let mut config = test_config("http://nacos.test:8848");
    config["servicesFilter"] = json!("order*, user*");
    let plugin = spawn_plugin(stub.clone(), config, None);

    let events = poll_round(&plugin);
    assert!(error_message(&events).is_none(), "{events:?}");
    let card = last_card(&events).expect("卡片");
    assert_eq!(card.items[0].value, "2/2");
    assert_eq!(card.items[1].value, "2");

    let requests = stub.requests();
    let instances = requests_ending_with(&requests, "/instance/list");
    let mut names: Vec<String> = instances
        .iter()
        .map(|request| query_params(&request.url)["serviceName"].clone())
        .collect();
    names.sort();
    assert_eq!(names, ["order-service", "user-service"]);
    plugin.shutdown();
}

#[test]
fn instance_response_shapes_are_tolerated() {
    for shape in [
        InstanceShape::PageItems,
        InstanceShape::Array,
        InstanceShape::Hosts,
    ] {
        let stub = NacosStub::new();
        one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
        stub.set_instance_shape(shape);
        let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);
        let events = poll_round(&plugin);
        assert!(error_message(&events).is_none(), "{shape:?}: {events:?}");
        let card = last_card(&events).expect("卡片");
        assert_eq!(card.items[0].value, "1/1", "{shape:?}");
        plugin.shutdown();
    }
}

#[test]
fn partial_instance_failure_retains_previous_state_and_marks_card() {
    let stub = NacosStub::new();
    stub.set_services(["svc-a", "svc-b"]);
    stub.set_instances("svc-a", vec![Instance::healthy("10.0.0.1", 8080)]);
    stub.set_instances("svc-b", vec![Instance::healthy("10.0.0.2", 8080)]);
    let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);
    poll_round(&plugin);

    // svc-b 实例查询失败：保留上一轮状态，不误报消失。
    stub.fail_service("svc-b");
    stub.set_instances("svc-a", vec![Instance::unhealthy("10.0.0.1", 8080)]);
    let events = poll_round(&plugin);
    assert!(error_message(&events).is_none(), "{events:?}");
    let found = notifications(&events);
    assert_eq!(found.len(), 1, "只应提醒 svc-a 异常：{events:?}");
    assert_eq!(found[0].dedup_key.as_deref(), Some("svc-a:10.0.0.1:8080"));
    let card = last_card(&events).expect("降级轮仍更新卡片");
    assert_eq!(card.items[0].value, "1/2");
    assert_eq!(card.status, "warn");
    assert_eq!(card.items.len(), 3);
    assert_eq!(card.items[2].label, "采集异常");
    assert_eq!(card.items[2].value, "1 个服务");

    // 恢复采集且 svc-a 恢复在线：不应为 svc-b 补发「出现」。
    stub.set_fail_all_instances(false);
    stub.set_instances("svc-a", vec![Instance::healthy("10.0.0.1", 8080)]);
    let mut state = stub.state.lock().expect("状态锁");
    state.fail_services.clear();
    drop(state);
    let events = poll_round(&plugin);
    let found = notifications(&events);
    assert_eq!(found.len(), 1, "只提醒 svc-a 恢复：{events:?}");
    assert_eq!(found[0].title, "svc-a 10.0.0.1:8080 上线");
    let card = last_card(&events).expect("卡片");
    assert_eq!(card.items[0].value, "2/2");
    assert_eq!(card.status, "ok");
    assert_eq!(card.items.len(), 2, "恢复后不再显示采集异常");

    let events = poll_round(&plugin);
    assert!(notifications(&events).is_empty());
    plugin.shutdown();
}

#[test]
fn all_instance_failures_fail_the_round() {
    let stub = NacosStub::new();
    stub.set_services(["svc-a", "svc-b"]);
    stub.set_instances("svc-a", vec![Instance::healthy("10.0.0.1", 8080)]);
    stub.set_instances("svc-b", vec![Instance::healthy("10.0.0.2", 8080)]);
    let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);
    poll_round(&plugin);

    stub.set_fail_all_instances(true);
    let events = poll_round(&plugin);
    let message = error_message(&events).expect("全部实例查询失败应上报错误");
    assert!(message.contains("全部失败"), "{message}");
    assert!(last_card(&events).is_none(), "失败轮不更新卡片");
    let failures = notifications(&events);
    assert_eq!(failures.len(), 1, "失败提醒一次：{events:?}");
    assert_eq!(failures[0].title, "Nacos 采集失败");

    // 恢复后继续采集，不重复基线，并提醒一次恢复。
    stub.set_fail_all_instances(false);
    let events = poll_round(&plugin);
    assert!(error_message(&events).is_none(), "{events:?}");
    let recovered = notifications(&events);
    assert_eq!(recovered.len(), 1, "恢复提醒一次：{events:?}");
    assert_eq!(recovered[0].title, "Nacos 恢复");
    assert_eq!(last_card(&events).expect("卡片").items[0].value, "2/2");
    plugin.shutdown();
}

#[test]
fn empty_service_list_reports_previous_instances_as_disappeared() {
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);
    poll_round(&plugin);

    stub.set_services(Vec::<String>::new());
    let events = poll_round(&plugin);
    let found = notifications(&events);
    assert_eq!(found.len(), 1, "{events:?}");
    assert_eq!(found[0].title, "svc-a 10.0.0.1:8080 下线");
    assert_eq!(found[0].dedup_key.as_deref(), Some("svc-a:10.0.0.1:8080"));
    let card = last_card(&events).expect("卡片");
    assert_eq!(card.items[0].value, "0/0");
    assert_eq!(card.status, "ok");
    plugin.shutdown();
}

#[test]
fn immediate_polls_bypass_configured_interval() {
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    let mut config = test_config("http://nacos.test:8848");
    config["interval"] = json!(3600);
    let plugin = spawn_plugin(stub.clone(), config, None);

    let events = poll_round(&plugin);
    assert!(last_card(&events).is_some(), "首轮采集应发布卡片");
    let requests_after_first = stub.requests().len();

    // F5 / 写后刷新走宿主 poll_now：即使配置间隔是 1 小时，也必须立刻重新拉取。
    stub.set_instances("svc-a", vec![Instance::disabled("10.0.0.1", 8080)]);
    let events = poll_round(&plugin);
    let card = last_card(&events).expect("立即轮询应发布新卡片");
    assert_eq!(card.items[0].value, "0/1", "应立即看到服务端最新状态");
    assert!(
        stub.requests().len() > requests_after_first,
        "立即轮询必须重新发起请求"
    );
    plugin.shutdown();
}

#[test]
fn restart_rebuilds_baseline_silently_and_persists_state() {
    let storage = MemoryStorage::new();
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    let config = test_config("http://nacos.test:8848");

    let storage_trait: Arc<dyn StorageBackend> = storage.clone();
    let plugin = spawn_plugin(stub.clone(), config.clone(), Some(storage_trait));
    let events = poll_round(&plugin);
    assert!(notifications(&events).is_empty());
    assert_eq!(
        storage.get("initialized").as_deref(),
        Some("true"),
        "基线后应持久化 initialized"
    );
    let prev: Value =
        serde_json::from_str(&storage.get("prev").expect("prev 应写入 KV")).expect("prev JSON");
    assert!(prev.get("svc-a:10.0.0.1:8080").is_some(), "{prev}");
    plugin.shutdown();

    // 应用重启期间实例发生替换：首轮仍只建基线，不补发出现/消失。
    stub.set_instances("svc-a", vec![Instance::healthy("10.0.0.9", 8080)]);
    let storage_trait: Arc<dyn StorageBackend> = storage.clone();
    let plugin = spawn_plugin(stub.clone(), config, Some(storage_trait));
    let events = poll_round(&plugin);
    assert!(
        notifications(&events).is_empty(),
        "重启后的首轮必须静默重建基线：{events:?}"
    );
    let card = last_card(&events).expect("重启后仍更新卡片");
    assert_eq!(card.items[0].value, "1/1");

    let prev: Value =
        serde_json::from_str(&storage.get("prev").expect("prev 应更新")).expect("prev JSON");
    assert!(prev.get("svc-a:10.0.0.9:8080").is_some(), "{prev}");
    assert!(prev.get("svc-a:10.0.0.1:8080").is_none(), "{prev}");

    let events = poll_round(&plugin);
    assert!(notifications(&events).is_empty());
    plugin.shutdown();
}

#[test]
fn instance_alias_changes_notification_title_and_keeps_endpoint_body() {
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    let mut config = test_config("http://nacos.test:8848");
    config["instanceAliases"] = json!("10.0.0.1=订单主节点");
    let plugin = spawn_plugin(stub.clone(), config, None);
    poll_round(&plugin);

    stub.set_instances("svc-a", vec![Instance::unhealthy("10.0.0.1", 8080)]);
    let events = poll_round(&plugin);
    let found = notifications(&events);
    assert_eq!(found.len(), 1, "{events:?}");
    assert_eq!(found[0].title, "svc-a 订单主节点 下线");
    assert_eq!(found[0].body, "10.0.0.1:8080");
    assert_eq!(found[0].severity, "warn");
    assert_console_action(found[0]);

    stub.set_instances("svc-a", vec![Instance::healthy("10.0.0.1", 8080)]);
    let events = poll_round(&plugin);
    let found = notifications(&events);
    assert_eq!(found.len(), 1, "{events:?}");
    assert_eq!(found[0].title, "svc-a 订单主节点 上线");
    assert_eq!(found[0].body, "10.0.0.1:8080");
    assert_eq!(found[0].severity, "info");
    plugin.shutdown();
}

#[test]
fn missing_instance_alias_falls_back_to_service_and_endpoint_in_title() {
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);
    poll_round(&plugin);

    stub.set_instances("svc-a", vec![Instance::disabled("10.0.0.1", 8080)]);
    let events = poll_round(&plugin);
    let found = notifications(&events);
    assert_eq!(found.len(), 1, "{events:?}");
    assert_eq!(found[0].title, "svc-a 10.0.0.1:8080 下线");
    assert_eq!(found[0].body, "10.0.0.1:8080");
    plugin.shutdown();
}

#[test]
fn instance_alias_text_ignores_blank_comment_and_invalid_lines() {
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    let mut config = test_config("http://nacos.test:8848");
    config["instanceAliases"] = json!(
        "# 实例备注\n\n10.0.0.1=旧备注\n  \n\
         10.0.0.1=订单主节点\n无效行\n10.0.0.9=未命中\n"
    );
    let plugin = spawn_plugin(stub.clone(), config, None);
    poll_round(&plugin);

    stub.set_instances("svc-a", vec![Instance::unhealthy("10.0.0.1", 8080)]);
    let events = poll_round(&plugin);
    let found = notifications(&events);
    assert_eq!(found.len(), 1, "{events:?}");
    assert_eq!(
        found[0].title, "svc-a 订单主节点 下线",
        "空行/注释/无效行忽略，重复配置后者覆盖"
    );
    plugin.shutdown();
}

#[test]
fn config_change_restart_keeps_scanned_baseline_and_applies_new_alias() {
    let storage = MemoryStorage::new();
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);

    let storage_trait: Arc<dyn StorageBackend> = storage.clone();
    let plugin = spawn_plugin(
        stub.clone(),
        test_config("http://nacos.test:8848"),
        Some(storage_trait),
    );
    let events = poll_round(&plugin);
    assert!(notifications(&events).is_empty(), "首轮基线静默");
    plugin.shutdown();

    // 备注名配置变更后运行时重建：沿用 state.json 中的实例基线，首轮仍静默。
    let mut config = test_config("http://nacos.test:8848");
    config["instanceAliases"] = json!("10.0.0.1=订单主节点");
    let storage_trait: Arc<dyn StorageBackend> = storage.clone();
    let plugin = spawn_plugin(stub.clone(), config, Some(storage_trait));
    let events = poll_round(&plugin);
    assert!(
        notifications(&events).is_empty(),
        "配置变更重启不得把已扫描实例误报为出现：{events:?}"
    );
    assert_eq!(
        last_card(&events).expect("重启后仍更新卡片").items[0].value,
        "1/1"
    );

    stub.set_instances("svc-a", vec![Instance::unhealthy("10.0.0.1", 8080)]);
    let events = poll_round(&plugin);
    let found = notifications(&events);
    assert_eq!(found.len(), 1, "{events:?}");
    assert_eq!(found[0].title, "svc-a 订单主节点 下线");
    assert_eq!(found[0].body, "10.0.0.1:8080");
    plugin.shutdown();
}

#[test]
fn edge_alerts_fire_once_for_appearance_flip_and_disappearance() {
    let stub = NacosStub::new();
    stub.set_services(["svc-a", "svc-b"]);
    stub.set_instances(
        "svc-a",
        vec![
            Instance::healthy("10.0.0.1", 8080),
            Instance::healthy("10.0.0.2", 8080),
        ],
    );
    stub.set_instances("svc-b", vec![Instance::healthy("10.0.0.3", 8080)]);
    let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);

    let events = poll_round(&plugin);
    assert!(notifications(&events).is_empty(), "首轮静默");

    // 出现一个新实例、一个实例变为不健康、svc-b 从服务列表消失。
    stub.set_services(["svc-a"]);
    stub.set_instances(
        "svc-a",
        vec![
            Instance::healthy("10.0.0.1", 8080),
            Instance::unhealthy("10.0.0.2", 8080),
            Instance::healthy("10.0.0.4", 8080),
        ],
    );
    let events = poll_round(&plugin);
    let found = notifications(&events);
    assert_eq!(found.len(), 3, "出现/翻转/消失各一条：{events:?}");

    let appeared = notification_with_key(&found, "svc-a:10.0.0.4:8080");
    assert_eq!(appeared.severity, "info");
    assert_eq!(appeared.title, "svc-a 10.0.0.4:8080 上线");
    assert_eq!(appeared.body, "10.0.0.4:8080");
    assert_console_action(appeared);

    let abnormal = notification_with_key(&found, "svc-a:10.0.0.2:8080");
    assert_eq!(abnormal.severity, "warn");
    assert_eq!(abnormal.title, "svc-a 10.0.0.2:8080 下线");
    assert_eq!(abnormal.body, "10.0.0.2:8080");

    let disappeared = notification_with_key(&found, "svc-b:10.0.0.3:8080");
    assert_eq!(disappeared.severity, "warn");
    assert_eq!(disappeared.title, "svc-b 10.0.0.3:8080 下线");
    assert_eq!(disappeared.body, "10.0.0.3:8080");

    let card = last_card(&events).expect("卡片");
    assert_eq!(card.items[0].value, "2/3");
    assert_eq!(card.status, "warn");

    // 同一状态不重复提醒。
    let events = poll_round(&plugin);
    assert!(
        notifications(&events).is_empty(),
        "边沿只提醒一次：{events:?}"
    );

    // 恢复 + 新出现的实例当前离线（仍按「出现」提醒）。
    stub.set_services(["svc-a", "svc-c"]);
    stub.set_instances(
        "svc-a",
        vec![
            Instance::healthy("10.0.0.1", 8080),
            Instance::healthy("10.0.0.2", 8080),
            Instance::healthy("10.0.0.4", 8080),
        ],
    );
    stub.set_instances("svc-c", vec![Instance::disabled("10.0.0.5", 8080)]);
    let events = poll_round(&plugin);
    let found = notifications(&events);
    assert_eq!(found.len(), 2, "恢复 + 离线新实例：{events:?}");

    let recovered = notification_with_key(&found, "svc-a:10.0.0.2:8080");
    assert_eq!(recovered.severity, "info");
    assert_eq!(recovered.title, "svc-a 10.0.0.2:8080 上线");
    assert_eq!(recovered.body, "10.0.0.2:8080");
    assert_console_action(recovered);

    let appeared_offline = notification_with_key(&found, "svc-c:10.0.0.5:8080");
    assert_eq!(appeared_offline.severity, "info");
    assert_eq!(appeared_offline.title, "svc-c 10.0.0.5:8080 下线");
    assert_eq!(appeared_offline.body, "10.0.0.5:8080");

    let card = last_card(&events).expect("卡片");
    assert_eq!(card.items[0].value, "3/4");

    let events = poll_round(&plugin);
    assert!(notifications(&events).is_empty());
    plugin.shutdown();
}

#[test]
fn allow_write_disabled_rejects_the_action_without_any_write_request() {
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    let plugin = spawn_plugin(stub.clone(), test_config("http://nacos.test:8848"), None);
    poll_round(&plugin);

    let events = invoke_action(&plugin, write_action("svc-a", "10.0.0.1", 8080, false));
    let (ok, message) = action_result(&events).expect("应回传动作结果");
    assert!(!ok);
    assert!(message.contains("未开启"), "{message}");
    assert_eq!(stub.write_calls(), 0, "默认关闭时不得发出写请求");
    assert!(
        requests_ending_with(&stub.requests(), "/console/ns/instance").is_empty(),
        "不得请求实例更新接口"
    );
    plugin.shutdown();
}

#[test]
fn confirm_write_uses_console_put_and_refreshes_the_card() {
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    stub.set_group("svc-a", "ORDER_GROUP");
    let mut config = test_config("http://nacos.test:8848");
    config["allowWrite"] = json!(true);
    config["namespace"] = json!("dev");
    let plugin = spawn_plugin(stub.clone(), config, None);
    poll_round(&plugin);

    let events = invoke_action(&plugin, write_action("svc-a", "10.0.0.1", 8080, false));
    let (ok, message) = action_result(&events).expect("应回传动作结果");
    assert!(ok, "{message}");
    assert!(message.contains("下线"), "{message}");

    let requests = stub.requests();
    let writes = requests_ending_with(&requests, "/console/ns/instance");
    assert_eq!(writes.len(), 1, "确认后只发一次写请求");
    assert_eq!(writes[0].method, "PUT");
    let query = query_params(&writes[0].url);
    assert_eq!(query["serviceName"], "svc-a");
    assert_eq!(query["ip"], "10.0.0.1");
    assert_eq!(query["port"], "8080");
    assert_eq!(query["enabled"], "false");
    assert_eq!(query["namespaceId"], "dev");
    assert_eq!(query["groupName"], "ORDER_GROUP");
    assert_eq!(query["clusterName"], "ShenZhen");
    assert_eq!(stub.write_calls(), 1);

    let infos = notifications(&events);
    assert_eq!(infos.len(), 1, "成功操作应写入一条通知历史：{events:?}");
    assert_eq!(infos[0].severity, "info");
    assert_eq!(infos[0].title, "svc-a 10.0.0.1:8080 下线");
    assert_eq!(infos[0].body, "10.0.0.1:8080");
    assert_console_action(infos[0]);

    let card = last_card(&events).expect("成功后应刷新卡片");
    assert_eq!(card.items[0].value, "0/1");
    assert_eq!(card.status, "warn");

    plugin.shutdown();
}

#[test]
fn write_403_shows_permission_hint_without_admin_fallback_or_retry() {
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    stub.set_write_status(403);
    let mut config = test_config("http://nacos.test:8848");
    config["allowWrite"] = json!(true);
    let plugin = spawn_plugin(stub.clone(), config, None);
    poll_round(&plugin);

    let events = invoke_action(&plugin, write_action("svc-a", "10.0.0.1", 8080, false));
    let (ok, message) = action_result(&events).expect("应回传动作结果");
    assert!(!ok);
    assert!(message.contains("403"), "{message}");
    assert!(message.contains("权限"), "{message}");
    assert_eq!(stub.write_calls(), 1, "403 不得自动重试");
    let write_requests: Vec<HttpRequest> = stub
        .requests()
        .into_iter()
        .filter(|request| {
            request.method.eq_ignore_ascii_case("PUT") && request.url.contains("/instance")
        })
        .collect();
    assert_eq!(write_requests.len(), 1, "403 只应尝试一次写请求");
    assert!(
        write_requests
            .iter()
            .all(|request| !request.url.contains("/admin/ns/instance")),
        "403 不得降级到 admin 路径"
    );

    let warn = notifications(&events);
    assert_eq!(warn.len(), 1, "失败应写一条警告通知：{events:?}");
    assert_eq!(warn[0].severity, "warn");
    assert_eq!(warn[0].title, "Nacos 操作失败");
    assert!(warn[0].body.contains("403"), "{}", warn[0].body);
    assert!(warn[0].body.contains("权限"), "{}", warn[0].body);

    let log = events.iter().find_map(|event| match event {
        PluginEvent::Log { level, message } if level == "warn" => Some(message.clone()),
        _ => None,
    });
    let log = log.expect("失败应写插件日志");
    assert!(
        log.contains("失败") && log.contains("10.0.0.1:8080"),
        "{log}"
    );

    assert!(last_card(&events).is_none(), "失败轮不刷新卡片");
    plugin.shutdown();
}

#[test]
fn write_failure_is_not_retried_and_only_warns_once() {
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    stub.set_write_status(500);
    let mut config = test_config("http://nacos.test:8848");
    config["allowWrite"] = json!(true);
    let plugin = spawn_plugin(stub.clone(), config, None);
    poll_round(&plugin);

    let events = invoke_action(&plugin, write_action("svc-a", "10.0.0.1", 8080, true));
    let (ok, message) = action_result(&events).expect("应回传动作结果");
    assert!(!ok);
    assert!(message.contains("500"), "{message}");
    assert_eq!(stub.write_calls(), 1, "失败后不得自动重试");
    assert_eq!(notifications(&events).len(), 1);
    plugin.shutdown();
}

// ---------------------------------------------------------------------------
// 管理器集成：真实安装/配置/调度链路，验证动态主机白名单与退避恢复。
// ---------------------------------------------------------------------------

struct StubTransport {
    stub: Arc<NacosStub>,
}

impl HttpTransport for StubTransport {
    fn send(&self, request: &HostHttpRequest) -> Result<HostHttpResponse, HttpError> {
        let headers = serde_json::to_value(&request.headers).unwrap_or(Value::Null);
        let form = request
            .form
            .as_ref()
            .map(|form| serde_json::to_value(form).unwrap_or(Value::Null));
        let response = self.stub.request(HttpRequest {
            method: request.method.clone(),
            url: request.url.clone(),
            headers,
            form,
            json: request.json.clone(),
            timeout: Some(request.timeout.as_secs()),
        });
        Ok(HostHttpResponse {
            status: response.status,
            headers: BTreeMap::new(),
            body: response.text,
        })
    }
}

fn write_nacos_config(store: &PluginStore, server: &str, extra: Value) {
    let mut values = json!({
        "server": server,
        "username": "nacos",
        "namespace": "",
        "cluster": "ShenZhen",
        "servicesFilter": "",
        "interval": 0
    });
    if let Some(extra) = extra.as_object() {
        for (key, value) in extra {
            values[key] = value.clone();
        }
    }
    std::fs::write(
        store.config_file("nacos.monitor"),
        json!({ "version": 1, "values": values }).to_string(),
    )
    .expect("写入 Nacos 插件配置");
}

fn spawn_nacos_runtime(dir: &TempDir, stub: Arc<NacosStub>) -> QuickJsRuntime {
    spawn_nacos_runtime_with(dir, stub, json!({}))
}

fn spawn_nacos_runtime_with(dir: &TempDir, stub: Arc<NacosStub>, extra: Value) -> QuickJsRuntime {
    let store = PluginStore::new(dir.path().join("plugins"));
    store.install_from_dir(&nacos_dir()).expect("安装 Nacos 包");
    write_nacos_config(&store, "http://nacos.example.test:8848", extra);
    QuickJsRuntime::spawn_with(
        store,
        dir.path().join("secrets.bin"),
        QuickJsRuntimeOptions {
            transport: Arc::new(StubTransport { stub }),
            interval_override: Some(Duration::from_millis(150)),
            backoff_cap: Duration::from_millis(400),
            ..Default::default()
        },
    )
}

fn wait_runtime_event(
    runtime: &QuickJsRuntime,
    timeout: Duration,
    mut predicate: impl FnMut(&RuntimeEvent) -> bool,
) -> Vec<RuntimeEvent> {
    let start = Instant::now();
    let mut collected = Vec::new();
    loop {
        let remaining = timeout
            .checked_sub(start.elapsed())
            .unwrap_or_else(|| panic!("等待管理器事件超时，已收到：{collected:?}"));
        match runtime.recv_event_timeout(remaining) {
            Some(event) => {
                let done = predicate(&event);
                collected.push(event);
                if done {
                    return collected;
                }
            }
            None => panic!("等待管理器事件超时，已收到：{collected:?}"),
        }
    }
}

#[test]
fn manager_runs_nacos_pack_with_dynamic_host_and_edge_alerts() {
    let dir = TempDir::new("nacos-manager-run");
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    let mut runtime = spawn_nacos_runtime(&dir, stub.clone());

    let events = wait_runtime_event(&runtime, Duration::from_secs(10), |event| {
        matches!(event, RuntimeEvent::Card { .. })
    });
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, RuntimeEvent::Notification(_))),
        "管理器链路首轮同样基线静默：{events:?}"
    );
    let card = events
        .iter()
        .find_map(|event| match event {
            RuntimeEvent::Card { card, .. } => Some(card),
            _ => None,
        })
        .expect("卡片事件");
    assert_eq!(card.title, "Nacos 监控");
    assert_eq!(card.items[0].value, "1/1");
    assert_eq!(card.status, super::card::Tone::Ok);
    // 明细卡：服务 → 实例（含端口/在线/健康），并带控制台链接。
    assert_eq!(card.services.len(), 1, "应发布服务明细：{card:?}");
    let service = &card.services[0];
    assert_eq!(service.name, "svc-a");
    assert_eq!(service.port, "8080");
    assert_eq!((service.online, service.total), (1, 1));
    assert_eq!(service.instances.len(), 1);
    assert_eq!(service.instances[0].name, "10.0.0.1:8080");
    assert!(service.instances[0].online && service.instances[0].healthy);
    assert_eq!(
        card.link.as_deref(),
        Some("http://nacos.example.test:8848"),
        "卡片应带控制台链接"
    );

    let requests = stub.requests();
    assert!(!requests.is_empty());
    assert!(
        requests
            .iter()
            .all(|request| request.url.starts_with("http://nacos.example.test:8848/")),
        "配置派生的动态主机应被白名单放行"
    );
    assert!(
        requests
            .iter()
            .any(|request| request.method == "POST" && request.url.contains("/auth/user/login")),
        "登录请求应到达假 Nacos"
    );

    // 翻转在线→离线：管理器应发布 warn 通知并保留打开控制台动作。
    stub.set_instances("svc-a", vec![Instance::unhealthy("10.0.0.1", 8080)]);
    let events = wait_runtime_event(&runtime, Duration::from_secs(10), |event| {
        matches!(
            event,
            RuntimeEvent::Notification(notification)
                if notification.severity == Severity::Warning
        )
    });
    let notification = events
        .iter()
        .find_map(|event| match event {
            RuntimeEvent::Notification(notification)
                if notification.severity == Severity::Warning =>
            {
                Some(notification)
            }
            _ => None,
        })
        .expect("异常通知");
    assert_eq!(notification.source, "nacos.monitor");
    assert_eq!(notification.title, "svc-a 10.0.0.1:8080 下线");
    assert_eq!(notification.body, "10.0.0.1:8080");
    assert_eq!(
        notification.dedup_key.as_deref(),
        Some("svc-a:10.0.0.1:8080")
    );
    assert_eq!(notification.actions.len(), 1);
    assert_eq!(notification.actions[0].label, "打开控制台");
    assert_eq!(
        notification.actions[0].url,
        "http://nacos.example.test:8848"
    );

    // 恢复：提醒级通知。
    stub.set_instances("svc-a", vec![Instance::healthy("10.0.0.1", 8080)]);
    let events = wait_runtime_event(&runtime, Duration::from_secs(10), |event| {
        matches!(
            event,
            RuntimeEvent::Notification(notification)
                if notification.severity == Severity::Reminder
        )
    });
    let notification = events
        .iter()
        .find_map(|event| match event {
            RuntimeEvent::Notification(notification)
                if notification.severity == Severity::Reminder =>
            {
                Some(notification)
            }
            _ => None,
        })
        .expect("恢复通知");
    assert_eq!(notification.title, "svc-a 10.0.0.1:8080 上线");
    assert_eq!(notification.body, "10.0.0.1:8080");

    runtime.shutdown();
}

#[test]
fn manager_dispatches_instance_write_action_and_reports_result() {
    let dir = TempDir::new("nacos-manager-write");
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    let mut runtime = spawn_nacos_runtime_with(&dir, stub.clone(), json!({ "allowWrite": true }));

    // 先等首轮卡片，确保插件已完成登录与基线扫描。
    let _ = wait_runtime_event(&runtime, Duration::from_secs(10), |event| {
        matches!(event, RuntimeEvent::Card { .. })
    });

    runtime.invoke_action(
        "nacos.monitor",
        write_action("svc-a", "10.0.0.1", 8080, false).to_string(),
    );
    let events = wait_runtime_event(&runtime, Duration::from_secs(10), |event| {
        matches!(event, RuntimeEvent::ActionResult { .. })
    });
    let (ok, message) = events
        .iter()
        .find_map(|event| match event {
            RuntimeEvent::ActionResult { ok, message, .. } => Some((*ok, message.clone())),
            _ => None,
        })
        .expect("管理器应回传动作结果");
    assert!(ok, "{message}");
    assert_eq!(stub.write_calls(), 1, "管理器通道应把动作投递给插件");

    let events = wait_runtime_event(&runtime, Duration::from_secs(10), |event| {
        matches!(event, RuntimeEvent::Card { .. })
    });
    let card = events
        .iter()
        .rev()
        .find_map(|event| match event {
            RuntimeEvent::Card { card, .. } => Some(card),
            _ => None,
        })
        .expect("写操作后应刷新卡片");
    assert_eq!(card.items[0].value, "0/1");

    runtime.shutdown();
}

#[test]
fn manager_backs_off_when_nacos_login_fails_then_recovers() {
    let dir = TempDir::new("nacos-manager-backoff");
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    stub.set_login_ok(false);
    let mut runtime = spawn_nacos_runtime(&dir, stub.clone());

    let mut failures = 0;
    let events = wait_runtime_event(&runtime, Duration::from_secs(10), |event| {
        if matches!(
            event,
            RuntimeEvent::Status {
                last_error: Some(_),
                ..
            }
        ) {
            failures += 1;
        }
        failures >= 2
    });
    let last_error = events
        .iter()
        .rev()
        .find_map(|event| match event {
            RuntimeEvent::Status {
                plugin_id,
                last_error: Some(error),
                ..
            } if plugin_id == "nacos.monitor" => Some(error.clone()),
            _ => None,
        })
        .expect("失败状态");
    assert!(last_error.contains("登录失败"), "{last_error}");
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, RuntimeEvent::Card { .. })),
        "登录失败不应产生卡片"
    );
    assert!(
        stub.login_count() >= 2,
        "管理器应在退避后自动重试登录：{}",
        stub.login_count()
    );

    // 恢复后由退避重试自动拉起，发布卡片并清除错误状态。
    stub.set_login_ok(true);
    let events = wait_runtime_event(&runtime, Duration::from_secs(10), |event| {
        matches!(event, RuntimeEvent::Card { .. })
    });
    let card = events
        .iter()
        .find_map(|event| match event {
            RuntimeEvent::Card { card, .. } => Some(card),
            _ => None,
        })
        .expect("恢复后的卡片");
    assert_eq!(card.items[0].value, "1/1");

    let events = wait_runtime_event(&runtime, Duration::from_secs(10), |event| {
        matches!(
            event,
            RuntimeEvent::Status {
                plugin_id,
                last_error: None,
                ..
            } if plugin_id == "nacos.monitor"
        )
    });
    assert!(events.iter().any(|event| matches!(
        event,
        RuntimeEvent::Status {
            plugin_id,
            last_error: None,
            ..
        } if plugin_id == "nacos.monitor"
    )));

    runtime.shutdown();
}

#[test]
fn enable_write_aligns_baseline_and_suppresses_healthy_recovery_repeat_alert() {
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    let mut config = test_config("http://nacos.test:8848");
    config["allowWrite"] = json!(true);
    let plugin = spawn_plugin(stub.clone(), config, None);
    poll_round(&plugin);

    // 写后立即刷新仍采到 enabled=true、healthy=false：Nacos 心跳尚未恢复。
    stub.set_instances("svc-a", vec![Instance::unhealthy("10.0.0.1", 8080)]);
    let events = invoke_action(&plugin, write_action("svc-a", "10.0.0.1", 8080, true));
    let (ok, message) = action_result(&events).expect("应回传动作结果");
    assert!(ok, "{message}");
    assert_eq!(
        notifications(&events).len(),
        1,
        "只应有一条操作留痕通知：{events:?}"
    );
    assert_eq!(notifications(&events)[0].title, "svc-a 10.0.0.1:8080 上线");

    // 基线已对齐为在线，卡片不得显示「已操作却仍离线」的中间态。
    let card = last_card(&events).expect("写后应刷新卡片");
    assert_eq!(card.items[0].value, "1/1");
    assert_eq!(card.status, "ok");

    // 30 秒后 healthy 恢复，轮询不得再补弹一次上线。
    stub.set_instances("svc-a", vec![Instance::healthy("10.0.0.1", 8080)]);
    let events = poll_round(&plugin);
    assert!(
        notifications(&events).is_empty(),
        "healthy 恢复不得补弹上线：{events:?}"
    );
    let card = last_card(&events).expect("轮询卡片");
    assert_eq!(card.items[0].value, "1/1");

    plugin.shutdown();
}

#[test]
fn disable_write_keeps_baseline_offline_without_repeat_alert() {
    let stub = NacosStub::new();
    one_online_service(&stub, "svc-a", "10.0.0.1", 8080);
    let mut config = test_config("http://nacos.test:8848");
    config["allowWrite"] = json!(true);
    let plugin = spawn_plugin(stub.clone(), config, None);
    poll_round(&plugin);

    stub.set_instances("svc-a", vec![Instance::disabled("10.0.0.1", 8080)]);
    let events = invoke_action(&plugin, write_action("svc-a", "10.0.0.1", 8080, false));
    assert!(action_result(&events).expect("动作结果").0);
    assert_eq!(
        notifications(&events).len(),
        1,
        "仅一条下线留痕：{events:?}"
    );
    let card = last_card(&events).expect("写后卡片");
    assert_eq!(card.items[0].value, "0/1");
    assert_eq!(card.status, "warn");

    // 连续上下线：先下线再上线，只有两条操作气泡。
    stub.set_instances("svc-a", vec![Instance::unhealthy("10.0.0.1", 8080)]);
    let events = invoke_action(&plugin, write_action("svc-a", "10.0.0.1", 8080, true));
    assert!(action_result(&events).expect("动作结果").0);
    assert_eq!(
        notifications(&events).len(),
        1,
        "上线只应留痕一次：{events:?}"
    );

    plugin.shutdown();
}
