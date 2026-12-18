//! 插件配置读写：非敏感值进 `config.json`，`password` 字段进 DPAPI 保护的
//! `secrets.bin`；运行时得到合并后的内存值（协议 §3、plan.md §2.12）。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::install::PluginStore;
use super::manifest::{ConfigField, ConfigFieldType, ConfigSchema, Manifest};
use crate::core::config::atomic_write;
use crate::core::secrets::SecretStore;
use crate::i18n::t;

/// `config.json` 的结构版本。
pub const CONFIG_VERSION: u32 = 1;

/// 宿主为所有插件注入的「托盘监控预览默认展开」字段 key。
pub const CARD_EXPANDED_KEY: &str = "cardExpanded";

/// 在插件 schema 末尾追加宿主字段；插件已自行声明同名字段时不重复。
///
/// 加载、保存与设置页表单都经过本函数，保证未声明该字段的插件也能读写。
pub fn with_host_fields(schema: &ConfigSchema) -> ConfigSchema {
    if schema.field(CARD_EXPANDED_KEY).is_some() {
        return schema.clone();
    }
    let mut augmented = schema.clone();
    augmented.fields.push(ConfigField {
        key: CARD_EXPANDED_KEY.to_owned(),
        field_type: ConfigFieldType::Switch,
        label: t("settings.plugins.card_expanded").to_owned(),
        required: false,
        default: Some(Value::Bool(false)),
        placeholder: None,
        help: None,
        format: None,
        min: None,
        max: None,
        options: Vec::new(),
    });
    augmented
}

/// 配置保存失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl std::fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

impl From<io::Error> for ConfigError {
    fn from(error: io::Error) -> Self {
        Self(format!("配置读写失败：{error}"))
    }
}

/// 磁盘格式。
#[derive(Debug, Serialize, Deserialize)]
struct ConfigFile {
    version: u32,
    #[serde(default)]
    values: BTreeMap<String, Value>,
}

/// 一次加载的结果。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigLoad {
    /// 非敏感配置（已按 schema 过滤，不含 password 字段）。
    pub values: BTreeMap<String, Value>,
    /// 已保存密钥的 password 字段。
    pub secret_present: BTreeSet<String>,
    /// 非敏感值 + 解密后的密钥 + 默认值，供模板与请求使用。
    pub resolved: BTreeMap<String, Value>,
    /// 文件损坏等非致命问题，界面/日志可提示。
    pub warning: Option<String>,
}

/// 插件配置仓库；`secrets_path` 指向数据目录根下的 `secrets.bin`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigRepository {
    secrets_path: PathBuf,
}

impl ConfigRepository {
    pub fn new(secrets_path: impl Into<PathBuf>) -> Self {
        Self {
            secrets_path: secrets_path.into(),
        }
    }

