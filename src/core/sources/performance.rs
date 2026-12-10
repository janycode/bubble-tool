//! 性能与电量采集样本、阈值判定与提醒（plan.md §2.9、§5.10）。
//!
//! 纯逻辑：样本与时钟由调用方注入，平台层每秒钟采一次并送入
//! [`ThresholdMonitor::observe`]；产生的 [`Alert`] 走现有通知策略引擎。

use std::time::{Duration, Instant};

use crate::core::config::PerformanceSettings;
use crate::core::notify::{Notification, Severity};
use crate::core::sources::device::{DeviceSample, DiskPartition, GpuSample, ProcessSample};
use crate::i18n::{fill, t};

/// 一次电量的快照。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatterySample {
    /// 剩余电量百分比（0–100）。
    pub percent: u8,
    /// 是否正在通过交流电充电。
    pub charging: bool,
}

/// 一次系统指标采样。
#[derive(Clone, Debug, PartialEq)]
pub struct PerformanceSample {
    /// 采样时刻；持续时长以它为准，避免 UI 繁忙时批量处理样本把时间压扁。
    pub sampled_at: Instant,
    /// 两次采样之间的 CPU 占用；首次采样没有基线时为 `None`。
    pub cpu_percent: Option<f32>,
    pub memory_used: u64,
    pub memory_total: u64,
    /// 可用内存（含备用缓存）；用于控制台内存构成。
    pub memory_available: u64,
    /// 系统盘（Windows 所在卷）的剩余与总字节数。
    pub disk_free: u64,
    pub disk_total: u64,
    /// 全部固定磁盘分区；系统盘为第一项。
    pub disks: Vec<DiskPartition>,
    /// 全部已连接物理网卡的接收/发送速率（字节/秒）；首次采样为 `None`。
    pub net_rx_bps: Option<u64>,
    pub net_tx_bps: Option<u64>,
    /// 网卡链路速率（比特/秒）；读取失败为 `None`。
    pub net_link_bps: Option<u64>,
    /// 每个逻辑处理器的占用百分比；采集不支持时为空。
    pub cpu_cores: Vec<f32>,
    /// 当前频率（MHz）；采集不支持时为 `None`。
    pub cpu_frequency_mhz: Option<f32>,
    /// GPU 采样；无硬件或读取失败为空。
    pub gpus: Vec<GpuSample>,
    /// CPU 温度（摄氏度）；采集失败为 `None`。
    pub cpu_temperature: Option<f32>,
    /// 进程排行；仅在采集开启且订阅存在时非空。
    pub processes: Vec<ProcessSample>,
    /// 无电池（台式机）或读取失败时为 `None`。
    pub battery: Option<BatterySample>,
}

impl PerformanceSample {
    /// 内存占用百分比；总量为 0（读取失败）时返回 `None`。
    pub fn memory_percent(&self) -> Option<f32> {
        (self.memory_total > 0).then(|| {
            self.memory_used.min(self.memory_total) as f32 / self.memory_total as f32 * 100.0
        })
    }

    /// 系统盘剩余百分比；总量为 0 时返回 `None`。
    pub fn disk_free_percent(&self) -> Option<f32> {
        (self.disk_total > 0)
            .then(|| self.disk_free.min(self.disk_total) as f32 / self.disk_total as f32 * 100.0)
    }
}

impl From<PerformanceSample> for DeviceSample {
    fn from(sample: PerformanceSample) -> Self {
        Self {
            device_id: Self::LOCAL_ID.to_owned(),
            name: computer_name(),
            cpu_percent: sample.cpu_percent,
            cpu_cores: sample.cpu_cores,
            cpu_frequency_mhz: sample.cpu_frequency_mhz,
            memory_used: sample.memory_used,
            memory_total: sample.memory_total,
            memory_available: sample.memory_available,
            disks: sample.disks,
            net_rx_bps: sample.net_rx_bps,
            net_tx_bps: sample.net_tx_bps,
            net_link_bps: sample.net_link_bps,
            gpus: sample.gpus,
            cpu_temperature: sample.cpu_temperature,
            processes: sample.processes,
            battery: sample.battery,
            sampled_at: sample.sampled_at,
        }
    }
}

