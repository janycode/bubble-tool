//! 官方 Jenkins QuickJS 包夹具测试（#24）。
//!
//! 直接读取 `plugins/official/jenkins.monitor/` 的真实 manifest 与 main.js，
//! 用假 HTTP stub 注入 Jenkins 响应，覆盖递归发现/缓存、构建开始/结束事件、
//! commit 去重、首轮基线静默、失败恢复与 Basic Auth。测试不触网。

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossbeam_channel::Receiver;
use serde_json::{json, Value};

use super::{
    CardUpdate, HttpRequest, HttpResponse, HttpStub, Notification, PluginErrorKind, PluginEvent,
    PluginSpec, QuickJsPlugin, StorageBackend,
};
use crate::core::plugins::install::PluginStore;
use crate::core::plugins::manifest::{ConfigFieldType, Manifest, PluginKind};
use crate::core::plugins::seed::{self, DEFAULT_ENABLED};
use crate::test_support::TempDir;

fn package_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("plugins")
        .join("official")
        .join("jenkins.monitor")
}

fn official_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("plugins")
        .join("official")
}

fn manifest() -> Manifest {
    Manifest::from_package_dir(&package_dir()).expect("Jenkins 包 manifest 应可加载")
}

fn config(server: &str) -> Value {
    json!({
        "server": server,
        "username": "bot",
        "apiToken": "token",
        "jobsFilter": ""
    })
}

fn response(status: u16, body: Value) -> HttpResponse {
    HttpResponse {
        ok: (200..300).contains(&status),
        status,
        headers: json!({}),
        json: body,
        text: String::new(),
    }
}

/// 带响应文本的成功响应，用于 crumb 端点。
fn text_response(status: u16, text: &str) -> HttpResponse {
    HttpResponse {
        ok: (200..300).contains(&status),
        status,
        headers: json!({}),
        json: Value::Null,
        text: text.to_owned(),
    }
}

/// 带 Set-Cookie 的成功响应，用于模拟 Jenkins 给 crumb 请求下发会话 cookie。
fn crumb_response(status: u16, text: &str, set_cookie: &str) -> HttpResponse {
    HttpResponse {
        ok: (200..300).contains(&status),
        status,
        headers: json!({ "set-cookie": set_cookie }),
        json: Value::Null,
        text: text.to_owned(),
    }
}

fn failed_response(status: u16, text: &str) -> HttpResponse {
    HttpResponse {
        ok: false,
        status,
        headers: json!({}),
        json: Value::Null,
        text: text.to_owned(),
    }
}

struct ContainerRoute {
    queue: VecDeque<HttpResponse>,
    repeat: Option<HttpResponse>,
}

/// 按 URL 路由的假 Jenkins：容器发现按路径查表，lastBuild 按 Job 队列出队，
/// 快捷触发与中止按 POST 路径查表。
#[derive(Default)]
struct JenkinsHttp {
    requests: Mutex<Vec<HttpRequest>>,
    containers: Mutex<BTreeMap<String, ContainerRoute>>,
    builds: Mutex<BTreeMap<String, VecDeque<HttpResponse>>>,
    posts: Mutex<BTreeMap<String, VecDeque<HttpResponse>>>,
}

impl JenkinsHttp {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn container(&self, url: &str, body: Value) {
        self.containers.lock().expect("容器响应锁").insert(
            format!("{}/api/json", url.trim_end_matches('/')),
            ContainerRoute {
                queue: VecDeque::new(),
                repeat: Some(response(200, body)),
            },
        );
    }

    /// 按轮次出队，队尾作为后续的固定响应。
    fn container_sequence(&self, url: &str, responses: Vec<HttpResponse>) {
        let repeat = responses.last().cloned();
        self.containers.lock().expect("容器响应锁").insert(
            format!("{}/api/json", url.trim_end_matches('/')),
            ContainerRoute {
                queue: responses.into(),
                repeat,
            },
        );
    }

    fn builds(&self, job_url: &str, responses: Vec<HttpResponse>) {
        self.builds
            .lock()
            .expect("构建响应锁")
            .insert(job_url.trim_end_matches('/').to_owned(), responses.into());
    }

    /// 注册 POST 路径的响应队列。
    fn post(&self, path: &str, responses: Vec<HttpResponse>) {
        self.posts
            .lock()
            .expect("动作响应锁")
            .insert(path.trim_end_matches('/').to_owned(), responses.into());
    }

    /// 注册 GET 路径的固定响应，用于 crumb / nextBuildNumber 探针。
    fn get(&self, path: &str, response: HttpResponse) {
        self.containers.lock().expect("容器响应锁").insert(
            path.trim_end_matches('/').to_owned(),
            ContainerRoute {
                queue: VecDeque::new(),
                repeat: Some(response),
            },
        );
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().expect("请求记录锁").clone()
    }

    fn discovery_requests(&self) -> Vec<HttpRequest> {
        self.requests()
            .into_iter()
            .filter(|request| request.url.contains("tree=jobs"))
            .collect()
    }

    fn build_requests(&self) -> Vec<HttpRequest> {
        self.requests()
            .into_iter()
            .filter(|request| request.url.contains("/lastBuild/api/json"))
            .collect()
    }

    fn post_requests(&self) -> Vec<HttpRequest> {
        self.requests()
            .into_iter()
            .filter(|request| request.method == "POST")
            .collect()
    }
}

impl HttpStub for JenkinsHttp {
    fn request(&self, request: HttpRequest) -> HttpResponse {
        self.requests
            .lock()
            .expect("请求记录锁")
            .push(request.clone());
        if request.url.contains("/lastBuild/api/json") {
            let job = request
                .url
                .split("/lastBuild/api/json")
                .next()
                .unwrap_or_default();
            let mut builds = self.builds.lock().expect("构建响应锁");
            if let Some(response) = builds.get_mut(job).and_then(VecDeque::pop_front) {
                return response;
            }
            return failed_response(404, "");
        }
        let path = request.url.split('?').next().unwrap_or_default();
        if request.method == "POST" {
            let mut posts = self.posts.lock().expect("动作响应锁");
            if let Some(queue) = posts.get_mut(path) {
                if let Some(response) = queue.pop_front() {
                    return response;
                }
            }
            return failed_response(404, "");
        }
        let mut containers = self.containers.lock().expect("容器响应锁");
        if let Some(route) = containers.get_mut(path) {
            if let Some(response) = route.queue.pop_front() {
                return response;
            }
            if let Some(response) = &route.repeat {
                return response.clone();
            }
        }
        failed_response(404, "")
    }
}

#[derive(Default)]
struct MemoryStorage {
    inner: Mutex<BTreeMap<String, String>>,
}

impl MemoryStorage {
    fn preload(&self, key: &str, value: Value) {
        self.inner
            .lock()
            .expect("存储锁")
            .insert(key.to_owned(), value.to_string());
    }

    fn get(&self, key: &str) -> Option<String> {
        self.inner.lock().expect("存储锁").get(key).cloned()
    }
}

impl StorageBackend for MemoryStorage {
    fn load(&self) -> BTreeMap<String, String> {
        self.inner.lock().expect("存储锁").clone()
    }

    fn save(&self, storage: &BTreeMap<String, String>) -> Result<(), String> {
        *self.inner.lock().expect("存储锁") = storage.clone();
        Ok(())
    }
}

