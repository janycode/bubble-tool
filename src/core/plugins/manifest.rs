//! 插件 manifest、配置表单 schema 与管线定义（协议 §2–§4）。
//!
//! 解析策略：未知字段宽容忽略；结构性错误（apiVersion 过高、id 非法、步骤超限、
//! 触发器缺参数等）在安装/加载时拒绝，避免运行时才踩坑。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use serde::{Deserialize, Deserializer, Serialize};

use super::card::Tone;
use super::jsonpath::JsonPath;
use crate::core::notify::Severity;

/// 宿主支持的协议版本。
pub const SUPPORTED_API_VERSION: u32 = 1;
/// 轮询间隔下限（秒）。
pub const MIN_INTERVAL_SECS: u64 = 5;
/// 轮询间隔默认值（秒）。
pub const DEFAULT_INTERVAL_SECS: u64 = 30;
/// QuickJS 插件默认入口文件（协议 §5.1）。
pub const DEFAULT_ENTRY: &str = "main.js";
/// 线性步骤上限。
pub const MAX_STEPS: usize = 3;
/// 单条通知动作上限。
pub const MAX_TRIGGER_ACTIONS: usize = 2;
/// 单请求默认超时与上限（秒）。
pub const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 15;
pub const MAX_REQUEST_TIMEOUT_SECS: u64 = 30;

/// manifest 解析/校验错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError(pub String);

impl std::fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ManifestError {}

impl From<serde_json::Error> for ManifestError {
    fn from(error: serde_json::Error) -> Self {
        Self(format!("manifest.json 不是合法 JSON：{error}"))
    }
}

/// 插件类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginKind {
    Declarative,
    Quickjs,
}

impl PluginKind {
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Declarative => "settings.plugins.kind.declarative",
            Self::Quickjs => "settings.plugins.kind.quickjs",
        }
    }
}

/// 插件分类：设置页、集市与预览面板的分组维度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PluginCategory {
    Weather,
    AiBalance,
    Middleware,
    #[default]
    Other,
}

impl PluginCategory {
    /// 宽容解析：未声明或未知取值都归「其他」，不拒绝安装。
    pub fn parse(text: &str) -> Self {
        match text.trim() {
            "weather" => Self::Weather,
            "ai-balance" => Self::AiBalance,
            "middleware" => Self::Middleware,
            // 旧值兼容：component 归入中间件。
            "component" => Self::Middleware,
            _ => Self::Other,
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Weather => "plugins.category.weather",
            Self::AiBalance => "plugins.category.ai_balance",
            Self::Middleware => "plugins.category.middleware",
            Self::Other => "plugins.category.other",
        }
    }

    /// 分组展示顺序：天气 → AI 余量 → 中间件 → 其他。
    pub fn rank(self) -> u8 {
        match self {
            Self::Weather => 1,
            Self::AiBalance => 2,
            Self::Middleware => 3,
            Self::Other => 4,
        }
    }

    /// 分组说明（设置页与集市展示）。
    pub fn description_key(self) -> &'static str {
        match self {
            Self::Weather => "plugins.category.desc.weather",
            Self::AiBalance => "plugins.category.desc.ai_balance",
            Self::Middleware => "plugins.category.desc.middleware",
            Self::Other => "plugins.category.desc.other",
        }
    }
}

/// 反序列化：未知分类归「其他」。
pub(crate) fn deserialize_category<'de, D>(deserializer: D) -> Result<PluginCategory, D::Error>
where
    D: Deserializer<'de>,
{
    let text = String::deserialize(deserializer)?;
    Ok(PluginCategory::parse(&text))
}

/// 插件包根目录的 `manifest.json`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub id: String,
    pub kind: PluginKind,
    pub api_version: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// 业务分类，用于分组展示；未声明或未知归「其他」。
    #[serde(default, deserialize_with = "deserialize_category")]
    pub category: PluginCategory,
    /// 插件图标（包内相对路径，缺省按 `icon.png` 处理）。
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub min_app_version: Option<String>,
    #[serde(default = "default_interval")]
    pub interval: u64,
    /// QuickJS 插件入口（相对包根目录，默认 `main.js`）；声明式插件忽略。
    #[serde(default = "default_entry")]
    pub entry: String,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub config: ConfigSchema,
    #[serde(default)]
    pub card: Option<CardSchema>,
    #[serde(default)]
    pub pipeline: Pipeline,
}

fn default_interval() -> u64 {
    DEFAULT_INTERVAL_SECS
}

fn default_entry() -> String {
    DEFAULT_ENTRY.to_owned()
}

/// 图标只接受包内相对路径：拒绝空串、`..`、根路径与盘符。
fn normalize_icon(icon: Option<String>) -> Option<String> {
    let icon = icon?.trim().to_owned();
    if icon.is_empty()
        || icon.contains("..")
        || icon.starts_with('/')
        || icon.starts_with('\\')
        || icon.as_bytes().get(1) == Some(&b':')
    {
        return None;
    }
    Some(icon)
}

impl Manifest {
    /// 解析并校验 manifest 字节。
    pub fn from_json(bytes: &[u8]) -> Result<Self, ManifestError> {
        let mut manifest: Self = serde_json::from_slice(bytes)?;
        manifest.normalize();
        manifest.validate()?;
        Ok(manifest)
    }

