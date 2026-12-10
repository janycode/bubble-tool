//! 声明式插件引擎：线性 HTTP 步骤、JSONPath 捕获、触发器与卡片模板。
//!
//! 本模块只做「一轮采集」的纯逻辑：HTTP 通过 [`HttpTransport`] 注入（测试用假实现），
//! 时间由调用方传入 Unix 秒，状态可序列化后由运行时持久化。线程与调度在
//! [`super::runtime`] 中，便于对触发器/退避/基线做确定性测试。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::card::{CardItem, StatusCard};
use super::config::{config_strings, value_to_string};
use super::http::{HttpFetcher, HttpPolicy, HttpRequest, HttpTransport};
use super::jsonpath::{capture_string, JsonPath};
use super::manifest::{Manifest, Step, Trigger, TriggerType};
use super::template::{self, Vars};
use crate::core::notify::{Action, Notification, Severity};

/// 失败退避上限（秒）：10 分钟（协议 §4.3）。
pub const MAX_BACKOFF_SECS: u64 = 10 * 60;

/// 解析错误或单个触发器的持久化状态。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThresholdState {
    /// 条件开始持续成立的 Unix 秒。
    pub since_unix: Option<i64>,
    /// 已提醒过（条件持续期间不重复提醒）。
    pub firing: bool,
}

/// 插件运行时状态，持久化到 `state.json`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginState {
    /// 是否已完成首轮成功采集（基线静默）。
    pub baseline: bool,
    /// 上一轮成功采集的全部捕获变量。
    pub values: BTreeMap<String, String>,
    /// 上一轮成功的实体：key → 字段变量。
    pub entities: BTreeMap<String, BTreeMap<String, String>>,
    /// changed/threshold 上一轮渲染后的值（按触发器状态键）。
    pub trigger_values: BTreeMap<String, String>,
    /// threshold 持续计时状态（按触发器状态键）。
    pub thresholds: BTreeMap<String, ThresholdState>,
    pub failing: bool,
    pub consecutive_failures: u32,
    /// 本轮失败是否已经提醒（恢复时据此决定是否提醒一次）。
    pub failure_notified: bool,
    pub last_error: Option<String>,
    pub last_poll_unix: Option<i64>,
    pub last_success_unix: Option<i64>,
    /// QuickJS 插件 `ctx.storage` 的持久化 KV（key → JSON 字符串）；声明式插件不使用。
    #[serde(default)]
    pub storage: BTreeMap<String, String>,
}

/// 单轮结果状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollStatus {
    Success { baseline: bool },
    Failure { error: String },
}

/// 单轮采集的产物。
#[derive(Debug, Clone, PartialEq)]
pub struct PollReport {
    pub notifications: Vec<Notification>,
    pub card: Option<StatusCard>,
    pub status: PollStatus,
    /// 下一轮建议间隔（正常为 interval，失败按指数退避，上限 10 分钟）。
    pub next_delay_secs: u64,
}

impl PollReport {
    pub fn is_failure(&self) -> bool {
        matches!(self.status, PollStatus::Failure { .. })
    }

    #[allow(dead_code)] // 运行时排障与后续 UI 展示使用
    pub fn error(&self) -> Option<&str> {
        match &self.status {
            PollStatus::Failure { error } => Some(error),
            PollStatus::Success { .. } => None,
        }
    }
}

/// 一轮采集的中间结果：捕获变量、实体字段、最后一个响应 JSON。
type Collected = (
    BTreeMap<String, String>,
    BTreeMap<String, BTreeMap<String, String>>,
    Option<Value>,
);

/// 构造失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineError(pub String);

impl std::fmt::Display for EngineError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for EngineError {}

/// 声明式插件实例。
pub struct PluginEngine {
    manifest: Manifest,
    /// 通知来源标识：实例 id（首个实例即插件 id，附加实例带 `#N`）。
    source: String,
    config: BTreeMap<String, String>,
    fetcher: HttpFetcher,
    state: PluginState,
    trigger_ids: Vec<String>,
    /// 本轮采集的 Unix 秒，供 `{{now}}` 模板与 `now-<n><unit>` 时间变量使用。
    now_unix: i64,
}