fn recv_until(
    events: &Receiver<PluginEvent>,
    deadline: Duration,
    mut stop: impl FnMut(&PluginEvent) -> bool,
) -> Vec<PluginEvent> {
    let start = std::time::Instant::now();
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

fn spawn(config: Value, http: Arc<JenkinsHttp>, storage: Arc<MemoryStorage>) -> QuickJsPlugin {
    let manifest = manifest();
    let main_js =
        std::fs::read_to_string(package_dir().join(&manifest.entry)).expect("读取 main.js");
    let plugin = QuickJsPlugin::spawn(
        PluginSpec::new(manifest.id, main_js)
            .with_config(config)
            .with_http(http)
            .with_storage(storage)
            .with_poll_timeout(Duration::from_secs(10)),
    )
    .expect("启动 Jenkins 插件");
    recv_until(plugin.events(), Duration::from_secs(10), |event| {
        matches!(event, PluginEvent::Ready { .. })
    });
    plugin
}

/// 跑一轮 poll，收集到 PollFinished 或 Error 为止。
fn poll(plugin: &QuickJsPlugin) -> Vec<PluginEvent> {
    plugin.poll();
    recv_until(plugin.events(), Duration::from_secs(10), |event| {
        matches!(
            event,
            PluginEvent::PollFinished { .. } | PluginEvent::Error(_)
        )
    })
}

fn notifications(events: &[PluginEvent]) -> Vec<Notification> {
    events
        .iter()
        .filter_map(|event| match event {
            PluginEvent::Notification(notification) => Some(notification.clone()),
            _ => None,
        })
        .collect()
}

fn card(events: &[PluginEvent]) -> Option<CardUpdate> {
    events.iter().find_map(|event| match event {
        PluginEvent::Card(card) => Some(card.clone()),
        _ => None,
    })
}

/// 触发一次 onAction，收集到 ActionFinished 或 Error 为止。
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

#[test]
fn package_is_valid_and_officially_seeded_disabled() {
    let manifest = manifest();
    assert_eq!(manifest.id, "jenkins.monitor");
    assert_eq!(manifest.kind, PluginKind::Quickjs);
    assert_eq!(manifest.api_version, 1);
    assert_eq!(manifest.interval, 30, "默认 30 秒轮询");
    assert_eq!(manifest.effective_interval(), 30);
    assert_eq!(manifest.entry, "main.js");
    assert!(!manifest.name.trim().is_empty());
    assert!(!manifest.description.trim().is_empty());
    assert_eq!(
        manifest.permissions.http.hosts,
        vec!["{{config.server}}".to_owned()]
    );
    assert_eq!(
        manifest.permissions.http.effective_methods(),
        vec!["GET".to_owned(), "POST".to_owned()],
        "读用 GET，快捷触发与中止用 POST"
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
            "apiToken",
            "interval",
            "jobsFilter",
            "allowTrigger",
            "buildTimeoutMinutes",
            "quickServices",
            "quickWebServices"
        ]
    );
    let server = manifest.config.field("server").expect("server");
    assert_eq!(server.field_type, ConfigFieldType::Text);
    assert_eq!(server.format.as_deref(), Some("url"));
    assert!(server.required);
    let username = manifest.config.field("username").expect("username");
    assert_eq!(username.field_type, ConfigFieldType::Text);
    assert!(username.required);
    let token = manifest.config.field("apiToken").expect("apiToken");
    assert_eq!(token.field_type, ConfigFieldType::Password);
    assert!(token.required);
    let filter = manifest.config.field("jobsFilter").expect("jobsFilter");
    assert_eq!(filter.field_type, ConfigFieldType::Text);
    assert!(!filter.required, "过滤规则可选");
    let allow_trigger = manifest.config.field("allowTrigger").expect("allowTrigger");
    assert_eq!(allow_trigger.field_type, ConfigFieldType::Switch);
    assert!(!allow_trigger.required, "触发开关可选");
    assert_eq!(allow_trigger.default, Some(json!(true)), "默认开启触发");
    let timeout = manifest
        .config
        .field("buildTimeoutMinutes")
        .expect("buildTimeoutMinutes");
    assert_eq!(timeout.field_type, ConfigFieldType::Number);
    assert!(!timeout.required, "超时时长可选");
    assert_eq!(timeout.default, Some(json!(20)), "默认 20 分钟");
    assert_eq!(timeout.min, Some(5.0), "下限 5 分钟");
    assert_eq!(timeout.max, Some(180.0), "上限 180 分钟");
    let quick_services = manifest
        .config
        .field("quickServices")
        .expect("quickServices");
    assert_eq!(quick_services.field_type, ConfigFieldType::Textarea);
    assert!(!quick_services.required, "快捷服务清单可选");
    let quick_web_services = manifest
        .config
        .field("quickWebServices")
        .expect("quickWebServices");
    assert_eq!(quick_web_services.field_type, ConfigFieldType::Textarea);
    assert!(!quick_web_services.required, "前端快捷服务清单可选");

    assert!(package_dir().join("manifest.json").is_file());
    assert!(package_dir().join("main.js").is_file());
    assert!(package_dir().join("README.md").is_file(), "包内应带 README");

    let temp = TempDir::new("jenkins-install");
    let store = PluginStore::new(temp.path().join("plugins"));
    let installed = store
        .install_from_dir(&package_dir())
        .unwrap_or_else(|error| panic!("Jenkins 包应可安装：{error}"));
    assert_eq!(installed.id, "jenkins.monitor");
    assert!(store
        .package_dir("jenkins.monitor")
        .join("main.js")
        .is_file());
    assert!(store
        .package_dir("jenkins.monitor")
        .join("README.md")
        .is_file());

    assert!(
        !DEFAULT_ENABLED.contains(&"jenkins.monitor"),
        "需要 Jenkins 凭据的包不应默认启用"
    );
    let temp = TempDir::new("jenkins-seed");
    let store = PluginStore::new(temp.path().join("plugins"));
    let seeded = seed::seed_from_with_defaults(&store, &official_root(), DEFAULT_ENABLED);
    assert!(
        seeded.iter().any(|id| id == "jenkins.monitor"),
        "官方播种应自动收录 Jenkins 包：{seeded:?}"
    );
    let registry = store.load_registry().expect("读取注册表");
    let entry = registry
        .plugins
        .iter()
        .find(|plugin| plugin.id == "jenkins.monitor")
        .expect("播种后的 Jenkins 条目");
    assert!(!entry.enabled, "官方 Jenkins 包默认不启用");
}

#[test]
fn requests_use_basic_auth_with_utf8_base64() {
    let server = "https://jenkins.example.com";
    let job = format!("{server}/job/demo");
    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": [{"name": "demo", "url": format!("{job}/"), "_class": "hudson.model.FreeStyleProject"}]}),
    );
    http.builds(
        &job,
        vec![response(200, json!({"number": 1, "building": false}))],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(
        json!({
            "server": server,
            "username": "构建机器人",
            "apiToken": "令牌:123"
        }),
        http.clone(),
        storage,
    );

    let events = poll(&plugin);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, PluginEvent::Error(_))),
        "轮询不应失败：{events:?}"
    );
    let requests = http.requests();
    assert!(!requests.is_empty());
    // base64("构建机器人:令牌:123")，UTF-8。
    let expected = "Basic 5p6E5bu65py65Zmo5Lq6OuS7pOeJjDoxMjM=";
    for request in &requests {
        assert_eq!(
            request.headers["Authorization"], expected,
            "每个请求都应带 Basic Auth：{}",
            request.url
        );
    }
}

#[test]
fn discards_duplicate_containers_and_resolves_relative_urls() {
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": [
            {"name": "", "url": format!("{server}/job/empty/"), "_class": "hudson.model.FreeStyleProject"},
            {"name": "relative", "url": "/job/relative/", "_class": "hudson.model.FreeStyleProject"},
            null
        ]}),
    );
    http.builds(
        &format!("{server}/job/relative"),
        vec![response(
            200,
            json!({"number": 3, "building": false, "result": "SUCCESS"}),
        )],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(config(server), http.clone(), storage);
    let events = poll(&plugin);
    assert!(notifications(&events).is_empty(), "首轮基线静默");
    let requests = http.build_requests();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0]
            .url
            .starts_with("https://jenkins.example.com/job/relative/lastBuild/api/json?tree="),
        "相对 URL 应补全为绝对地址：{}",
        requests[0].url
    );
}

#[test]
fn discovers_folders_and_reuses_cache() {
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": [
            {"name": "team", "url": format!("{server}/job/team/"), "_class": "com.cloudbees.hudson.plugins.folder.Folder"},
            {"name": "plain", "url": format!("{server}/job/plain/"), "_class": "hudson.model.FreeStyleProject"},
            {"name": "matrix", "url": format!("{server}/job/matrix/"), "_class": "hudson.model.MatrixProject"}
        ]}),
    );
    http.container(
        &format!("{server}/job/team"),
        json!({"jobs": [
            {"name": "mb", "url": format!("{server}/job/team/job/mb/"), "_class": "org.jenkinsci.plugins.workflow.multibranch.WorkflowMultiBranchProject"},
            {"name": "nested", "url": format!("{server}/job/team/job/nested/"), "_class": "hudson.model.FreeStyleProject"}
        ]}),
    );
    http.container(
        &format!("{server}/job/team/job/mb"),
        json!({"jobs": [
            {"name": "main", "url": format!("{server}/job/team/job/mb/job/main/"), "_class": "org.jenkinsci.plugins.workflow.job.WorkflowJob"}
        ]}),
    );
    let job_urls = [
        format!("{server}/job/plain"),
        format!("{server}/job/matrix"),
        format!("{server}/job/team/job/nested"),
        format!("{server}/job/team/job/mb/job/main"),
    ];
    for (index, job) in job_urls.iter().enumerate() {
        http.builds(
            job,
            vec![response(
                200,
                json!({
                    "number": index + 1,
                    "building": false,
                    "result": "SUCCESS",
                    "timestamp": 1_700_000_000_000u64 + index as u64,
                    "url": format!("{job}/{}/", index + 1)
                }),
            )],
        );
    }
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(config(server), http.clone(), storage.clone());

    let events = poll(&plugin);
    assert!(notifications(&events).is_empty(), "首轮基线静默");
    let card = card(&events).expect("基线轮也应更新卡片");
    assert_eq!(card.title, "Jenkins");
    assert_eq!(card.items[0].value, "4", "应发现 4 个叶子 Job");
    assert_eq!(
        card.link.as_deref(),
        Some(server),
        "卡片应带 Jenkins 根地址作为打开控制台链接"
    );
    assert_eq!(
        http.discovery_requests().len(),
        3,
        "根 + team + mb 共 3 次发现"
    );
    assert_eq!(http.build_requests().len(), 4);
    assert!(
        storage.get("discovery").is_some(),
        "发现结果应缓存到 storage"
    );

    let events = poll(&plugin);
    assert!(notifications(&events).is_empty());
    assert_eq!(
        http.discovery_requests().len(),
        3,
        "缓存 300s 内不应重复发现"
    );
    assert_eq!(http.build_requests().len(), 8, "第二轮只轮询 lastBuild");
    plugin.shutdown();
}

