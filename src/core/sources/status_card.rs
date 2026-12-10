//! 状态卡片快照：性能/电量卡片由采样线程生成并缓存，预览面板只读（#14）。

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::core::config::PerformanceSettings;
use crate::core::plugins::manifest::PluginCategory;
use crate::core::sources::performance::PerformanceSample;
use crate::i18n::{fill, t};

/// 快照的新鲜度上限（plan.md M2：预览读取缓存，数据新鲜度 ≤5s）。
pub const STATUS_CARD_MAX_AGE: Duration = Duration::from_secs(5);

/// 状态徽标色调；由界面映射为具体颜色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusTone {
    Neutral,
    Good,
    Warning,
    Critical,
}

/// 卡片内的一条键值项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusItem {
    pub label: String,
    pub value: String,
}

/// 服务实例明细（结构化卡片，如 Nacos）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceCard {
    /// 展示名（通常为 `ip:port`）。
    pub name: String,
    pub online: bool,
    pub healthy: bool,
    pub weight: String,
    pub cluster: String,
    /// 最近上线时间（本地化文案或空串）。
    pub last_online: String,
}

/// 服务明细卡：一个服务一张卡，实例逐行展示。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceCard {
    pub name: String,
    pub port: String,
    pub online: usize,
    pub total: usize,
    pub instances: Vec<InstanceCard>,
}

/// 构建明细卡：一个 Job 一张卡（Jenkins 等构建类插件）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildCard {
    /// Job 完整路径，用于唯一标识与排序兜底。
    pub job: String,
    /// 展示名，取 Job 路径末段。
    pub name: String,
    /// 父文件夹路径，作卡片副标题；顶层 Job 为空串。
    pub folder: String,
    pub number: u32,
    pub building: bool,
    /// 构建结果原始值：SUCCESS / FAILURE / ABORTED / UNSTABLE 等。
    pub result: String,
    pub branch: String,
    /// 触发参数中的项目名，用于快捷构建匹配。
    pub project: String,
    /// 构建开始时间（Unix 毫秒）。
    pub timestamp: i64,
    /// 构建耗时（毫秒）。
    pub duration: i64,
    pub url: String,
}

/// 可共享的状态卡片：标题、键值项与状态徽标。
///
/// 字段已是本地化文案，预览面板无需再依赖 i18n 表。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusCard {
    /// 稳定标识（`performance` / `battery` / 插件 id），供界面排序或按需取用。
    pub id: String,
    pub title: String,
    pub items: Vec<StatusItem>,
    pub tone: StatusTone,
    /// 插件分类；`None` 表示内建卡片（性能/电量），用于预览分组。
    pub category: Option<PluginCategory>,
    /// 结构化明细（服务→实例）；为空时按普通摘要卡渲染。
    pub services: Vec<ServiceCard>,
    /// 构建明细（Jenkins 等构建类插件）；为空时按普通摘要卡渲染。
    pub builds: Vec<BuildCard>,
    /// 卡片附带的打开链接（如 Nacos 控制台），仅 http(s)。
    pub link: Option<String>,
    /// 卡片发布时间（本地 Unix 秒），用于显示「上次刷新」；`None` 表示未知。
    pub refreshed_at_unix: Option<i64>,
}

/// 某一时刻的完整卡片集合。
#[derive(Clone, Debug, PartialEq)]
pub struct StatusSnapshot {
    pub cards: Vec<StatusCard>,
    pub captured_at: Instant,
}

/// 实例三态色调：在线且健康为良好，在线不健康为警示，离线为严重。
///
/// 预览面板与 Nacos 控制台共用本函数，保证同一实例在两处颜色语义一致。
pub fn instance_tone(instance: &InstanceCard) -> StatusTone {
    match (instance.online, instance.healthy) {
        (true, true) => StatusTone::Good,
        (true, false) => StatusTone::Warning,
        (false, _) => StatusTone::Critical,
    }
}

