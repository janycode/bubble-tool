//! 插件配置表单的纯逻辑草稿：按 configSchema 初始化、编辑、校验与生成保存值。
//!
//! UI 渲染在 `ui::settings`，这里不依赖 egui，便于对「默认值/必填/密码保留」等
//! 行为做确定性测试。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::core::plugins::config::{validate_values, value_to_string};
use crate::core::plugins::manifest::{ConfigFieldType, ConfigSchema};

// 宿主注入字段与插件表单共用同一份实现（加载/保存也走它）。
pub use crate::core::plugins::config::{with_host_fields, CARD_EXPANDED_KEY};

/// 正在编辑的插件配置。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FormDraft {
    /// 所有字段的当前值；password 字段存放用户新输入的明文（未修改时为空串）。
    values: BTreeMap<String, Value>,
    /// 用户修改过的 password 字段；只有这些字段会写回 secrets.bin。
    dirty_secrets: BTreeSet<String>,
    /// 加载时已存在密钥的字段（表单显示「已保存」提示）。
    secret_present: BTreeSet<String>,
}

impl FormDraft {
    /// 由已保存值 + schema 默认值构造；password 始终从空白开始（掩码）。
    pub fn from_loaded(
        schema: &ConfigSchema,
        values: &BTreeMap<String, Value>,
        secret_present: &BTreeSet<String>,
    ) -> Self {
        let mut draft = Self {
            values: BTreeMap::new(),
            dirty_secrets: BTreeSet::new(),
            secret_present: secret_present.clone(),
        };
        for field in &schema.fields {
            let value = if field.field_type == ConfigFieldType::Password {
                Value::String(String::new())
            } else {
                values
                    .get(&field.key)
                    .cloned()
                    .unwrap_or_else(|| field.default_value())
            };
            draft.values.insert(field.key.clone(), value);
        }
        draft
    }