    /// 从插件包目录读取 `manifest.json`；QuickJS 插件同时校验入口文件存在。
    pub fn from_package_dir(dir: &Path) -> Result<Self, ManifestError> {
        let path = dir.join("manifest.json");
        let bytes = std::fs::read(&path)
            .map_err(|error| ManifestError(format!("读取 {} 失败：{error}", path.display())))?;
        let manifest = Self::from_json(&bytes)?;
        if manifest.kind == PluginKind::Quickjs && !dir.join(&manifest.entry).is_file() {
            return Err(ManifestError(format!(
                "QuickJS 插件缺少入口文件 {}（包内未找到）",
                manifest.entry
            )));
        }
        Ok(manifest)
    }

    /// 实际轮询间隔：协议下限 5 秒，默认 30 秒。
    pub fn effective_interval(&self) -> u64 {
        self.interval.max(MIN_INTERVAL_SECS)
    }

    fn normalize(&mut self) {
        if self.name.trim().is_empty() {
            self.name = self.id.clone();
        }
        if self.version.trim().is_empty() {
            self.version = "0.0.0".to_owned();
        }
        if self.kind == PluginKind::Quickjs && self.entry.trim().is_empty() {
            self.entry = DEFAULT_ENTRY.to_owned();
        }
        self.permissions.normalize();
        self.icon = normalize_icon(self.icon.take());
    }

    fn validate(&self) -> Result<(), ManifestError> {
        validate_id(&self.id)?;
        if self.api_version > SUPPORTED_API_VERSION {
            return Err(ManifestError(format!(
                "插件需要 apiVersion {}，当前宿主仅支持 {}，请升级应用",
                self.api_version, SUPPORTED_API_VERSION
            )));
        }
        if self.api_version == 0 {
            return Err(ManifestError("apiVersion 必须 ≥ 1".to_owned()));
        }
        if self.kind == PluginKind::Quickjs {
            validate_entry(&self.entry)?;
        }
        if self.pipeline.steps.len() > MAX_STEPS {
            return Err(ManifestError(format!(
                "pipeline.steps 最多 {MAX_STEPS} 个请求，收到 {}",
                self.pipeline.steps.len()
            )));
        }
        self.permissions.http.validate(&self.config)?;
        self.config.validate()?;
        self.pipeline.validate(&self.config)?;
        if let Some(card) = &self.card {
            for item in &card.items {
                if item.label.trim().is_empty() {
                    return Err(ManifestError("card.items[].label 不能为空".to_owned()));
                }
            }
        }
        Ok(())
    }
}

/// id 必须是点分小写。
pub(crate) fn validate_id(id: &str) -> Result<(), ManifestError> {
    if id.is_empty() {
        return Err(ManifestError("插件 id 不能为空".to_owned()));
    }
    if !id.bytes().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'-' | b'_')
    }) {
        return Err(ManifestError(format!(
            "插件 id 只能包含小写字母、数字、点、连字符和下划线：{id}"
        )));
    }
    if id.split('.').any(str::is_empty) {
        return Err(ManifestError(format!("插件 id 的点分段不能为空：{id}")));
    }
    Ok(())
}

/// 入口必须是包内相对 `.js` 路径：拒绝绝对路径、`..` 与盘符，防止越出包目录。
fn validate_entry(entry: &str) -> Result<(), ManifestError> {
    let path = Path::new(entry);
    let mut has_normal = false;
    for component in path.components() {
        match component {
            Component::Normal(_) => has_normal = true,
            _ => {
                return Err(ManifestError(format!(
                    "QuickJS 插件 entry 必须是包内相对 .js 路径：{entry}"
                )));
            }
        }
    }
    if !has_normal
        || !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("js"))
    {
        return Err(ManifestError(format!(
            "QuickJS 插件 entry 必须指向 .js 文件：{entry}"
        )));
    }
    Ok(())
}

/// 权限声明。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Permissions {
    pub http: HttpPermissions,
}

impl Permissions {
    fn normalize(&mut self) {
        self.http.normalize();
    }
}

/// HTTP 权限。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HttpPermissions {
    /// 允许的域名；支持字面量或 `{{config.<field>}}`（字段需 `format: "url"`）。
    pub hosts: Vec<String>,
    /// 允许的方法；缺省为 GET/POST。
    pub methods: Vec<String>,
}

impl HttpPermissions {
    fn normalize(&mut self) {
        self.methods = self
            .methods
            .iter()
            .map(|method| method.trim().to_ascii_uppercase())
            .filter(|method| !method.is_empty())
            .collect();
        self.methods.sort();
        self.methods.dedup();
        self.hosts = self
            .hosts
            .iter()
            .map(|host| host.trim().to_owned())
            .filter(|host| !host.is_empty())
            .collect();
    }

    /// 有效方法集合（空列表 = 协议默认 GET/POST）。
    pub fn effective_methods(&self) -> Vec<String> {
        if self.methods.is_empty() {
            vec!["GET".to_owned(), "POST".to_owned()]
        } else {
            self.methods.clone()
        }
    }

    fn validate(&self, config: &ConfigSchema) -> Result<(), ManifestError> {
        for method in self.effective_methods() {
            if !matches!(method.as_str(), "GET" | "POST" | "PUT") {
                return Err(ManifestError(format!(
                    "permissions.http.methods 仅支持 GET/POST/PUT：{method}"
                )));
            }
        }
        for host in &self.hosts {
            if host.contains("://") || host.contains('/') {
                return Err(ManifestError(format!(
                    "permissions.http.hosts 只接受域名，不接受 URL：{host}"
                )));
            }
            for name in super::template::placeholders(host) {
                let Some(field_name) = name.strip_prefix("config.") else {
                    return Err(ManifestError(format!(
                        "动态域名只支持 {{{{config.<field>}}}}：{host}"
                    )));
                };
                let Some(field) = config.field(field_name) else {
                    return Err(ManifestError(format!(
                        "动态域名引用了未声明的配置字段：{field_name}"
                    )));
                };
                if field.format.as_deref() != Some("url") {
                    return Err(ManifestError(format!(
                        "动态域名字段 {field_name} 必须声明 format: \"url\""
                    )));
                }
            }
        }
        Ok(())
    }
}