/// 实例最近上线时间；空串视为无值，界面据此决定是否展示。
pub fn instance_last_online(instance: &InstanceCard) -> Option<&str> {
    let value = instance.last_online.trim();
    (!value.is_empty()).then_some(value)
}

/// Nacos 服务置顶的展示排序：按 pinned 中的先后位置升序，未置顶者保持原顺序排在最后。
///
/// 稳定排序保证同组内维持插件返回顺序；预览面板与 Nacos 控制台共用本函数。
pub fn order_services_by_pin<T>(
    services: &mut [T],
    name_of: impl Fn(&T) -> &str,
    pinned: &[String],
) {
    services.sort_by_key(|service| {
        let name = name_of(service);
        pinned
            .iter()
            .position(|pinned_name| pinned_name == name)
            .unwrap_or(usize::MAX)
    });
}

/// 构建卡片排序：最近构建时间倒序；未构建（`timestamp<=0`）排最后；同时间按 `job` 升序。
///
/// Jenkins 控制台按本规则展示，保证用户先看最近有动静的 Job。
pub fn order_builds_by_recency(builds: &mut [BuildCard]) {
    builds.sort_by(|a, b| match (a.timestamp > 0, b.timestamp > 0) {
        (true, true) => b
            .timestamp
            .cmp(&a.timestamp)
            .then_with(|| a.job.cmp(&b.job)),
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (false, false) => a.job.cmp(&b.job),
    });
}

/// 卡片默认排序键：分类 rank、标题、id；内建卡片无分类，rank 为 0 排在最前。
pub fn card_default_key(card: &StatusCard) -> (u8, String, String) {
    let rank = card.category.map(PluginCategory::rank).unwrap_or(0);
    (rank, card.title.clone(), card.id.clone())
}

/// 按自定义顺序排序：已登记项按 `custom_order` 下标升序，未登记项按默认键追加末尾。
///
/// `custom_order` 为空时退化为纯默认键排序。设置页与预览面板共用本函数，保证两处顺序一致。
pub fn order_by_custom<T>(
    items: &mut [T],
    id_of: impl Fn(&T) -> &str,
    default_key: impl Fn(&T) -> (u8, String, String),
    custom_order: &[String],
) {
    if custom_order.is_empty() {
        items.sort_by_key(|item| default_key(item));
        return;
    }
    items.sort_by_key(
        |item| match custom_order.iter().position(|id| id == id_of(item)) {
            Some(position) => (0_u8, position, 0_u8, String::new(), String::new()),
            None => {
                let (rank, title, id) = default_key(item);
                (1_u8, 0_usize, rank, title, id)
            }
        },
    );
}

/// 预览卡片排序：按自定义顺序重排，未登记卡片按默认键追加末尾。
pub fn order_cards<'a>(cards: &[&'a StatusCard], custom_order: &[String]) -> Vec<&'a StatusCard> {
    let mut ordered = cards.to_vec();
    order_by_custom(
        &mut ordered,
        |card| &card.id,
        |card| card_default_key(card),
        custom_order,
    );
    ordered
}

/// 线程安全的卡片缓存；采样线程写，UI/预览线程读。
#[derive(Debug, Default)]
pub struct StatusCardStore {
    inner: Mutex<Option<StatusSnapshot>>,
    /// 未完成待办数：迷你条（#27）读取，app 只在清单变化时写入。
    todos_pending: Mutex<Option<usize>>,
}