#[test]
fn discovery_stops_at_depth_six() {
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    // root(depth 0) -> f1 .. f6(depth 6)；f6 下的 f7 不再展开。
    let mut container_urls = vec![server.to_owned()];
    let mut prefix = server.to_owned();
    for level in 1..=7 {
        prefix = format!("{prefix}/job/f{level}");
        container_urls.push(prefix.clone());
    }
    for (level, container) in container_urls.iter().take(7).enumerate() {
        let child_level = level + 1;
        let mut jobs = vec![json!({
            "name": format!("f{child_level}"),
            "url": format!("{container}/job/f{child_level}/"),
            "_class": "com.cloudbees.hudson.plugins.folder.Folder"
        })];
        if level == 6 {
            jobs.push(json!({
                "name": "deep",
                "url": format!("{container}/job/deep/"),
                "_class": "hudson.model.FreeStyleProject"
            }));
        }
        http.container(container, json!({ "jobs": jobs }));
    }
    let deep = format!("{}/job/deep", container_urls[6]);
    http.builds(
        &deep,
        vec![response(200, json!({"number": 1, "building": true}))],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(config(server), http.clone(), storage);

    let events = poll(&plugin);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, PluginEvent::Error(_))),
        "深度截断不应报错：{events:?}"
    );
    assert_eq!(http.discovery_requests().len(), 7, "root..f6 共 7 次");
    let requests = http.build_requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].url.starts_with(&deep), "{}", requests[0].url);
    assert!(
        !http
            .requests()
            .iter()
            .any(|request| request.url.contains("/job/f7")),
        "超过深度 6 的容器不应被请求"
    );
    plugin.shutdown();
}

fn commit(id: &str, message: &str, author: &str) -> Value {
    json!({
        "id": id,
        "commitId": id,
        "msg": message,
        "author": { "fullName": author },
        "timestamp": 1_700_000_000_000u64
    })
}

fn build_response(
    number: u64,
    building: bool,
    result: Option<&str>,
    commits: Vec<Value>,
    branch: Option<&str>,
    project: &str,
    url: &str,
) -> HttpResponse {
    let mut parameters = Vec::new();
    if let Some(branch) = branch {
        parameters.push(json!({ "name": "BRANCH_NAME", "value": branch }));
    }
    if !project.is_empty() {
        parameters.push(json!({ "name": "PROJECT", "value": project }));
    }
    let actions = if parameters.is_empty() {
        json!([])
    } else {
        json!([{ "parameters": parameters }])
    };
    response(
        200,
        json!({
            "number": number,
            "building": building,
            "result": result,
            "timestamp": 1_700_000_000_000u64 + number,
            "duration": 65_000,
            "url": url,
            "actions": actions,
            "changeSet": { "items": commits }
        }),
    )
}

#[test]
fn starts_and_ends_builds_with_commit_dedup() {
    let server = "https://jenkins.example.com";
    let folder = format!("{server}/job/team");
    let job = format!("{folder}/job/api");
    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": [
            {"name": "team", "url": format!("{folder}/"), "_class": "com.cloudbees.hudson.plugins.folder.Folder"}
        ]}),
    );
    http.container(
        &folder,
        json!({"jobs": [
            {"name": "api", "url": format!("{job}/"), "_class": "org.jenkinsci.plugins.workflow.job.WorkflowJob"}
        ]}),
    );

    let baseline = "0000000baseline0000000000000000000000";
    let fresh1 = "1111111feature00000000000000000000000";
    let fresh2 = "2222222fix00000000000000000000000000";
    let fresh3 = "3333333docs0000000000000000000000000";
    let fresh4 = "4444444refactor000000000000000000000";
    let fresh5 = "5555555test0000000000000000000000000";
    http.builds(
        &job,
        vec![
            build_response(
                41,
                false,
                Some("SUCCESS"),
                vec![commit(baseline, "chore: baseline", "alice")],
                Some("main"),
                "api-project",
                &format!("{job}/41/"),
            ),
            build_response(
                42,
                true,
                None,
                vec![],
                Some("main"),
                "api-project",
                &format!("{job}/42/"),
            ),
            build_response(
                42,
                true,
                None,
                vec![],
                Some("main"),
                "api-project",
                &format!("{job}/42/"),
            ),
            build_response(
                42,
                false,
                Some("SUCCESS"),
                vec![
                    commit(baseline, "chore: baseline", "alice"),
                    commit(fresh1, "feat: one\n\nbody", "bob"),
                    commit(fresh1, "feat: one\n\nbody", "bob"),
                    commit(fresh2, "fix: two", "carol"),
                    commit(fresh3, "docs: three", "dave"),
                    commit(fresh4, "refactor: four", "erin"),
                    commit(fresh5, "test: five", "frank"),
                ],
                Some("main"),
                "api-project",
                &format!("{job}/42/"),
            ),
            build_response(
                42,
                false,
                Some("SUCCESS"),
                vec![],
                Some("main"),
                "api-project",
                &format!("{job}/42/"),
            ),
            build_response(
                43,
                false,
                Some("FAILURE"),
                vec![],
                Some("main"),
                "api-project",
                &format!("{job}/43/"),
            ),
        ],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(config(server), http, storage);

    // 1. 首轮基线：不通知，卡片显示最近结果。
    let events = poll(&plugin);
    assert!(notifications(&events).is_empty(), "首轮基线静默");
    let first_card = card(&events).expect("卡片");
    assert_eq!(first_card.items[0].value, "1");
    assert_eq!(first_card.items[1].value, "0");
    assert!(first_card.items[3].value.contains("#41 成功"));

    // 2. building 且号数增加 → 开始提醒。
    let events = poll(&plugin);
    let started = notifications(&events);
    assert_eq!(started.len(), 1, "开始提醒一次");
    assert_eq!(started[0].severity, "info");
    assert_eq!(started[0].title, "api-project main 开始构建");
    assert_eq!(started[0].dedup_key.as_deref(), Some("team/api#42:start"));
    assert!(started[0].body.contains("#42"), "{}", started[0].body);
    assert_eq!(started[0].actions.len(), 1);
    assert!(started[0].actions[0]
        .open_url
        .as_deref()
        .is_some_and(|url| url.ends_with("/42/")));
    let building_card = card(&events).expect("开始轮卡片");
    assert_eq!(building_card.items[1].value, "1");
    assert!(building_card.items[3].value.contains("#42 构建中"));

    // 3. 同一构建号重复轮询不重复提醒。
    let events = poll(&plugin);
    assert!(notifications(&events).is_empty(), "构建中不重复提醒");

    // 4. 构建结束：SUCCESS 为 info，commit 去重、最多 3 条、展示前缀。
    let events = poll(&plugin);
    let finished = notifications(&events);
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].severity, "info");
    assert_eq!(finished[0].title, "api-project main 构建成功");
    assert_eq!(finished[0].dedup_key.as_deref(), Some("team/api#42:end"));
    assert!(
        finished[0].body.contains("构建 #42 成功"),
        "{}",
        finished[0].body
    );
    for prefix in ["「1111111」", "「2222222」", "「3333333」"] {
        assert!(finished[0].body.contains(prefix), "{}", finished[0].body);
    }
    for missing in ["「0000000」", "「4444444」", "「5555555」"] {
        assert!(
            !finished[0].body.contains(missing),
            "还应去重/截断：{missing} in {}",
            finished[0].body
        );
    }
    assert_eq!(
        finished[0].body.matches("「1111111」").count(),
        1,
        "同一 commit 只展示一次：{}",
        finished[0].body
    );
    assert!(
        finished[0].body.contains("等 5 条"),
        "应概括本轮新提交总数：{}",
        finished[0].body
    );
    assert!(finished[0].body.contains("<bob>"), "{}", finished[0].body);
    let success_card = card(&events).expect("结束轮卡片");
    assert_eq!(success_card.status, "ok");
    assert_eq!(success_card.items[2].value, "0", "失败数为 0");
    assert!(success_card.items[3].value.contains("#42 成功"));

    // 5. 同一构建号再次完成不重复提醒。
    let events = poll(&plugin);
    assert!(notifications(&events).is_empty());

    // 6. 非 SUCCESS → warn；卡片整体状态变为 warn。
    let events = poll(&plugin);
    let failed = notifications(&events);
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].severity, "warn");
    assert!(failed[0].title.contains("构建失败"), "{}", failed[0].title);
    assert!(failed[0].body.contains("FAILURE"), "{}", failed[0].body);
    assert_eq!(failed[0].dedup_key.as_deref(), Some("team/api#43:end"));
    let failed_card = card(&events).expect("失败轮卡片");
    assert_eq!(failed_card.status, "warn");
    assert_eq!(failed_card.items[2].value, "1", "失败数");
    assert_eq!(failed_card.items[2].tone, "warn");
    assert!(failed_card.items[3].value.contains("#43 FAILURE"));
    assert_eq!(failed_card.items[3].tone, "warn");
    plugin.shutdown();
}

