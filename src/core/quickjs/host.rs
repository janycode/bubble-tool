//! 宿主能力绑定：HTTP stub、插件级内存 KV、通知、卡片、外链与日志。
//!
//! 绑定方式：Rust 侧只注册最小化的 `__bubble_host.*` 原生函数（参数/返回值均为
//! JSON 字符串），随后求值一段 JS 前导脚本，把原生函数包装成协议要求的
//! `ctx.http.request/batch`、`ctx.storage.*` 等对象 API，并删除全局原始句柄。
//! 这样宿主函数不需要在 Rust 里构建复杂 JS 对象，错误信息与 JSON 序列化也集中在一处。

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crossbeam_channel::Sender;
use rquickjs::{Ctx, Function, Object};

use super::{
    CardUpdate, HttpRequest, HttpResponse, HttpStub, Notification, PluginEvent, StorageBackend,
    MAX_BATCH_REQUESTS,
};

/// JS 前导脚本：把 `__bubble_host` 原生函数包装为协议中的 `ctx` 对象。
///
/// 原生函数均为同步调用，只返回 `{ok, data|error}` JSON envelope：Rust 闭包不捕获
/// `Ctx`（否则会与 JSContext 形成引用环，Runtime 释放时 QuickJS 断言失败），
/// 错误解包与异常抛出都在 JS 侧完成。
const PRELUDE_JS: &str = r#"
(() => {
  const host = globalThis.__bubble_host;
  const unwrap = (raw) => {
    const result = JSON.parse(raw);
    if (!result.ok) throw new Error(result.error);
    return result.data;
  };
  globalThis.__bubble_ctx = {
    http: {
      request: (req) => unwrap(host.httpRequest(JSON.stringify(req))),
      batch: (reqs) => unwrap(host.httpBatch(JSON.stringify(reqs))),
    },
    storage: {
      get: (key) => {
        const raw = host.storageGet(String(key));
        if (raw === null || raw === undefined) return undefined;
        return JSON.parse(raw);
      },
      set: (key, value) => { unwrap(host.storageSet(String(key), JSON.stringify(value))); },
      remove: (key) => { unwrap(host.storageRemove(String(key))); },
    },
    notify: (obj) => { unwrap(host.notify(JSON.stringify(obj))); },
    setCard: (obj) => { unwrap(host.setCard(JSON.stringify(obj))); },
    actionResult: (obj) => { unwrap(host.actionResult(JSON.stringify(obj))); },
    openUrl: (url) => { unwrap(host.openUrl(String(url))); },
    log: (level, message) => { unwrap(host.log(String(level), String(message))); },
  };
  delete globalThis.__bubble_host;
})();
"#;