/// 配置表单 schema。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigSchema {
    pub fields: Vec<ConfigField>,
}

impl ConfigSchema {
    pub fn field(&self, key: &str) -> Option<&ConfigField> {
        self.fields.iter().find(|field| field.key == key)
    }

    /// 所有 `password` 字段的 key。
    pub fn password_keys(&self) -> BTreeSet<String> {
        self.fields
            .iter()
            .filter(|field| field.field_type == ConfigFieldType::Password)
            .map(|field| field.key.clone())
            .collect()
    }

    /// 各字段的默认值；select 取第一个选项。
    pub fn defaults(&self) -> BTreeMap<String, serde_json::Value> {
        self.fields
            .iter()
            .map(|field| (field.key.clone(), field.default_value()))
            .collect()
    }

    fn validate(&self) -> Result<(), ManifestError> {
        let mut seen = BTreeSet::new();
        for field in &self.fields {
            if field.key.trim().is_empty() {
                return Err(ManifestError("config.fields[].key 不能为空".to_owned()));
            }
            if !seen.insert(field.key.as_str()) {
                return Err(ManifestError(format!(
                    "config.fields 的 key 重复：{}",
                    field.key
                )));
            }
            if matches!(
                field.field_type,
                ConfigFieldType::Select | ConfigFieldType::MultiSelect
            ) && field.options.is_empty()
            {
                return Err(ManifestError(format!(
                    "{} 字段 {} 必须提供 options",
                    field.field_type.label(),
                    field.key
                )));
            }
            if field.field_type == ConfigFieldType::MultiSelect
                && field
                    .default
                    .as_ref()
                    .is_some_and(|value| !value.is_array())
            {
                return Err(ManifestError(format!(
                    "multiSelect 字段 {} 的 default 必须是数组",
                    field.key
                )));
            }
            if let (Some(min), Some(max)) = (field.min, field.max) {
                if min > max {
                    return Err(ManifestError(format!(
                        "number 字段 {} 的 min 大于 max",
                        field.key
                    )));
                }
            }
        }
        Ok(())
    }
}

/// 配置字段类型（协议 §3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConfigFieldType {
    Text,
    Password,
    Number,
    Switch,
    Select,
    MultiSelect,
    Textarea,
}

impl ConfigFieldType {
    /// 协议 `type` 字段的字面量。
    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Password => "password",
            Self::Number => "number",
            Self::Switch => "switch",
            Self::Select => "select",
            Self::MultiSelect => "multiSelect",
            Self::Textarea => "textarea",
        }
    }
}

/// 一个配置字段。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigField {
    pub key: String,
    #[serde(rename = "type")]
    pub field_type: ConfigFieldType,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<serde_json::Value>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub help: Option<String>,
    /// 目前只识别 `url`（text 字段参与动态域名权限）。
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub options: Vec<SelectOption>,
}

impl ConfigField {
    /// 展示标签：缺省回退到 key。
    pub fn display_label(&self) -> &str {
        if self.label.trim().is_empty() {
            &self.key
        } else {
            &self.label
        }
    }

    pub fn default_value(&self) -> serde_json::Value {
        if let Some(default) = &self.default {
            return default.clone();
        }
        match self.field_type {
            ConfigFieldType::Text | ConfigFieldType::Password | ConfigFieldType::Textarea => {
                serde_json::Value::String(String::new())
            }
            ConfigFieldType::Number => serde_json::Value::from(0),
            ConfigFieldType::Switch => serde_json::Value::Bool(false),
            ConfigFieldType::Select => self
                .options
                .first()
                .map(|option| option.value.clone())
                .unwrap_or(serde_json::Value::Null),
            ConfigFieldType::MultiSelect => self
                .default
                .clone()
                .unwrap_or_else(|| serde_json::Value::Array(Vec::new())),
        }
    }
}

/// select 的一个选项。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectOption {
    pub label: String,
    pub value: serde_json::Value,
}

/// 声明式管线。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pipeline {
    pub steps: Vec<Step>,
    pub entities: Option<EntitySpec>,
    pub triggers: Vec<Trigger>,
}

impl Pipeline {
    fn validate(&self, config: &ConfigSchema) -> Result<(), ManifestError> {
        for (index, step) in self.steps.iter().enumerate() {
            step.validate(index, config)?;
        }
        if let Some(entities) = &self.entities {
            if entities.key.trim().is_empty() {
                return Err(ManifestError("pipeline.entities.key 不能为空".to_owned()));
            }
            JsonPath::parse(&entities.path)
                .map_err(|error| ManifestError(format!("pipeline.entities.path 无效：{error}")))?;
        }
        for trigger in &self.triggers {
            trigger.validate(config)?;
            if trigger.trigger_type == TriggerType::Edge && self.entities.is_none() {
                return Err(ManifestError(format!(
                    "edge 触发器 {} 需要 pipeline.entities",
                    trigger.identity(0)
                )));
            }
        }
        Ok(())
    }
}