#[test]
fn baseline_survives_runtime_restart_and_reuses_discovery_cache() {
    let server = "https://jenkins.example.com";
    let job = format!("{server}/job/api");
    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": [
            {"name": "api", "url": format!("{job}/"), "_class": "hudson.model.FreeStyleProject"}
        ]}),
    );
    let commit_id = "abcdef1234567890abcdef1234567890abcdef12";
    http.builds(
        &job,
        vec![
            build_response(7, true, None, vec![], None, "", &format!("{job}/7/")),
            build_response(
                7,
                false,
                Some("SUCCESS"),
                vec![commit(commit_id, "feat: persisted", "alice")],
                None,
                "",
                &format!("{job}/7/"),
            ),
        ],
    );
    let storage = Arc::new(MemoryStorage::default());

    let first = spawn(config(server), http.clone(), storage.clone());
    assert!(
        notifications(&poll(&first)).is_empty(),
        "首次观察已在构建：开始不提醒"
    );
    let finished = notifications(&poll(&first));
    assert_eq!(finished.len(), 1, "该构建结束应正常提醒");
    assert_eq!(finished[0].severity, "info");
    first.shutdown();
    assert_eq!(http.discovery_requests().len(), 1);

    // 模拟应用重启：同一持久化 KV，新运行时。
    http.builds(
        &job,
        vec![
            build_response(
                7,
                false,
                Some("SUCCESS"),
                vec![commit(commit_id, "feat: persisted", "alice")],
                None,
                "",
                &format!("{job}/7/"),
            ),
            build_response(8, true, None, vec![], None, "", &format!("{job}/8/")),
        ],
    );
    let second = spawn(config(server), http.clone(), storage.clone());
    let events = poll(&second);
    assert!(
        notifications(&events).is_empty(),
        "重启后不应重复通知已结束的构建"
    );
    let events = poll(&second);
    let started = notifications(&events);
    assert_eq!(started.len(), 1, "重启后新构建应开始提醒");
    assert_eq!(started[0].dedup_key.as_deref(), Some("api#8:start"));
    assert_eq!(
        http.discovery_requests().len(),
        1,
        "重启后仍复用 300s 发现缓存"
    );
    assert!(storage.get("jobs").is_some());
    second.shutdown();
}

#[test]
fn filters_jobs_case_insensitively_with_exclusions() {
    let server = "https://jenkins.example.com";
    let names = ["API-Service", "web-frontend", "api-archive"];

    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": names
            .iter()
            .map(|name| json!({
                "name": name,
                "url": format!("{server}/job/{name}/"),
                "_class": "hudson.model.FreeStyleProject"
            }))
            .collect::<Vec<_>>()}),
    );
    for name in names {
        http.builds(
            &format!("{server}/job/{name}"),
            vec![build_response(
                1,
                false,
                Some("SUCCESS"),
                vec![],
                None,
                "",
                &format!("{server}/job/{name}/1/"),
            )],
        );
    }
    let storage = Arc::new(MemoryStorage::default());
    let mut filtered = config(server);
    filtered["jobsFilter"] = json!("api, !archive");
    let plugin = spawn(filtered, http.clone(), storage);
    let events = poll(&plugin);
    assert!(notifications(&events).is_empty(), "首轮基线");
    let requests = http.build_requests();
    assert_eq!(requests.len(), 1, "只有 API-Service 命中");
    assert!(
        requests[0].url.contains("/job/API-Service/"),
        "{}",
        requests[0].url
    );
    assert_eq!(card(&events).expect("卡片").items[0].value, "1");
    plugin.shutdown();

    // 只有排除项：监控除 web 外的全部。
    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": names
            .iter()
            .map(|name| json!({
                "name": name,
                "url": format!("{server}/job/{name}/"),
                "_class": "hudson.model.FreeStyleProject"
            }))
            .collect::<Vec<_>>()}),
    );
    for name in names {
        http.builds(
            &format!("{server}/job/{name}"),
            vec![build_response(
                1,
                false,
                Some("SUCCESS"),
                vec![],
                None,
                "",
                &format!("{server}/job/{name}/1/"),
            )],
        );
    }
    let mut excluded = config(server);
    excluded["jobsFilter"] = json!("!web");
    let plugin = spawn(excluded, http.clone(), Arc::new(MemoryStorage::default()));
    let events = poll(&plugin);
    assert_eq!(card(&events).expect("卡片").items[0].value, "2");
    let urls: Vec<String> = http
        .build_requests()
        .into_iter()
        .map(|request| request.url)
        .collect();
    assert_eq!(urls.len(), 2);
    assert!(urls.iter().all(|url| !url.contains("web-frontend")));
    plugin.shutdown();
}

#[test]
fn auth_or_network_failure_notifies_once_then_recovers() {
    let server = "https://jenkins.example.com";
    let job = format!("{server}/job/api");
    for (failure, needle) in [
        (failed_response(401, ""), "认证失败"),
        (failed_response(0, "连接被拒绝"), "无法连接"),
    ] {
        let http = JenkinsHttp::new();
        http.container_sequence(
            server,
            vec![
                failure,
                response(
                    200,
                    json!({"jobs": [
                        {"name": "api", "url": format!("{job}/"), "_class": "hudson.model.FreeStyleProject"}
                    ]}),
                ),
            ],
        );
        http.builds(
            &job,
            vec![build_response(
                1,
                false,
                Some("SUCCESS"),
                vec![],
                None,
                "",
                &format!("{job}/1/"),
            )],
        );
        let storage = Arc::new(MemoryStorage::default());
        let plugin = spawn(config(server), http, storage.clone());

        let events = poll(&plugin);
        let error = events
            .iter()
            .find_map(|event| match event {
                PluginEvent::Error(error) => Some(error.clone()),
                _ => None,
            })
            .expect("应把错误交给管理器");
        assert_eq!(error.kind, PluginErrorKind::Script);
        assert!(error.message.contains(needle), "{error:?}");
        let alerts = notifications(&events);
        assert_eq!(alerts.len(), 1, "失败提醒一次");
        assert_eq!(alerts[0].severity, "warn");
        assert_eq!(alerts[0].title, "Jenkins 连接失败");
        assert!(alerts[0].body.contains(needle), "{}", alerts[0].body);
        assert_eq!(
            alerts[0].dedup_key.as_deref(),
            Some("jenkins-connection-error")
        );
        assert!(card(&events).is_none(), "失败轮不更新卡片");

        let events = poll(&plugin);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, PluginEvent::Error(_))),
            "恢复轮不应报错：{events:?}"
        );
        let alerts = notifications(&events);
        assert_eq!(alerts.len(), 1, "恢复提醒一次");
        assert_eq!(alerts[0].severity, "info");
        assert_eq!(alerts[0].title, "Jenkins 连接已恢复");
        assert!(card(&events).is_some());
        assert_eq!(storage.get("failing").as_deref(), Some("false"));

        let events = poll(&plugin);
        assert!(notifications(&events).is_empty(), "恢复不重复提醒");
        plugin.shutdown();
    }
}

#[test]
fn all_last_build_failures_trigger_failure_and_recovery() {
    let server = "https://jenkins.example.com";
    let job = format!("{server}/job/api");
    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": [
            {"name": "api", "url": format!("{job}/"), "_class": "hudson.model.FreeStyleProject"}
        ]}),
    );
    http.builds(
        &job,
        vec![
            failed_response(401, ""),
            build_response(
                1,
                false,
                Some("SUCCESS"),
                vec![],
                None,
                "",
                &format!("{job}/1/"),
            ),
        ],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(config(server), http.clone(), storage.clone());

    let events = poll(&plugin);
    let alerts = notifications(&events);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].title, "Jenkins 连接失败");
    assert!(alerts[0].body.contains("认证失败"), "{}", alerts[0].body);
    assert!(events
        .iter()
        .any(|event| matches!(event, PluginEvent::Error(_))));

    let events = poll(&plugin);
    assert!(events
        .iter()
        .any(|event| matches!(event, PluginEvent::PollFinished { .. })));
    let alerts = notifications(&events);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].title, "Jenkins 连接已恢复");
    assert_eq!(http.build_requests().len(), 2);
    assert!(card(&events).is_some());
    plugin.shutdown();
}

