//! 状态卡片模型：宿主统一渲染，供预览面板与迷你条消费（协议 §7）。
//!
//! #14（预览面板）与 #20（集市/卡片消费）通过 [`crate::core::plugins::runtime::CardCache`]
//! 读取各插件最近一次成功采集的卡片，不应自行发起请求。

use serde::{Deserialize, Serialize};

/// 卡片状态与单项语气。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Neutral,
    Ok,
    Warn,
    Critical,
}

impl Tone {
    /// 取更严重的一档；用于没有显式 `status` 时由条目推导卡片状态。
    pub fn max(self, other: Self) -> Self {
        let rank = |tone: Self| match tone {
            Self::Neutral => 0,
            Self::Ok => 1,
            Self::Warn => 2,
            Self::Critical => 3,
        };
        if rank(other) > rank(self) {
            other
        } else {
            self
        }
    }
}

/// 卡片里的一个指标。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardItem {
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub tone: Tone,
}

/// 卡片里的服务实例明细（结构化卡片，如 Nacos）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardInstance {
    pub name: String,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub healthy: bool,
    #[serde(default)]
    pub weight: String,
    #[serde(default)]
    pub cluster: String,
    #[serde(default)]
    pub last_online: String,
}

/// 卡片里的服务明细。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardService {
    pub name: String,
    #[serde(default)]
    pub port: String,
    #[serde(default)]
    pub online: usize,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub instances: Vec<CardInstance>,
}

/// 一张状态卡片。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusCard {
    pub title: String,
    pub status: Tone,
    #[serde(default)]
    pub items: Vec<CardItem>,
    /// 结构化明细（服务→实例）；为空时按普通摘要卡渲染。
    #[serde(default)]
    pub services: Vec<CardService>,
    /// 卡片附带的打开链接（如 Nacos 控制台），仅 http(s)。
    #[serde(default)]
    pub link: Option<String>,
}

impl StatusCard {
    /// 卡片状态缺省时取所有条目的最高严重程度。
    pub fn status_from_items(items: &[CardItem]) -> Tone {
        items
            .iter()
            .fold(Tone::Neutral, |worst, item| worst.max(item.tone))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_max_orders_neutral_ok_warn_critical() {
        assert_eq!(Tone::Neutral.max(Tone::Ok), Tone::Ok);
        assert_eq!(Tone::Warn.max(Tone::Ok), Tone::Warn);
        assert_eq!(Tone::Critical.max(Tone::Warn), Tone::Critical);
        assert_eq!(Tone::Ok.max(Tone::Ok), Tone::Ok);
    }

    #[test]
    fn status_from_items_uses_worst_item() {
        let items = vec![
            CardItem {
                label: "a".into(),
                value: "1".into(),
                tone: Tone::Ok,
            },
            CardItem {
                label: "b".into(),
                value: "0".into(),
                tone: Tone::Warn,
            },
        ];
        assert_eq!(StatusCard::status_from_items(&items), Tone::Warn);
        assert_eq!(StatusCard::status_from_items(&[]), Tone::Neutral);
    }

    #[test]
    fn card_serde_matches_protocol_shape() {
        let card = StatusCard {
            title: "Nacos".into(),
            status: Tone::Warn,
            items: vec![CardItem {
                label: "在线实例".into(),
                value: "23/25".into(),
                tone: Tone::Warn,
            }],
            services: vec![CardService {
                name: "demo-service".into(),
                port: "8080".into(),
                online: 1,
                total: 2,
                instances: vec![CardInstance {
                    name: "10.0.0.1:8080".into(),
                    online: true,
                    healthy: true,
                    weight: "1".into(),
                    cluster: "DEFAULT".into(),
                    last_online: "12:00:01".into(),
                }],
            }],
            link: Some("http://127.0.0.1:8848/nacos".into()),
        };
        let value = serde_json::to_value(&card).expect("序列化卡片");
        assert_eq!(value["status"], "warn");
        assert_eq!(value["items"][0]["tone"], "warn");
        assert_eq!(
            serde_json::from_value::<StatusCard>(value).expect("反序列化卡片"),
            card
        );
    }
}