/// 一步 HTTP 请求 + JSONPath 捕获。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub request: RequestSpec,
    #[serde(default)]
    pub capture: BTreeMap<String, String>,
}

impl Step {
    fn validate(&self, index: usize, config: &ConfigSchema) -> Result<(), ManifestError> {
        self.request.validate(index, config)?;
        for (name, path) in &self.capture {
            if name.trim().is_empty() {
                return Err(ManifestError(format!(
                    "pipeline.steps[{index}].capture 变量名不能为空"
                )));
            }
            JsonPath::parse(path).map_err(|error| {
                ManifestError(format!(
                    "pipeline.steps[{index}].capture.{name} 无效：{error}"
                ))
            })?;
        }
        Ok(())
    }
}

/// 请求定义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestSpec {
    #[serde(default = "default_method")]
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub form: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub json: Option<serde_json::Value>,
    /// 单请求超时（秒），默认 15、上限 30。
    #[serde(default)]
    pub timeout: Option<u64>,
}

fn default_method() -> String {
    "GET".to_owned()
}

impl RequestSpec {
    /// 有效超时（秒）。
    pub fn effective_timeout(&self) -> u64 {
        self.timeout
            .unwrap_or(DEFAULT_REQUEST_TIMEOUT_SECS)
            .clamp(1, MAX_REQUEST_TIMEOUT_SECS)
    }

    fn validate(&self, index: usize, config: &ConfigSchema) -> Result<(), ManifestError> {
        if self.url.trim().is_empty() {
            return Err(ManifestError(format!(
                "pipeline.steps[{index}].request.url 不能为空"
            )));
        }
        let method = self.method.trim().to_ascii_uppercase();
        // 声明式 pipeline 只读：写操作仅由 QuickJS onAction 在二次确认后触发（ADR-0004）。
        if !matches!(method.as_str(), "GET" | "POST") {
            return Err(ManifestError(format!(
                "pipeline.steps[{index}].request.method 仅支持 GET/POST：{}",
                self.method
            )));
        }
        if self.form.is_some() && self.json.is_some() {
            return Err(ManifestError(format!(
                "pipeline.steps[{index}].request 不能同时设置 form 与 json"
            )));
        }
        // 动态权限字段的引用在 permissions 校验中处理；这里只确认 config 前缀合法。
        for text in std::iter::once(&self.url)
            .chain(self.headers.values())
            .chain(self.form.iter().flat_map(|form| form.values()))
        {
            for name in super::template::placeholders(text) {
                if let Some(field) = name.strip_prefix("config.") {
                    if config.field(field).is_none() {
                        return Err(ManifestError(format!(
                            "pipeline.steps[{index}] 引用了未声明的配置字段：{field}"
                        )));
                    }
                }
            }
        }
        Ok(())
    }
}

/// 可选实体声明：逐项比较前后两轮快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntitySpec {
    pub path: String,
    pub key: String,
}

/// 触发器类型（协议 §4.3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TriggerType {
    Changed,
    Threshold,
    Edge,
    Failure,
    Recovered,
}

/// 数值比较运算符。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompareOp {
    #[serde(rename = ">")]
    Gt,
    #[serde(rename = ">=")]
    Ge,
    #[serde(rename = "<")]
    Lt,
    #[serde(rename = "<=")]
    Le,
    #[serde(rename = "==")]
    Eq,
    #[serde(rename = "!=")]
    Ne,
}

impl CompareOp {
    pub fn evaluate(self, value: f64, threshold: f64) -> bool {
        match self {
            Self::Gt => value > threshold,
            Self::Ge => value >= threshold,
            Self::Lt => value < threshold,
            Self::Le => value <= threshold,
            Self::Eq => value == threshold,
            Self::Ne => value != threshold,
        }
    }
}

/// 边沿事件方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKind {
    Appeared,
    Disappeared,
}

/// 通知级别（协议 §6 的 `info` / `warn` / `critical`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeverityName {
    #[default]
    Info,
    Warn,
    Critical,
}

impl From<SeverityName> for Severity {
    fn from(name: SeverityName) -> Self {
        match name {
            SeverityName::Info => Self::Reminder,
            SeverityName::Warn => Self::Warning,
            SeverityName::Critical => Self::Urgent,
        }
    }
}

/// 一个触发器。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trigger {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type")]
    pub trigger_type: TriggerType,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub op: Option<CompareOp>,
    #[serde(default)]
    pub threshold: Option<String>,
    /// 条件需持续的秒数（仅 threshold）。
    #[serde(rename = "for", default)]
    pub for_seconds: Option<u64>,
    /// edge 的方向；同时接受 `edge` 别名（协议未给出字段名）。
    #[serde(default, alias = "edge")]
    pub event: Option<EdgeKind>,
    #[serde(default)]
    pub severity: SeverityName,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub dedup_key: Option<String>,
    /// `changed` 专用：仅当新值落在该集合内才提醒；模板可引用 `config.*`（如多选）。
    #[serde(default)]
    pub r#in: Option<String>,
    #[serde(default)]
    pub actions: Vec<DeclarativeAction>,
}

impl Trigger {
    /// 状态键：优先 manifest 中的 id，否则用 `type#序号`。
    pub fn identity(&self, index: usize) -> String {
        if self.id.trim().is_empty() {
            format!("{:?}#{index}", self.trigger_type).to_ascii_lowercase()
        } else {
            self.id.clone()
        }
    }