#[test]
fn discovery_cache_expires_after_300_seconds() {
    let server = "https://jenkins.example.com";
    let fresh = format!("{server}/job/fresh");
    let cached = format!("{server}/job/cached");
    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": [
            {"name": "fresh", "url": format!("{fresh}/"), "_class": "hudson.model.FreeStyleProject"}
        ]}),
    );
    http.builds(
        &fresh,
        vec![build_response(
            2,
            false,
            Some("SUCCESS"),
            vec![],
            None,
            "",
            &format!("{fresh}/2/"),
        )],
    );
    let storage = Arc::new(MemoryStorage::default());
    storage.preload("server", json!(server));
    storage.preload(
        "discovery",
        json!({
            "at": 0,
            "server": server,
            "jobs": [{ "name": "cached", "url": cached }]
        }),
    );
    storage.preload(
        "jobs",
        json!({
            "j:cached": {
                "initialized": true,
                "lastNumber": 5,
                "notifiedBuild": 5,
                "lastResult": "SUCCESS",
                "lastTimestamp": 1,
                "lastDuration": 0,
                "lastUrl": "",
                "lastBranch": "",
                "lastProject": "",
                "shownCommits": []
            }
        }),
    );
    let plugin = spawn(config(server), http.clone(), storage.clone());

    let events = poll(&plugin);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, PluginEvent::Error(_))),
        "缓存过期应重新发现：{events:?}"
    );
    assert_eq!(http.discovery_requests().len(), 1, "300s 后重新发现");
    let requests = http.build_requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].url.starts_with(&fresh));
    assert!(!requests[0].url.contains("/job/cached"));
    assert_eq!(card(&events).expect("卡片").items[0].value, "1");

    let states: Value =
        serde_json::from_str(&storage.get("jobs").expect("Job 状态")).expect("合法 JSON");
    assert!(states.get("j:cached").is_none(), "已删除 Job 的状态应清理");
    assert!(states.get("j:fresh").is_some());
    plugin.shutdown();
}

#[test]
fn discovery_is_capped_at_two_thousand_jobs() {
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    let jobs: Vec<Value> = (1..=2001)
        .map(|index| {
            json!({
                "name": format!("job{index}"),
                "url": format!("{server}/job/job{index}/"),
                "_class": "hudson.model.FreeStyleProject"
            })
        })
        .collect();
    http.container(server, json!({ "jobs": jobs }));
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(config(server), http.clone(), storage);

    let events = poll(&plugin);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, PluginEvent::Error(_))),
        "2000 个 Job 不应触发错误：{:?}",
        events
            .iter()
            .filter(|event| matches!(event, PluginEvent::Error(_)))
            .collect::<Vec<_>>()
    );
    let requests = http.build_requests();
    assert_eq!(requests.len(), 2000, "发现上限 2000");
    assert!(
        !requests
            .iter()
            .any(|request| request.url.contains("/job/job2001/")),
        "第 2001 个 Job 应被截断"
    );
    assert_eq!(card(&events).expect("卡片").items[0].value, "2000");
    plugin.shutdown();
}

fn action_config(server: &str, allow_trigger: bool) -> Value {
    json!({
        "server": server,
        "username": "bot",
        "apiToken": "token",
        "jobsFilter": "",
        "allowTrigger": allow_trigger,
        "quickServices": "om\nwm",
        "quickWebServices": "om-web\nwm-web"
    })
}

#[test]
fn trigger_build_posts_form_and_records_pending() {
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    // 1. crumb 与下一构建号探测；2. 触发请求本身。
    http.get(
        &format!("{server}/crumbIssuer/api/json"),
        text_response(
            200,
            r#"{"crumb":"abc","crumbRequestField":"Jenkins-Crumb"}"#,
        ),
    );
    http.get(
        &format!("{server}/job/server-builder-image/api/json"),
        response(200, json!({ "nextBuildNumber": 42 })),
    );
    http.post(
        &format!("{server}/job/server-builder-image/buildWithParameters"),
        vec![response(201, json!({}))],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    let events = invoke_action(
        &plugin,
        json!({
            "op": "trigger",
            "project": "om",
            "branch": "test"
        }),
    );
    assert_eq!(
        action_result(&events),
        Some((true, "已触发 om（test）构建".to_owned())),
        "触发成功应回传结果"
    );

    let posts = http.post_requests();
    assert_eq!(posts.len(), 1, "应只发一次触发请求");
    assert_eq!(posts[0].method, "POST");
    let form = posts[0].form.clone().expect("表单请求体");
    assert_eq!(form["PROJECT"], json!("om"));
    assert_eq!(form["BRANCH_NAME"], json!("test"));
    assert_eq!(form["TAG"], json!("no"));
    assert_eq!(form["DEPLOY_TEST"], json!("yes"));
    assert_eq!(form["SERVER_HOST"], json!("10.10.0.215"));
    assert_eq!(
        posts[0].headers["Authorization"], "Basic Ym90OnRva2Vu",
        "触发请求应带 Basic Auth"
    );
    assert_eq!(
        posts[0].headers["Jenkins-Crumb"],
        json!("abc"),
        "开启 crumb 的 Jenkins 必须带上 crumb 头，否则 POST 会被 403 拒绝"
    );

    let pending: Value = serde_json::from_str(&storage.get("pending").expect("应写入 pending"))
        .expect("pending 为 JSON");
    assert_eq!(
        pending["backend:om:test"]["number"],
        json!(42),
        "触发后应回填下一构建号，中止才有号可停"
    );
    assert!(pending["backend:om:test"]["at"].as_u64().is_some());
    assert_eq!(
        pending["backend:om:test"]["branch"],
        json!("test"),
        "在途记录应带上分支，供完成时区分生产构建"
    );
    plugin.shutdown();
}

#[test]
fn trigger_build_reuses_crumb_session_cookie() {
    // Jenkins 的 crumb 绑定会话：crumbIssuer 下发的 JSESSIONID 必须随写操作回传，
    // 否则服务端判定 crumb 无效并 403（线上已复现）。
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/crumbIssuer/api/json"),
        crumb_response(
            200,
            r#"{"crumb":"abc","crumbRequestField":"Jenkins-Crumb"}"#,
            "JSESSIONID.1a2b=sess-123; Path=/jenkins; HttpOnly",
        ),
    );
    http.get(
        &format!("{server}/job/server-builder-image/api/json"),
        response(200, json!({ "nextBuildNumber": 7 })),
    );
    http.post(
        &format!("{server}/job/server-builder-image/buildWithParameters"),
        vec![response(201, json!({}))],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(action_config(server, true), http.clone(), storage);

    let events = invoke_action(
        &plugin,
        json!({ "op": "trigger", "project": "tm", "branch": "test" }),
    );
    assert_eq!(
        action_result(&events),
        Some((true, "已触发 tm（test）构建".to_owned()))
    );

    let posts = http.post_requests();
    assert_eq!(posts.len(), 1);
    assert_eq!(
        posts[0].headers["Cookie"], "JSESSIONID.1a2b=sess-123",
        "crumb 的会话 cookie 必须回传，否则 Jenkins 判 crumb 无效并 403"
    );
    plugin.shutdown();
}

#[test]
fn trigger_build_without_crumb_still_dispatches() {
    // crumb 端点不存在时不能阻断触发，行为退回不带 crumb。
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/job/server-builder-image/api/json"),
        response(200, json!({ "nextBuildNumber": 7 })),
    );
    http.post(
        &format!("{server}/job/server-builder-image/buildWithParameters"),
        vec![response(201, json!({}))],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(action_config(server, true), http.clone(), storage);

    let events = invoke_action(
        &plugin,
        json!({ "op": "trigger", "project": "om", "branch": "main" }),
    );
    assert_eq!(action_result(&events).map(|(ok, _)| ok), Some(true));
    let post = &http.post_requests()[0];
    assert!(
        post.headers.get("Jenkins-Crumb").is_none(),
        "取不到 crumb 时不应凭空造头"
    );
    assert_eq!(post.form.as_ref().expect("表单")["TAG"], json!("yes"));
    plugin.shutdown();
}

#[test]
fn trigger_build_reports_missing_crumb_instead_of_auth_failure() {
    // 线上 403 的响应体含 No valid crumb，提示不能再说成认证失败。
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/crumbIssuer/api/json"),
        text_response(
            200,
            r#"{"crumb":"abc","crumbRequestField":"Jenkins-Crumb"}"#,
        ),
    );
    http.post(
        &format!("{server}/job/server-builder-image/buildWithParameters"),
        vec![failed_response(
            403,
            "No valid crumb was included in the request",
        )],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(action_config(server, true), http.clone(), storage);

    let events = invoke_action(
        &plugin,
        json!({ "op": "trigger", "project": "om", "branch": "test" }),
    );
    let (ok, message) = action_result(&events).expect("应回传结果");
    assert!(!ok);
    assert!(message.contains("crumb"), "{message}");
    assert!(!message.contains("认证失败"), "{message}");
    plugin.shutdown();
}

#[test]
fn trigger_build_requires_allow_trigger() {
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(action_config(server, false), http.clone(), storage);

    let events = invoke_action(
        &plugin,
        json!({
            "op": "trigger",
            "project": "om",
            "branch": "main"
        }),
    );
    let (ok, message) = action_result(&events).expect("应回传结果");
    assert!(!ok);
    assert!(message.contains("未开启快捷触发"), "{message}");
    assert!(http.post_requests().is_empty(), "开关关闭时不得发请求");
    plugin.shutdown();
}

#[test]
fn trigger_build_rejects_unknown_branch() {
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(action_config(server, true), http.clone(), storage);

    let events = invoke_action(
        &plugin,
        json!({
            "op": "trigger",
            "project": "om",
            "branch": "release"
        }),
    );
    let (ok, message) = action_result(&events).expect("应回传结果");
    assert!(!ok);
    assert!(message.contains("分支"), "{message}");
    assert!(http.post_requests().is_empty(), "非法分支不得发请求");
    plugin.shutdown();
}

#[test]
fn stop_build_without_pending_reports_not_started() {
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(action_config(server, true), http.clone(), storage);

    let events = invoke_action(
        &plugin,
        json!({
            "op": "stop",
            "project": "om",
            "branch": "test"
        }),
    );
    let (ok, message) = action_result(&events).expect("应回传结果");
    assert!(!ok);
    assert!(message.contains("构建尚未开始"), "{message}");
    assert!(http.post_requests().is_empty(), "无记录时不得发请求");
    plugin.shutdown();
}

#[test]
fn stop_build_posts_to_stop_endpoint_and_clears_pending() {
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/crumbIssuer/api/json"),
        text_response(
            200,
            r#"{"crumb":"abc","crumbRequestField":"Jenkins-Crumb"}"#,
        ),
    );
    http.post(
        &format!("{server}/job/server-builder-image/5/stop"),
        vec![response(200, json!({}))],
    );
    let storage = Arc::new(MemoryStorage::default());
    storage.preload(
        "pending",
        json!({ "backend:om:test": { "at": 1, "number": 5 } }),
    );
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    let events = invoke_action(
        &plugin,
        json!({
            "op": "stop",
            "project": "om",
            "branch": "test"
        }),
    );
    assert_eq!(
        action_result(&events),
        Some((true, "已中止 om（test）#5".to_owned())),
        "中止成功应回传结果"
    );
    let posts = http.post_requests();
    assert_eq!(posts.len(), 1);
    assert!(
        posts[0].url.ends_with("/job/server-builder-image/5/stop"),
        "{}",
        posts[0].url
    );
    assert_eq!(
        posts[0].headers["Jenkins-Crumb"],
        json!("abc"),
        "中止同样需要 crumb"
    );
    let pending: Value = serde_json::from_str(&storage.get("pending").expect("pending 仍存在"))
        .expect("pending 为 JSON");
    assert!(pending.get("backend:om:test").is_none(), "成功后应清除记录");
    plugin.shutdown();
}

