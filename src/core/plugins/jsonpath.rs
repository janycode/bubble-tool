//! 声明式插件使用的 JSONPath 子集。
//!
//! 支持：`$`、`.field`、`['field']` / `["field"]`、`[0]`、`[*]`。不支持递归下降、
//! 过滤表达式与切片——协议 v1 的 capture/entities 只用到这些形式，宿主保持最小攻击面。

use serde_json::Value;

/// 路径中的一段。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Key(String),
    Index(usize),
    Wildcard,
}

/// 解析后的 JSONPath。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonPath {
    segments: Vec<Segment>,
}

/// 路径语法错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathError(pub String);

impl std::fmt::Display for PathError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for PathError {}

impl JsonPath {
    /// 解析路径；必须以 `$` 开头。
    pub fn parse(path: &str) -> Result<Self, PathError> {
        let path = path.trim();
        let Some(mut rest) = path.strip_prefix('$') else {
            return Err(PathError(format!("JSONPath 必须以 $ 开头：{path}")));
        };
        let mut segments = Vec::new();
        while !rest.is_empty() {
            if let Some(after_dot) = rest.strip_prefix('.') {
                let end = after_dot
                    .find(['.', '['])
                    .unwrap_or(after_dot.len());
                let key = &after_dot[..end];
                if key.is_empty() {
                    return Err(PathError(format!("JSONPath 字段名为空：{path}")));
                }
                segments.push(Segment::Key(key.to_owned()));
                rest = &after_dot[end..];
            } else if let Some(after_bracket) = rest.strip_prefix('[') {
                let close = after_bracket
                    .find(']')
                    .ok_or_else(|| PathError(format!("JSONPath 缺少 ]：{path}")))?;
                let inner = after_bracket[..close].trim();
                if inner == "*" {
                    segments.push(Segment::Wildcard);
                } else if inner.len() >= 2
                    && ((inner.starts_with('\'') && inner.ends_with('\''))
                        || (inner.starts_with('"') && inner.ends_with('"')))
                {
                    let key = &inner[1..inner.len() - 1];
                    if key.is_empty() {
                        return Err(PathError(format!("JSONPath 字段名为空：{path}")));
                    }
                    segments.push(Segment::Key(key.to_owned()));
                } else if !inner.is_empty() && inner.bytes().all(|byte| byte.is_ascii_digit()) {
                    let index: usize = inner
                        .parse()
                        .map_err(|_| PathError(format!("JSONPath 下标越界：{path}")))?;
                    segments.push(Segment::Index(index));
                } else {
                    return Err(PathError(format!("JSONPath 片段无效：[{inner}]")));
                }
                rest = &after_bracket[close + 1..];
            } else {
                return Err(PathError(format!("JSONPath 片段无效：{rest}")));
            }
        }
        Ok(Self { segments })
    }

    /// 选中所有匹配值；路径不存在返回空列表。
    pub fn select<'a>(&self, root: &'a Value) -> Vec<&'a Value> {
        let mut current = vec![root];
        for segment in &self.segments {
            let mut next = Vec::new();
            for value in current {
                match segment {
                    Segment::Key(key) => {
                        if let Some(found) = value.get(key) {
                            next.push(found);
                        }
                    }
                    Segment::Index(index) => {
                        if let Some(found) = value.as_array().and_then(|items| items.get(*index)) {
                            next.push(found);
                        }
                    }
                    Segment::Wildcard => match value {
                        Value::Array(items) => next.extend(items.iter()),
                        Value::Object(map) => next.extend(map.values()),
                        _ => {}
                    },
                }
            }
            current = next;
        }
        current
    }

    /// 第一个匹配值。
    pub fn first<'a>(&self, root: &'a Value) -> Option<&'a Value> {
        self.select(root).into_iter().next()
    }
}

/// 捕获值转字符串：字符串原样、数字/布尔按 JSON 字面量、null 为空串、
/// 数组/对象压缩成 JSON 文本。
pub fn capture_string(value: &Value) -> String {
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
    use serde_json::json;

    #[test]
    fn selects_nested_fields_indexes_and_wildcards() {
        let data = json!({
            "balance_infos": [
                { "total_balance": "8.20", "currency": "CNY" },
                { "total_balance": "1.00", "currency": "USD" }
            ],
            "items": [
                { "id": "a", "enabled": true },
                { "id": "b", "enabled": false }
            ],
            "meta": { "total": 2 }
        });

        let path = JsonPath::parse("$.balance_infos[0].total_balance").expect("解析");
        assert_eq!(path.first(&data), Some(&json!("8.20")));
        assert_eq!(capture_string(path.first(&data).unwrap()), "8.20");

        let path = JsonPath::parse("$['meta'][\"total\"]").expect("解析");
        assert_eq!(capture_string(path.first(&data).unwrap()), "2");

        let path = JsonPath::parse("$.items[*].id").expect("解析");
        let ids: Vec<&Value> = path.select(&data);
        assert_eq!(ids, vec![&json!("a"), &json!("b")]);

        let path = JsonPath::parse("$.items[*]").expect("解析");
        assert_eq!(path.select(&data).len(), 2);

        let path = JsonPath::parse("$").expect("根路径");
        assert_eq!(path.select(&data), vec![&data]);
    }

    #[test]
    fn missing_paths_and_wrong_types_select_nothing() {
        let data = json!({ "items": { "a": 1 }, "number": 3 });
        for path in [
            "$.missing",
            "$.items[0]",
            "$.number[0]",
            "$.number.field",
        ] {
            let parsed = JsonPath::parse(path).expect("解析");
            assert!(parsed.select(&data).is_empty(), "{path}");
        }
        let parsed = JsonPath::parse("$.items[*]").expect("解析");
        assert_eq!(parsed.select(&data).len(), 1);
    }

    #[test]
    fn rejects_invalid_paths() {
        for path in [
            "balance",
            "$.",
            "$[]",
            "$[abc]",
            "$[-1]",
            "$.a[",
            "$..a",
        ] {
            assert!(JsonPath::parse(path).is_err(), "{path}");
        }
    }

    #[test]
    fn capture_string_covers_scalar_and_structured_values() {
        assert_eq!(capture_string(&json!("text")), "text");
        assert_eq!(capture_string(&json!(8.2)), "8.2");
        assert_eq!(capture_string(&json!(42)), "42");
        assert_eq!(capture_string(&json!(true)), "true");
        assert_eq!(capture_string(&json!(null)), "");
        assert_eq!(capture_string(&json!([1, 2])), "[1,2]");
        assert_eq!(capture_string(&json!({"a": 1})), r#"{"a":1}"#);
    }
}