    fn validate(&self, config: &ConfigSchema) -> Result<(), ManifestError> {
        match self.trigger_type {
            TriggerType::Changed => {
                if self.value.as_deref().unwrap_or("").trim().is_empty() {
                    return Err(ManifestError(format!(
                        "changed 触发器 {} 需要 value",
                        self.identity(0)
                    )));
                }
            }
            TriggerType::Threshold => {
                if self.value.as_deref().unwrap_or("").trim().is_empty()
                    || self.threshold.as_deref().unwrap_or("").trim().is_empty()
                    || self.op.is_none()
                {
                    return Err(ManifestError(format!(
                        "threshold 触发器 {} 需要 value、op 与 threshold",
                        self.identity(0)
                    )));
                }
            }
            TriggerType::Edge => {
                if self.event.is_none() {
                    return Err(ManifestError(format!(
                        "edge 触发器 {} 需要 event: appeared|disappeared",
                        self.identity(0)
                    )));
                }
            }
            TriggerType::Failure | TriggerType::Recovered => {}
        }
        if self.r#in.is_some() && self.trigger_type != TriggerType::Changed {
            return Err(ManifestError(format!(
                "触发器 {} 的 in 仅 changed 类型支持",
                self.identity(0)
            )));
        }
        if self.actions.len() > MAX_TRIGGER_ACTIONS {
            return Err(ManifestError(format!(
                "触发器 {} 的 actions 最多 {MAX_TRIGGER_ACTIONS} 个",
                self.identity(0)
            )));
        }
        for action in &self.actions {
            if action.label.trim().is_empty() {
                return Err(ManifestError(format!(
                    "触发器 {} 的 action.label 不能为空",
                    self.identity(0)
                )));
            }
        }
        for text in std::iter::once(&self.title)
            .chain(std::iter::once(&self.body))
            .chain(self.value.iter())
            .chain(self.threshold.iter())
            .chain(self.dedup_key.iter())
            .chain(self.r#in.iter())
        {
            for name in super::template::placeholders(text) {
                if let Some(field) = name.strip_prefix("config.") {
                    if config.field(field).is_none() {
                        return Err(ManifestError(format!(
                            "触发器引用了未声明的配置字段：{field}"
                        )));
                    }
                }
            }
        }
        Ok(())
    }
}

/// 通知动作（协议 §6）；声明式插件只支持打开链接。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeclarativeAction {
    pub label: String,
    #[serde(default)]
    pub open_url: Option<String>,
}