/// 计算机名；读取失败时回退为「本机」。
fn computer_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "本机".to_owned())
}

/// 提醒种类；去重键与文案一一对应。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertKind {
    CpuHigh,
    MemoryHigh,
    DiskLow,
    BatteryLow,
    BatteryCritical,
}

impl AlertKind {
    /// 通知里使用的中文标题 key。
    fn title_key(self) -> &'static str {
        match self {
            Self::CpuHigh => "notification.performance.cpu.title",
            Self::MemoryHigh => "notification.performance.memory.title",
            Self::DiskLow => "notification.performance.disk.title",
            Self::BatteryLow => "notification.battery.low.title",
            Self::BatteryCritical => "notification.battery.critical.title",
        }
    }

    /// 通知正文模板 key。
    fn body_key(self) -> &'static str {
        match self {
            Self::CpuHigh => "notification.performance.cpu.body",
            Self::MemoryHigh => "notification.performance.memory.body",
            Self::DiskLow => "notification.performance.disk.body",
            Self::BatteryLow => "notification.battery.low.body",
            Self::BatteryCritical => "notification.battery.critical.body",
        }
    }

    /// 通知来源：性能类归入 `performance`，电量单独一个来源。
    pub fn source(self) -> &'static str {
        match self {
            Self::CpuHigh | Self::MemoryHigh | Self::DiskLow => "performance",
            Self::BatteryLow | Self::BatteryCritical => "battery",
        }
    }

    /// 冷却去重键；紧急级虽豁免冷却，仍使用独立键便于历史阅读。
    pub fn dedup_key(self) -> &'static str {
        match self {
            Self::CpuHigh => "performance.cpu",
            Self::MemoryHigh => "performance.memory",
            Self::DiskLow => "performance.disk",
            Self::BatteryLow => "battery.low",
            Self::BatteryCritical => "battery.critical",
        }
    }

    /// 提醒级别（plan.md §2.9：低电量警告/紧急，其余警告）。
    pub fn severity(self) -> Severity {
        match self {
            Self::BatteryCritical => Severity::Urgent,
            _ => Severity::Warning,
        }
    }
}

/// 一次阈值提醒。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Alert {
    pub kind: AlertKind,
    /// 触发时的实测百分比（已四舍五入到整数显示）。
    pub percent: u8,
    /// 触发时的配置阈值。
    pub threshold: u8,
    /// 高负载持续分钟数；磁盘与电量不使用。
    pub minutes: u8,
}

impl Alert {
    /// 组装成通知，交由策略引擎处理冷却/免打扰/通道。
    pub fn notification(self) -> Notification {
        let percent = self.percent.to_string();
        let threshold = self.threshold.to_string();
        let minutes = self.minutes.to_string();
        let body = match self.kind {
            AlertKind::CpuHigh | AlertKind::MemoryHigh => fill(
                self.kind.body_key(),
                &[
                    ("current", &percent),
                    ("threshold", &threshold),
                    ("minutes", &minutes),
                ],
            ),
            AlertKind::DiskLow => fill(
                self.kind.body_key(),
                &[("free", &percent), ("threshold", &threshold)],
            ),
            AlertKind::BatteryLow | AlertKind::BatteryCritical => fill(
                self.kind.body_key(),
                &[("current", &percent), ("threshold", &threshold)],
            ),
        };
        Notification::new(self.kind.severity(), t(self.kind.title_key()), body)
            .with_source(self.kind.source())
            .with_dedup_key(self.kind.dedup_key())
            .with_kind(self.kind.dedup_key())
    }
}

/// 高负载的持续计时器：达到阈值开始计时，跌破阈值清空。
#[derive(Clone, Copy, Debug, Default)]
struct SustainedHigh {
    since: Option<Instant>,
    alerted: bool,
}