/// 成功 envelope；`data` 为已序列化的 JSON。
fn ok_envelope(data: Option<String>) -> String {
    match data {
        Some(data) => format!(r#"{{"ok":true,"data":{data}}}"#),
        None => r#"{"ok":true}"#.to_string(),
    }
}

/// 失败 envelope；由 JS 前导脚本转成 `Error(message)`。
fn error_envelope(message: &str) -> String {
    serde_json::json!({ "ok": false, "error": message }).to_string()
}

/// 插件线程内的宿主状态；`Rc` 由绑定闭包与线程共享。
pub(crate) struct HostBridge {
    plugin_id: String,
    events: Sender<PluginEvent>,
    http: Arc<dyn HttpStub>,
    storage: RefCell<BTreeMap<String, String>>,
    storage_bytes: Cell<usize>,
    storage_limit_bytes: usize,
    persist: Option<Arc<dyn StorageBackend>>,
}

impl HostBridge {
    pub(crate) fn new(
        plugin_id: String,
        events: Sender<PluginEvent>,
        http: Arc<dyn HttpStub>,
        storage_limit_bytes: usize,
        persist: Option<Arc<dyn StorageBackend>>,
    ) -> Self {
        // 先恢复已落盘的 KV；字节额度按 key+value 累计（与写入校验口径一致）。
        let storage = persist
            .as_ref()
            .map(|backend| backend.load())
            .unwrap_or_default();
        let storage_bytes = storage
            .iter()
            .map(|(key, value)| key.len() + value.len())
            .sum();
        Self {
            plugin_id,
            events,
            http,
            storage: RefCell::new(storage),
            storage_bytes: Cell::new(storage_bytes),
            storage_limit_bytes,
            persist,
        }
    }

    fn emit(&self, event: PluginEvent) {
        let _ = self.events.send(event);
    }

    fn log(&self, level: &str, message: &str) -> Result<(), String> {
        // 复用声明式插件的 URL 凭据清洗：去掉 userinfo/查询串/片段后再落日志与事件。
        let message = crate::core::plugins::engine::PluginEngine::redact_error(message);
        match level {
            "debug" => tracing::debug!(
                plugin = %self.plugin_id,
                plugin_level = level,
                "{message}"
            ),
            "info" => tracing::info!(
                plugin = %self.plugin_id,
                plugin_level = level,
                "{message}"
            ),
            "warn" => tracing::warn!(
                plugin = %self.plugin_id,
                plugin_level = level,
                "{message}"
            ),
            "error" => tracing::error!(
                plugin = %self.plugin_id,
                plugin_level = level,
                "{message}"
            ),
            _ => return Err(format!("ctx.log 不支持的级别：{level}")),
        }
        self.emit(PluginEvent::Log {
            level: level.to_string(),
            message,
        });
        Ok(())
    }

    fn notify(&self, payload: &str) -> Result<(), String> {
        let notification: Notification = serde_json::from_str(payload)
            .map_err(|error| format!("ctx.notify 参数不符合通知模型：{error}"))?;
        if !matches!(notification.severity.as_str(), "info" | "warn" | "critical") {
            return Err(format!(
                "ctx.notify severity 取值无效：{}",
                notification.severity
            ));
        }
        if notification.actions.len() > 2 {
            return Err("ctx.notify actions 最多 2 个".to_string());
        }
        for action in &notification.actions {
            if action.label.is_empty() {
                return Err("ctx.notify action.label 不能为空".to_string());
            }
            if action.open_url.is_none() && action.action_id.is_none() {
                return Err("ctx.notify action 需要 openUrl 或 actionId".to_string());
            }
        }
        self.emit(PluginEvent::Notification(notification));
        Ok(())
    }

    fn set_card(&self, payload: &str) -> Result<(), String> {
        let card: CardUpdate = serde_json::from_str(payload)
            .map_err(|error| format!("ctx.setCard 参数不符合卡片模型：{error}"))?;
        if !matches!(card.status.as_str(), "neutral" | "ok" | "warn" | "critical") {
            return Err(format!("ctx.setCard status 取值无效：{}", card.status));
        }
        for item in &card.items {
            if !matches!(item.tone.as_str(), "neutral" | "ok" | "warn" | "critical") {
                return Err(format!("ctx.setCard tone 取值无效：{}", item.tone));
            }
        }
        if let Some(link) = card.link.as_deref() {
            if !(link.starts_with("https://") || link.starts_with("http://")) {
                return Err(format!("ctx.setCard link 仅接受 http(s) 链接：{link}"));
            }
        }
        self.emit(PluginEvent::Card(card));
        Ok(())
    }

    /// 写操作结果回传：只接受 `{ok, message}`，消息复用日志的凭据清洗。
    fn action_result(&self, payload: &str) -> Result<(), String> {
        let value: serde_json::Value = serde_json::from_str(payload)
            .map_err(|error| format!("ctx.actionResult 参数无效：{error}"))?;
        let object = value
            .as_object()
            .ok_or_else(|| "ctx.actionResult 参数必须是对象".to_owned())?;
        let ok = object
            .get("ok")
            .and_then(serde_json::Value::as_bool)
            .ok_or_else(|| "ctx.actionResult.ok 必须是布尔值".to_owned())?;
        let message = object
            .get("message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_owned();
        let message = crate::core::plugins::engine::PluginEngine::redact_error(&message);
        self.emit(PluginEvent::ActionResult { ok, message });
        Ok(())
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(format!("ctx.openUrl 仅接受 http(s) 链接：{url}"));
        }
        self.emit(PluginEvent::OpenUrl(url.to_string()));
        Ok(())
    }

    fn http_request(&self, payload: &str) -> Result<String, String> {
        let request: HttpRequest = serde_json::from_str(payload)
            .map_err(|error| format!("ctx.http.request 参数无效：{error}"))?;
        let response = self.execute_request(request);
        serde_json::to_string(&response).map_err(|error| format!("HTTP 响应序列化失败：{error}"))
    }

    fn execute_request(&self, request: HttpRequest) -> HttpResponse {
        self.http.try_request(request).unwrap_or_else(|message| {
            tracing::warn!(
                plugin = %self.plugin_id,
                error = %message,
                "插件 HTTP 请求被宿主代理拒绝"
            );
            HttpResponse::failed(message)
        })
    }

    fn http_batch(&self, payload: &str) -> Result<String, String> {
        let requests: Vec<HttpRequest> = serde_json::from_str(payload)
            .map_err(|error| format!("ctx.http.batch 参数无效：{error}"))?;
        if requests.len() > MAX_BATCH_REQUESTS {
            return Err(format!(
                "ctx.http.batch 单次最多 {MAX_BATCH_REQUESTS} 个请求，收到 {}",
                requests.len()
            ));
        }
        if requests.is_empty() {
            return Ok("[]".to_owned());
        }

        // 真实并发（≤8），结果按入参下标回收，保证返回顺序与请求顺序一致。
        let workers = requests.len().min(MAX_BATCH_REQUESTS);
        let next = AtomicUsize::new(0);
        let slots: Mutex<Vec<Option<Result<HttpResponse, String>>>> =
            Mutex::new((0..requests.len()).map(|_| None).collect());
        {
            let http = self.http.clone();
            let plugin_id = self.plugin_id.clone();
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    let http = http.clone();
                    let plugin_id = &plugin_id;
                    let next = &next;
                    let slots = &slots;
                    let requests = &requests;
                    scope.spawn(move || loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(request) = requests.get(index) else {
                            break;
                        };
                        let result = http.try_request(request.clone());
                        if let Err(message) = &result {
                            tracing::warn!(
                                plugin = %plugin_id,
                                error = %message,
                                "插件 HTTP 批量请求被宿主代理拒绝"
                            );
                        }
                        slots.lock().expect("批量结果锁")[index] = Some(result);
                    });
                }
            });
        }
        let results = slots.into_inner().expect("批量结果锁");
        let responses: Vec<HttpResponse> = results
            .into_iter()
            .map(|result| match result {
                Some(Ok(response)) => response,
                Some(Err(message)) => HttpResponse::failed(message),
                None => HttpResponse::failed("批量请求未返回结果"),
            })
            .collect();
        serde_json::to_string(&responses)
            .map_err(|error| format!("HTTP 批量响应序列化失败：{error}"))
    }

    fn storage_get(&self, key: &str) -> Option<String> {
        self.storage.borrow().get(key).cloned()
    }

    fn storage_set(&self, key: &str, value_json: &str) -> Result<(), String> {
        if key.is_empty() {
            return Err("ctx.storage.set key 不能为空".to_string());
        }
        let mut storage = self.storage.borrow_mut();
        let previous = storage
            .get(key)
            .map(|value| key.len() + value.len())
            .unwrap_or(0);
        let projected = self
            .storage_bytes
            .get()
            .saturating_sub(previous)
            .saturating_add(key.len() + value_json.len());
        if projected > self.storage_limit_bytes {
            return Err(format!(
                "ctx.storage 超出 {} 字节上限（本次写入后 {projected} 字节）",
                self.storage_limit_bytes
            ));
        }
        storage.insert(key.to_string(), value_json.to_string());
        self.storage_bytes.set(projected);
        self.persist_storage(&storage)
    }

    /// 把当前 KV 写入持久化后端；未配置后端时保持原型的内存语义。
    fn persist_storage(&self, storage: &BTreeMap<String, String>) -> Result<(), String> {
        match &self.persist {
            Some(backend) => backend
                .save(storage)
                .map_err(|error| format!("ctx.storage 持久化失败：{error}")),
            None => Ok(()),
        }
    }

    fn storage_remove(&self, key: &str) -> Result<(), String> {
        let mut storage = self.storage.borrow_mut();
        let removed = storage.remove(key);
        if let Some(value) = removed {
            self.storage_bytes.set(
                self.storage_bytes
                    .get()
                    .saturating_sub(key.len() + value.len()),
            );
            self.persist_storage(&storage)?;
        }
        Ok(())
    }
}