#[test]
fn stop_build_cancels_queued_item_before_start() {
    // 排队中的构建还没有构建号，/job/{n}/stop 必然 404，应改为取消队列项。
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/crumbIssuer/api/json"),
        text_response(
            200,
            r#"{"crumb":"abc","crumbRequestField":"Jenkins-Crumb"}"#,
        ),
    );
    http.get(
        &format!("{server}/queue/item/24456/api/json"),
        text_response(200, r#"{"id":24456}"#),
    );
    http.post(
        &format!("{server}/queue/cancelItem"),
        vec![text_response(204, "")],
    );
    let storage = Arc::new(MemoryStorage::default());
    storage.preload(
        "pending",
        json!({ "backend:tm:test": { "at": 1, "number": 1876, "queue": 24456 } }),
    );
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    let events = invoke_action(
        &plugin,
        json!({ "op": "stop", "project": "tm", "branch": "test" }),
    );
    assert_eq!(
        action_result(&events),
        Some((true, "已取消 tm（test）排队构建".to_owned()))
    );
    let posts = http.post_requests();
    assert_eq!(posts.len(), 1);
    assert!(
        posts[0].url.contains("/queue/cancelItem?id=24456"),
        "{}",
        posts[0].url
    );
    assert_eq!(posts[0].headers["Jenkins-Crumb"], json!("abc"));
    let pending: Value = serde_json::from_str(&storage.get("pending").expect("pending 仍存在"))
        .expect("pending 为 JSON");
    assert!(pending.get("backend:tm:test").is_none(), "取消后应清除记录");
    plugin.shutdown();
}

#[test]
fn stop_build_falls_back_to_stop_when_queue_item_already_running() {
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/crumbIssuer/api/json"),
        text_response(
            200,
            r#"{"crumb":"abc","crumbRequestField":"Jenkins-Crumb"}"#,
        ),
    );
    http.get(
        &format!("{server}/queue/item/24456/api/json"),
        text_response(200, r#"{"id":24456,"executable":{"number":1876}}"#),
    );
    http.post(
        &format!("{server}/job/server-builder-image/1876/stop"),
        vec![response(200, json!({}))],
    );
    let storage = Arc::new(MemoryStorage::default());
    storage.preload(
        "pending",
        json!({ "backend:tm:test": { "at": 1, "number": 1876, "queue": 24456 } }),
    );
    let plugin = spawn(action_config(server, true), http.clone(), storage);

    let events = invoke_action(
        &plugin,
        json!({ "op": "stop", "project": "tm", "branch": "test" }),
    );
    assert_eq!(
        action_result(&events),
        Some((true, "已中止 tm（test）#1876".to_owned()))
    );
    let posts = http.post_requests();
    assert_eq!(posts.len(), 1);
    assert!(
        posts[0]
            .url
            .ends_with("/job/server-builder-image/1876/stop"),
        "开始后应改按构建号中止：{}",
        posts[0].url
    );
    plugin.shutdown();
}

#[test]
fn trigger_build_records_queue_item_id() {
    // 触发响应 Location 指向队列项，中止排队中的构建要靠它。
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/job/server-builder-image/api/json"),
        response(200, json!({ "nextBuildNumber": 1876 })),
    );
    let mut accepted = response(201, json!({}));
    accepted.headers = json!({ "location": "https://jenkins.example.com/queue/item/24456/" });
    http.post(
        &format!("{server}/job/server-builder-image/buildWithParameters"),
        vec![accepted],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    invoke_action(
        &plugin,
        json!({ "op": "trigger", "project": "tm", "branch": "test" }),
    );
    let pending: Value = serde_json::from_str(&storage.get("pending").expect("应写入 pending"))
        .expect("pending 为 JSON");
    assert_eq!(
        pending["backend:tm:test"]["queue"],
        json!(24456),
        "应记录队列项 id，供排队期间中止使用"
    );
    plugin.shutdown();
}

#[test]
fn stop_build_falls_back_to_queue_when_build_number_missing() {
    // 触发被 Jenkins 合并成同队列项时拿不到队列 id：按号中止 404，
    // 应回查队列并按参数匹配，取消那个等待中的构建。
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/crumbIssuer/api/json"),
        text_response(
            200,
            r#"{"crumb":"abc","crumbRequestField":"Jenkins-Crumb"}"#,
        ),
    );
    http.get(
        &format!("{server}/queue/api/json"),
        text_response(
            200,
            r#"{"items":[{"id":24463,"task":{"url":"https://jenkins.example.com/job/server-builder-image/"},"params":"PROJECT=tm\nBRANCH_NAME=test\n"}]}"#,
        ),
    );
    http.get(
        &format!("{server}/queue/item/24463/api/json"),
        text_response(200, r#"{"id":24463}"#),
    );
    http.post(
        &format!("{server}/job/server-builder-image/1876/stop"),
        vec![failed_response(404, "")],
    );
    http.post(
        &format!("{server}/queue/cancelItem"),
        vec![text_response(204, "")],
    );
    let storage = Arc::new(MemoryStorage::default());
    storage.preload(
        "pending",
        json!({ "backend:tm:test": { "at": 1, "number": 1876 } }),
    );
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    let events = invoke_action(
        &plugin,
        json!({ "op": "stop", "project": "tm", "branch": "test" }),
    );
    assert_eq!(
        action_result(&events),
        Some((true, "已取消 tm（test）排队构建".to_owned()))
    );
    let posts = http.post_requests();
    assert!(
        posts
            .iter()
            .any(|post| post.url.contains("/queue/cancelItem?id=24463")),
        "应取消匹配到的队列项"
    );
    plugin.shutdown();
}