impl SustainedHigh {
    fn update(&mut self, high: Option<bool>, now: Instant, sustain: Duration) -> bool {
        match high {
            Some(true) => {
                let since = *self.since.get_or_insert(now);
                if !self.alerted && now.saturating_duration_since(since) >= sustain {
                    self.alerted = true;
                    return true;
                }
            }
            Some(false) => *self = Self::default(),
            None => *self = Self::default(),
        }
        false
    }
}

/// 电量档位，用于只在升级时提醒一次。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum BatteryLevel {
    #[default]
    Normal,
    Warning,
    Critical,
}

/// 阈值监视器：注入样本与时间，产出需要发送的提醒。
#[derive(Debug, Default)]
pub struct ThresholdMonitor {
    cpu: SustainedHigh,
    memory: SustainedHigh,
    disk_low: bool,
    battery: BatteryLevel,
}

impl ThresholdMonitor {
    /// 处理一条样本；返回本次需要新增的提醒（可能 0 条或多条）。
    pub fn observe(
        &mut self,
        sample: &PerformanceSample,
        settings: &PerformanceSettings,
    ) -> Vec<Alert> {
        let mut alerts = Vec::new();
        let sustain = Duration::from_secs(u64::from(settings.sustain_minutes) * 60);

        let cpu_high = sample
            .cpu_percent
            .map(|percent| percent >= f32::from(settings.cpu_percent));
        if self.cpu.update(cpu_high, sample.sampled_at, sustain) {
            alerts.push(Alert {
                kind: AlertKind::CpuHigh,
                percent: sample.cpu_percent.unwrap_or_default().round() as u8,
                threshold: settings.cpu_percent,
                minutes: settings.sustain_minutes,
            });
        }

        let memory_high = sample
            .memory_percent()
            .map(|percent| percent >= f32::from(settings.memory_percent));
        if self.memory.update(memory_high, sample.sampled_at, sustain) {
            alerts.push(Alert {
                kind: AlertKind::MemoryHigh,
                percent: sample.memory_percent().unwrap_or_default().round() as u8,
                threshold: settings.memory_percent,
                minutes: settings.sustain_minutes,
            });
        }

        match sample.disk_free_percent() {
            Some(free) if free < f32::from(settings.disk_free_percent) => {
                if !self.disk_low {
                    self.disk_low = true;
                    alerts.push(Alert {
                        kind: AlertKind::DiskLow,
                        // 向下取整，避免 9.9% 被写成「剩余 10%，低于 10%」。
                        percent: free.floor().clamp(0.0, 100.0) as u8,
                        threshold: settings.disk_free_percent,
                        minutes: 0,
                    });
                }
            }
            _ => self.disk_low = false,
        }

        let level = battery_level(sample.battery, settings);
        if level > self.battery {
            let battery = sample.battery.expect("升级到警告/紧急时必有电量样本");
            alerts.push(Alert {
                kind: if level == BatteryLevel::Critical {
                    AlertKind::BatteryCritical
                } else {
                    AlertKind::BatteryLow
                },
                percent: battery.percent,
                threshold: if level == BatteryLevel::Critical {
                    settings.battery_urgent_percent
                } else {
                    settings.battery_warn_percent
                },
                minutes: 0,
            });
        }
        self.battery = level;

        alerts
    }
}

