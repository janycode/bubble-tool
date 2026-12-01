//! 插件模板占位符：`{{config.x}}` / `{{capture.x}}` / 实体字段 / 时间变量。
//!
//! 语法有意保持最小：`{{` 与 `}}` 之间是一个变量名，值按字符串拼接。缺失变量
//! 渲染为空串（让后续 JSONPath/阈值解析给出可读错误），未闭合的 `{{` 按字面量保留。
//!
//! 时间变量由宿主注入当前 Unix 秒（`Vars::now_unix`）：
//! - `{{now}}`：当前 Unix 秒
//! - `{{now-30d}}` / `{{now-12h}}` / `{{now-15m}}` / `{{now-90s}}` / `{{now-30}}`：
//!   相对偏移（`d` 天、`h` 小时、`m` 分钟、`s` 或省略单位表示秒），用于需要时间窗
//!   参数的接口（如 OpenAI costs 的 `start_time`）。

use std::borrow::Cow;
use std::collections::BTreeMap;

/// 渲染时可用的变量集合。
#[derive(Debug, Clone, Copy)]
pub struct Vars<'a> {
    pub config: &'a BTreeMap<String, String>,
    pub captures: &'a BTreeMap<String, String>,
    /// 实体字段、`key`、`error` 等一次性变量，优先级最高。
    pub extra: &'a BTreeMap<String, String>,
    /// 当前 Unix 秒；`None` 时不解析 `now` 时间变量。
    pub now_unix: Option<i64>,
}

impl Vars<'_> {
    /// 解析单个变量名；`config.` / `capture.` 显式前缀，裸名称按
    /// extra → captures → config → 时间变量 查找。
    fn get(&self, name: &str) -> Option<Cow<'_, str>> {
        if let Some(field) = name.strip_prefix("config.") {
            return self
                .config
                .get(field)
                .map(|value| Cow::Borrowed(value.as_str()));
        }
        if let Some(field) = name.strip_prefix("capture.") {
            return self
                .captures
                .get(field)
                .map(|value| Cow::Borrowed(value.as_str()));
        }
        if let Some(value) = self
            .extra
            .get(name)
            .or_else(|| self.captures.get(name))
            .or_else(|| self.config.get(name))
        {
            return Some(Cow::Borrowed(value.as_str()));
        }
        if let Some(now) = self.now_unix {
            if let Some(value) = time_value(name, now) {
                return Some(Cow::Owned(value));
            }
        }
        None
    }
}

/// 解析 `now` / `now-<n><unit>`；未知写法返回 `None`。
fn time_value(name: &str, now_unix: i64) -> Option<String> {
    if name == "now" {
        return Some(now_unix.to_string());
    }
    let rest = name.strip_prefix("now-")?;
    let digits_end = rest
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(rest.len());
    if digits_end == 0 {
        return None;
    }
    let amount: i64 = rest[..digits_end].parse().ok()?;
    let scale = match &rest[digits_end..] {
        "" | "s" => 1,
        "m" => 60,
        "h" => 60 * 60,
        "d" => 24 * 60 * 60,
        _ => return None,
    };
    now_unix
        .checked_sub(amount.checked_mul(scale)?)
        .map(|value| value.to_string())
}

/// 模板是否包含至少一个占位符。
#[allow(dead_code)]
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
                    output.push_str(value.as_ref());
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
        let (config, captures, extra) =
            maps(&[("apiKey", "bearer-1")], &[("balance", "8.20")], &[]);
        let vars = Vars {
            config: &config,
            captures: &captures,
            extra: &extra,
            now_unix: None,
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
            now_unix: None,
        };
        assert_eq!(render("{{name}}", &vars), "from-extra");

        let empty = BTreeMap::new();
        let vars = Vars {
            config: &config,
            captures: &captures,
            extra: &empty,
            now_unix: None,
        };
        assert_eq!(render("{{name}}", &vars), "from-capture");

        let vars = Vars {
            config: &config,
            captures: &empty,
            extra: &empty,
            now_unix: None,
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
            now_unix: None,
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
    fn renders_now_and_relative_time_placeholders() {
        let (config, captures, extra) = maps(&[], &[], &[]);
        let vars = Vars {
            config: &config,
            captures: &captures,
            extra: &extra,
            now_unix: Some(1_700_000_000),
        };
        assert_eq!(render("{{now}}", &vars), "1700000000");
        assert_eq!(render("{{now-30d}}", &vars), "1697408000");
        assert_eq!(render("{{now-12h}}", &vars), "1699956800");
        assert_eq!(render("{{now-15m}}", &vars), "1699999100");
        assert_eq!(render("{{now-90s}}", &vars), "1699999910");
        assert_eq!(render("{{now-30}}", &vars), "1699999970");
        assert_eq!(render("{{now-1x}}", &vars), "");
        assert_eq!(render("{{now-}}", &vars), "");
        assert_eq!(render("{{now-999999999999999999d}}", &vars), "");

        // 未注入时间时按普通缺失变量处理。
        let vars = Vars {
            now_unix: None,
            ..vars
        };
        assert_eq!(render("{{now}}", &vars), "");
        assert_eq!(render("{{now-1d}}", &vars), "");

        // 用户变量优先于时间变量，避免新增能力改变既有包的行为。
        let (config, captures, extra) = maps(&[("now", "conf")], &[("now-1d", "cap")], &[]);
        let vars = Vars {
            config: &config,
            captures: &captures,
            extra: &extra,
            now_unix: Some(100),
        };
        assert_eq!(render("{{now}}", &vars), "conf");
        assert_eq!(render("{{now-1d}}", &vars), "cap");
    }

    #[test]
    fn renders_nested_json_string_values_only() {
        let (config, captures, extra) = maps(&[("threshold", "10")], &[("value", "3")], &[]);
        let vars = Vars {
            config: &config,
            captures: &captures,
            extra: &extra,
            now_unix: None,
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