#[test]
fn card_carries_builds_sorted_with_unbuilt_last() {
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": [
            {"name": "folder/om", "url": format!("{server}/job/folder/job/om/"), "_class": "hudson.model.FreeStyleProject"},
            {"name": "folder/wm", "url": format!("{server}/job/folder/job/wm/"), "_class": "hudson.model.FreeStyleProject"}
        ]}),
    );
    http.builds(
        &format!("{server}/job/folder/job/om"),
        vec![build_response(
            12,
            false,
            Some("SUCCESS"),
            vec![],
            Some("main"),
            "om",
            &format!("{server}/job/folder/job/om/12/"),
        )],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(config(server), http.clone(), storage);

    let events = poll(&plugin);
    let builds = &card(&events).expect("卡片").builds;
    assert_eq!(builds.len(), 2, "已构建与未构建各一条");
    assert_eq!(builds[0].job, "folder/om");
    assert_eq!(builds[0].name, "om");
    assert_eq!(builds[0].folder, "folder");
    assert_eq!(builds[0].number, 12);
    assert_eq!(builds[0].branch, "main");
    assert_eq!(builds[0].project, "om");
    assert!(!builds[0].building);
    assert_eq!(builds[1].job, "folder/wm", "未构建排最后");
    assert_eq!(builds[1].number, 0);
    assert_eq!(builds[1].folder, "folder");
    plugin.shutdown();
}

#[test]
fn frontend_test_trigger_posts_to_same_name_job() {
    // 前端测试构建走同名独立 Job，参数为分支、宿主与留空的 MAIL。
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/crumbIssuer/api/json"),
        text_response(
            200,
            r#"{"crumb":"abc","crumbRequestField":"Jenkins-Crumb"}"#,
        ),
    );
    http.get(
        &format!("{server}/job/om-web/api/json"),
        response(200, json!({ "nextBuildNumber": 5 })),
    );
    http.post(
        &format!("{server}/job/om-web/buildWithParameters"),
        vec![response(201, json!({}))],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    let events = invoke_action(
        &plugin,
        json!({
            "op": "trigger",
            "kind": "frontend",
            "project": "om-web",
            "branch": "test"
        }),
    );
    assert_eq!(
        action_result(&events),
        Some((true, "已触发 om-web（test）构建".to_owned()))
    );
    let posts = http.post_requests();
    assert_eq!(posts.len(), 1, "应只发一次触发请求");
    assert_eq!(
        posts[0].url,
        format!("{server}/job/om-web/buildWithParameters"),
        "前端测试必须打到同名 Job"
    );
    let form = posts[0].form.clone().expect("表单请求体");
    assert_eq!(form["BRANCH_NAME"], json!("test"));
    assert_eq!(form["SERVER_HOST"], json!("http://10.10.0.215"));
    assert_eq!(form["MAIL"], json!(""), "MAIL 默认留空");
    assert!(
        form.get("PROJECT").is_none(),
        "前端测试 Job 无项目名参数：{form:?}"
    );
    let pending: Value = serde_json::from_str(&storage.get("pending").expect("应写入 pending"))
        .expect("pending 为 JSON");
    assert_eq!(
        pending["frontend:om-web:test"]["number"],
        json!(5),
        "前端在途记录必须带 frontend 前缀"
    );
    plugin.shutdown();
}

#[test]
fn frontend_main_trigger_posts_only_project_name_to_shared_job() {
    // 前端生产走固定共享 Job client-prod，只传项目名。
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/view/prod/job/client-prod/api/json"),
        response(200, json!({ "nextBuildNumber": 9 })),
    );
    http.post(
        &format!("{server}/view/prod/job/client-prod/buildWithParameters"),
        vec![response(201, json!({}))],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    let events = invoke_action(
        &plugin,
        json!({
            "op": "trigger",
            "kind": "frontend",
            "project": "om-web",
            "branch": "main"
        }),
    );
    assert_eq!(
        action_result(&events),
        Some((true, "已触发 om-web（main）构建".to_owned()))
    );
    let posts = http.post_requests();
    assert_eq!(posts.len(), 1);
    assert_eq!(
        posts[0].url,
        format!("{server}/view/prod/job/client-prod/buildWithParameters")
    );
    let form = posts[0].form.clone().expect("表单请求体");
    assert_eq!(form["PROJECT_NAME"], json!("om-web"));
    assert_eq!(form.as_object().expect("表单为对象").len(), 1, "只传项目名");
    let pending: Value = serde_json::from_str(&storage.get("pending").expect("应写入 pending"))
        .expect("pending 为 JSON");
    assert_eq!(pending["frontend:om-web:main"]["number"], json!(9));
    plugin.shutdown();
}

#[test]
fn frontend_and_backend_same_project_pending_keys_do_not_collide() {
    // 前后端同名项目同时构建时，在途记录按类型前缀隔离。
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/crumbIssuer/api/json"),
        text_response(
            200,
            r#"{"crumb":"abc","crumbRequestField":"Jenkins-Crumb"}"#,
        ),
    );
    http.get(
        &format!("{server}/job/server-builder-image/api/json"),
        response(200, json!({ "nextBuildNumber": 41 })),
    );
    http.get(
        &format!("{server}/job/om/api/json"),
        response(200, json!({ "nextBuildNumber": 42 })),
    );
    http.post(
        &format!("{server}/job/server-builder-image/buildWithParameters"),
        vec![response(201, json!({}))],
    );
    http.post(
        &format!("{server}/job/om/buildWithParameters"),
        vec![response(201, json!({}))],
    );
    let storage = Arc::new(MemoryStorage::default());
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    invoke_action(
        &plugin,
        json!({ "op": "trigger", "kind": "backend", "project": "om", "branch": "test" }),
    );
    invoke_action(
        &plugin,
        json!({ "op": "trigger", "kind": "frontend", "project": "om", "branch": "test" }),
    );
    let pending: Value = serde_json::from_str(&storage.get("pending").expect("应写入 pending"))
        .expect("pending 为 JSON");
    assert_eq!(pending["backend:om:test"]["number"], json!(41));
    assert_eq!(pending["frontend:om:test"]["number"], json!(42));
    assert_eq!(pending.as_object().expect("对象").len(), 2);
    plugin.shutdown();
}

#[test]
fn frontend_main_stop_falls_back_to_build_param_lookup() {
    // 前端生产共享 Job 拿不到队列项时，按 PROJECT_NAME 回查构建号再中止。
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/crumbIssuer/api/json"),
        text_response(
            200,
            r#"{"crumb":"abc","crumbRequestField":"Jenkins-Crumb"}"#,
        ),
    );
    http.get(
        &format!("{server}/queue/api/json"),
        text_response(200, r#"{"items":[]}"#),
    );
    http.get(
        &format!("{server}/view/prod/job/client-prod/api/json"),
        text_response(
            200,
            r#"{"builds":[{"number":12,"building":true,"actions":[{"parameters":[{"name":"PROJECT_NAME","value":"om-web"}]}]}]}"#,
        ),
    );
    http.post(
        &format!("{server}/view/prod/job/client-prod/12/stop"),
        vec![response(200, json!({}))],
    );
    let storage = Arc::new(MemoryStorage::default());
    storage.preload(
        "pending",
        json!({ "frontend:om-web:main": { "at": 1, "number": 0 } }),
    );
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    let events = invoke_action(
        &plugin,
        json!({
            "op": "stop",
            "kind": "frontend",
            "project": "om-web",
            "branch": "main"
        }),
    );
    assert_eq!(
        action_result(&events),
        Some((true, "已中止 om-web（main）#12".to_owned()))
    );
    let posts = http.post_requests();
    assert_eq!(posts.len(), 1);
    assert!(
        posts[0].url.ends_with("/view/prod/job/client-prod/12/stop"),
        "应按回查到的构建号中止：{}",
        posts[0].url
    );
    plugin.shutdown();
}

#[test]
fn frontend_test_stop_matches_queue_by_branch_param() {
    // 前端测试 Job 无项目名参数，中止回查按 BRANCH_NAME 匹配队列项。
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/crumbIssuer/api/json"),
        text_response(
            200,
            r#"{"crumb":"abc","crumbRequestField":"Jenkins-Crumb"}"#,
        ),
    );
    http.get(
        &format!("{server}/queue/api/json"),
        text_response(
            200,
            r#"{"items":[{"id":24470,"task":{"url":"https://jenkins.example.com/job/om-web/"},"params":"BRANCH_NAME=test\nSERVER_HOST=http://10.10.0.215\n"}]}"#,
        ),
    );
    http.get(
        &format!("{server}/queue/item/24470/api/json"),
        text_response(200, r#"{"id":24470}"#),
    );
    http.post(
        &format!("{server}/queue/cancelItem"),
        vec![text_response(204, "")],
    );
    let storage = Arc::new(MemoryStorage::default());
    storage.preload(
        "pending",
        json!({ "frontend:om-web:test": { "at": 1, "number": 0 } }),
    );
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    let events = invoke_action(
        &plugin,
        json!({
            "op": "stop",
            "kind": "frontend",
            "project": "om-web",
            "branch": "test"
        }),
    );
    assert_eq!(
        action_result(&events),
        Some((true, "已取消 om-web（test）排队构建".to_owned()))
    );
    assert!(
        http.post_requests()
            .iter()
            .any(|post| post.url.contains("/queue/cancelItem?id=24470")),
        "应按分支参数匹配并取消队列项"
    );
    plugin.shutdown();
}