impl StatusCardStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// 发布未完成待办数；数据量极小，由 app 在待办增删/完成状态变化时调用。
    pub fn set_todos_pending(&self, pending: usize) {
        let _ = self
            .todos_pending
            .lock()
            .map(|mut slot| *slot = Some(pending));
    }

    /// 读取未完成待办数；app 尚未发布时返回 `None`（迷你条显示占位）。
    pub fn todos_pending(&self) -> Option<usize> {
        self.todos_pending.lock().ok().and_then(|slot| *slot)
    }

    /// 用最新卡片替换缓存。
    #[allow(dead_code)] // 整体替换语义保留给测试与后续数据源；性能采样走 upsert
    pub fn update(&self, cards: Vec<StatusCard>, captured_at: Instant) {
        let _ = self.inner.lock().map(|mut slot| {
            *slot = Some(StatusSnapshot { cards, captured_at });
        });
    }

    /// 按 id 合并卡片（同 id 覆盖），保留其他来源（性能/电量更新时不丢插件卡片）。
    pub fn upsert(&self, cards: Vec<StatusCard>, captured_at: Instant) {
        let _ = self.inner.lock().map(|mut slot| {
            let mut merged: BTreeMap<String, StatusCard> = slot
                .as_ref()
                .map(|snapshot| {
                    snapshot
                        .cards
                        .iter()
                        .cloned()
                        .map(|card| (card.id.clone(), card))
                        .collect()
                })
                .unwrap_or_default();
            for card in cards {
                merged.insert(card.id.clone(), card);
            }
            *slot = Some(StatusSnapshot {
                cards: merged.into_values().collect(),
                captured_at,
            });
        });
    }

    /// 移除指定来源的卡片（插件停用/卸载）；不影响其他卡片。
    pub fn remove_ids(&self, ids: &[String]) {
        let _ = self.inner.lock().map(|mut slot| {
            if let Some(snapshot) = slot.as_mut() {
                snapshot.cards.retain(|card| !ids.contains(&card.id));
            }
        });
    }

    /// 读取快照；超过 [`STATUS_CARD_MAX_AGE`] 或从未写入时返回 `None`。
    ///
    /// 预览面板（#14）通过 [`shared_store`] 读取，数据新鲜度保证 ≤5 秒。
    pub fn snapshot(&self, now: Instant) -> Option<StatusSnapshot> {
        let snapshot = self.inner.lock().ok()?.clone()?;
        (now.saturating_duration_since(snapshot.captured_at) <= STATUS_CARD_MAX_AGE)
            .then_some(snapshot)
    }
}

/// 进程级共享缓存：采样线程写入，预览面板（#14）读取。
///
/// 读取方应使用 [`StatusCardStore::snapshot`] 并传入当前 `Instant`；
/// 超过 [`STATUS_CARD_MAX_AGE`] 的快照会自动失效，避免显示陈旧数据。
pub fn shared_store() -> &'static Arc<StatusCardStore> {
    static STORE: OnceLock<Arc<StatusCardStore>> = OnceLock::new();
    STORE.get_or_init(|| Arc::new(StatusCardStore::new()))
}

/// 由一条样本生成性能与电量两张卡片。
pub fn performance_cards(
    sample: &PerformanceSample,
    settings: &PerformanceSettings,
) -> Vec<StatusCard> {
    // 卡片刷新时刻取构建时刻：调用方（采样线程）在采样后立即调用本函数。
    let refreshed_at_unix = crate::core::history::now_unix_seconds();
    vec![
        performance_card(sample, settings, refreshed_at_unix),
        battery_card(sample, settings, refreshed_at_unix),
    ]
}