    pub fn value(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    /// 文本/选择等通用赋值；password 字段应使用 [`FormDraft::set_secret`]。
    pub fn set_value(&mut self, key: &str, value: Value) {
        self.values.insert(key.to_owned(), value);
    }

    /// 输入密码明文（空串表示清除）。
    pub fn set_secret(&mut self, key: &str, plaintext: &str) {
        self.values
            .insert(key.to_owned(), Value::String(plaintext.to_owned()));
        self.dirty_secrets.insert(key.to_owned());
    }

    /// 用户清空密码（保存时删除已存密钥）。
    pub fn clear_secret(&mut self, key: &str) {
        self.set_secret(key, "");
    }

    /// 是否已有可用密钥：加载时存在，或本次输入了非空值。
    pub fn secret_is_set(&self, key: &str) -> bool {
        let typed = self.values.get(key).and_then(Value::as_str).unwrap_or("");
        if self.dirty_secrets.contains(key) {
            return !typed.is_empty();
        }
        !typed.is_empty() || self.secret_present.contains(key)
    }

    /// 表单文本（数字/布尔按显示形式）。
    pub fn text(&self, key: &str) -> String {
        self.values
            .get(key)
            .map(value_to_string)
            .unwrap_or_default()
    }

    /// 校验当前值；required password 可由已有密钥满足。
    pub fn validate(&self, schema: &ConfigSchema) -> Result<(), Vec<String>> {
        validate_values(schema, &self.save_values(schema), &self.secret_present)
    }

    /// 生成保存值：非 password 字段全部提交；password 仅提交修改过的字段。
    pub fn save_values(&self, schema: &ConfigSchema) -> BTreeMap<String, Value> {
        let mut values = BTreeMap::new();
        for field in &schema.fields {
            let Some(value) = self.values.get(&field.key) else {
                continue;
            };
            if field.field_type == ConfigFieldType::Password {
                if self.dirty_secrets.contains(&field.key) {
                    values.insert(field.key.clone(), value.clone());
                }
            } else {
                values.insert(field.key.clone(), value.clone());
            }
        }
        values
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plugins::manifest::Manifest;
    use serde_json::json;

    fn schema() -> ConfigSchema {
        Manifest::from_json(
            r#"{
              "id":"demo.form","kind":"declarative","apiVersion":1,
              "config":{"fields":[
                {"key":"apiKey","label":"API Key","type":"password","required":true},
                {"key":"threshold","label":"阈值","type":"number","default":10,"min":0,"max":100},
                {"key":"mode","label":"模式","type":"select","options":[
                  {"label":"A","value":"a"},{"label":"B","value":"b"}]},
                {"key":"enabled","label":"启用","type":"switch","default":true},
                {"key":"note","label":"备注","type":"textarea","default":"hi"}
              ]},
              "pipeline":{"steps":[]}}"#
                .as_bytes(),
        )
        .expect("manifest")
        .config
    }

    #[test]
    fn draft_starts_from_defaults_and_masks_existing_secrets() {
        let draft = FormDraft::from_loaded(&schema(), &BTreeMap::new(), &BTreeSet::new());
        assert_eq!(draft.text("threshold"), "10");
        assert_eq!(draft.text("mode"), "a");
        assert_eq!(draft.value("enabled"), Some(&json!(true)));
        assert_eq!(draft.text("note"), "hi");
        assert_eq!(draft.text("apiKey"), "", "密码不预填");
        assert!(!draft.secret_is_set("apiKey"));

        let mut present = BTreeSet::new();
        present.insert("apiKey".to_owned());
        let draft = FormDraft::from_loaded(&schema(), &BTreeMap::new(), &present);
        assert!(draft.secret_is_set("apiKey"));
        draft.validate(&schema()).expect("已有密钥满足必填");
    }

    #[test]
    fn untouched_passwords_are_not_submitted_but_typed_and_cleared_are() {
        let mut present = BTreeSet::new();
        present.insert("apiKey".to_owned());
        let mut draft = FormDraft::from_loaded(&schema(), &BTreeMap::new(), &present);
        assert!(!draft.save_values(&schema()).contains_key("apiKey"));

        draft.set_secret("apiKey", "new-secret");
        assert_eq!(draft.save_values(&schema())["apiKey"], json!("new-secret"));
        assert!(draft.dirty_secrets.contains("apiKey"));

        draft.clear_secret("apiKey");
        assert_eq!(draft.save_values(&schema())["apiKey"], json!(""));
        assert!(!draft.secret_is_set("apiKey"));
    }

    #[test]
    fn validation_reports_required_range_and_select_errors() {
        let mut draft = FormDraft::from_loaded(&schema(), &BTreeMap::new(), &BTreeSet::new());
        let errors = draft.validate(&schema()).expect_err("缺密码");
        assert!(errors.iter().any(|error| error.contains("API Key")));

        draft.set_secret("apiKey", "k");
        draft.set_value("threshold", json!(200));
        draft.set_value("mode", json!("z"));
        let errors = draft.validate(&schema()).expect_err("越界与选项");
        assert_eq!(errors.len(), 2, "{errors:?}");

        draft.set_value("threshold", json!(50));
        draft.set_value("mode", json!("b"));
        draft.validate(&schema()).expect("有效");
    }

    #[test]
    fn multiselect_draft_keeps_array_values() {
        let manifest = Manifest::from_json(
            r#"{
              "id":"demo.ms","kind":"declarative","apiVersion":1,
              "config":{"fields":[{"key":"tags","type":"multiSelect","default":["a"],
                "options":[{"label":"A","value":"a"},{"label":"B","value":"b"}]}]}}"#
                .as_bytes(),
        )
        .expect("manifest");
        let mut draft =
            FormDraft::from_loaded(&manifest.config, &BTreeMap::new(), &BTreeSet::new());
        assert_eq!(draft.value("tags"), Some(&json!(["a"])));
        draft.set_value("tags", json!(["b"]));
        assert_eq!(draft.save_values(&manifest.config)["tags"], json!(["b"]));
        draft.validate(&manifest.config).expect("合法");
    }

    #[test]
    fn text_edits_do_not_mark_password_fields_dirty() {
        let mut draft = FormDraft::from_loaded(&schema(), &BTreeMap::new(), &BTreeSet::new());
        draft.set_value("note", json!("changed"));
        assert!(!draft.dirty_secrets.contains("apiKey"));
        assert_eq!(draft.save_values(&schema())["note"], json!("changed"));
    }

    #[test]
    fn host_fields_append_card_expanded_once_and_persist_it() {
        let augmented = with_host_fields(&schema());
        let field = augmented
            .field(CARD_EXPANDED_KEY)
            .expect("未声明时应注入宿主字段");
        assert_eq!(field.field_type, ConfigFieldType::Switch);
        assert_eq!(field.default, Some(Value::Bool(false)));
        assert!(!field.required);
        assert_eq!(
            with_host_fields(&augmented).fields.len(),
            augmented.fields.len(),
            "已声明时不应重复注入"
        );

        let draft = FormDraft::from_loaded(&augmented, &BTreeMap::new(), &BTreeSet::new());
        assert_eq!(draft.value(CARD_EXPANDED_KEY), Some(&Value::Bool(false)));
        assert_eq!(
            draft.save_values(&augmented)[CARD_EXPANDED_KEY],
            Value::Bool(false)
        );
    }
}