/// 把电量快照映射为档位；充电中或没有电池时视为正常，不提醒。
fn battery_level(battery: Option<BatterySample>, settings: &PerformanceSettings) -> BatteryLevel {
    match battery {
        Some(battery) if !battery.charging => {
            if battery.percent <= settings.battery_urgent_percent {
                BatteryLevel::Critical
            } else if battery.percent <= settings.battery_warn_percent {
                BatteryLevel::Warning
            } else {
                BatteryLevel::Normal
            }
        }
        _ => BatteryLevel::Normal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::notify::Severity;

    fn battery(percent: u8, charging: bool) -> Option<BatterySample> {
        Some(BatterySample { percent, charging })
    }

    /// 构造样本：内存/磁盘用千分比保证整数百分比。
    fn sample(
        at: Instant,
        cpu: Option<f32>,
        memory_percent: f32,
        disk_free_percent: f32,
        battery: Option<BatterySample>,
    ) -> PerformanceSample {
        PerformanceSample {
            sampled_at: at,
            cpu_percent: cpu,
            memory_used: (memory_percent * 100.0).round() as u64,
            memory_total: 10_000,
            memory_available: ((100.0 - memory_percent) * 100.0).round() as u64,
            disk_free: (disk_free_percent * 100.0).round() as u64,
            disk_total: 10_000,
            disks: vec![DiskPartition {
                drive: "C:".to_owned(),
                free: (disk_free_percent * 100.0).round() as u64,
                total: 10_000,
            }],
            net_rx_bps: Some(1024),
            net_tx_bps: Some(512),
            net_link_bps: Some(1_000_000_000),
            cpu_cores: vec![10.0, 20.0],
            cpu_frequency_mhz: Some(3_600.0),
            gpus: Vec::new(),
            cpu_temperature: Some(45.0),
            processes: Vec::new(),
            battery,
        }
    }

    /// 默认阈值（90%、5 分钟），其余指标处于安全区。
    fn idle(at: Instant, cpu: f32) -> PerformanceSample {
        sample(at, Some(cpu), 40.0, 50.0, battery(80, false))
    }

    fn secs(base: Instant, seconds: u64) -> Instant {
        base + Duration::from_secs(seconds)
    }

    #[test]
    fn sample_percent_helpers_handle_zero_totals() {
        let at = Instant::now();
        let mut sample = sample(at, Some(10.0), 90.0, 10.0, None);
        assert_eq!(sample.memory_percent(), Some(90.0));
        assert_eq!(sample.disk_free_percent(), Some(10.0));

        sample.memory_total = 0;
        sample.disk_total = 0;
        assert_eq!(sample.memory_percent(), None);
        assert_eq!(sample.disk_free_percent(), None);
    }

    #[test]
    fn cpu_alert_needs_the_full_sustain_duration() {
        let settings = PerformanceSettings::default();
        let t0 = Instant::now();
        let mut monitor = ThresholdMonitor::default();

        assert!(monitor.observe(&idle(t0, 95.0), &settings).is_empty());
        assert!(
            monitor
                .observe(&idle(secs(t0, 299), 95.0), &settings)
                .is_empty(),
            "未满 5 分钟不应提醒"
        );
        let alerts = monitor.observe(&idle(secs(t0, 300), 96.0), &settings);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, AlertKind::CpuHigh);
        assert_eq!(alerts[0].kind.severity(), Severity::Warning);
        assert_eq!(alerts[0].percent, 96);
        assert_eq!(alerts[0].threshold, 90);

        assert!(
            monitor
                .observe(&idle(secs(t0, 360), 99.0), &settings)
                .is_empty(),
            "持续高负载只提醒一次"
        );
        assert!(monitor
            .observe(&idle(secs(t0, 420), 50.0), &settings)
            .is_empty());
        assert!(monitor
            .observe(&idle(secs(t0, 480), 95.0), &settings)
            .is_empty());
        assert_eq!(
            monitor.observe(&idle(secs(t0, 780), 95.0), &settings).len(),
            1,
            "回退后重新计时，满 5 分钟再次提醒"
        );
    }

    #[test]
    fn sustained_high_must_be_continuous() {
        let settings = PerformanceSettings::default();
        let t0 = Instant::now();
        let mut monitor = ThresholdMonitor::default();

        monitor.observe(&idle(t0, 95.0), &settings);
        monitor.observe(&idle(secs(t0, 120), 95.0), &settings);
        monitor.observe(&idle(secs(t0, 180), 40.0), &settings);
        monitor.observe(&idle(secs(t0, 240), 95.0), &settings);
        assert!(monitor
            .observe(&idle(secs(t0, 420), 95.0), &settings)
            .is_empty());
        assert_eq!(
            monitor.observe(&idle(secs(t0, 540), 95.0), &settings).len(),
            1,
            "两次高负载之间回退后必须重新计满 5 分钟"
        );
    }

    #[test]
    fn custom_memory_threshold_and_duration_are_respected() {
        let settings = PerformanceSettings {
            memory_percent: 80,
            sustain_minutes: 2,
            ..PerformanceSettings::default()
        };
        let t0 = Instant::now();
        let mut monitor = ThresholdMonitor::default();

        assert!(monitor
            .observe(&sample(t0, Some(10.0), 85.0, 50.0, None), &settings)
            .is_empty());
        assert!(monitor
            .observe(
                &sample(secs(t0, 119), Some(10.0), 85.0, 50.0, None),
                &settings
            )
            .is_empty());
        let alerts = monitor.observe(
            &sample(secs(t0, 120), Some(10.0), 85.0, 50.0, None),
            &settings,
        );
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, AlertKind::MemoryHigh);
        assert_eq!(alerts[0].threshold, 80);
        assert_eq!(alerts[0].minutes, 2);
    }

    #[test]
    fn load_threshold_is_inclusive_at_exactly_the_configured_value() {
        let settings = PerformanceSettings {
            sustain_minutes: 1,
            ..PerformanceSettings::default()
        };
        let t0 = Instant::now();
        let mut monitor = ThresholdMonitor::default();
        assert!(monitor
            .observe(&sample(t0, Some(90.0), 90.0, 50.0, None), &settings)
            .is_empty());
        let alerts = monitor.observe(
            &sample(secs(t0, 60), Some(90.0), 90.0, 50.0, None),
            &settings,
        );
        assert_eq!(alerts.len(), 2, "CPU 与内存正好 90% 都应触发");
        assert_eq!(alerts[0].kind, AlertKind::CpuHigh);
        assert_eq!(alerts[1].kind, AlertKind::MemoryHigh);

        let mut monitor = ThresholdMonitor::default();
        monitor.observe(&sample(t0, Some(89.9), 89.9, 50.0, None), &settings);
        assert!(
            monitor
                .observe(
                    &sample(secs(t0, 60), Some(89.9), 89.9, 50.0, None),
                    &settings
                )
                .is_empty(),
            "低于阈值不应触发"
        );
    }

    #[test]
    fn cpu_below_the_threshold_never_alerts() {
        let settings = PerformanceSettings::default();
        let t0 = Instant::now();
        let mut monitor = ThresholdMonitor::default();
        for minute in 0..10 {
            assert!(monitor
                .observe(&idle(secs(t0, minute * 60), 89.9), &settings)
                .is_empty());
        }
    }

    #[test]
    fn disk_alert_is_edge_triggered_and_rearms_after_recovery() {
        let settings = PerformanceSettings::default();
        let t0 = Instant::now();
        let mut monitor = ThresholdMonitor::default();

        assert!(
            monitor
                .observe(&sample(t0, Some(10.0), 40.0, 10.0, None), &settings)
                .is_empty(),
            "正好 10% 不算低于阈值"
        );
        let alerts = monitor.observe(&sample(secs(t0, 1), Some(10.0), 40.0, 9.9, None), &settings);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, AlertKind::DiskLow);
        assert_eq!(alerts[0].kind.severity(), Severity::Warning);
        assert_eq!(alerts[0].threshold, 10);
        assert_eq!(alerts[0].percent, 9, "9.9% 向下取整，避免圆成 10%");

        assert!(
            monitor
                .observe(&sample(secs(t0, 2), Some(10.0), 40.0, 8.0, None), &settings)
                .is_empty(),
            "持续不足只提醒一次"
        );
        assert!(monitor
            .observe(
                &sample(secs(t0, 3), Some(10.0), 40.0, 40.0, None),
                &settings
            )
            .is_empty());
        assert_eq!(
            monitor
                .observe(&sample(secs(t0, 4), Some(10.0), 40.0, 5.0, None), &settings)
                .len(),
            1,
            "恢复到阈值以上后再次跌破应重新提醒"
        );
    }

    #[test]
    fn battery_maps_thresholds_to_warning_and_urgent() {
        let settings = PerformanceSettings::default();
        let t0 = Instant::now();
        let mut monitor = ThresholdMonitor::default();

        assert!(monitor
            .observe(
                &sample(t0, Some(10.0), 40.0, 50.0, battery(21, false)),
                &settings
            )
            .is_empty());
        let alerts = monitor.observe(
            &sample(secs(t0, 1), Some(10.0), 40.0, 50.0, battery(20, false)),
            &settings,
        );
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, AlertKind::BatteryLow);
        assert_eq!(alerts[0].kind.severity(), Severity::Warning);
        assert_eq!(alerts[0].threshold, 20);

        assert!(
            monitor
                .observe(
                    &sample(secs(t0, 2), Some(10.0), 40.0, 50.0, battery(15, false)),
                    &settings
                )
                .is_empty(),
            "同一档位不重复提醒"
        );
        let alerts = monitor.observe(
            &sample(secs(t0, 3), Some(10.0), 40.0, 50.0, battery(10, false)),
            &settings,
        );
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, AlertKind::BatteryCritical);
        assert_eq!(alerts[0].kind.severity(), Severity::Urgent);
        assert_eq!(alerts[0].threshold, 10);

        assert!(
            monitor
                .observe(
                    &sample(secs(t0, 4), Some(10.0), 40.0, 50.0, battery(9, false)),
                    &settings
                )
                .is_empty(),
            "紧急档位不重复提醒"
        );
        assert!(monitor
            .observe(
                &sample(secs(t0, 5), Some(10.0), 40.0, 50.0, battery(80, false)),
                &settings
            )
            .is_empty());
        assert_eq!(
            monitor
                .observe(
                    &sample(secs(t0, 6), Some(10.0), 40.0, 50.0, battery(19, false)),
                    &settings
                )
                .len(),
            1,
            "电量恢复后再次跌破警告阈值应重新提醒"
        );
    }

    #[test]
    fn charging_or_missing_battery_suppresses_alerts_and_resets_levels() {
        let settings = PerformanceSettings::default();
        let t0 = Instant::now();
        let mut monitor = ThresholdMonitor::default();

        for (index, battery) in [battery(5, true), None, battery(10, true)]
            .into_iter()
            .enumerate()
        {
            assert!(
                monitor
                    .observe(
                        &sample(secs(t0, index as u64), Some(10.0), 40.0, 50.0, battery),
                        &settings
                    )
                    .is_empty(),
                "充电中或无电池不应提醒"
            );
        }

        let alerts = monitor.observe(
            &sample(secs(t0, 10), Some(10.0), 40.0, 50.0, battery(10, false)),
            &settings,
        );
        assert_eq!(alerts.len(), 1, "拔掉电源后按紧急级提醒");
        assert_eq!(alerts[0].kind.severity(), Severity::Urgent);
    }

    #[test]
    fn alerts_become_notifications_with_stable_dedup_keys() {
        let cpu = Alert {
            kind: AlertKind::CpuHigh,
            percent: 96,
            threshold: 90,
            minutes: 5,
        };
        let notification = cpu.notification();
        assert_eq!(notification.source, "performance");
        assert_eq!(notification.dedup_key.as_deref(), Some("performance.cpu"));
        assert_eq!(notification.reminder_key(), "performance.cpu");
        assert_eq!(notification.severity, Severity::Warning);
        assert!(notification.title.contains("CPU"), "{}", notification.title);
        assert!(notification.body.contains("96"), "{}", notification.body);
        assert!(notification.body.contains("5"), "{}", notification.body);

        let urgent = Alert {
            kind: AlertKind::BatteryCritical,
            percent: 8,
            threshold: 10,
            minutes: 0,
        }
        .notification();
        assert_eq!(urgent.source, "battery");
        assert_eq!(urgent.dedup_key.as_deref(), Some("battery.critical"));
        assert_eq!(urgent.severity, Severity::Urgent);
        assert!(urgent.body.contains("8"), "{}", urgent.body);
    }
}