    /// 读取指定实例的配置；文件缺失/损坏时回退默认值并通过 `warning` 说明。
    ///
    /// `instance_id` 是实例目录名（首实例等于插件 id，附加实例为 `<插件id>#N`），
    /// 多实例据此各读各的 `config.json` 与密钥键，互不覆盖。
    pub fn load_for(
        &self,
        store: &PluginStore,
        manifest: &Manifest,
        instance_id: &str,
    ) -> ConfigLoad {
        let mut warning = None;
        // 宿主字段（如 cardExpanded）即使 manifest 未声明也要读写。
        let schema = with_host_fields(&manifest.config);
        let mut values = defaults_without_secrets(&schema);
        match fs::read(store.config_file(instance_id)) {
            Ok(bytes) => match serde_json::from_slice::<ConfigFile>(&bytes) {
                Ok(file) => merge_known_values(&schema, file.values, &mut values),
                Err(error) => {
                    warning = Some(format!("config.json 无法解析，使用默认配置：{error}"));
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                warning = Some(format!("config.json 读取失败，使用默认配置：{error}"));
            }
        }

        let secrets = match SecretStore::load(&self.secrets_path) {
            Ok(secrets) => Some(secrets),
            Err(error) => {
                let message = format!("secrets.bin 读取失败：{error}");
                warning = Some(match warning {
                    Some(existing) => format!("{existing}；{message}"),
                    None => message,
                });
                None
            }
        };
        let mut secret_present = BTreeSet::new();
        let mut resolved = values.clone();
        for field in manifest
            .config
            .fields
            .iter()
            .filter(|field| field.field_type == ConfigFieldType::Password)
        {
            if let Some(secret) = secrets
                .as_ref()
                .and_then(|secrets| secrets.get(&secret_key(instance_id, &field.key)))
            {
                secret_present.insert(field.key.clone());
                resolved.insert(field.key.clone(), Value::String(secret));
            }
        }
        // 补齐缺省值（包括未保存的 password 字段，值为空串）。
        for (key, value) in schema.defaults() {
            resolved.entry(key).or_insert(value);
        }

        ConfigLoad {
            values,
            secret_present,
            resolved,
            warning,
        }
    }

    /// 校验并保存配置；`values` 中 password 字段：
    /// - 非空字符串：加密覆盖；
    /// - 空字符串：清除已保存密钥；
    /// - 缺省：保留原密钥。
    pub fn save_for(
        &self,
        store: &PluginStore,
        manifest: &Manifest,
        instance_id: &str,
        values: &BTreeMap<String, Value>,
    ) -> Result<(), ConfigError> {
        let mut secrets = SecretStore::load(&self.secrets_path)
            .map_err(|error| ConfigError(format!("secrets.bin 读取失败：{error}")))?;
        // 与加载一致：宿主字段也参与校验与归一化，否则保存时会被丢掉。
        let schema = with_host_fields(&manifest.config);
        let secret_present: BTreeSet<String> = schema
            .password_keys()
            .into_iter()
            .filter(|field| secrets.contains(&secret_key(instance_id, field)))
            .collect();
        validate_values(&schema, values, &secret_present)
            .map_err(|errors| ConfigError(errors.join("；")))?;

        let normalized = normalize_values(&schema, values);
        let mut secrets_changed = false;
        for (field, action) in &normalized.secrets {
            let key = secret_key(instance_id, field);
            match action {
                Some(plaintext) if !plaintext.is_empty() => {
                    secrets
                        .set(key, plaintext)
                        .map_err(|error| ConfigError(error.to_string()))?;
                    secrets_changed = true;
                }
                Some(_) => {
                    secrets_changed |= secrets.remove(&key);
                }
                None => {}
            }
        }
        if secrets_changed {
            secrets
                .save()
                .map_err(|error| ConfigError(error.to_string()))?;
        }

        fs::create_dir_all(store.plugin_dir(instance_id))?;
        let body = serde_json::to_vec_pretty(&ConfigFile {
            version: CONFIG_VERSION,
            values: normalized.values,
        })
        .map_err(|error| ConfigError(error.to_string()))?;
        atomic_write(&store.config_file(instance_id), &body)?;
        Ok(())
    }

    /// 旧版配置迁移：把 `<插件id>` 目录下的配置与 `plugin.<插件id>.<字段>` 密钥
    /// 复制到指定实例（正常布局下首实例 id 等于插件 id，旧数据已在位，此函数为无操作）。
    ///
    /// 1. 只在目标缺失时写入，重复执行不覆盖新数据；
    /// 2. 旧文件保留不删，首实例数据不受影响；
    /// 3. 附加实例从默认值开始，不继承旧配置，保证实例间隔离。
    pub fn migrate_legacy(
        &self,
        store: &PluginStore,
        manifest: &Manifest,
        instance_id: &str,
    ) -> Result<(), ConfigError> {
        if instance_id == manifest.id {
            return Ok(());
        }
        let legacy_config = store.config_file(&manifest.id);
        let target_config = store.config_file(instance_id);
        if !target_config.exists() && legacy_config.exists() {
            if let Some(parent) = target_config.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&legacy_config, &target_config)?;
        }

        let mut secrets = SecretStore::load(&self.secrets_path)
            .map_err(|error| ConfigError(format!("secrets.bin 读取失败：{error}")))?;
        let mut changed = false;
        for field in manifest.config.password_keys() {
            let legacy_key = secret_key(&manifest.id, &field);
            let target_key = secret_key(instance_id, &field);
            if !secrets.contains(&target_key) {
                if let Some(plaintext) = secrets.get(&legacy_key) {
                    secrets
                        .set(target_key, &plaintext)
                        .map_err(|error| ConfigError(error.to_string()))?;
                    changed = true;
                }
            }
        }
        if changed {
            secrets
                .save()
                .map_err(|error| ConfigError(error.to_string()))?;
        }
        Ok(())
    }
}

/// 密钥在 `secrets.bin` 中的键名，按实例 id 隔离。
pub fn secret_key(instance_id: &str, field: &str) -> String {
    format!("plugin.{instance_id}.{field}")
}

fn defaults_without_secrets(schema: &ConfigSchema) -> BTreeMap<String, Value> {
    let passwords = schema.password_keys();
    schema
        .defaults()
        .into_iter()
        .filter(|(key, _)| !passwords.contains(key))
        .collect()
}

fn merge_known_values(
    schema: &ConfigSchema,
    stored: BTreeMap<String, Value>,
    values: &mut BTreeMap<String, Value>,
) {
    let passwords = schema.password_keys();
    for (key, value) in stored {
        if passwords.contains(&key) {
            // 历史文件里可能误存明文密码：不读取、下次保存时自然清除。
            continue;
        }
        if schema.field(&key).is_some() {
            values.insert(key, value);
        }
    }
}

