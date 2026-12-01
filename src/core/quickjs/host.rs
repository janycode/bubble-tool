//! 宿主能力绑定：HTTP stub、插件级内存 KV、通知、卡片、外链与日志。
//!
//! 绑定方式：Rust 侧只注册最小化的 `__bubble_host.*` 原生函数（参数/返回值均为
//! JSON 字符串），随后求值一段 JS 前导脚本，把原生函数包装成协议要求的
//! `ctx.http.request/batch`、`ctx.storage.*` 等对象 API，并删除全局原始句柄。
//! 这样宿主函数不需要在 Rust 里构建复杂 JS 对象，错误信息与 JSON 序列化也集中在一处。

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use crossbeam_channel::Sender;
use rquickjs::{Ctx, Function, Object};

use super::{CardUpdate, HttpRequest, HttpStub, Notification, PluginEvent, MAX_BATCH_REQUESTS};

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
      remove: (key) => { host.storageRemove(String(key)); },
    },
    notify: (obj) => { unwrap(host.notify(JSON.stringify(obj))); },
    setCard: (obj) => { unwrap(host.setCard(JSON.stringify(obj))); },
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
}

impl HostBridge {
    pub(crate) fn new(
        plugin_id: String,
        events: Sender<PluginEvent>,
        http: Arc<dyn HttpStub>,
        storage_limit_bytes: usize,
    ) -> Self {
        Self {
            plugin_id,
            events,
            http,
            storage: RefCell::new(BTreeMap::new()),
            storage_bytes: Cell::new(0),
            storage_limit_bytes,
        }
    }

    fn emit(&self, event: PluginEvent) {
        let _ = self.events.send(event);
    }

    fn log(&self, level: &str, message: &str) -> Result<(), String> {
        if !matches!(level, "debug" | "info" | "warn" | "error") {
            return Err(format!("ctx.log 不支持的级别：{level}"));
        }
        // 敏感信息打码的挂点：M2 在进入日志系统前统一处理 message。
        tracing::info!(
            plugin = %self.plugin_id,
            plugin_level = level,
            "{message}"
        );
        self.emit(PluginEvent::Log {
            level: level.to_string(),
            message: message.to_string(),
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
        self.emit(PluginEvent::Card(card));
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
        let response = self.http.request(request);
        serde_json::to_string(&response).map_err(|error| format!("HTTP 响应序列化失败：{error}"))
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
        let responses: Vec<_> = requests
            .into_iter()
            .map(|request| self.http.request(request))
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
        Ok(())
    }

    fn storage_remove(&self, key: &str) {
        let removed = self.storage.borrow_mut().remove(key);
        if let Some(value) = removed {
            self.storage_bytes.set(
                self.storage_bytes
                    .get()
                    .saturating_sub(key.len() + value.len()),
            );
        }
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
            Function::new(ctx.clone(), move |key: String| host.storage_remove(&key))?,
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