#[test]
fn frontend_main_stop_reports_unknown_build_when_params_unreadable() {
    // 共享 Job 既无排队项、参数回查也匹配不到时，必须明确失败，不能误伤其他构建。
    let server = "https://jenkins.example.com";
    let http = JenkinsHttp::new();
    http.get(
        &format!("{server}/crumbIssuer/api/json"),
        text_response(
            200,
            r#"{"crumb":"abc","crumbRequestField":"Jenkins-Crumb"}"#,
        ),
    );
    http.get(
        &format!("{server}/queue/api/json"),
        text_response(200, r#"{"items":[]}"#),
    );
    http.get(
        &format!("{server}/view/prod/job/client-prod/api/json"),
        text_response(
            200,
            r#"{"builds":[{"number":12,"building":true,"actions":[{"parameters":[{"name":"PROJECT_NAME","value":"wm-web"}]}]}]}"#,
        ),
    );
    let storage = Arc::new(MemoryStorage::default());
    storage.preload(
        "pending",
        json!({ "frontend:om-web:main": { "at": 1, "number": 0 } }),
    );
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    let events = invoke_action(
        &plugin,
        json!({
            "op": "stop",
            "kind": "frontend",
            "project": "om-web",
            "branch": "main"
        }),
    );
    let (ok, message) = action_result(&events).expect("应回传结果");
    assert!(!ok);
    assert!(
        message.contains("无法确定对应构建"),
        "应提示无法确定对应构建：{message}"
    );
    assert!(
        http.post_requests().is_empty(),
        "匹配不到时不得发出中止请求"
    );
    plugin.shutdown();
}

/// 预置某个 Job 的在途状态：已通知上一号数，本轮观察该号数构建结束。
fn preload_jenkins_job_state(
    storage: &MemoryStorage,
    job_name: &str,
    project: &str,
    branch: &str,
    number: u64,
) {
    let mut jobs = serde_json::Map::new();
    jobs.insert(
        format!("j:{job_name}"),
        json!({
            "initialized": true,
            "lastNumber": number,
            "notifiedBuild": number.saturating_sub(1),
            "lastResult": "BUILDING",
            "lastTimestamp": 0,
            "lastDuration": 0,
            "lastUrl": "",
            "lastBranch": branch,
            "lastProject": project,
            "shownCommits": []
        }),
    );
    storage.preload("jobs", Value::Object(jobs));
}

#[test]
fn local_prod_success_upgrades_to_critical_and_clears_pending() {
    let server = "https://jenkins.example.com";
    let job = format!("{server}/job/server-builder-image");
    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": [
            {"name": "server-builder-image", "url": format!("{job}/"), "_class": "org.jenkinsci.plugins.workflow.job.WorkflowJob"}
        ]}),
    );
    http.builds(
        &job,
        vec![build_response(
            41,
            false,
            Some("SUCCESS"),
            vec![],
            Some("main"),
            "om",
            &format!("{job}/41/"),
        )],
    );
    let storage = Arc::new(MemoryStorage::default());
    preload_jenkins_job_state(&storage, "server-builder-image", "om", "main", 41);
    storage.preload("server", json!(server));
    storage.preload(
        "pending",
        json!({
            "backend:om:main": {
                "at": 1,
                "number": 41,
                "queue": 0,
                "project": "om",
                "kind": "backend",
                "branch": "main"
            }
        }),
    );
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    let notes = notifications(&poll(&plugin));
    assert_eq!(notes.len(), 1, "应只发一条构建结束通知：{notes:?}");
    assert_eq!(
        notes[0].severity, "critical",
        "本机手动触发的生产成功构建应为紧急级"
    );
    assert_eq!(
        notes[0].dedup_key.as_deref(),
        Some("server-builder-image#41:end")
    );
    let pending: Value = serde_json::from_str(&storage.get("pending").expect("pending 应保留"))
        .expect("pending 为 JSON");
    assert!(
        pending.get("backend:om:main").is_none(),
        "构建完成后应清掉本机触发记录"
    );
    plugin.shutdown();
}

#[test]
fn local_prod_failure_keeps_warn_and_clears_pending() {
    let server = "https://jenkins.example.com";
    let job = format!("{server}/job/server-builder-image");
    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": [
            {"name": "server-builder-image", "url": format!("{job}/"), "_class": "org.jenkinsci.plugins.workflow.job.WorkflowJob"}
        ]}),
    );
    http.builds(
        &job,
        vec![build_response(
            41,
            false,
            Some("FAILURE"),
            vec![],
            Some("main"),
            "om",
            &format!("{job}/41/"),
        )],
    );
    let storage = Arc::new(MemoryStorage::default());
    preload_jenkins_job_state(&storage, "server-builder-image", "om", "main", 41);
    storage.preload("server", json!(server));
    storage.preload(
        "pending",
        json!({
            "backend:om:main": { "at": 1, "number": 41, "queue": 0, "project": "om", "kind": "backend", "branch": "main" }
        }),
    );
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    let notes = notifications(&poll(&plugin));
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].severity, "warn", "失败构建保持警告级");
    let pending: Value = serde_json::from_str(&storage.get("pending").expect("pending 应保留"))
        .expect("pending 为 JSON");
    assert!(
        pending.get("backend:om:main").is_none(),
        "失败构建同样已结束，应清掉本机触发记录"
    );
    plugin.shutdown();
}

#[test]
fn prod_success_without_local_pending_stays_info() {
    let server = "https://jenkins.example.com";
    let job = format!("{server}/job/server-builder-image");
    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": [
            {"name": "server-builder-image", "url": format!("{job}/"), "_class": "org.jenkinsci.plugins.workflow.job.WorkflowJob"}
        ]}),
    );
    http.builds(
        &job,
        vec![build_response(
            41,
            false,
            Some("SUCCESS"),
            vec![],
            Some("main"),
            "om",
            &format!("{job}/41/"),
        )],
    );
    let storage = Arc::new(MemoryStorage::default());
    preload_jenkins_job_state(&storage, "server-builder-image", "om", "main", 41);
    storage.preload("server", json!(server));
    storage.preload(
        "pending",
        json!({
            "backend:wm:main": { "at": 1, "number": 41, "queue": 0, "project": "wm", "kind": "backend", "branch": "main" }
        }),
    );
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    let notes = notifications(&poll(&plugin));
    assert_eq!(notes.len(), 1);
    assert_eq!(
        notes[0].severity, "info",
        "其他生产构建（非本机触发的项目）保持提醒级"
    );
    let pending: Value = serde_json::from_str(&storage.get("pending").expect("pending 应保留"))
        .expect("pending 为 JSON");
    assert!(
        pending.get("backend:wm:main").is_some(),
        "未匹配的在途记录不应被误删"
    );
    plugin.shutdown();
}

#[test]
fn frontend_local_prod_success_upgrades_without_branch_param() {
    // 前端生产共享 Job 只传 PROJECT_NAME，没有 BRANCH_NAME 参数，按 Job 短名识别为生产。
    let server = "https://jenkins.example.com";
    let job = format!("{server}/job/client-prod");
    let http = JenkinsHttp::new();
    http.container(
        server,
        json!({"jobs": [
            {"name": "client-prod", "url": format!("{job}/"), "_class": "org.jenkinsci.plugins.workflow.job.WorkflowJob"}
        ]}),
    );
    http.builds(
        &job,
        vec![response(
            200,
            json!({
                "number": 9,
                "building": false,
                "result": "SUCCESS",
                "timestamp": 1_700_000_000_009u64,
                "duration": 65_000,
                "url": format!("{job}/9/"),
                "actions": [{ "parameters": [{ "name": "PROJECT_NAME", "value": "om-web" }] }],
                "changeSet": { "items": [] }
            }),
        )],
    );
    let storage = Arc::new(MemoryStorage::default());
    preload_jenkins_job_state(&storage, "client-prod", "om-web", "", 9);
    storage.preload("server", json!(server));
    storage.preload(
        "pending",
        json!({
            "frontend:om-web:main": {
                "at": 1,
                "number": 9,
                "queue": 0,
                "project": "om-web",
                "kind": "frontend",
                "branch": "main"
            }
        }),
    );
    let plugin = spawn(action_config(server, true), http.clone(), storage.clone());

    let notes = notifications(&poll(&plugin));
    assert_eq!(notes.len(), 1);
    assert_eq!(
        notes[0].severity, "critical",
        "本机手动触发的前端生产成功构建同样应为紧急级"
    );
    let pending: Value = serde_json::from_str(&storage.get("pending").expect("pending 应保留"))
        .expect("pending 为 JSON");
    assert!(pending.get("frontend:om-web:main").is_none());
    plugin.shutdown();
}