fn performance_card(
    sample: &PerformanceSample,
    settings: &PerformanceSettings,
    refreshed_at_unix: i64,
) -> StatusCard {
    let unavailable = t("status.card.value.unavailable");
    let cpu_value = sample.cpu_percent.map_or_else(
        || unavailable.to_owned(),
        |percent| format!("{percent:.0}%"),
    );
    let memory_value = match sample.memory_percent() {
        Some(percent) => fill(
            "status.card.memory.value",
            &[
                ("used", &format_bytes(sample.memory_used)),
                ("total", &format_bytes(sample.memory_total)),
                ("percent", &format!("{percent:.0}")),
            ],
        ),
        None => unavailable.to_owned(),
    };
    let disk_value = match sample.disk_free_percent() {
        Some(percent) => fill(
            "status.card.disk.value",
            &[
                ("free", &format_bytes(sample.disk_free)),
                ("percent", &format!("{percent:.0}")),
            ],
        ),
        None => unavailable.to_owned(),
    };
    let network_value = match (sample.net_rx_bps, sample.net_tx_bps) {
        (Some(rx), Some(tx)) => fill(
            "status.card.network.value",
            &[("down", &format_rate(rx)), ("up", &format_rate(tx))],
        ),
        _ => unavailable.to_owned(),
    };

    let cpu_high = sample
        .cpu_percent
        .is_some_and(|percent| percent >= f32::from(settings.cpu_percent));
    let memory_high = sample
        .memory_percent()
        .is_some_and(|percent| percent >= f32::from(settings.memory_percent));
    let disk_low = sample
        .disk_free_percent()
        .is_some_and(|percent| percent < f32::from(settings.disk_free_percent));
    let tone = if cpu_high || memory_high || disk_low {
        StatusTone::Warning
    } else {
        StatusTone::Neutral
    };

    StatusCard {
        id: "performance".to_owned(),
        title: t("status.card.performance.title").to_owned(),
        items: vec![
            item("status.card.cpu", cpu_value),
            item("status.card.memory", memory_value),
            item("status.card.disk", disk_value),
            item("status.card.network", network_value),
        ],
        services: Vec::new(),
        builds: Vec::new(),
        link: None,
        tone,
        category: None,
        refreshed_at_unix: Some(refreshed_at_unix),
    }
}

fn battery_card(
    sample: &PerformanceSample,
    settings: &PerformanceSettings,
    refreshed_at_unix: i64,
) -> StatusCard {
    let (level_value, state_value, tone) = match sample.battery {
        Some(battery) => {
            let state = if battery.charging {
                t("status.card.battery.charging")
            } else {
                t("status.card.battery.discharging")
            };
            let tone = if battery.charging {
                StatusTone::Good
            } else if battery.percent <= settings.battery_urgent_percent {
                StatusTone::Critical
            } else if battery.percent <= settings.battery_warn_percent {
                StatusTone::Warning
            } else {
                StatusTone::Neutral
            };
            (format!("{}%", battery.percent), state.to_owned(), tone)
        }
        None => (
            t("status.card.value.unavailable").to_owned(),
            t("status.card.battery.none").to_owned(),
            StatusTone::Neutral,
        ),
    };

    StatusCard {
        id: "battery".to_owned(),
        title: t("status.card.battery.title").to_owned(),
        items: vec![
            item("status.card.battery.level", level_value),
            item("status.card.battery.state", state_value),
        ],
        services: Vec::new(),
        builds: Vec::new(),
        link: None,
        tone,
        category: None,
        refreshed_at_unix: Some(refreshed_at_unix),
    }
}

fn item(label_key: &'static str, value: String) -> StatusItem {
    StatusItem {
        label: t(label_key).to_owned(),
        value,
    }
}

/// 内存/磁盘容量：二进制单位，与任务管理器一致。
fn format_bytes(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    let bytes = bytes as f64;
    if bytes >= GIB {
        format!("{:.1} GB", bytes / GIB)
    } else if bytes >= MIB {
        format!("{:.0} MB", bytes / MIB)
    } else {
        format!("{:.0} KB", bytes / 1024.0)
    }
}