/// 注册原生宿主函数并求值前导脚本。
///
/// 所有闭包只捕获 `Rc<HostBridge>`，不捕获 `Ctx`/`Context`。
pub(crate) fn install(ctx: &Ctx<'_>, host: Rc<HostBridge>) -> rquickjs::Result<()> {
    let raw = Object::new(ctx.clone())?;

    {
        let host = host.clone();
        raw.set(
            "httpRequest",
            Function::new(ctx.clone(), move |payload: String| {
                match host.http_request(&payload) {
                    Ok(data) => ok_envelope(Some(data)),
                    Err(message) => error_envelope(&message),
                }
            })?,
        )?;
    }
    {
        let host = host.clone();
        raw.set(
            "httpBatch",
            Function::new(ctx.clone(), move |payload: String| {
                match host.http_batch(&payload) {
                    Ok(data) => ok_envelope(Some(data)),
                    Err(message) => error_envelope(&message),
                }
            })?,
        )?;
    }
    {
        let host = host.clone();
        raw.set(
            "storageGet",
            Function::new(ctx.clone(), move |key: String| host.storage_get(&key))?,
        )?;
    }
    {
        let host = host.clone();
        raw.set(
            "storageSet",
            Function::new(ctx.clone(), move |key: String, value: String| {
                match host.storage_set(&key, &value) {
                    Ok(()) => ok_envelope(None),
                    Err(message) => error_envelope(&message),
                }
            })?,
        )?;
    }
    {
        let host = host.clone();
        raw.set(
            "storageRemove",
            Function::new(ctx.clone(), move |key: String| {
                match host.storage_remove(&key) {
                    Ok(()) => ok_envelope(None),
                    Err(message) => error_envelope(&message),
                }
            })?,
        )?;
    }
    {
        let host = host.clone();
        raw.set(
            "notify",
            Function::new(ctx.clone(), move |payload: String| {
                match host.notify(&payload) {
                    Ok(()) => ok_envelope(None),
                    Err(message) => error_envelope(&message),
                }
            })?,
        )?;
    }
    {
        let host = host.clone();
        raw.set(
            "setCard",
            Function::new(ctx.clone(), move |payload: String| {
                match host.set_card(&payload) {
                    Ok(()) => ok_envelope(None),
                    Err(message) => error_envelope(&message),
                }
            })?,
        )?;
    }
    {
        let host = host.clone();
        raw.set(
            "actionResult",
            Function::new(ctx.clone(), move |payload: String| {
                match host.action_result(&payload) {
                    Ok(()) => ok_envelope(None),
                    Err(message) => error_envelope(&message),
                }
            })?,
        )?;
    }
    {
        let host = host.clone();
        raw.set(
            "openUrl",
            Function::new(ctx.clone(), move |url: String| match host.open_url(&url) {
                Ok(()) => ok_envelope(None),
                Err(message) => error_envelope(&message),
            })?,
        )?;
    }
    {
        let host = host.clone();
        raw.set(
            "log",
            Function::new(
                ctx.clone(),
                move |level: String, message: String| match host.log(&level, &message) {
                    Ok(()) => ok_envelope(None),
                    Err(error) => error_envelope(&error),
                },
            )?,
        )?;
    }

    ctx.globals().set("__bubble_host", raw)?;
    ctx.eval::<(), _>(PRELUDE_JS)?;
    Ok(())
}
