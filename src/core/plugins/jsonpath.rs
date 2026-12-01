//! 声明式插件使用的 JSONPath 子集。
//!
//! 支持：`$`、`.field`、`['field']` / `["field"]`、`[0]`、`[*]`。不支持递归下降、
//! 过滤表达式与切片——协议 v1 的 capture/entities 只用到这些形式，宿主保持最小攻击面。
//!
//! capture 还支持 `sum:` 前缀（如 `sum:$.data[*].results[*].amount.value`），
//! 把全部匹配的数值相加后作为一个数字捕获；用于分桶接口（如 OpenAI costs）
//! 的区间合计。`sum:` 没有匹配时捕获 0，遇到非数值时按缺失处理。

use serde_json::Value;

/// 路径中的一段。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Key(String),
    Index(usize),
    Wildcard,
}

/// 捕获时的聚合方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Aggregate {
    /// 取第一个匹配值（协议默认）。
    First,
    /// 把全部匹配的数值相加。
    Sum,
}

/// 解析后的 JSONPath。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonPath {
    segments: Vec<Segment>,
    aggregate: Aggregate,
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
    /// 解析路径；必须以 `$` 开头，可带 `sum:` 前缀。
    pub fn parse(path: &str) -> Result<Self, PathError> {
        let path = path.trim();
        let (path, aggregate) = match path.strip_prefix("sum:") {
            Some(rest) => (rest.trim(), Aggregate::Sum),
            None => (path, Aggregate::First),
        };
        let Some(mut rest) = path.strip_prefix('$') else {
            return Err(PathError(format!("JSONPath 必须以 $ 开头：{path}")));
        };
        let mut segments = Vec::new();
        while !rest.is_empty() {
            if let Some(after_dot) = rest.strip_prefix('.') {
                let end = after_dot.find(['.', '[']).unwrap_or(after_dot.len());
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
        Ok(Self {
            segments,
            aggregate,
        })
    }

    /// 按 manifest 声明的聚合方式生成捕获值。
    pub fn capture(&self, root: &Value) -> Option<Value> {
        match self.aggregate {
            Aggregate::First => self.first(root).cloned(),
            Aggregate::Sum => {
                let mut total = 0.0f64;
                for value in self.select(root) {
                    total += numeric_value(value)?;
                }
                Some(number_value(total))
            }
        }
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

/// 求和时接受 JSON 数字与数字字符串（部分接口把金额序列化为字符串）。
fn numeric_value(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
}

/// 求和结果转 JSON 数字：整数保持整数形态（`4` 而非 `4.0`），便于卡片展示。
fn number_value(total: f64) -> Value {
    if total.fract() == 0.0 && total >= i64::MIN as f64 && total <= i64::MAX as f64 {
        return Value::from(total as i64);
    }
    serde_json::Number::from_f64(total)
        .map(Value::Number)
        .unwrap_or(Value::Null)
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
        for path in ["$.missing", "$.items[0]", "$.number[0]", "$.number.field"] {
            let parsed = JsonPath::parse(path).expect("解析");
            assert!(parsed.select(&data).is_empty(), "{path}");
        }
        let parsed = JsonPath::parse("$.items[*]").expect("解析");
        assert_eq!(parsed.select(&data).len(), 1);
    }

    #[test]
    fn rejects_invalid_paths() {
        for path in ["balance", "$.", "$[]", "$[abc]", "$[-1]", "$.a[", "$..a"] {
            assert!(JsonPath::parse(path).is_err(), "{path}");
        }
    }

    #[test]
    fn sum_capture_aggregates_all_numeric_matches() {
        let data = json!({
            "data": [
                { "results": [{ "amount": { "value": 1.25 } }, { "amount": { "value": 2.5 } }] },
                { "results": [{ "amount": { "value": 0.25 } }] }
            ]
        });
        let path = JsonPath::parse("sum:$.data[*].results[*].amount.value").expect("解析");
        assert_eq!(path.capture(&data), Some(json!(4)));
        assert_eq!(capture_string(&path.capture(&data).unwrap()), "4");

        let single = json!({ "data": [{ "value": 0.3 }] });
        let path = JsonPath::parse("sum: $.data[*].value").expect("冒号后允许空白");
        assert_eq!(path.capture(&single), Some(json!(0.3)));

        let empty = json!({ "data": [] });
        let path = JsonPath::parse("sum:$.data[*].value").expect("解析");
        assert_eq!(path.capture(&empty), Some(json!(0)));

        let strings = json!({ "data": [{ "value": "1.5" }, { "value": 2 }] });
        assert_eq!(path.capture(&strings), Some(json!(3.5)));
    }

    #[test]
    fn sum_capture_is_missing_when_any_match_is_not_numeric() {
        let data = json!({ "data": [{ "value": 1 }, { "value": "oops" }] });
        let path = JsonPath::parse("sum:$.data[*].value").expect("解析");
        assert_eq!(path.capture(&data), None);

        let data = json!({ "data": [{ "value": 1 }, { "value": null }] });
        assert_eq!(path.capture(&data), None);
    }

    #[test]
    fn plain_capture_keeps_first_match_semantics() {
        let data = json!({ "data": [{ "value": 1 }, { "value": 2 }] });
        let path = JsonPath::parse("$.data[*].value").expect("解析");
        assert_eq!(path.capture(&data), Some(json!(1)));
        assert!(JsonPath::parse("sum:data[*]").is_err(), "sum 仍需 $ 路径");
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