/// 网络速率：二进制单位（1024 进制，1 MB/s = 1,048,576 字节/秒），与容量显示口径一致。
fn format_rate(bytes_per_second: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    let value = bytes_per_second as f64;
    if value >= MIB {
        format!("{:.1} MB/s", value / MIB)
    } else if value >= 1024.0 {
        format!("{:.1} KB/s", value / 1024.0)
    } else {
        format!("{bytes_per_second} B/s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::sources::device::DiskPartition;
    use crate::core::sources::performance::BatterySample;

    fn base_sample(battery: Option<BatterySample>) -> PerformanceSample {
        PerformanceSample {
            sampled_at: Instant::now(),
            cpu_percent: Some(23.4),
            memory_used: 8 * 1024 * 1024 * 1024,
            memory_total: 16 * 1024 * 1024 * 1024,
            memory_available: 8 * 1024 * 1024 * 1024,
            disk_free: 100 * 1024 * 1024 * 1024,
            disk_total: 512 * 1024 * 1024 * 1024,
            disks: vec![DiskPartition {
                drive: "C:".to_owned(),
                free: 100 * 1024 * 1024 * 1024,
                total: 512 * 1024 * 1024 * 1024,
            }],
            net_rx_bps: Some(1_500_000),
            net_tx_bps: Some(300_000),
            net_link_bps: Some(1_000_000_000),
            cpu_cores: vec![23.4],
            cpu_frequency_mhz: Some(3_600.0),
            gpus: Vec::new(),
            cpu_temperature: Some(45.0),
            processes: Vec::new(),
            battery,
        }
    }

    fn find_card<'a>(cards: &'a [StatusCard], id: &str) -> &'a StatusCard {
        cards
            .iter()
            .find(|card| card.id == id)
            .unwrap_or_else(|| panic!("缺少卡片 {id}"))
    }

    fn item<'a>(card: &'a StatusCard, label: &'static str) -> &'a str {
        card.items
            .iter()
            .find(|item| item.label == t(label))
            .map(|item| item.value.as_str())
            .unwrap_or_else(|| panic!("卡片 {} 缺少项 {label}", card.id))
    }

    #[test]
    fn cards_show_localized_values_for_every_metric() {
        let cards = performance_cards(
            &base_sample(Some(BatterySample {
                percent: 85,
                charging: true,
            })),
            &PerformanceSettings::default(),
        );
        assert_eq!(cards.len(), 2);

        let performance = find_card(&cards, "performance");
        assert_eq!(performance.title, t("status.card.performance.title"));
        assert_eq!(performance.tone, StatusTone::Neutral);
        assert!(item(performance, "status.card.cpu").contains("23"));
        assert!(item(performance, "status.card.memory").contains("8.0 GB"));
        assert!(item(performance, "status.card.memory").contains("16.0 GB"));
        assert!(item(performance, "status.card.disk").contains("100.0 GB"));
        assert!(item(performance, "status.card.network").contains("1.4 MB/s"));
        assert!(item(performance, "status.card.network").contains("293.0 KB/s"));

        let battery = find_card(&cards, "battery");
        assert_eq!(battery.title, t("status.card.battery.title"));
        assert_eq!(battery.tone, StatusTone::Good, "充电中显示良好");
        assert_eq!(item(battery, "status.card.battery.level"), "85%");
        assert_eq!(
            item(battery, "status.card.battery.state"),
            t("status.card.battery.charging")
        );
    }

    #[test]
    fn performance_tone_warns_when_a_threshold_is_crossed() {
        let settings = PerformanceSettings::default();

        let mut sample = base_sample(None);
        sample.cpu_percent = Some(95.0);
        assert_eq!(
            performance_cards(&sample, &settings)[0].tone,
            StatusTone::Warning
        );

        let mut sample = base_sample(None);
        sample.memory_used = sample.memory_total * 95 / 100;
        assert_eq!(
            performance_cards(&sample, &settings)[0].tone,
            StatusTone::Warning
        );

        let mut sample = base_sample(None);
        sample.disk_free = sample.disk_total / 20; // 5%
        assert_eq!(
            performance_cards(&sample, &settings)[0].tone,
            StatusTone::Warning
        );
    }

    #[test]
    fn battery_tone_maps_warning_and_critical_thresholds() {
        let settings = PerformanceSettings::default();
        for (percent, expected) in [
            (50, StatusTone::Neutral),
            (20, StatusTone::Warning),
            (10, StatusTone::Critical),
        ] {
            let cards = performance_cards(
                &base_sample(Some(BatterySample {
                    percent,
                    charging: false,
                })),
                &settings,
            );
            assert_eq!(find_card(&cards, "battery").tone, expected, "{percent}%");
        }
    }

    #[test]
    fn format_rate_uses_binary_units() {
        assert_eq!(format_rate(0), "0 B/s");
        assert_eq!(format_rate(1023), "1023 B/s");
        assert_eq!(format_rate(1024), "1.0 KB/s");
        assert_eq!(format_rate(1024 * 1024), "1.0 MB/s");
        // 1,048,576 字节/秒正好 1 MiB/s，不再是十进制的 1.0 MB/s 边界。
        assert_eq!(format_rate(1_000_000), "976.6 KB/s");
    }

    #[test]
    fn missing_metrics_and_battery_degrade_to_placeholders() {
        let mut sample = base_sample(None);
        sample.cpu_percent = None;
        sample.net_rx_bps = None;
        sample.net_tx_bps = None;
        let cards = performance_cards(&sample, &PerformanceSettings::default());
        let performance = find_card(&cards, "performance");
        assert_eq!(
            item(performance, "status.card.cpu"),
            t("status.card.value.unavailable")
        );
        assert!(
            item(performance, "status.card.network").contains(t("status.card.value.unavailable"))
        );

        let battery = find_card(&cards, "battery");
        assert_eq!(battery.tone, StatusTone::Neutral);
        assert_eq!(
            item(battery, "status.card.battery.state"),
            t("status.card.battery.none")
        );
    }

    #[test]
    fn store_returns_fresh_snapshots_and_expires_after_five_seconds() {
        let store = StatusCardStore::new();
        let t0 = Instant::now();
        assert!(store.snapshot(t0).is_none(), "未写入时没有快照");

        let cards = performance_cards(&base_sample(None), &PerformanceSettings::default());
        store.update(cards.clone(), t0);
        let snapshot = store
            .snapshot(t0 + Duration::from_secs(4))
            .expect("4 秒内应新鲜");
        assert_eq!(snapshot.cards, cards);
        assert_eq!(snapshot.captured_at, t0);
        assert!(
            store.snapshot(t0 + STATUS_CARD_MAX_AGE).is_some(),
            "正好 5 秒仍算新鲜（≤5s）"
        );
        assert!(
            store
                .snapshot(t0 + STATUS_CARD_MAX_AGE + Duration::from_millis(1))
                .is_none(),
            "超过 5 秒应视为过期"
        );
    }

    #[test]
    fn upsert_merges_sources_and_remove_ids_drops_only_plugins() {
        let store = StatusCardStore::new();
        let t0 = Instant::now();
        store.update(
            performance_cards(&base_sample(None), &PerformanceSettings::default()),
            t0,
        );
        let plugin = StatusCard {
            id: "demo.plugin".to_owned(),
            title: "插件".to_owned(),
            items: vec![StatusItem {
                label: "余额".to_owned(),
                value: "8.20".to_owned(),
            }],
            tone: StatusTone::Warning,
            services: Vec::new(),
            builds: Vec::new(),
            link: None,
            category: Some(PluginCategory::AiBalance),
            refreshed_at_unix: None,
        };
        store.upsert(vec![plugin.clone()], t0 + Duration::from_secs(1));
        let snapshot = store
            .snapshot(t0 + Duration::from_secs(2))
            .expect("合并后的快照");
        assert_eq!(snapshot.cards.len(), 3, "性能/电量/插件三张卡片");
        assert!(snapshot.cards.iter().any(|card| card.id == "demo.plugin"));

        // 性能采样再次 upsert 不应丢掉插件卡片。
        store.upsert(
            performance_cards(&base_sample(None), &PerformanceSettings::default()),
            t0 + Duration::from_secs(3),
        );
        assert_eq!(
            store
                .snapshot(t0 + Duration::from_secs(4))
                .expect("仍在新鲜期")
                .cards
                .len(),
            3
        );

        store.remove_ids(&["demo.plugin".to_owned()]);
        let snapshot = store
            .snapshot(t0 + Duration::from_secs(4))
            .expect("移除后仍有性能卡片");
        assert_eq!(snapshot.cards.len(), 2);
        assert!(snapshot.cards.iter().all(|card| card.id != "demo.plugin"));
    }

    #[test]
    fn shared_store_is_one_process_wide_instance() {
        assert!(Arc::ptr_eq(shared_store(), shared_store()));
    }

    fn service(name: &str) -> ServiceCard {
        ServiceCard {
            name: name.to_owned(),
            port: "8848".to_owned(),
            online: 1,
            total: 1,
            instances: Vec::new(),
        }
    }

    fn instance(online: bool, healthy: bool, last_online: &str) -> InstanceCard {
        InstanceCard {
            name: "10.0.0.1:8848".to_owned(),
            online,
            healthy,
            weight: "1".to_owned(),
            cluster: "ShenZhen".to_owned(),
            last_online: last_online.to_owned(),
        }
    }

    #[test]
    fn pinned_services_come_first_in_pin_order_and_others_keep_arrival_order() {
        let mut services = vec![service("a"), service("b"), service("c"), service("d")];
        let pinned = vec!["c".to_owned(), "a".to_owned()];
        order_services_by_pin(&mut services, |service| &service.name, &pinned);
        let names: Vec<&str> = services
            .iter()
            .map(|service| service.name.as_str())
            .collect();
        assert_eq!(names, vec!["c", "a", "b", "d"]);

        // 无置顶时顺序必须与插件返回顺序一致。
        let mut services = vec![service("a"), service("b"), service("c")];
        order_services_by_pin(&mut services, |service| &service.name, &[]);
        let names: Vec<&str> = services
            .iter()
            .map(|service| service.name.as_str())
            .collect();
        assert_eq!(names, vec!["a", "b", "c"]);
    }

    fn card(id: &str, title: &str, category: Option<PluginCategory>) -> StatusCard {
        StatusCard {
            id: id.to_owned(),
            title: title.to_owned(),
            items: Vec::new(),
            tone: StatusTone::Neutral,
            services: Vec::new(),
            builds: Vec::new(),
            link: None,
            category,
            refreshed_at_unix: None,
        }
    }

    #[test]
    fn empty_custom_order_falls_back_to_default_key() {
        let battery = card("battery", "Beta", None);
        let performance = card("performance", "Alpha", None);
        let nacos = card("nacos", "Nacos", Some(PluginCategory::Middleware));
        let cards = vec![&nacos, &battery, &performance];

        let ordered = order_cards(&cards, &[]);
        let ids: Vec<&str> = ordered.iter().map(|card| card.id.as_str()).collect();
        // 内建 rank 0 在前，同 rank 按标题；中间件 rank 更大排最后。
        assert_eq!(ids, vec!["performance", "battery", "nacos"]);
    }

    #[test]
    fn custom_order_places_registered_first_and_appends_unregistered_by_default_key() {
        let battery = card("battery", "Beta", None);
        let performance = card("performance", "Alpha", None);
        let nacos = card("nacos", "Nacos", Some(PluginCategory::Middleware));
        let fresh = card("fresh", "Zed", Some(PluginCategory::Other));
        let cards = vec![&battery, &fresh, &nacos, &performance];

        let custom = vec!["nacos".to_owned(), "battery".to_owned()];
        let ordered = order_cards(&cards, &custom);
        let ids: Vec<&str> = ordered.iter().map(|card| card.id.as_str()).collect();
        // 已登记按登记顺序；未登记的 performance（内建）先于 fresh（其他）。
        assert_eq!(ids, vec!["nacos", "battery", "performance", "fresh"]);
    }

    #[test]
    fn custom_order_ignores_unknown_ids() {
        let battery = card("battery", "Beta", None);
        let performance = card("performance", "Alpha", None);
        let cards = vec![&battery, &performance];
        let custom = vec!["ghost".to_owned()];

        let ordered = order_cards(&cards, &custom);
        let ids: Vec<&str> = ordered.iter().map(|card| card.id.as_str()).collect();
        assert_eq!(ids, vec!["performance", "battery"]);
    }

    #[test]
    fn order_by_custom_sorts_plain_ids() {
        let mut items = vec!["c".to_owned(), "a".to_owned(), "b".to_owned()];
        let custom = vec!["b".to_owned(), "a".to_owned()];
        order_by_custom(
            &mut items,
            |item| item.as_str(),
            |item| (0, item.clone(), String::new()),
            &custom,
        );
        assert_eq!(items, vec!["b", "a", "c"]);
    }

    fn build(job: &str, timestamp: i64) -> BuildCard {
        BuildCard {
            job: job.to_owned(),
            name: job.to_owned(),
            folder: String::new(),
            number: 1,
            building: false,
            result: "SUCCESS".to_owned(),
            branch: String::new(),
            project: String::new(),
            timestamp,
            duration: 0,
            url: String::new(),
        }
    }

    #[test]
    fn builds_sort_by_recency_with_unbuilt_last_and_job_tiebreak() {
        let mut builds = vec![
            build("b", 100),
            build("a", 0),
            build("c", 300),
            build("d", 100),
        ];
        order_builds_by_recency(&mut builds);
        let jobs: Vec<&str> = builds.iter().map(|item| item.job.as_str()).collect();
        assert_eq!(jobs, vec!["c", "b", "d", "a"]);
    }

    #[test]
    fn order_builds_handles_empty_and_single() {
        order_builds_by_recency(&mut []);
        let mut one = vec![build("only", 5)];
        order_builds_by_recency(&mut one);
        assert_eq!(one[0].job, "only");
    }

    #[test]
    fn instance_tone_covers_three_states() {
        assert_eq!(instance_tone(&instance(true, true, "")), StatusTone::Good);
        assert_eq!(
            instance_tone(&instance(true, false, "")),
            StatusTone::Warning
        );
        assert_eq!(
            instance_tone(&instance(false, true, "")),
            StatusTone::Critical
        );
        assert_eq!(
            instance_tone(&instance(false, false, "")),
            StatusTone::Critical
        );
    }

    #[test]
    fn instance_last_online_trims_and_treats_blank_as_missing() {
        assert_eq!(
            instance_last_online(&instance(true, true, "5 分钟前")),
            Some("5 分钟前")
        );
        assert_eq!(instance_last_online(&instance(true, true, "  ")), None);
    }

    #[test]
    fn store_tracks_todos_pending_without_touching_cards() {
        let store = StatusCardStore::new();
        assert_eq!(store.todos_pending(), None, "尚未发布时为缺失");

        store.set_todos_pending(3);
        assert_eq!(store.todos_pending(), Some(3));
        store.set_todos_pending(0);
        assert_eq!(store.todos_pending(), Some(0), "0 是有效计数而非缺失");
        assert!(
            store.snapshot(Instant::now()).is_none(),
            "待办计数不写入卡片快照"
        );
    }

    #[test]
    fn store_update_replaces_the_previous_snapshot() {
        let store = StatusCardStore::new();
        let t0 = Instant::now();
        let first = performance_cards(&base_sample(None), &PerformanceSettings::default());
        store.update(first, t0);
        let second = performance_cards(
            &base_sample(Some(BatterySample {
                percent: 15,
                charging: false,
            })),
            &PerformanceSettings::default(),
        );
        store.update(second.clone(), t0 + Duration::from_secs(1));
        let snapshot = store
            .snapshot(t0 + Duration::from_secs(2))
            .expect("应读到最新快照");
        assert_eq!(snapshot.cards, second);
        assert_eq!(snapshot.captured_at, t0 + Duration::from_secs(1));
    }
}