impl PluginEngine {
    /// 用已解析配置（含解密后的密码）与持久化状态创建引擎。
    pub fn new(
        manifest: Manifest,
        config_values: &BTreeMap<String, Value>,
        mut state: PluginState,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, EngineError> {
        let source = manifest.id.clone();
        let config = config_strings(&manifest.config, config_values);
        let policy = HttpPolicy::from_permissions(&manifest.permissions.http, &config)
            .map_err(|error| EngineError(format!("HTTP 权限解析失败：{error}")))?;
        // 触发器 id 去重，避免持久化状态互相覆盖。
        let mut seen = BTreeSet::new();
        let mut trigger_ids = Vec::with_capacity(manifest.pipeline.triggers.len());
        for (index, trigger) in manifest.pipeline.triggers.iter().enumerate() {
            let id = trigger.identity(index);
            if !seen.insert(id.clone()) {
                return Err(EngineError(format!("触发器 id 重复：{id}")));
            }
            trigger_ids.push(id);
        }
        if state.consecutive_failures > 0 && !state.failing {
            // 旧状态可能不一致；以失败计数为准恢复退避。
            state.failing = true;
        }
        Ok(Self {
            manifest,
            source,
            config,
            fetcher: HttpFetcher::new(transport, policy),
            state,
            trigger_ids,
            now_unix: 0,
        })
    }

    /// 覆盖通知来源（多实例：传实例 id）。
    pub fn with_source(mut self, source: String) -> Self {
        self.source = source;
        self
    }

    pub fn state(&self) -> &PluginState {
        &self.state
    }

    /// 正常间隔；连续失败时 `interval * 2^failures`，上限 10 分钟。
    pub fn next_delay_secs(&self) -> u64 {
        if self.state.consecutive_failures == 0 {
            return self.manifest.effective_interval();
        }
        let exponent = self.state.consecutive_failures.min(16);
        self.manifest
            .effective_interval()
            .saturating_mul(1u64 << exponent)
            .min(MAX_BACKOFF_SECS)
    }

    /// 执行一轮采集。
    pub fn poll(&mut self, now_unix: i64) -> PollReport {
        self.now_unix = now_unix;
        match self.collect() {
            Ok((captures, entity_vars, _last_json)) => {
                self.apply_success(now_unix, captures, entity_vars)
            }
            Err(error) => self.apply_failure(now_unix, error),
        }
    }

    /// 执行全部步骤，返回捕获变量、实体与最后一个响应 JSON。
    fn collect(&self) -> Result<Collected, String> {
        let mut captures = BTreeMap::new();
        let mut last_json = None;
        for (index, step) in self.manifest.pipeline.steps.iter().enumerate() {
            let request = self.build_request(index, step, &captures)?;
            let response = self
                .fetcher
                .execute(request)
                .map_err(|error| format!("第 {} 步失败：{error}", index + 1))?;
            if !response.is_success() {
                return Err(format!("第 {} 步返回 HTTP {}", index + 1, response.status));
            }
            let last_step = index + 1 == self.manifest.pipeline.steps.len();
            let needs_json = !step.capture.is_empty()
                || (last_step && self.manifest.pipeline.entities.is_some());
            if needs_json {
                let json = response
                    .json()
                    .map_err(|error| format!("第 {} 步响应无效：{error}", index + 1))?;
                if last_step {
                    last_json = Some(json.clone());
                }
                for (name, path) in &step.capture {
                    let path = JsonPath::parse(path)
                        .map_err(|error| format!("capture.{name} 路径无效：{error}"))?;
                    let value = path
                        .capture(&json)
                        .map(|value| capture_string(&value))
                        .unwrap_or_default();
                    captures.insert(name.clone(), value);
                }
            }
        }
        let entity_vars = self.collect_entities(&captures, last_json.as_ref())?;
        Ok((captures, entity_vars, last_json))
    }

    fn build_request(
        &self,
        index: usize,
        step: &Step,
        captures: &BTreeMap<String, String>,
    ) -> Result<HttpRequest, String> {
        let empty = BTreeMap::new();
        let vars = Vars {
            config: &self.config,
            captures,
            extra: &empty,
            now_unix: Some(self.now_unix),
        };
        let url = template::render(&step.request.url, &vars);
        if url.trim().is_empty() {
            return Err(format!("第 {} 步 URL 渲染为空", index + 1));
        }
        let headers = step
            .request
            .headers
            .iter()
            .map(|(name, value)| (name.clone(), template::render(value, &vars)))
            .collect();
        let form = step.request.form.as_ref().map(|form| {
            form.iter()
                .map(|(name, value)| (name.clone(), template::render(value, &vars)))
                .collect()
        });
        let json = step
            .request
            .json
            .as_ref()
            .map(|value| template::render_json(value, &vars));
        Ok(HttpRequest {
            method: step.request.method.to_ascii_uppercase(),
            url,
            headers,
            form,
            json,
            timeout: Duration::from_secs(step.request.effective_timeout()),
        })
    }

    fn collect_entities(
        &self,
        captures: &BTreeMap<String, String>,
        last_json: Option<&Value>,
    ) -> Result<BTreeMap<String, BTreeMap<String, String>>, String> {
        let Some(spec) = &self.manifest.pipeline.entities else {
            return Ok(BTreeMap::new());
        };
        let json = last_json.ok_or_else(|| "entities 需要最后一个步骤返回 JSON".to_owned())?;
        let path =
            JsonPath::parse(&spec.path).map_err(|error| format!("entities.path 无效：{error}"))?;
        let mut entities = BTreeMap::new();
        for (index, item) in path.select(json).into_iter().enumerate() {
            let mut fields = entity_fields(item);
            fields.insert("index".to_owned(), index.to_string());
            let key = template::render(
                &spec.key,
                &Vars {
                    config: &self.config,
                    captures,
                    extra: &fields,
                    now_unix: Some(self.now_unix),
                },
            );
            let key = if key.trim().is_empty() {
                format!("#{index}")
            } else {
                key
            };
            fields.insert("key".to_owned(), key.clone());
            entities.insert(key, fields);
        }
        Ok(entities)
    }

    /// 清洗错误文本中的 URL：去掉 userinfo、查询串与片段，避免 API Key 等
    /// 凭据经 {{error}} 进入气泡、历史或 state.json（plan.md §2.12）。
    pub fn redact_error(message: &str) -> String {
        let mut out = String::with_capacity(message.len());
        let mut rest = message;
        loop {
            let next = ["https://", "http://"]
                .iter()
                .filter_map(|prefix| rest.find(prefix))
                .min();
            let Some(position) = next else {
                out.push_str(rest);
                break;
            };
            out.push_str(&rest[..position]);
            let url = &rest[position..];
            let scheme_len = if url.starts_with("https://") { 8 } else { 7 };
            out.push_str(&url[..scheme_len]);
            let after = &url[scheme_len..];
            let end = after
                .find(|character: char| {
                    character.is_whitespace()
                        || matches!(character, '"' | '\'' | ')' | ']' | '}' | ',' | ';')
                })
                .unwrap_or(after.len());
            let (url_body, tail) = after.split_at(end);
            let authority_end = url_body.find('/').unwrap_or(url_body.len());
            let (authority, path) = url_body.split_at(authority_end);
            let host = match authority.rfind('@') {
                Some(index) => &authority[index + 1..],
                None => authority,
            };
            out.push_str(host);
            match path.find(['?', '#']) {
                Some(index) => {
                    out.push_str(&path[..index]);
                    out.push_str(if path.as_bytes()[index] == b'?' {
                        "?<redacted>"
                    } else {
                        "#<redacted>"
                    });
                }
                None => out.push_str(path),
            }
            rest = tail;
        }
        out
    }

    fn apply_failure(&mut self, now_unix: i64, error: String) -> PollReport {
        let error = Self::redact_error(&error);
        let was_failing = self.state.failing;
        self.state.failing = true;
        self.state.consecutive_failures = self.state.consecutive_failures.saturating_add(1);
        self.state.last_error = Some(error.clone());
        self.state.last_poll_unix = Some(now_unix);

        let mut notifications = Vec::new();
        if !was_failing {
            self.state.failure_notified = true;
            let captures = self.state.values.clone();
            let mut extra = BTreeMap::new();
            extra.insert("error".to_owned(), error.clone());
            for (index, trigger) in self.manifest.pipeline.triggers.iter().enumerate() {
                if trigger.trigger_type != TriggerType::Failure {
                    continue;
                }
                notifications.push(self.notification_for(index, trigger, &captures, &extra, None));
            }
        }
        PollReport {
            notifications,
            card: None,
            status: PollStatus::Failure { error },
            next_delay_secs: self.next_delay_secs(),
        }
    }

    fn apply_success(
        &mut self,
        now_unix: i64,
        captures: BTreeMap<String, String>,
        entity_vars: BTreeMap<String, BTreeMap<String, String>>,
    ) -> PollReport {
        let was_baseline = !self.state.baseline;
        let was_failing = self.state.failing;
        let failure_notified = self.state.failure_notified;
        let previous_values = self.state.values.clone();
        let previous_entities = self.state.entities.clone();
        let previous_trigger_values = self.state.trigger_values.clone();
        let mut notifications = Vec::new();

        // 恢复提醒：只在「失败 → 成功」跳变且失败已提醒时发一次。
        if was_failing && failure_notified {
            for (index, trigger) in self.manifest.pipeline.triggers.iter().enumerate() {
                if trigger.trigger_type != TriggerType::Recovered {
                    continue;
                }
                let empty = BTreeMap::new();
                notifications.push(self.notification_for(
                    index,
                    trigger,
                    &previous_values,
                    &empty,
                    None,
                ));
            }
        }

        let mut next_trigger_values = previous_trigger_values.clone();
        let mut next_thresholds = self.state.thresholds.clone();
        for (index, trigger) in self.manifest.pipeline.triggers.iter().enumerate() {
            let id = &self.trigger_ids[index];
            match trigger.trigger_type {
                TriggerType::Changed => {
                    let vars = Vars {
                        config: &self.config,
                        captures: &captures,
                        extra: &BTreeMap::new(),
                        now_unix: Some(self.now_unix),
                    };
                    let value = trigger.value.as_deref().unwrap_or("");
                    let rendered = template::render(value, &vars);
                    // `in` 为空集合时一律不提醒（用户未选择任何类别）。
                    let filtered_out = trigger
                        .r#in
                        .as_deref()
                        .map(|raw| !parse_in_set(&template::render(raw, &vars)).contains(&rendered))
                        .unwrap_or(false);
                    if !was_baseline && !filtered_out {
                        if let Some(previous) = previous_trigger_values.get(id) {
                            if previous != &rendered {
                                notifications.push(self.notification_for(
                                    index,
                                    trigger,
                                    &captures,
                                    &BTreeMap::new(),
                                    None,
                                ));
                            }
                        }
                    }
                    next_trigger_values.insert(id.clone(), rendered);
                }
                TriggerType::Threshold => {
                    let vars = Vars {
                        config: &self.config,
                        captures: &captures,
                        extra: &BTreeMap::new(),
                        now_unix: Some(self.now_unix),
                    };
                    let rendered_value =
                        template::render(trigger.value.as_deref().unwrap_or(""), &vars);
                    let rendered_threshold =
                        template::render(trigger.threshold.as_deref().unwrap_or(""), &vars);
                    next_trigger_values.insert(id.clone(), rendered_value.clone());
                    let Some(value) = parse_number(&rendered_value) else {
                        continue;
                    };
                    let Some(threshold) = parse_number(&rendered_threshold) else {
                        continue;
                    };
                    let Some(op) = trigger.op else {
                        continue;
                    };
                    let condition = op.evaluate(value, threshold);
                    let mut threshold_state =
                        self.state.thresholds.get(id).cloned().unwrap_or_default();
                    if condition {
                        if threshold_state.since_unix.is_none() {
                            threshold_state.since_unix = Some(now_unix);
                        }
                        let held = now_unix - threshold_state.since_unix.unwrap_or(now_unix)
                            >= trigger.for_seconds.unwrap_or(0) as i64;
                        if held && !threshold_state.firing && !was_baseline {
                            notifications.push(self.notification_for(
                                index,
                                trigger,
                                &captures,
                                &BTreeMap::new(),
                                None,
                            ));
                            threshold_state.firing = true;
                        }
                    } else {
                        threshold_state.since_unix = None;
                        threshold_state.firing = false;
                    }
                    next_thresholds.insert(id.clone(), threshold_state);
                }
                TriggerType::Edge => {
                    if was_baseline {
                        continue;
                    }
                    let Some(event) = trigger.event else {
                        continue;
                    };
                    let mut vars_captures = captures.clone();
                    for (key, value) in &previous_values {
                        vars_captures
                            .entry(key.clone())
                            .or_insert_with(|| value.clone());
                    }
                    for (key, fields) in &entity_vars {
                        if !previous_entities.contains_key(key)
                            && event == super::manifest::EdgeKind::Appeared
                        {
                            notifications.push(self.notification_for(
                                index,
                                trigger,
                                &vars_captures,
                                fields,
                                Some(key),
                            ));
                        }
                    }
                    for (key, fields) in &previous_entities {
                        if !entity_vars.contains_key(key)
                            && event == super::manifest::EdgeKind::Disappeared
                        {
                            notifications.push(self.notification_for(
                                index,
                                trigger,
                                &vars_captures,
                                fields,
                                Some(key),
                            ));
                        }
                    }
                }
                TriggerType::Failure | TriggerType::Recovered => {}
            }
        }

        self.state.baseline = true;
        self.state.values = captures;
        self.state.entities = entity_vars;
        self.state.trigger_values = next_trigger_values;
        self.state.thresholds = next_thresholds;
        self.state.failing = false;
        self.state.consecutive_failures = 0;
        self.state.failure_notified = false;
        self.state.last_error = None;
        self.state.last_poll_unix = Some(now_unix);
        self.state.last_success_unix = Some(now_unix);

        let card = self.render_card();
        PollReport {
            notifications,
            card,
            status: PollStatus::Success {
                baseline: was_baseline,
            },
            next_delay_secs: self.next_delay_secs(),
        }
    }

    fn render_card(&self) -> Option<StatusCard> {
        let schema = self.manifest.card.as_ref()?;
        let vars = Vars {
            config: &self.config,
            captures: &self.state.values,
            extra: &BTreeMap::new(),
            now_unix: Some(self.now_unix),
        };
        let items: Vec<CardItem> = schema
            .items
            .iter()
            .map(|item| CardItem {
                label: template::render(&item.label, &vars),
                value: template::render(&item.value, &vars),
                tone: item.tone,
            })
            .collect();
        let title = schema
            .title
            .as_deref()
            .map(|title| template::render(title, &vars))
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| self.manifest.name.clone());
        let status = schema
            .status
            .unwrap_or_else(|| StatusCard::status_from_items(&items));
        Some(StatusCard {
            title,
            status,
            items,
            services: Vec::new(),
            builds: Vec::new(),
            link: None,
        })
    }