/// 校验结果归一化：只保留 schema 声明的键；password 单独返回动作。
struct NormalizedValues {
    values: BTreeMap<String, Value>,
    secrets: BTreeMap<String, Option<String>>,
}

fn normalize_values(schema: &ConfigSchema, values: &BTreeMap<String, Value>) -> NormalizedValues {
    let mut normalized = NormalizedValues {
        values: BTreeMap::new(),
        secrets: BTreeMap::new(),
    };
    for field in &schema.fields {
        let Some(value) = values.get(&field.key) else {
            continue;
        };
        if field.field_type == ConfigFieldType::Password {
            let plaintext = value.as_str().unwrap_or("").to_owned();
            normalized
                .secrets
                .insert(field.key.clone(), Some(plaintext));
        } else {
            normalized.values.insert(field.key.clone(), value.clone());
        }
    }
    normalized
}

/// 校验配置值；`secret_present` 用于 required password 判断。
pub fn validate_values(
    schema: &ConfigSchema,
    values: &BTreeMap<String, Value>,
    secret_present: &BTreeSet<String>,
) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    for field in &schema.fields {
        let label = field.display_label();
        match field.field_type {
            ConfigFieldType::Password => {
                let provided = values
                    .get(&field.key)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                if !provided.is_empty() {
                    continue;
                }
                if field.required && !secret_present.contains(&field.key) {
                    errors.push(format!("{label}为必填"));
                }
            }
            ConfigFieldType::Text | ConfigFieldType::Textarea => {
                let Some(value) = values.get(&field.key) else {
                    if field.required {
                        errors.push(format!("{label}为必填"));
                    }
                    continue;
                };
                let Some(text) = value.as_str() else {
                    errors.push(format!("{label}必须是文本"));
                    continue;
                };
                if field.required && text.trim().is_empty() {
                    errors.push(format!("{label}为必填"));
                }
            }
            ConfigFieldType::Number => {
                let Some(value) = values.get(&field.key) else {
                    if field.required {
                        errors.push(format!("{label}为必填"));
                    }
                    continue;
                };
                let Some(number) = value.as_f64().or_else(|| {
                    value
                        .as_str()
                        .and_then(|text| text.trim().parse::<f64>().ok())
                }) else {
                    errors.push(format!("{label}必须是数字"));
                    continue;
                };
                if let Some(min) = field.min {
                    if number < min {
                        errors.push(format!("{label}不能小于 {min}"));
                    }
                }
                if let Some(max) = field.max {
                    if number > max {
                        errors.push(format!("{label}不能大于 {max}"));
                    }
                }
            }
            ConfigFieldType::Switch => {
                if let Some(value) = values.get(&field.key) {
                    if !value.is_boolean() {
                        errors.push(format!("{label}必须是开关值"));
                    }
                } else if field.required {
                    errors.push(format!("{label}为必填"));
                }
            }
            ConfigFieldType::Select => {
                let Some(value) = values.get(&field.key) else {
                    if field.required {
                        errors.push(format!("{label}为必填"));
                    }
                    continue;
                };
                if !field.options.iter().any(|option| option.value == *value) {
                    errors.push(format!("{label}的取值不在选项内"));
                }
            }
            ConfigFieldType::MultiSelect => {
                let Some(value) = values.get(&field.key) else {
                    if field.required {
                        errors.push(format!("{label}为必填"));
                    }
                    continue;
                };
                let Some(items) = value.as_array() else {
                    errors.push(format!("{label}必须是多选数组"));
                    continue;
                };
                if items
                    .iter()
                    .any(|item| !field.options.iter().any(|option| option.value == *item))
                {
                    errors.push(format!("{label}的取值不在选项内"));
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Nacos 实例备注名配置字段；内容为「IP=备注名」逐行文本。
pub const INSTANCE_ALIAS_FIELD: &str = "instanceAliases";

/// Nacos 上下线写操作开关；缺省与非法值都按关闭处理。
pub const ALLOW_WRITE_FIELD: &str = "allowWrite";

/// 读取上下线写操作开关；未配置或非布尔值时默认关闭。
pub fn allow_write(values: &BTreeMap<String, Value>) -> bool {
    values
        .get(ALLOW_WRITE_FIELD)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Jenkins 快捷构建触发开关；缺省与非法值都按开启处理。
pub const ALLOW_TRIGGER_FIELD: &str = "allowTrigger";

/// Jenkins 后端快捷服务名清单；内容为逐行服务名，test 与 main 共用。
pub const QUICK_SERVICES_FIELD: &str = "quickServices";

/// Jenkins 前端快捷服务名清单；内容为逐行服务名，test 与 main 走不同 job。
pub const QUICK_WEB_SERVICES_FIELD: &str = "quickWebServices";

/// 读取快捷构建触发开关；未配置或非布尔值时默认开启。
pub fn allow_trigger(values: &BTreeMap<String, Value>) -> bool {
    values
        .get(ALLOW_TRIGGER_FIELD)
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// Jenkins 在途构建超时（分钟）；缺省 20，按配置钳制到 5–180。
pub const BUILD_TIMEOUT_MINUTES_FIELD: &str = "buildTimeoutMinutes";
pub const DEFAULT_BUILD_TIMEOUT_MINUTES: u32 = 20;
pub const MIN_BUILD_TIMEOUT_MINUTES: u32 = 5;
pub const MAX_BUILD_TIMEOUT_MINUTES: u32 = 180;

/// 读取在途构建超时分钟数；未配置或非法值按缺省，超出范围按边界钳制。
pub fn build_timeout_minutes(values: &BTreeMap<String, Value>) -> u32 {
    values
        .get(BUILD_TIMEOUT_MINUTES_FIELD)
        .and_then(Value::as_u64)
        .map(|minutes| {
            minutes.clamp(
                u64::from(MIN_BUILD_TIMEOUT_MINUTES),
                u64::from(MAX_BUILD_TIMEOUT_MINUTES),
            ) as u32
        })
        .unwrap_or(DEFAULT_BUILD_TIMEOUT_MINUTES)
}

/// 解析快捷服务名：逐行 trim、去空、保序去重。
pub fn quick_services(text: &str) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut services = Vec::new();
    for line in text.lines() {
        let name = line.trim();
        if name.is_empty() {
            continue;
        }
        if seen.insert(name.to_owned()) {
            services.push(name.to_owned());
        }
    }
    services
}

/// 前端快捷服务名与后端同规则解析，仅配置来源不同。
pub fn quick_web_services(text: &str) -> Vec<String> {
    quick_services(text)
}

/// 实例备注名查询表：`IP` → 备注名。
pub type InstanceAliasMap = BTreeMap<String, String>;

/// 解析批量备注名文本：空行与 `#` 注释忽略，同一 IP 重复配置时后者覆盖前者。
pub fn instance_alias_map(text: &str) -> InstanceAliasMap {
    let mut aliases = InstanceAliasMap::new();
    for line in text.lines() {
        let Some((ip, alias)) = parse_alias_line(line) else {
            continue;
        };
        if alias.is_empty() {
            aliases.remove(&ip);
        } else {
            aliases.insert(ip, alias.to_owned());
        }
    }
    aliases
}

/// 更新批量文本中的一条备注名：匹配行替换（移到最后），备注名为空时删除；
/// 空行、注释与无效行保持原样。
pub fn upsert_instance_alias(text: &str, ip: &str, alias: &str) -> String {
    let ip = ip.trim();
    let alias = alias.trim();
    let mut lines: Vec<&str> = text
        .lines()
        .filter(|line| line_ip(line) != Some(ip))
        .collect();
    let updated = format!("{ip}={alias}");
    if !alias.is_empty() {
        lines.push(&updated);
    }
    lines.join("\n")
}

/// 读取插件配置中的实例备注名，更新一条后保存。
pub fn save_instance_alias(
    repo: &ConfigRepository,
    store: &PluginStore,
    manifest: &Manifest,
    instance_id: &str,
    ip: &str,
    alias: &str,
) -> Result<(), ConfigError> {
    let mut values = repo.load_for(store, manifest, instance_id).values;
    let current = values
        .get(INSTANCE_ALIAS_FIELD)
        .and_then(Value::as_str)
        .unwrap_or_default();
    let updated = upsert_instance_alias(current, ip, alias);
    values.insert(INSTANCE_ALIAS_FIELD.to_owned(), Value::String(updated));
    repo.save_for(store, manifest, instance_id, &values)
}

/// 解析一行「IP=备注名」；空行、`#` 注释与格式错误返回 `None`。
fn parse_alias_line(line: &str) -> Option<(String, &str)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (ip, alias) = line.split_once('=')?;
    let ip = ip.trim();
    if ip.is_empty() {
        return None;
    }
    Some((ip.to_owned(), alias.trim()))
}

/// 行内的实例 IP；空行、`#` 注释与格式错误返回 `None`。
fn line_ip(line: &str) -> Option<&str> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (ip, _) = line.split_once('=')?;
    let ip = ip.trim();
    if ip.is_empty() {
        return None;
    }
    Some(ip)
}

/// 配置值转字符串，供模板替换（数字/布尔/结构按 JSON 形式）。
pub fn config_strings(
    schema: &ConfigSchema,
    values: &BTreeMap<String, Value>,
) -> BTreeMap<String, String> {
    schema
        .fields
        .iter()
        .map(|field| {
            let value = values
                .get(&field.key)
                .cloned()
                .unwrap_or_else(|| field.default_value());
            (field.key.clone(), value_to_string(&value))
        })
        .collect()
}

/// 单个配置值转字符串。
pub fn value_to_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use serde_json::json;

    fn manifest() -> Manifest {
        Manifest::from_json(
            r#"{
              "id":"demo.config","kind":"declarative","apiVersion":1,
              "name":"配置演示",
              "permissions":{"http":{"hosts":["api.example.com"]}},
              "config":{"fields":[
                {"key":"apiKey","label":"API Key","type":"password","required":true},
                {"key":"threshold","label":"阈值","type":"number","default":10,"min":0,"max":100},
                {"key":"mode","label":"模式","type":"select","options":[
                  {"label":"A","value":"a"},{"label":"B","value":"b"}]},
                {"key":"enabled","label":"启用","type":"switch","default":true},
                {"key":"note","label":"备注","type":"textarea"}
              ]},
              "pipeline":{"steps":[]}}"#
                .as_bytes(),
        )
        .expect("manifest")
    }

    fn values(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect()
    }

    #[test]
    fn missing_files_load_schema_defaults_without_secrets() {
        let dir = TempDir::new("plugin-config-default");
        let store = PluginStore::new(dir.path().join("plugins"));
        let repo = ConfigRepository::new(dir.path().join("secrets.bin"));
        let load = repo.load_for(&store, &manifest(), "demo.config");
        assert_eq!(load.values["threshold"], json!(10));
        assert_eq!(load.values["mode"], json!("a"));
        assert_eq!(load.values["enabled"], json!(true));
        assert!(!load.values.contains_key("apiKey"), "密码不进普通配置");
        assert!(load.secret_present.is_empty());
        assert_eq!(load.resolved["apiKey"], json!(""));
        assert!(load.warning.is_none());
    }

    #[test]
    fn save_keeps_secrets_encrypted_and_roundtrips() {
        let dir = TempDir::new("plugin-config-secret");
        let store = PluginStore::new(dir.path().join("plugins"));
        let repo = ConfigRepository::new(dir.path().join("secrets.bin"));
        let manifest = manifest();

        repo.save_for(
            &store,
            &manifest,
            "demo.config",
            &values(&[
                ("apiKey", json!("sk-demo")),
                ("threshold", json!(5)),
                ("mode", json!("b")),
                ("enabled", json!(false)),
                ("note", json!("hello")),
            ]),
        )
        .expect("保存");

        let config_text = fs::read_to_string(store.config_file("demo.config")).expect("配置");
        assert!(
            !config_text.contains("sk-demo"),
            "config.json 不得含明文密码"
        );
        let secrets_text = fs::read_to_string(dir.path().join("secrets.bin")).expect("凭据");
        assert!(
            !secrets_text.contains("sk-demo"),
            "secrets.bin 不得含明文密码"
        );

        let load = repo.load_for(&store, &manifest, "demo.config");
        assert_eq!(load.values["threshold"], json!(5));
        assert_eq!(load.values["mode"], json!("b"));
        assert_eq!(load.resolved["apiKey"], json!("sk-demo"));
        assert!(load.secret_present.contains("apiKey"));
    }

    #[test]
    fn host_card_expanded_field_roundtrips_for_manifests_without_it() {
        let dir = TempDir::new("plugin-config-host-field");
        let store = PluginStore::new(dir.path().join("plugins"));
        let repo = ConfigRepository::new(dir.path().join("secrets.bin"));
        let manifest = manifest();
        assert!(
            manifest.config.field(CARD_EXPANDED_KEY).is_none(),
            "夹具 manifest 未声明宿主字段"
        );

        repo.save_for(
            &store,
            &manifest,
            "demo.config",
            &values(&[
                ("apiKey", json!("k")),
                ("threshold", json!(10)),
                ("cardExpanded", json!(true)),
            ]),
        )
        .expect("保存宿主字段");

        let load = repo.load_for(&store, &manifest, "demo.config");
        assert_eq!(load.values[CARD_EXPANDED_KEY], json!(true));
        assert_eq!(load.resolved[CARD_EXPANDED_KEY], json!(true));
    }

    #[test]
    fn resaving_without_password_keeps_it_and_empty_clears_it() {
        let dir = TempDir::new("plugin-config-secret-keep");
        let store = PluginStore::new(dir.path().join("plugins"));
        let repo = ConfigRepository::new(dir.path().join("secrets.bin"));
        let manifest = manifest();
        repo.save_for(
            &store,
            &manifest,
            "demo.config",
            &values(&[("apiKey", json!("first")), ("threshold", json!(10))]),
        )
        .expect("首次保存");

        // 表单未修改密码：不传 apiKey。
        repo.save_for(
            &store,
            &manifest,
            "demo.config",
            &values(&[("threshold", json!(20))]),
        )
        .expect("保留密码");
        let load = repo.load_for(&store, &manifest, "demo.config");
        assert_eq!(load.resolved["apiKey"], json!("first"));
        assert_eq!(load.values["threshold"], json!(20));

        // 显式空串清除密码。
        repo.save_for(
            &store,
            &manifest,
            "demo.config",
            &values(&[("apiKey", json!("")), ("threshold", json!(20))]),
        )
        .expect("清除密码");
        let load = repo.load_for(&store, &manifest, "demo.config");
        assert!(!load.secret_present.contains("apiKey"));
        assert_eq!(load.resolved["apiKey"], json!(""));
    }

    #[test]
    fn validation_covers_required_types_ranges_and_options() {
        let schema = manifest().config;
        let no_secret = BTreeSet::new();
        let errors = validate_values(&schema, &BTreeMap::new(), &no_secret).expect_err("必填");
        assert!(
            errors.iter().any(|error| error.contains("API Key")),
            "{errors:?}"
        );

        let errors = validate_values(
            &schema,
            &values(&[
                ("apiKey", json!("key")),
                ("threshold", json!(101)),
                ("mode", json!("c")),
                ("enabled", json!("yes")),
            ]),
            &no_secret,
        )
        .expect_err("范围/选项/类型");
        assert_eq!(errors.len(), 3, "{errors:?}");

        let mut present = BTreeSet::new();
        present.insert("apiKey".to_owned());
        validate_values(&schema, &values(&[("threshold", json!(50))]), &present)
            .expect("已有密钥可省略");
    }

    #[test]
    fn multiselect_validation_accepts_only_known_options() {
        let manifest = Manifest::from_json(
            r#"{
              "id":"demo.ms","kind":"declarative","apiVersion":1,
              "config":{"fields":[{"key":"tags","type":"multiSelect","default":[],
                "options":[{"label":"A","value":"a"},{"label":"B","value":"b"}]}]}}"#
                .as_bytes(),
        )
        .expect("manifest");
        let schema = manifest.config;
        let no_secret = BTreeSet::new();
        validate_values(&schema, &values(&[("tags", json!(["a", "b"]))]), &no_secret)
            .expect("合法多选");
        validate_values(&schema, &values(&[("tags", json!([]))]), &no_secret).expect("空多选合法");
        let errors = validate_values(&schema, &values(&[("tags", json!(["a", "c"]))]), &no_secret)
            .expect_err("未知选项");
        assert!(
            errors.iter().any(|error| error.contains("选项")),
            "{errors:?}"
        );
        let errors = validate_values(&schema, &values(&[("tags", json!("a"))]), &no_secret)
            .expect_err("非数组");
        assert!(
            errors.iter().any(|error| error.contains("数组")),
            "{errors:?}"
        );
    }

    #[test]
    fn stored_password_in_config_json_is_ignored() {
        let dir = TempDir::new("plugin-config-legacy");
        let store = PluginStore::new(dir.path().join("plugins"));
        let repo = ConfigRepository::new(dir.path().join("secrets.bin"));
        fs::create_dir_all(store.plugin_dir("demo.config")).expect("目录");
        fs::write(
            store.config_file("demo.config"),
            br#"{"version":1,"values":{"apiKey":"plain-text","threshold":3}}"#,
        )
        .expect("写旧配置");
        let load = repo.load_for(&store, &manifest(), "demo.config");
        assert!(!load.values.contains_key("apiKey"));
        assert_eq!(load.values["threshold"], json!(3));
    }

    #[test]
    fn allow_write_defaults_to_false_and_reads_the_boolean_field() {
        let mut values = BTreeMap::new();
        assert!(!allow_write(&values), "缺省应关闭写操作");
        values.insert(ALLOW_WRITE_FIELD.to_owned(), json!("true"));
        assert!(!allow_write(&values), "非布尔值按关闭处理");
        values.insert(ALLOW_WRITE_FIELD.to_owned(), json!(true));
        assert!(allow_write(&values));
    }

    #[test]
    fn allow_trigger_defaults_to_true_and_reads_the_boolean_field() {
        let mut values = BTreeMap::new();
        assert!(allow_trigger(&values), "缺省应开启快捷触发");
        values.insert(ALLOW_TRIGGER_FIELD.to_owned(), json!("false"));
        assert!(allow_trigger(&values), "非布尔值按开启处理");
        values.insert(ALLOW_TRIGGER_FIELD.to_owned(), json!(false));
        assert!(!allow_trigger(&values));
    }

    #[test]
    fn build_timeout_minutes_defaults_and_clamps_to_range() {
        let mut values = BTreeMap::new();
        assert_eq!(build_timeout_minutes(&values), 20, "缺省 20 分钟");
        values.insert(BUILD_TIMEOUT_MINUTES_FIELD.to_owned(), json!("20"));
        assert_eq!(build_timeout_minutes(&values), 20, "非数字按缺省");
        values.insert(BUILD_TIMEOUT_MINUTES_FIELD.to_owned(), json!(2));
        assert_eq!(build_timeout_minutes(&values), 5, "低于下限钳制到 5");
        values.insert(BUILD_TIMEOUT_MINUTES_FIELD.to_owned(), json!(600));
        assert_eq!(build_timeout_minutes(&values), 180, "高于上限钳制到 180");
        values.insert(BUILD_TIMEOUT_MINUTES_FIELD.to_owned(), json!(30));
        assert_eq!(build_timeout_minutes(&values), 30);
    }

    #[test]
    fn quick_services_trims_dedups_and_keeps_order() {
        let text = " om \n\nwm\n om\nom\n";
        assert_eq!(quick_services(text), vec!["om".to_owned(), "wm".to_owned()]);
        assert!(quick_services("").is_empty());
        assert!(quick_services("   \n\n").is_empty());
    }

    #[test]
    fn quick_web_services_reuses_backend_parsing() {
        let text = " om-web \n\nwm-web\n om-web\n";
        assert_eq!(
            quick_web_services(text),
            vec!["om-web".to_owned(), "wm-web".to_owned()]
        );
        assert!(quick_web_services("").is_empty());
    }

    #[test]
    fn instance_alias_reads_by_ip_only() {
        let text = "10.0.0.1=订单主节点\n10.0.0.2=订单备节点\n无效行\n";
        let aliases = instance_alias_map(text);
        let alias = |ip: &str| aliases.get(ip).map(String::as_str).unwrap_or("");
        assert_eq!(alias("10.0.0.1"), "订单主节点");
        assert_eq!(alias("10.0.0.9"), "");
        assert_eq!(alias("10.0.0.2"), "订单备节点");
    }

    #[test]
    fn upsert_instance_alias_replaces_matching_line_and_preserves_others() {
        let text = "10.0.0.1=旧备注\n10.0.0.2=支付\n无效行";
        let updated = upsert_instance_alias(text, "10.0.0.1", "新备注");
        assert_eq!(updated, "10.0.0.2=支付\n无效行\n10.0.0.1=新备注");
        let cleared = upsert_instance_alias(&updated, "10.0.0.1", "");
        assert_eq!(cleared, "10.0.0.2=支付\n无效行");
        let invalid = upsert_instance_alias("", "10.0.0.1", "备注");
        assert_eq!(invalid, "10.0.0.1=备注");
    }

    #[test]
    fn instance_alias_ignores_blank_comment_lines_and_keeps_the_last_value() {
        let text = "# 备注\n\n10.0.0.1=旧备注\n  \n10.0.0.1=新备注\n10.0.0.2=";
        let map = instance_alias_map(text);
        assert_eq!(map.get("10.0.0.1").map(String::as_str), Some("新备注"));
        assert_eq!(map.get("10.0.0.2"), None, "空备注视为未配置");
        assert_eq!(map.len(), 1, "空白注释行与空备注不进入查询表：{map:?}");
    }

    #[test]
    fn save_instance_alias_updates_the_field_and_keeps_other_values() {
        let dir = TempDir::new("plugin-alias-save");
        let store = PluginStore::new(dir.path().join("plugins"));
        let repo = ConfigRepository::new(dir.path().join("secrets.bin"));
        let manifest = Manifest::from_json(
            r#"{
              "id":"demo.alias","kind":"declarative","apiVersion":1,
              "name":"备注演示",
              "config":{"fields":[
                {"key":"instanceAliases","label":"实例备注名","type":"textarea","default":""},
                {"key":"threshold","label":"阈值","type":"number","default":10}
              ]},
              "pipeline":{"steps":[]}}"#
                .as_bytes(),
        )
        .expect("manifest");
        repo.save_for(
            &store,
            &manifest,
            "demo.alias",
            &values(&[
                ("instanceAliases", json!("10.0.0.1=旧备注")),
                ("threshold", json!(5)),
            ]),
        )
        .expect("首次保存");

        save_instance_alias(
            &repo,
            &store,
            &manifest,
            "demo.alias",
            "10.0.0.1",
            "订单主节点",
        )
        .expect("更新备注");

        let load = repo.load_for(&store, &manifest, "demo.alias");
        assert_eq!(load.values["instanceAliases"], json!("10.0.0.1=订单主节点"));
        assert_eq!(load.values["threshold"], json!(5), "其他配置保持不变");
    }

    #[test]
    fn config_strings_render_all_types() {
        let schema = manifest().config;
        let rendered = config_strings(
            &schema,
            &values(&[
                ("apiKey", json!("k")),
                ("threshold", json!(5.5)),
                ("enabled", json!(false)),
                ("mode", json!("a")),
            ]),
        );
        assert_eq!(rendered["apiKey"], "k");
        assert_eq!(rendered["threshold"], "5.5");
        assert_eq!(rendered["enabled"], "false");
        assert_eq!(rendered["mode"], "a");
        assert_eq!(rendered["note"], "");
    }

    #[test]
    fn second_instance_config_is_isolated_from_first() {
        let dir = TempDir::new("plugin-config-isolation");
        let store = PluginStore::new(dir.path().join("plugins"));
        let repo = ConfigRepository::new(dir.path().join("secrets.bin"));
        let manifest = manifest();
        let first = "demo.config";
        let second = "demo.config#2";

        repo.save_for(
            &store,
            &manifest,
            first,
            &values(&[
                ("apiKey", json!("sk-first")),
                ("threshold", json!(5)),
                ("mode", json!("b")),
            ]),
        )
        .expect("首实例保存");

        let other = repo.load_for(&store, &manifest, second);
        assert_eq!(other.values["threshold"], json!(10), "附加实例应为默认值");
        assert!(
            !other.secret_present.contains("apiKey"),
            "附加实例不得读到首实例凭据"
        );

        repo.save_for(
            &store,
            &manifest,
            second,
            &values(&[("apiKey", json!("sk-second")), ("threshold", json!(99))]),
        )
        .expect("附加实例保存");

        let reloaded = repo.load_for(&store, &manifest, first);
        assert_eq!(reloaded.values["threshold"], json!(5), "首实例配置不受影响");
        assert_eq!(
            reloaded.resolved["apiKey"],
            json!("sk-first"),
            "首实例凭据不受影响"
        );
        assert!(
            store.config_file(second).is_file(),
            "附加实例应有独立配置文件"
        );
        assert_ne!(
            store.config_file(first),
            store.config_file(second),
            "两实例配置文件路径必须不同"
        );
    }

    #[test]
    fn legacy_migration_copies_once_and_keeps_old_layout() {
        let dir = TempDir::new("plugin-config-legacy-migrate");
        let store = PluginStore::new(dir.path().join("plugins"));
        let repo = ConfigRepository::new(dir.path().join("secrets.bin"));
        let manifest = manifest();
        let legacy_id = "demo.config";
        let instance_id = "demo.config#2";

        // 旧布局：配置与密钥都写在插件 id 目录下。
        fs::create_dir_all(store.plugin_dir(legacy_id)).expect("旧目录");
        fs::write(
            store.config_file(legacy_id),
            br#"{"version":1,"values":{"threshold":7}}"#,
        )
        .expect("旧配置");
        let mut secrets = SecretStore::load(&dir.path().join("secrets.bin")).expect("凭据库");
        secrets
            .set(secret_key(legacy_id, "apiKey"), "sk-legacy")
            .expect("旧密钥");
        secrets.save().expect("保存凭据");

        repo.migrate_legacy(&store, &manifest, instance_id)
            .expect("迁移");

        let migrated = repo.load_for(&store, &manifest, instance_id);
        assert_eq!(migrated.values["threshold"], json!(7));
        assert_eq!(migrated.resolved["apiKey"], json!("sk-legacy"));

        // 旧布局保留，首实例仍可读。
        assert!(store.config_file(legacy_id).is_file());
        let first = repo.load_for(&store, &manifest, legacy_id);
        assert_eq!(first.resolved["apiKey"], json!("sk-legacy"));

        // 迁移幂等：改新实例配置后再次迁移不覆盖新数据。
        repo.save_for(
            &store,
            &manifest,
            instance_id,
            &values(&[("threshold", json!(3))]),
        )
        .expect("改新实例");
        repo.migrate_legacy(&store, &manifest, instance_id)
            .expect("再迁移");
        let after = repo.load_for(&store, &manifest, instance_id);
        assert_eq!(after.values["threshold"], json!(3), "不得覆盖新数据");

        // 首实例目录与插件 id 相同时是空操作。
        repo.migrate_legacy(&store, &manifest, legacy_id)
            .expect("同目录迁移");
    }
}
