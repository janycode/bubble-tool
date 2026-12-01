//! 插件模板占位符：`{{config.x}}` / `{{capture.x}}` / 实体字段。
//!
//! 语法有意保持最小：`{{` 与 `}}` 之间是一个变量名，值按字符串拼接。缺失变量
//! 渲染为空串（让后续 JSONPath/阈值解析给出可读错误），未闭合的 `{{` 按字面量保留。

use std::collections::BTreeMap;

/// 渲染时可用的变量集合。
#[derive(Debug, Clone, Copy)]
pub struct Vars<'a> {
    pub config: &'a BTreeMap<String, String>,
    pub captures: &'a BTreeMap<String, String>,
    /// 实体字段、`key`、`error` 等一次性变量，优先级最高。
    pub extra: &'a BTreeMap<String, String>,
}

impl Vars<'_> {
    /// 解析单个变量名；`config.` / `capture.` 显式前缀，裸名称按 extra → captures → config 查找。
    fn get(&self, name: &str) -> Option<&str> {
        if let Some(field) = name.strip_prefix("config.") {
            return self.config.get(field).map(String::as_str);
        }
        if let Some(field) = name.strip_prefix("capture.") {
            return self.captures.get(field).map(String::as_str);
        }
        self.extra
            .get(name)
            .or_else(|| self.captures.get(name))
            .or_else(|| self.config.get(name))
            .map(String::as_str)
    }
}

/// 模板是否包含至少一个占位符。
pub fn has_placeholder(template: &str) -> bool {
    template.contains("{{")
}

/// 提取模板中的占位符名称（已去除空白，未闭合的忽略）。
pub fn placeholders(template: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let name = after[..end].trim();
        if !name.is_empty() {
            names.push(name.to_owned());
        }
        rest = &after[end + 2..];
    }
    names
}

/// 渲染模板。未闭合的占位符原样输出，不报错。
pub fn render(template: &str, vars: &Vars<'_>) -> String {
    let mut output = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        output.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let name = after[..end].trim();
                if let Some(value) = vars.get(name) {
                    output.push_str(value);
                }
                rest = &after[end + 2..];
            }
            None => {
                // 未闭合：保留剩余字面量。
                output.push_str(&rest[start..]);
                return output;
            }
        }
    }
    output.push_str(rest);
    output
}

/// 递归渲染 JSON 中的所有字符串值（对象键保持原样）。
pub fn render_json(value: &serde_json::Value, vars: &Vars<'_>) -> serde_json::Value {
    match value {
        serde_json::Value::String(text) => serde_json::Value::String(render(text, vars)),
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(|item| render_json(item, vars)).collect())
        }
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), render_json(value, vars)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn maps(
        config: &[(&str, &str)],
        captures: &[(&str, &str)],
        extra: &[(&str, &str)],
    ) -> (
        BTreeMap<String, String>,
        BTreeMap<String, String>,
        BTreeMap<String, String>,
    ) {
        let to_map = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect()
        };
        (to_map(config), to_map(captures), to_map(extra))
    }

    #[test]
    fn renders_config_and_capture_variables() {
        let (config, captures, extra) = maps(
            &[("apiKey", "bearer-1")],
            &[("balance", "8.20")],
            &[],
        );
        let vars = Vars {
            config: &config,
            captures: &captures,
            extra: &extra,
        };
        assert_eq!(
            render("Bearer {{config.apiKey}} / {{capture.balance}}", &vars),
            "Bearer bearer-1 / 8.20"
        );
        assert_eq!(render("{{balance}} {{currency}}", &vars), "8.20 ");
    }

    #[test]
    fn bare_names_prefer_extra_then_captures_then_config() {
        let (config, captures, extra) = maps(
            &[("name", "from-config")],
            &[("name", "from-capture")],
            &[("name", "from-extra")],
        );
        let vars = Vars {
            config: &config,
            captures: &captures,
            extra: &extra,
        };
        assert_eq!(render("{{name}}", &vars), "from-extra");

        let empty = BTreeMap::new();
        let vars = Vars {
            config: &config,
            captures: &captures,
            extra: &empty,
        };
        assert_eq!(render("{{name}}", &vars), "from-capture");

        let vars = Vars {
            config: &config,
            captures: &empty,
            extra: &empty,
        };
        assert_eq!(render("{{name}}", &vars), "from-config");
    }

    #[test]
    fn missing_and_unclosed_placeholders_are_tolerated() {
        let (config, captures, extra) = maps(&[], &[], &[]);
        let vars = Vars {
            config: &config,
            captures: &captures,
            extra: &extra,
        };
        assert_eq!(render("a{{missing}}b", &vars), "ab");
        assert_eq!(render("a{{config.unknown}}b", &vars), "ab");
        assert_eq!(render("plain", &vars), "plain");
        assert_eq!(render("broken {{name", &vars), "broken {{name");
        assert_eq!(render("{{ spaced }}", &vars), "");
        assert!(has_placeholder("x {{y}}"));
        assert!(!has_placeholder("x y"));
    }

    #[test]
    fn renders_nested_json_string_values_only() {
        let (config, captures, extra) = maps(&[("threshold", "10")], &[("value", "3")], &[]);
        let vars = Vars {
            config: &config,
            captures: &captures,
            extra: &extra,
        };
        let value = serde_json::json!({
            "text": "{{value}} < {{config.threshold}}",
            "nested": { "array": ["{{value}}", 1, true, null] },
            "{{value}}": "键不渲染"
        });
        let rendered = render_json(&value, &vars);
        assert_eq!(rendered["text"], "3 < 10");
        assert_eq!(rendered["nested"]["array"][0], "3");
        assert_eq!(rendered["nested"]["array"][1], 1);
        assert_eq!(rendered["{{value}}"], "键不渲染");
    }
}