    /// 构造一条通知；`extra` 提供实体字段/错误等一次性变量。
    fn notification_for(
        &self,
        _index: usize,
        trigger: &Trigger,
        captures: &BTreeMap<String, String>,
        extra: &BTreeMap<String, String>,
        entity_key: Option<&str>,
    ) -> Notification {
        let vars = Vars {
            config: &self.config,
            captures,
            extra,
            now_unix: Some(self.now_unix),
        };
        let title = {
            let rendered = template::render(&trigger.title, &vars);
            if rendered.trim().is_empty() {
                self.manifest.name.clone()
            } else {
                rendered
            }
        };
        let body = template::render(&trigger.body, &vars);
        let severity: Severity = trigger.severity.into();
        let mut notification = Notification::new(severity, title, body)
            .with_source(self.source.clone())
            .with_kind(format!("{}#{}", self.source, trigger.id));
        if let Some(raw) = trigger.dedup_key.as_deref() {
            let rendered = template::render(raw, &vars);
            if !rendered.trim().is_empty() {
                let key = match entity_key {
                    Some(entity) if !raw.contains("{{") => format!("{rendered}:{entity}"),
                    _ => rendered,
                };
                notification = notification.with_dedup_key(key);
            }
        }
        let actions: Vec<Action> = trigger
            .actions
            .iter()
            .filter_map(|action| {
                let url = template::render(action.open_url.as_deref().unwrap_or(""), &vars);
                if url.trim().is_empty() {
                    return None;
                }
                Some(Action::new(template::render(&action.label, &vars), url))
            })
            .take(2)
            .collect();
        notification.with_actions(actions)
    }
}