/// 卡片模板。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardSchema {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub status: Option<Tone>,
    #[serde(default)]
    pub items: Vec<CardItemSchema>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardItemSchema {
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub tone: Tone,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FULL_MANIFEST: &str = r#"{
        "id": "ai.deepseek-balance",
        "kind": "declarative",
        "apiVersion": 1,
        "name": "DeepSeek 余额",
        "version": "1.0.0",
        "description": "余额低于阈值时提醒",
        "minAppVersion": "0.1.0",
        "interval": 3600,
        "permissions": { "http": { "hosts": ["api.deepseek.com"], "methods": ["GET"] } },
        "config": {
          "fields": [
            { "key": "apiKey", "label": "API Key", "type": "password", "required": true },
            { "key": "threshold", "label": "阈值", "type": "number", "default": 10, "min": 0, "max": 1000 }
          ]
        },
        "card": { "items": [{ "label": "余额", "value": "{{balance}} {{currency}}", "tone": "warn" }] },
        "pipeline": {
          "steps": [{
            "request": {
              "method": "GET",
              "url": "https://api.deepseek.com/user/balance",
              "headers": { "Authorization": "Bearer {{config.apiKey}}" },
              "form": null,
              "json": null
            },
            "capture": {
              "balance": "$.balance_infos[0].total_balance",
              "currency": "$.balance_infos[0].currency"
            }
          }],
          "triggers": [{
            "id": "low-balance",
            "type": "threshold",
            "value": "{{balance}}",
            "op": "<",
            "threshold": "{{config.threshold}}",
            "for": 0,
            "severity": "warn",
            "title": "AI 余额不足",
            "body": "余额仅剩 {{balance}} {{currency}}",
            "dedupKey": "balance-low"
          }]
        }
      }"#;

    #[test]
    fn parses_the_protocol_example_manifest() {
        let manifest = Manifest::from_json(FULL_MANIFEST.as_bytes()).expect("解析示例 manifest");
        assert_eq!(manifest.id, "ai.deepseek-balance");
        assert_eq!(manifest.kind, PluginKind::Declarative);
        assert_eq!(manifest.interval, 3600);
        assert_eq!(manifest.config.fields.len(), 2);
        assert_eq!(
            manifest.config.field("threshold").unwrap().default,
            Some(json!(10))
        );
        assert_eq!(manifest.config.password_keys().len(), 1);
        assert_eq!(manifest.pipeline.steps.len(), 1);
        assert_eq!(
            manifest.pipeline.steps[0].capture["balance"],
            "$.balance_infos[0].total_balance"
        );
        let trigger = &manifest.pipeline.triggers[0];
        assert_eq!(trigger.trigger_type, TriggerType::Threshold);
        assert_eq!(trigger.op, Some(CompareOp::Lt));
        assert_eq!(trigger.severity, SeverityName::Warn);
        assert_eq!(trigger.for_seconds, Some(0));
        assert_eq!(manifest.card.as_ref().unwrap().items[0].tone, Tone::Warn);
    }

    #[test]
    fn unknown_fields_are_ignored_and_defaults_applied() {
        let manifest = Manifest::from_json(
            br#"{
              "id": "demo.min",
              "kind": "declarative",
              "apiVersion": 1,
              "future": { "nested": true },
              "pipeline": { "steps": [] }
            }"#,
        )
        .expect("宽容解析");
        assert_eq!(manifest.name, "demo.min");
        assert_eq!(manifest.version, "0.0.0");
        assert_eq!(manifest.interval, DEFAULT_INTERVAL_SECS);
        assert_eq!(manifest.effective_interval(), 30);
        assert_eq!(
            manifest.permissions.http.effective_methods(),
            vec!["GET".to_owned(), "POST".to_owned()]
        );
        assert!(manifest.card.is_none());
    }

    #[test]
    fn interval_below_minimum_is_clamped_not_rejected() {
        let manifest = Manifest::from_json(
            br#"{"id":"demo.fast","kind":"declarative","apiVersion":1,
                 "interval":1,"pipeline":{"steps":[]}}"#,
        )
        .expect("解析");
        assert_eq!(manifest.interval, 1);
        assert_eq!(manifest.effective_interval(), MIN_INTERVAL_SECS);
    }

    #[test]
    fn rejects_newer_api_version_invalid_id_and_too_many_steps() {
        for (json, needle) in [
            (
                r#"{"id":"demo.x","kind":"declarative","apiVersion":2,"pipeline":{"steps":[]}}"#,
                "apiVersion",
            ),
            (
                r#"{"id":"Demo X","kind":"declarative","apiVersion":1,"pipeline":{"steps":[]}}"#,
                "id",
            ),
            (
                r#"{"id":"demo.steps","kind":"declarative","apiVersion":1,
                    "permissions":{"http":{"hosts":["a.com"]}},
                    "pipeline":{"steps":[
                      {"request":{"url":"https://a.com/1"}},
                      {"request":{"url":"https://a.com/2"}},
                      {"request":{"url":"https://a.com/3"}},
                      {"request":{"url":"https://a.com/4"}}
                    ]}}"#,
                "最多 3",
            ),
        ] {
            let error = Manifest::from_json(json.as_bytes()).expect_err("应拒绝");
            assert!(error.0.contains(needle), "{error}");
        }
    }

    #[test]
    fn validates_config_fields_and_dynamic_hosts() {
        let select_without_options = r#"{
          "id":"demo.select","kind":"declarative","apiVersion":1,
          "config":{"fields":[{"key":"mode","type":"select"}]},
          "pipeline":{"steps":[]}}"#;
        assert!(Manifest::from_json(select_without_options.as_bytes()).is_err());

        let missing_url_format = r#"{
          "id":"demo.dyn","kind":"declarative","apiVersion":1,
          "permissions":{"http":{"hosts":["{{config.server}}"]}},
          "config":{"fields":[{"key":"server","type":"text"}]},
          "pipeline":{"steps":[{"request":{"url":"{{config.server}}/api"}}]}}"#;
        let error = Manifest::from_json(missing_url_format.as_bytes()).expect_err("动态域名需 url");
        assert!(error.0.contains("format"), "{error}");

        let valid_dynamic = r#"{
          "id":"demo.dyn","kind":"declarative","apiVersion":1,
          "permissions":{"http":{"hosts":["{{config.server}}","api.example.com"]}},
          "config":{"fields":[{"key":"server","type":"text","format":"url"}]},
          "pipeline":{"steps":[{"request":{"url":"{{config.server}}/api"}}]}}"#;
        let manifest = Manifest::from_json(valid_dynamic.as_bytes()).expect("有效动态域名");
        assert_eq!(manifest.permissions.http.hosts.len(), 2);
    }

    #[test]
    fn declarative_pipeline_is_read_only_but_quickjs_may_declare_put() {
        // 声明式只读：pipeline 使用 PUT 必须被拒绝（ADR-0004）。
        let error = Manifest::from_json(
            br#"{"id":"demo.put","kind":"declarative","apiVersion":1,
                "permissions":{"http":{"hosts":["nacos.example.com"],"methods":["GET","POST","PUT"]}},
                "pipeline":{"steps":[{"request":{
                  "url":"https://nacos.example.com/v3/console/ns/instance",
                  "method":"PUT"}}]}}"#,
        )
        .expect_err("声明式 pipeline 不允许 PUT");
        assert!(error.0.contains("GET/POST"), "{error}");

        // QuickJS 的 onAction 写操作（如 Nacos 上下线）仍可声明 PUT。
        let quickjs = Manifest::from_json(
            br#"{"id":"demo.quickjs","kind":"quickjs","apiVersion":1,"entry":"main.js",
                "permissions":{"http":{"hosts":["nacos.example.com"],
                  "methods":["GET","POST","PUT"]}}}"#,
        )
        .expect("QuickJS 清单可声明 PUT");
        assert!(quickjs
            .permissions
            .http
            .effective_methods()
            .contains(&"PUT".to_owned()));
    }

    #[test]
    fn rejects_bad_requests_and_triggers() {
        for (json, needle) in [
            (
                r#"{"id":"demo.req","kind":"declarative","apiVersion":1,
                    "permissions":{"http":{"hosts":["a.com"]}},
                    "pipeline":{"steps":[{"request":{"url":"https://a.com/x","method":"DELETE"}}]}}"#,
                "GET/POST",
            ),
            (
                r#"{"id":"demo.req","kind":"declarative","apiVersion":1,
                    "permissions":{"http":{"hosts":["a.com"]}},
                    "pipeline":{"steps":[{"request":{"url":"https://a.com/x",
                      "form":{"a":"b"},"json":{"a":1}}}]}}"#,
                "form",
            ),
            (
                r#"{"id":"demo.changed","kind":"declarative","apiVersion":1,
                    "permissions":{"http":{"hosts":["a.com"]}},
                    "pipeline":{"steps":[{"request":{"url":"https://a.com/x"}}],
                    "triggers":[{"type":"changed","title":"t"}]}}"#,
                "changed",
            ),
            (
                r#"{"id":"demo.edge","kind":"declarative","apiVersion":1,
                    "permissions":{"http":{"hosts":["a.com"]}},
                    "pipeline":{"steps":[{"request":{"url":"https://a.com/x"}}],
                    "triggers":[{"type":"edge","event":"appeared","title":"t"}]}}"#,
                "entities",
            ),
            (
                r#"{"id":"demo.action","kind":"declarative","apiVersion":1,
                    "permissions":{"http":{"hosts":["a.com"]}},
                    "pipeline":{"steps":[{"request":{"url":"https://a.com/x"}}],
                    "triggers":[{"type":"failure","title":"t","actions":[
                      {"label":"a","openUrl":"https://a.com"},
                      {"label":"b","openUrl":"https://a.com"},
                      {"label":"c","openUrl":"https://a.com"}]}]}}"#,
                "最多 2",
            ),
        ] {
            let error = Manifest::from_json(json.as_bytes()).expect_err("应拒绝");
            assert!(error.0.contains(needle), "{error}");
        }
    }

    #[test]
    fn trigger_aliases_for_edge_direction_are_accepted() {
        let manifest = Manifest::from_json(
            br#"{
              "id":"demo.edge","kind":"declarative","apiVersion":1,
              "permissions":{"http":{"hosts":["a.com"]}},
              "pipeline":{
                "steps":[{"request":{"url":"https://a.com/x"}}],
                "entities":{"path":"$.items[*]","key":"{{id}}"},
                "triggers":[{"type":"edge","edge":"disappeared","title":"t"}]}}"#,
        )
        .expect("edge 别名");
        assert_eq!(
            manifest.pipeline.triggers[0].event,
            Some(EdgeKind::Disappeared)
        );
    }

    #[test]
    fn config_defaults_cover_all_field_types() {
        let schema = ConfigSchema {
            fields: vec![
                ConfigField {
                    key: "text".into(),
                    field_type: ConfigFieldType::Text,
                    ..test_field()
                },
                ConfigField {
                    key: "password".into(),
                    field_type: ConfigFieldType::Password,
                    ..test_field()
                },
                ConfigField {
                    key: "number".into(),
                    field_type: ConfigFieldType::Number,
                    ..test_field()
                },
                ConfigField {
                    key: "switch".into(),
                    field_type: ConfigFieldType::Switch,
                    ..test_field()
                },
                ConfigField {
                    key: "select".into(),
                    field_type: ConfigFieldType::Select,
                    options: vec![SelectOption {
                        label: "A".into(),
                        value: json!("a"),
                    }],
                    ..test_field()
                },
                ConfigField {
                    key: "textarea".into(),
                    field_type: ConfigFieldType::Textarea,
                    ..test_field()
                },
            ],
        };
        let defaults = schema.defaults();
        assert_eq!(defaults["text"], json!(""));
        assert_eq!(defaults["password"], json!(""));
        assert_eq!(defaults["number"], json!(0));
        assert_eq!(defaults["switch"], json!(false));
        assert_eq!(defaults["select"], json!("a"));
        assert_eq!(defaults["textarea"], json!(""));
    }

    fn test_field() -> ConfigField {
        ConfigField {
            key: String::new(),
            field_type: ConfigFieldType::Text,
            label: String::new(),
            required: false,
            default: None,
            placeholder: None,
            help: None,
            format: None,
            min: None,
            max: None,
            options: Vec::new(),
        }
    }

    #[test]
    fn quickjs_packages_require_the_entry_file() {
        let dir = crate::test_support::TempDir::new("manifest-quickjs");
        let package = dir.path();
        std::fs::write(
            package.join("manifest.json"),
            br#"{"id":"demo.quickjs","kind":"quickjs","apiVersion":1,"name":"Q"}"#,
        )
        .expect("manifest");
        let error = Manifest::from_package_dir(package).expect_err("缺少 main.js 应拒绝");
        assert!(error.0.contains("main.js"), "{error}");

        std::fs::write(package.join("main.js"), "export function onPoll() {}").expect("main.js");
        let manifest = Manifest::from_package_dir(package).expect("入口存在");
        assert_eq!(manifest.kind, PluginKind::Quickjs);
        assert_eq!(manifest.entry, "main.js");

        std::fs::write(
            package.join("manifest.json"),
            br#"{"id":"demo.quickjs","kind":"quickjs","apiVersion":1,"entry":"js/app.js"}"#,
        )
        .expect("自定义入口 manifest");
        let error = Manifest::from_package_dir(package).expect_err("缺少自定义入口");
        assert!(error.0.contains("js/app.js"), "{error}");
        std::fs::create_dir_all(package.join("js")).expect("创建子目录");
        std::fs::write(package.join("js/app.js"), "export function onPoll() {}").expect("app.js");
        let manifest = Manifest::from_package_dir(package).expect("自定义入口存在");
        assert_eq!(manifest.entry, "js/app.js");
    }

    #[test]
    fn quickjs_entry_must_stay_inside_the_package() {
        for entry in ["../evil.js", "C:/evil.js", "/evil.js", "js/../../evil.js"] {
            let json = format!(
                r#"{{"id":"demo.bad-entry","kind":"quickjs","apiVersion":1,"entry":"{entry}"}}"#
            );
            let error = Manifest::from_json(json.as_bytes()).expect_err(entry);
            assert!(error.0.contains("entry"), "{entry}: {error}");
        }
        // 声明式插件不要求入口文件，entry 字段被宽容忽略。
        let manifest = Manifest::from_json(
            br#"{"id":"demo.declarative","kind":"declarative","apiVersion":1,
                 "pipeline":{"steps":[]}}"#,
        )
        .expect("声明式无需入口");
        assert_eq!(manifest.entry, "main.js");
    }

    #[test]
    fn severity_names_map_to_host_severity() {
        assert_eq!(Severity::from(SeverityName::Info), Severity::Reminder);
        assert_eq!(Severity::from(SeverityName::Warn), Severity::Warning);
        assert_eq!(Severity::from(SeverityName::Critical), Severity::Urgent);
    }

    #[test]
    fn compare_ops_evaluate_as_expected() {
        assert!(CompareOp::Gt.evaluate(2.0, 1.0));
        assert!(!CompareOp::Gt.evaluate(1.0, 1.0));
        assert!(CompareOp::Ge.evaluate(1.0, 1.0));
        assert!(CompareOp::Lt.evaluate(0.5, 1.0));
        assert!(CompareOp::Le.evaluate(1.0, 1.0));
        assert!(CompareOp::Eq.evaluate(1.0, 1.0));
        assert!(CompareOp::Ne.evaluate(1.0, 2.0));
    }

    #[test]
    fn category_defaults_to_other_and_unknown_values_are_lenient() {
        let manifest = Manifest::from_json(
            br#"{"id":"demo.cat","kind":"declarative","apiVersion":1,"pipeline":{"steps":[]}}"#,
        )
        .expect("解析");
        assert_eq!(manifest.category, PluginCategory::Other);
        assert_eq!(manifest.icon, None);

        let manifest = Manifest::from_json(
            br#"{"id":"demo.cat","kind":"declarative","apiVersion":1,"category":"weather",
                "icon":"icons/a.png","pipeline":{"steps":[]}}"#,
        )
        .expect("解析");
        assert_eq!(manifest.category, PluginCategory::Weather);
        assert_eq!(manifest.icon.as_deref(), Some("icons/a.png"));

        let manifest = Manifest::from_json(
            br#"{"id":"demo.cat","kind":"declarative","apiVersion":1,"category":"bogus",
                "pipeline":{"steps":[]}}"#,
        )
        .expect("解析");
        assert_eq!(manifest.category, PluginCategory::Other, "未知分类归其他");
    }

    #[test]
    fn icon_rejects_escaping_paths() {
        for icon in ["../evil.png", "/abs.png", "C:/evil.png", "a/../b.png"] {
            let json = format!(
                r#"{{"id":"demo.ic","kind":"declarative","apiVersion":1,"icon":"{icon}",
                    "pipeline":{{"steps":[]}}}}"#
            );
            let manifest = Manifest::from_json(json.as_bytes()).expect("解析");
            assert_eq!(manifest.icon, None, "{icon} 应被拒绝");
        }
    }

    #[test]
    fn multiselect_requires_options_and_array_default() {
        let no_options = r#"{"id":"demo.ms","kind":"declarative","apiVersion":1,
            "config":{"fields":[{"key":"tags","type":"multiSelect"}]}}"#;
        assert!(Manifest::from_json(no_options.as_bytes()).is_err());

        let with_default = r#"{"id":"demo.ms","kind":"declarative","apiVersion":1,
            "config":{"fields":[{"key":"tags","type":"multiSelect","default":["a"],
              "options":[{"label":"A","value":"a"}]}]}}"#;
        let manifest = Manifest::from_json(with_default.as_bytes()).expect("数组默认值");
        assert_eq!(
            manifest.config.field("tags").unwrap().default_value(),
            json!(["a"])
        );

        let bad_default = r#"{"id":"demo.ms","kind":"declarative","apiVersion":1,
            "config":{"fields":[{"key":"tags","type":"multiSelect","default":"a",
              "options":[{"label":"A","value":"a"}]}]}}"#;
        assert!(Manifest::from_json(bad_default.as_bytes()).is_err());
    }

    #[test]
    fn trigger_in_is_changed_only() {
        let threshold = r#"{"id":"demo.in","kind":"declarative","apiVersion":1,
            "permissions":{"http":{"hosts":["a.com"]}},
            "pipeline":{"steps":[{"request":{"url":"https://a.com/x"}}],
            "triggers":[{"type":"threshold","value":"{{balance}}","op":"<","threshold":"1","in":"1,2"}]}}"#;
        let error = Manifest::from_json(threshold.as_bytes()).expect_err("threshold 不支持 in");
        assert!(error.0.contains("in"), "{error}");

        let changed = r#"{"id":"demo.in","kind":"declarative","apiVersion":1,
            "permissions":{"http":{"hosts":["a.com"]}},
            "config":{"fields":[{"key":"alertTypes","type":"multiSelect",
              "options":[{"label":"雨","value":"61"}]}]},
            "pipeline":{"steps":[{"request":{"url":"https://a.com/x"}}],
            "triggers":[{"type":"changed","value":"{{balance}}","in":"{{config.alertTypes}}"}]}}"#;
        assert!(Manifest::from_json(changed.as_bytes()).is_ok());
    }
}