fn parse_number(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok()
}

/// `in` 集合解析：渲染结果按 JSON 数组或逗号分隔；空串为空集合。
///
/// 数组的每个元素本身也可以是逗号分隔的码表（多选选项值），需要二次展开。
fn parse_in_set(rendered: &str) -> BTreeSet<String> {
    fn expand<'a>(parts: impl Iterator<Item = &'a str>) -> BTreeSet<String> {
        parts
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect()
    }

    let text = rendered.trim();
    if text.starts_with('[') {
        if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) {
            let parts: Vec<String> = items
                .iter()
                .flat_map(|item| {
                    value_to_string(item)
                        .split(',')
                        .map(str::trim)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .collect();
            return expand(parts.iter().map(String::as_str));
        }
    }
    expand(text.split(','))
}

/// 实体条目的顶层字段转字符串；嵌套结构保留 JSON 文本。
fn entity_fields(value: &Value) -> BTreeMap<String, String> {
    match value {
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| (key.clone(), value_to_string(value)))
            .collect(),
        other => {
            let mut fields = BTreeMap::new();
            fields.insert("value".to_owned(), value_to_string(other));
            fields
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plugins::card::Tone;
    use crate::core::plugins::http::tests::{redirect, response, FakeTransport};
    use crate::core::plugins::http::{HttpError, HttpResponse};
    use serde_json::json;

    fn manifest(extra: &str) -> Manifest {
        let text = format!(
            r#"{{
              "id":"demo.balance","kind":"declarative","apiVersion":1,
              "name":"余额演示","version":"1.0.0","interval":30,
              "permissions":{{"http":{{"hosts":["api.example.com"],"methods":["GET","POST"]}}}},
              "config":{{"fields":[
                {{"key":"apiKey","type":"password"}},
                {{"key":"threshold","type":"number","default":10}}
              ]}},
              "card":{{"items":[
                {{"label":"余额","value":"{{{{balance}}}} {{{{currency}}}}","tone":"warn"}}
              ]}},
              "pipeline":{{
                "steps":[{{
                  "request":{{
                    "method":"GET",
                    "url":"https://api.example.com/balance",
                    "headers":{{"Authorization":"Bearer {{{{config.apiKey}}}}"}}
                  }},
                  "capture":{{
                    "balance":"$.balance_infos[0].total_balance",
                    "currency":"$.balance_infos[0].currency"
                  }}
                }}],
                "triggers":[{extra}]
              }}
            }}"#
        );
        Manifest::from_json(text.as_bytes()).expect("测试 manifest")
    }

    fn body(balance: &str) -> String {
        format!(r#"{{"balance_infos":[{{"total_balance":"{balance}","currency":"CNY"}}]}}"#)
    }

    fn config(threshold: f64) -> BTreeMap<String, Value> {
        let mut values = BTreeMap::new();
        values.insert("apiKey".to_owned(), json!("sk-test"));
        values.insert("threshold".to_owned(), json!(threshold));
        values
    }

    fn engine(
        manifest: Manifest,
        responses: Vec<Result<HttpResponse, HttpError>>,
        config: BTreeMap<String, Value>,
    ) -> (PluginEngine, Arc<FakeTransport>) {
        let transport = Arc::new(FakeTransport::new(responses));
        let engine =
            PluginEngine::new(manifest, &config, PluginState::default(), transport.clone())
                .expect("创建引擎");
        (engine, transport)
    }

    fn ok(balance: &str) -> Result<HttpResponse, HttpError> {
        Ok(response(200, &body(balance)))
    }

    #[test]
    fn first_success_is_a_silent_baseline_that_renders_the_card() {
        let threshold = r#"{"id":"low","type":"threshold","value":"{{balance}}",
            "op":"<","threshold":"{{config.threshold}}","severity":"warn",
            "title":"余额不足","body":"仅剩 {{balance}} {{currency}}",
            "dedupKey":"balance-low",
            "actions":[{"label":"去充值","openUrl":"https://example.com/topup"}]}"#;
        let (mut engine, transport) = engine(
            manifest(threshold),
            vec![ok("8.20"), ok("8.20")],
            config(10.0),
        );

        let report = engine.poll(100);
        assert!(report.notifications.is_empty(), "首轮必须基线静默");
        assert_eq!(report.status, PollStatus::Success { baseline: true });
        assert_eq!(report.card.as_ref().unwrap().status, Tone::Warn);
        assert_eq!(report.card.as_ref().unwrap().items[0].value, "8.20 CNY");
        assert_eq!(
            transport.requests()[0].headers["Authorization"],
            "Bearer sk-test"
        );

        // 第二轮条件仍成立，threshold 在基线后才提醒一次。
        let report = engine.poll(130);
        assert_eq!(report.notifications.len(), 1);
        let notification = &report.notifications[0];
        assert_eq!(notification.source, "demo.balance");
        assert_eq!(notification.reminder_key(), "demo.balance#low");
        assert_eq!(notification.severity, Severity::Warning);
        assert_eq!(notification.title, "余额不足");
        assert_eq!(notification.body, "仅剩 8.20 CNY");
        assert_eq!(notification.dedup_key.as_deref(), Some("balance-low"));
        assert_eq!(notification.actions[0].url, "https://example.com/topup");

        let report = engine.poll(160);
        assert!(report.notifications.is_empty(), "条件持续期间不重复提醒");
    }

    #[test]
    fn changed_trigger_fires_only_after_baseline_and_when_value_differs() {
        let changed = r#"{"id":"price","type":"changed","value":"{{balance}}",
            "severity":"info","title":"价格变化","body":"{{balance}}"}"#;
        let (mut engine, _) = engine(
            manifest(changed),
            vec![ok("8.20"), ok("8.20"), ok("9.10")],
            config(10.0),
        );
        assert!(engine.poll(0).notifications.is_empty());
        assert!(engine.poll(30).notifications.is_empty());
        let report = engine.poll(60);
        assert_eq!(report.notifications.len(), 1);
        assert_eq!(report.notifications[0].severity, Severity::Reminder);
        assert_eq!(report.notifications[0].body, "9.10");
        assert!(engine.poll(90).notifications.is_empty());
    }

    #[test]
    fn changed_in_filters_to_selected_values_and_rearms() {
        let text = r#"{
          "id":"demo.weather","kind":"declarative","apiVersion":1,"name":"天气",
          "permissions":{"http":{"hosts":["api.example.com"]}},
          "config":{"fields":[{"key":"alertTypes","type":"multiSelect","options":[
            {"label":"雨","value":"61,63"},{"label":"雪","value":"71,73"}]}]},
          "pipeline":{
            "steps":[{"request":{"url":"https://api.example.com/w"},
              "capture":{"weather":"$.code"}}],
            "triggers":[{"id":"change","type":"changed","value":"{{weather}}",
              "in":"{{config.alertTypes}}","severity":"info","title":"天气变化","body":"{{weather}}"}]}}"#;
        let manifest = Manifest::from_json(text.as_bytes()).expect("manifest");
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(response(200, r#"{"code":"61"}"#)),
            Ok(response(200, r#"{"code":"71"}"#)),
            Ok(response(200, r#"{"code":"95"}"#)),
            Ok(response(200, r#"{"code":"71"}"#)),
        ]));
        let mut config = BTreeMap::new();
        config.insert("alertTypes".to_owned(), json!(["71,73"]));
        let mut engine =
            PluginEngine::new(manifest, &config, PluginState::default(), transport).expect("引擎");
        assert!(engine.poll(0).notifications.is_empty(), "基线");
        assert_eq!(engine.poll(30).notifications.len(), 1, "选中值变化提醒");
        assert!(engine.poll(60).notifications.is_empty(), "未选中不提醒");
        assert_eq!(
            engine.poll(90).notifications.len(),
            1,
            "再次进入选中重新武装"
        );
    }

    #[test]
    fn changed_in_empty_selection_is_silent_and_comma_form_is_accepted() {
        let build = |extra: &str| {
            let text = format!(
                r#"{{
                  "id":"demo.in","kind":"declarative","apiVersion":1,"name":"过滤",
                  "permissions":{{"http":{{"hosts":["api.example.com"]}}}},
                  "config":{{"fields":[{{"key":"alertTypes","type":"multiSelect","options":[
                    {{"label":"雨","value":"61"}}]}}]}},
                  "pipeline":{{
                    "steps":[{{"request":{{"url":"https://api.example.com/w"}},
                      "capture":{{"weather":"$.code"}}}}],
                    "triggers":[{{"id":"c","type":"changed","value":"{{{{weather}}}}",
                      "in":"{extra}","severity":"info","title":"变化","body":"{{{{weather}}}}"}}]}}}}"#
            );
            Manifest::from_json(text.as_bytes()).expect("manifest")
        };

        // 空多选 = 空集合，任何变化都不提醒。
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(response(200, r#"{"code":"61"}"#)),
            Ok(response(200, r#"{"code":"71"}"#)),
        ]));
        let mut config = BTreeMap::new();
        config.insert("alertTypes".to_owned(), json!([]));
        let mut engine = PluginEngine::new(
            build("{{config.alertTypes}}"),
            &config,
            PluginState::default(),
            transport,
        )
        .expect("引擎");
        assert!(engine.poll(0).notifications.is_empty());
        assert!(engine.poll(30).notifications.is_empty(), "空选择一律静默");

        // 静态逗号集合。
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(response(200, r#"{"code":"61"}"#)),
            Ok(response(200, r#"{"code":"71"}"#)),
        ]));
        let mut engine = PluginEngine::new(
            build("61,71"),
            &BTreeMap::new(),
            PluginState::default(),
            transport,
        )
        .expect("引擎");
        assert!(engine.poll(0).notifications.is_empty());
        assert_eq!(engine.poll(30).notifications.len(), 1, "逗号集合命中");
    }

    #[test]
    fn threshold_for_seconds_requires_a_continuous_window_and_rearms() {
        let threshold = r#"{"id":"low","type":"threshold","value":"{{balance}}",
            "op":"<","threshold":"10","for":60,
            "severity":"warn","title":"低余额","body":"{{balance}}"}"#;
        let (mut engine, _) = engine(
            manifest(threshold),
            vec![
                ok("5"),
                ok("5"),
                ok("5"),
                ok("5"),
                ok("20"),
                ok("5"),
                ok("5"),
            ],
            config(10.0),
        );
        assert!(engine.poll(0).notifications.is_empty(), "基线");
        assert!(
            engine.poll(30).notifications.is_empty(),
            "持续 30s，不足 60s"
        );
        assert_eq!(engine.poll(60).notifications.len(), 1, "持续 60s 触发");
        assert!(engine.poll(90).notifications.is_empty(), "已提醒不重复");
        assert!(engine.poll(120).notifications.is_empty(), "条件解除");
        assert!(engine.poll(150).notifications.is_empty(), "重新计时");
        assert_eq!(engine.poll(210).notifications.len(), 1, "再次持续 60s");
    }

    #[test]
    fn edge_triggers_report_appeared_and_disappeared_entities() {
        let edge = r#"{"id":"service","type":"edge","event":"appeared",
            "severity":"warn","title":"服务上线","body":"{{name}} ({{key}})",
            "dedupKey":"service"}"#;
        let text = format!(
            r#"{{
              "id":"demo.services","kind":"declarative","apiVersion":1,
              "name":"服务演示","version":"1.0.0","interval":30,
              "permissions":{{"http":{{"hosts":["api.example.com"]}}}},
              "pipeline":{{
                "steps":[{{"request":{{"url":"https://api.example.com/services"}}}}],
                "entities":{{"path":"$.items[*]","key":"{{{{id}}}}"}},
                "triggers":[{edge}]
              }}
            }}"#
        );
        let manifest = Manifest::from_json(text.as_bytes()).expect("manifest");
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(response(200, r#"{"items":[{"id":"a","name":"Alpha"}]}"#)),
            Ok(response(
                200,
                r#"{"items":[{"id":"a","name":"Alpha"},{"id":"b","name":"Beta"}]}"#,
            )),
            Ok(response(200, r#"{"items":[]}"#)),
        ]));
        let mut engine = PluginEngine::new(
            manifest,
            &BTreeMap::new(),
            PluginState::default(),
            transport,
        )
        .expect("引擎");
        assert!(engine.poll(0).notifications.is_empty(), "基线静默");
        let report = engine.poll(30);
        assert_eq!(report.notifications.len(), 1);
        assert_eq!(report.notifications[0].body, "Beta (b)");
        assert_eq!(
            report.notifications[0].dedup_key.as_deref(),
            Some("service:b")
        );
        assert!(
            engine.poll(60).notifications.is_empty(),
            "消失不触发 appeared"
        );
    }

    #[test]
    fn disappeared_edge_fires_for_removed_entities() {
        let edge = r#"{"id":"gone","type":"edge","event":"disappeared",
            "severity":"critical","title":"服务下线","body":"{{name}}"}"#;
        let manifest = Manifest::from_json(
            format!(
                r#"{{
                  "id":"demo.gone","kind":"declarative","apiVersion":1,"name":"下线演示",
                  "permissions":{{"http":{{"hosts":["api.example.com"]}}}},
                  "pipeline":{{
                    "steps":[{{"request":{{"url":"https://api.example.com/services"}}}}],
                    "entities":{{"path":"$.items[*]","key":"{{{{id}}}}"}},
                    "triggers":[{edge}]
                  }}
                }}"#
            )
            .as_bytes(),
        )
        .expect("manifest");
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(response(200, r#"{"items":[{"id":"a","name":"Alpha"}]}"#)),
            Ok(response(200, r#"{"items":[]}"#)),
        ]));
        let mut engine = PluginEngine::new(
            manifest,
            &BTreeMap::new(),
            PluginState::default(),
            transport,
        )
        .expect("引擎");
        assert!(engine.poll(0).notifications.is_empty());
        let report = engine.poll(30);
        assert_eq!(report.notifications.len(), 1);
        assert_eq!(report.notifications[0].body, "Alpha");
        assert_eq!(report.notifications[0].severity, Severity::Urgent);
    }

    #[test]
    fn failure_and_recovery_fire_once_and_backoff_is_exponential() {
        let triggers = r#"{"id":"fail","type":"failure","severity":"warn",
            "title":"采集失败","body":"{{error}}","dedupKey":"down"},
            {"id":"up","type":"recovered","severity":"info",
            "title":"采集恢复","body":"已恢复","dedupKey":"up"}"#;
        let (mut engine, _) = engine(
            manifest(triggers),
            vec![
                Err(HttpError::Transport("connection refused".into())),
                Err(HttpError::Transport("connection refused".into())),
                ok("8.20"),
                ok("8.20"),
            ],
            config(10.0),
        );
        let report = engine.poll(0);
        assert_eq!(report.notifications.len(), 1);
        assert_eq!(
            report.notifications[0].body,
            "第 1 步失败：HTTP 请求失败：connection refused"
        );
        assert_eq!(report.next_delay_secs, 60, "首次失败 interval*2");
        assert_eq!(engine.state().consecutive_failures, 1);

        let report = engine.poll(60);
        assert!(report.notifications.is_empty(), "同一失败状态只提醒一次");
        assert_eq!(report.next_delay_secs, 120, "连续失败指数退避");

        let report = engine.poll(180);
        assert_eq!(report.status, PollStatus::Success { baseline: true });
        assert_eq!(report.notifications.len(), 1);
        assert_eq!(report.notifications[0].title, "采集恢复");
        assert_eq!(engine.state().consecutive_failures, 0);
        assert_eq!(report.next_delay_secs, 30);

        assert!(engine.poll(210).notifications.is_empty(), "恢复只提醒一次");
    }

    #[test]
    fn backoff_is_capped_at_ten_minutes() {
        let triggers = r#"{"id":"fail","type":"failure","title":"失败"}"#;
        // 用状态直接验证上限，避免发出 10 次请求。
        let state = PluginState {
            failing: true,
            consecutive_failures: 20,
            ..PluginState::default()
        };
        let engine = PluginEngine::new(
            manifest(triggers),
            &config(10.0),
            state,
            Arc::new(FakeTransport::new(vec![])),
        )
        .expect("引擎");
        assert_eq!(engine.next_delay_secs(), MAX_BACKOFF_SECS);
    }

    #[test]
    fn post_form_and_json_bodies_render_templates_across_steps() {
        let manifest = Manifest::from_json(
            r#"{
              "id":"demo.bodies","kind":"declarative","apiVersion":1,"name":"请求体",
              "permissions":{"http":{"hosts":["api.example.com"],"methods":["GET","POST"]}},
              "config":{"fields":[{"key":"note","type":"text","default":"hello"}]},
              "pipeline":{
                "steps":[
                  {"request":{"url":"https://api.example.com/token"},
                   "capture":{"token":"$.token"}},
                  {"request":{"method":"POST","url":"https://api.example.com/form",
                    "form":{"token":"{{capture.token}}","note":"{{config.note}}"}}},
                  {"request":{"method":"POST","url":"https://api.example.com/json",
                    "json":{"token":"{{capture.token}}","nested":["{{config.note}}",1]}}}
                ],
                "triggers":[]}}"#
                .as_bytes(),
        )
        .expect("manifest");
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(response(200, r#"{"token":"abc"}"#)),
            Ok(response(200, "{}")),
            Ok(response(200, "{}")),
        ]));
        let mut engine = PluginEngine::new(
            manifest,
            &BTreeMap::new(),
            PluginState::default(),
            transport.clone(),
        )
        .expect("引擎");
        engine.poll(0);
        let requests = transport.requests();
        assert_eq!(requests.len(), 3);
        let form = requests[1].form.as_ref().expect("form body");
        assert_eq!(form["token"], "abc");
        assert_eq!(form["note"], "hello");
        let json = requests[2].json.as_ref().expect("json body");
        assert_eq!(json["token"], "abc");
        assert_eq!(json["nested"][0], "hello");
        assert_eq!(json["nested"][1], 1);
        assert!(requests[1].json.is_none());
        assert!(requests[2].form.is_none());
    }

    #[test]
    fn error_redaction_strips_credentials_from_urls() {
        let message = "第 1 步失败：HTTP 请求失败：https://devapi.qweather.com/v7/weather/now?location=101&key=SECRET failed";
        let redacted = PluginEngine::redact_error(message);
        assert!(!redacted.contains("SECRET"));
        assert!(!redacted.contains("location=101"));
        assert!(redacted.contains("https://devapi.qweather.com/v7/weather/now?<redacted>"));

        let userinfo = PluginEngine::redact_error("https://user:pass@api.example.com/x?token=abc");
        assert!(!userinfo.contains("user:pass"));
        assert!(!userinfo.contains("token=abc"));
        assert_eq!(userinfo, "https://api.example.com/x?<redacted>");

        assert_eq!(PluginEngine::redact_error("普通错误"), "普通错误");
    }

    #[test]
    fn failed_later_step_aborts_the_round_without_capturing() {
        let manifest = Manifest::from_json(
            r#"{
              "id":"demo.two","kind":"declarative","apiVersion":1,"name":"两步",
              "permissions":{"http":{"hosts":["api.example.com"]}},
              "pipeline":{
                "steps":[
                  {"request":{"url":"https://api.example.com/one"},
                   "capture":{"token":"$.token"}},
                  {"request":{"method":"POST","url":"https://api.example.com/two",
                    "headers":{"Authorization":"Bearer {{capture.token}}"}}}
                ],
                "triggers":[{"id":"f","type":"failure","title":"失败"}]}}"#
                .as_bytes(),
        )
        .expect("manifest");
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(response(200, r#"{"token":"abc"}"#)),
            Ok(response(500, "boom")),
        ]));
        let mut engine = PluginEngine::new(
            manifest,
            &BTreeMap::new(),
            PluginState::default(),
            transport.clone(),
        )
        .expect("引擎");
        let report = engine.poll(0);
        assert!(report.is_failure());
        assert_eq!(
            report.notifications.len(),
            1,
            "failure 触发器在失败跳变时提醒一次"
        );
        assert_eq!(transport.requests().len(), 2);
        assert_eq!(
            transport.requests()[1].headers["Authorization"],
            "Bearer abc"
        );
        assert!(engine.state().values.is_empty(), "失败轮不更新捕获");
    }

    #[test]
    fn json_failure_is_treated_as_poll_failure() {
        let (mut engine, _) = engine(
            manifest(r#"{"id":"f","type":"failure","title":"失败"}"#),
            vec![Ok(response(200, "not-json"))],
            config(10.0),
        );
        let report = engine.poll(0);
        assert!(report.is_failure());
        assert!(report.error().unwrap().contains("JSON"), "{report:?}");
    }

    #[test]
    fn card_defaults_to_worst_item_tone_and_manifest_name() {
        let (mut engine, _) = engine(manifest(""), vec![ok("1")], config(10.0));
        let report = engine.poll(0);
        let card = report.card.expect("卡片");
        assert_eq!(card.title, "余额演示");
        assert_eq!(card.status, Tone::Warn);
        assert_eq!(card.items[0].label, "余额");
    }

    #[test]
    fn request_urls_render_time_variables_from_the_poll_clock() {
        let manifest = Manifest::from_json(
            br#"{
              "id":"demo.time","kind":"declarative","apiVersion":1,
              "permissions":{"http":{"hosts":["api.example.com"]}},
              "pipeline":{"steps":[{
                "request":{"url":"https://api.example.com/costs?start_time={{now-30d}}"}
              }]}
            }"#,
        )
        .expect("manifest");
        let transport = Arc::new(FakeTransport::new(vec![Ok(response(200, "{}"))]));
        let mut engine = PluginEngine::new(
            manifest,
            &BTreeMap::new(),
            PluginState::default(),
            transport.clone(),
        )
        .expect("引擎");
        engine.poll(1_700_000_000);
        assert_eq!(
            transport.requests()[0].url,
            "https://api.example.com/costs?start_time=1697408000"
        );
    }

    #[test]
    fn sum_capture_feeds_threshold_and_card() {
        let manifest = Manifest::from_json(
            r#"{
              "id":"demo.sum","kind":"declarative","apiVersion":1,
              "name":"合计演示",
              "permissions":{"http":{"hosts":["api.example.com"]}},
              "config":{"fields":[{"key":"threshold","type":"number","default":5}]},
              "card":{"items":[{"label":"花费","value":"${{spend}}"}]},
              "pipeline":{
                "steps":[{"request":{"url":"https://api.example.com/costs"},
                  "capture":{"spend":"sum:$.data[*].results[*].amount.value"}}],
                "triggers":[{"id":"spend","type":"threshold","value":"{{spend}}",
                  "op":">","threshold":"{{config.threshold}}","severity":"warn",
                  "title":"花费超阈值","body":"${{spend}}"}]}}"#
                .as_bytes(),
        )
        .expect("manifest");
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(response(
                200,
                r#"{"data":[{"results":[{"amount":{"value":1.25}},{"amount":{"value":1.25}}]}]}"#,
            )),
            Ok(response(
                200,
                r#"{"data":[{"results":[{"amount":{"value":3}}]},{"results":[{"amount":{"value":3}}]}]}"#,
            )),
        ]));
        let mut engine = PluginEngine::new(
            manifest,
            &BTreeMap::new(),
            PluginState::default(),
            transport,
        )
        .expect("引擎");
        let report = engine.poll(0);
        assert!(report.notifications.is_empty(), "首轮基线静默");
        assert_eq!(report.card.as_ref().unwrap().items[0].value, "$2.5");
        let report = engine.poll(30);
        assert_eq!(report.notifications.len(), 1);
        assert_eq!(report.notifications[0].body, "$6");
        assert_eq!(report.card.as_ref().unwrap().items[0].value, "$6");
    }

    #[test]
    fn redirect_within_whitelist_is_followed() {
        let (mut engine, transport) = engine(
            manifest(""),
            vec![Ok(redirect(302, "/moved")), ok("1")],
            config(10.0),
        );
        engine.poll(0);
        assert_eq!(transport.requests()[1].url, "https://api.example.com/moved");
    }
}
