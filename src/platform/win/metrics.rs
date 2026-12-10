//! 系统指标采样线程：每秒采集 CPU/内存/磁盘/网络/电量（plan.md §5.10）。
//!
//! 采集全部走原生 API，失败只记 debug 并降级为 `None`/0，绝不 panic；
//! 每次采样同时刷新状态卡片缓存，UI 线程通过通道拿到样本做阈值提醒。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use tracing::{debug, trace};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_SUCCESS, FILETIME};
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

use crate::core::config::PerformanceSettings;
use crate::core::sources::device::DeviceSample;
use crate::core::sources::performance::{BatterySample, PerformanceSample};
use crate::core::sources::status_card::{performance_cards, StatusCardStore};
use crate::platform::win::performance_extra::{
    read_available_memory, read_cpu_temperature, read_partitions, GpuReader, ProcessSampler,
};

/// 采样间隔（plan.md §4：系统指标 1 秒刷新）。
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
/// `MIB_IF_ROW2.Type` 中的回环接口，计入会重复统计本机流量。
const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
/// `SYSTEM_POWER_STATUS.BatteryFlag` 的「无电池」位。
const BATTERY_FLAG_NO_BATTERY: u8 = 128;

/// 订阅者集合：采样线程持有发送端列表，句柄 Drop 时按 id 移除对应发送端。
type Subscribers = Arc<Mutex<Vec<(u64, Sender<DeviceSample>)>>>;

/// 可克隆的刷新句柄：预览面板在自己的 viewport 回调里直接触发补采，
/// 不必等待根窗口跑帧（隐藏的根窗口收不到 WM_PAINT）。
#[derive(Clone, Debug)]
pub struct MetricsRefresher(Sender<()>);

impl MetricsRefresher {
    /// 请求立即采样一次；信号已在途或采样线程退出时静默忽略，绝不阻塞 UI。
    pub fn refresh(&self) {
        let _ = self.0.try_send(());
    }
}

/// 订阅句柄：持有接收端，Drop 时按 id 自动退订。
pub struct MetricsSubscription {
    pub receiver: Receiver<DeviceSample>,
    /// 订阅 id；用于在 Drop 时定位并移除对应发送端。
    id: u64,
    subscribers: Subscribers,
}

impl Drop for MetricsSubscription {
    fn drop(&mut self) {
        if let Ok(mut list) = self.subscribers.lock() {
            list.retain(|(id, _)| *id != self.id);
        }
    }
}

/// 后台指标服务：线程按可配置间隔采样，UI 线程取样本并同步阈值设置。
pub struct MetricsService {
    samples: Receiver<PerformanceSample>,
    settings: Arc<Mutex<PerformanceSettings>>,
    sample_interval: Arc<Mutex<Duration>>,
    stop: Sender<()>,
    /// 预览面板「刷新」：不等待下一次采样节拍，立即补采一条（#14）。
    refresh: Sender<()>,
    /// 性能控制台订阅者；无订阅者时不采集重指标。
    subscriptions: Subscribers,
    next_subscription_id: Arc<AtomicU64>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MetricsService {
    /// 启动采样线程；线程创建失败时服务只返回空样本，不影响通知送达。
    pub fn start(settings: PerformanceSettings, cards: Arc<StatusCardStore>) -> Self {
        let (sample_tx, samples) = crossbeam_channel::unbounded();
        let (stop, stop_rx) = crossbeam_channel::bounded(1);
        let (refresh, refresh_rx) = crossbeam_channel::bounded(1);
        let subscriptions: Subscribers = Arc::new(Mutex::new(Vec::new()));
        let next_subscription_id = Arc::new(AtomicU64::new(1));
        let settings = Arc::new(Mutex::new(settings));
        let sample_interval = Arc::new(Mutex::new(SAMPLE_INTERVAL));
        let thread_settings = settings.clone();
        let thread_interval = sample_interval.clone();
        let thread_subscriptions = subscriptions.clone();
        let handle = std::thread::Builder::new()
            .name("bubble-metrics".to_owned())
            .spawn(move || {
                run(
                    sample_tx,
                    &thread_settings,
                    &thread_interval,
                    &cards,
                    &stop_rx,
                    &refresh_rx,
                    &thread_subscriptions,
                )
            })
            .map_err(|error| debug!(%error, "系统指标采样线程启动失败"))
            .ok();
        debug!(?SAMPLE_INTERVAL, "系统指标采样线程已启动");
        Self {
            samples,
            settings,
            sample_interval,
            stop,
            refresh,
            subscriptions,
            next_subscription_id,
            handle,
        }
    }

    /// 更新采样间隔（迷你条刷新频率）；下一轮节拍生效。
    pub fn set_sample_interval(&self, interval: Duration) {
        if let Ok(mut current) = self.sample_interval.lock() {
            *current = interval;
        }
    }

    /// 供预览面板持有的一次性刷新句柄。
    pub fn refresher(&self) -> MetricsRefresher {
        MetricsRefresher(self.refresh.clone())
    }

    /// 订阅实时样本：性能控制台打开时调用，句柄 Drop 即退订。
    pub fn subscribe(&self) -> MetricsSubscription {
        let (sender, receiver) = crossbeam_channel::unbounded();
        let id = self.next_subscription_id.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut list) = self.subscriptions.lock() {
            list.push((id, sender));
        }
        MetricsSubscription {
            receiver,
            id,
            subscribers: self.subscriptions.clone(),
        }
    }

    /// 更新阈值（卡片徽标随下一帧采样刷新）。
    pub fn set_settings(&self, settings: PerformanceSettings) {
        if let Ok(mut current) = self.settings.lock() {
            if *current != settings {
                trace!(?settings, "性能电阈值设置已同步到采样线程");
                *current = settings;
            }
        }
    }

    /// 取出上次读取后的全部样本（通常 0–1 条）。
    pub fn drain(&self) -> Vec<PerformanceSample> {
        self.samples.try_iter().collect()
    }
}

impl Drop for MetricsService {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// 采样线程主循环：立即采一次建立基线，之后按可配置间隔节拍直到服务被释放。
///
/// 预览面板的刷新信号会打断节拍等待，立刻再采一条（不新增常驻轮询）。
fn run(
    samples: Sender<PerformanceSample>,
    settings: &Mutex<PerformanceSettings>,
    sample_interval: &Mutex<Duration>,
    cards: &StatusCardStore,
    stop: &Receiver<()>,
    refresh: &Receiver<()>,
    subscriptions: &Subscribers,
) {
    let mut sampler = NativeSampler::default();
    loop {
        let now = Instant::now();
        let thresholds = settings
            .lock()
            .map(|settings| settings.clone())
            .unwrap_or_default();
        // 1. 重指标（GPU/温度/进程）仅在有人订阅且开关开启时采集，关闭即停。
        let detail = subscriptions
            .lock()
            .map(|list| !list.is_empty())
            .unwrap_or(false);
        let sample = sampler.sample(
            now,
            detail,
            thresholds.temperature_monitoring,
            thresholds.process_ranking,
        );
        cards.upsert(performance_cards(&sample, &thresholds), now);
        if samples.send(sample.clone()).is_err() {
            break;
        }
        // 2. 逐个订阅者投递；某个通道满只丢弃该订阅者的样本，绝不阻塞采样。
        if detail {
            let device = DeviceSample::from(sample);
            if let Ok(list) = subscriptions.lock() {
                for (_, sender) in list.iter() {
                    let _ = sender.try_send(device.clone());
                }
            }
        }
        let interval = sample_interval
            .lock()
            .map(|interval| *interval)
            .unwrap_or(SAMPLE_INTERVAL);
        crossbeam_channel::select! {
            recv(stop) -> _ => break,
            recv(refresh) -> _ => {}
            default(interval) => {}
        }
    }
    debug!("系统指标采样线程已退出");
}

/// 持有上一次 CPU/网络计数，用于按时间差算占用与速率。
#[derive(Debug, Default)]
struct NativeSampler {
    cpu: Option<[u64; 2]>,
    network: Option<(Instant, HashMap<u64, [u64; 2]>)>,
    gpu: GpuReader,
    processes: ProcessSampler,
}

impl NativeSampler {
    /// 采集一条样本。
    ///
    /// `detail` 为假时跳过 GPU/温度/进程，避免无订阅者时的额外开销。
    fn sample(
        &mut self,
        now: Instant,
        detail: bool,
        temperature_enabled: bool,
        process_enabled: bool,
    ) -> PerformanceSample {
        let cpu_percent = self.read_cpu();
        let (net_rx_bps, net_tx_bps, net_link_bps) = self.read_network(now);
        let (memory_used, memory_total) = match read_memory() {
            Some((used, total)) => (used, total),
            None => {
                debug!("GlobalMemoryStatusEx 读取失败，内存数据降级");
                (0, 0)
            }
        };
        let (disk_free, disk_total) = match read_system_disk() {
            Some((free, total)) => (free, total),
            None => {
                debug!("GetDiskFreeSpaceEx 读取失败，磁盘数据降级");
                (0, 0)
            }
        };
        let (gpus, cpu_temperature, processes) = if detail {
            (
                self.gpu.read(),
                temperature_enabled.then(read_cpu_temperature).flatten(),
                if process_enabled {
                    self.processes.sample(now)
                } else {
                    Vec::new()
                },
            )
        } else {
            (Vec::new(), None, Vec::new())
        };
        PerformanceSample {
            sampled_at: now,
            cpu_percent,
            memory_used,
            memory_total,
            memory_available: read_available_memory().unwrap_or_default(),
            disk_free,
            disk_total,
            disks: read_partitions(),
            net_rx_bps,
            net_tx_bps,
            net_link_bps,
            cpu_cores: Vec::new(),
            cpu_frequency_mhz: None,
            gpus,
            cpu_temperature,
            processes,
            battery: read_battery(),
        }
    }

    /// CPU 总占用：`GetSystemTimes` 两次差值按时间计，与任务管理器口径一致。
    fn read_cpu(&mut self) -> Option<f32> {
        let Some(current) = cpu_times() else {
            debug!("GetSystemTimes 读取失败，CPU 数据降级");
            self.cpu = None;
            return None;
        };
        let percent = self.cpu.and_then(|previous| cpu_load(previous, current));
        self.cpu = Some(current);
        percent
    }

    /// 网络速率：按接口 LUID 求两次采样的字节差；首次采样没有基线。
    ///
    /// 同时返回当前最大链路速率，控制台网络详情使用。
    fn read_network(&mut self, now: Instant) -> (Option<u64>, Option<u64>, Option<u64>) {
        let Some(current) = network_counters() else {
            self.network = None;
            return (None, None, None);
        };
        let rates = self
            .network
            .as_ref()
            .map(|(at, previous)| {
                let seconds = now.saturating_duration_since(*at).as_secs_f64();
                network_rates(previous, &current, seconds)
            })
            .unwrap_or((None, None));
        let link = read_link_speed_table();
        self.network = Some((now, current));
        (rates.0, rates.1, link)
    }
}

/// 读取当前最大链路速率；在释放 MIB 表之前借用行数据。
fn read_link_speed_table() -> Option<u64> {
    let mut table: *mut windows::Win32::NetworkManagement::IpHelper::MIB_IF_TABLE2 =
        std::ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) } != ERROR_SUCCESS || table.is_null() {
        return None;
    }
    let rows = unsafe {
        std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize)
    };
    let link = rows
        .iter()
        .filter(|row| row.OperStatus == IfOperStatusUp && row.Type != IF_TYPE_SOFTWARE_LOOPBACK)
        .map(|row| row.TransmitLinkSpeed)
        .filter(|speed| *speed > 0)
        .max();
    unsafe { FreeMibTable(table.cast()) };
    link
}

/// `GetSystemTimes` 的累计值：`[空闲, 内核 + 用户]`（100ns 单位）。
fn cpu_times() -> Option<[u64; 2]> {
    let (mut idle, mut kernel, mut user) = Default::default();
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    let ticks =
        |value: FILETIME| u64::from(value.dwHighDateTime) << 32 | u64::from(value.dwLowDateTime);
    Some([ticks(idle), ticks(kernel) + ticks(user)])
}

/// 两次累计值之间的 CPU 占用；总量没有前进时返回 `None`。
fn cpu_load(previous: [u64; 2], current: [u64; 2]) -> Option<f32> {
    let total = current[1].checked_sub(previous[1])?;
    let idle = current[0].checked_sub(previous[0])?;
    (total > 0)
        .then(|| (total.saturating_sub(idle) as f32 / total as f32 * 100.0).clamp(0.0, 100.0))
}

fn read_memory() -> Option<(u64, u64)> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some((
        status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
        status.ullTotalPhys,
    ))
}

/// 系统盘（Windows 所在卷）的剩余与总容量。
fn read_system_disk() -> Option<(u64, u64)> {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned());
    let root: Vec<u16> = format!("{drive}\\").encode_utf16().chain(Some(0)).collect();
    let (mut free, mut total) = (0u64, 0u64);
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(root.as_ptr()),
            None,
            Some(&mut total),
            Some(&mut free),
        )
    }
    .ok()?;
    (total > 0).then_some((free, total))
}

/// 全部已连接、非回环接口的累计收发字节。
fn network_counters() -> Option<HashMap<u64, [u64; 2]>> {
    let mut table: *mut windows::Win32::NetworkManagement::IpHelper::MIB_IF_TABLE2 =
        std::ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) } != ERROR_SUCCESS || table.is_null() {
        debug!("GetIfTable2 读取失败，网络速率降级");
        return None;
    }
    // 行数由同一次系统分配给出，只在释放表前借用。
    let rows = unsafe {
        std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize)
    };
    let mut counters = HashMap::new();
    for row in rows {
        if row.OperStatus == IfOperStatusUp && row.Type != IF_TYPE_SOFTWARE_LOOPBACK {
            counters.insert(
                unsafe { row.InterfaceLuid.Value },
                [row.InOctets, row.OutOctets],
            );
        }
    }
    unsafe { FreeMibTable(table.cast()) };
    Some(counters)
}

/// 两次采样的总速率；只统计两次都存在且计数未回绕的接口。
fn network_rates(
    previous: &HashMap<u64, [u64; 2]>,
    current: &HashMap<u64, [u64; 2]>,
    seconds: f64,
) -> (Option<u64>, Option<u64>) {
    if seconds <= 0.0 || seconds > 5.0 {
        return (None, None);
    }
    let mut deltas = [0u64; 2];
    let mut matched = false;
    for (luid, current) in current {
        let Some(previous) = previous.get(luid) else {
            continue;
        };
        matched = true;
        for (index, delta) in deltas.iter_mut().enumerate() {
            if let Some(bytes) = current[index].checked_sub(previous[index]) {
                *delta = delta.saturating_add(bytes);
            }
        }
    }
    if !matched {
        return (None, None);
    }
    (
        Some((deltas[0] as f64 / seconds) as u64),
        Some((deltas[1] as f64 / seconds) as u64),
    )
}

/// 电量与充电状态；台式机或读取失败返回 `None`。
fn read_battery() -> Option<BatterySample> {
    let mut status = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
        debug!("GetSystemPowerStatus 读取失败，电量数据降级");
        return None;
    }
    if status.BatteryFlag == 0xFF
        || status.BatteryFlag & BATTERY_FLAG_NO_BATTERY != 0
        || status.BatteryLifePercent == 0xFF
    {
        return None;
    }
    Some(BatterySample {
        percent: status.BatteryLifePercent.min(100),
        // ACLineStatus = 1 表示已接入交流电；接电即视为充电中。
        charging: status.ACLineStatus == 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_load_uses_the_time_delta() {
        assert_eq!(cpu_load([100, 1_000], [200, 2_000]), Some(90.0));
        assert_eq!(cpu_load([0, 1_000], [0, 1_000]), None, "没有经过时间");
        assert_eq!(
            cpu_load([500, 2_000], [100, 1_000]),
            None,
            "计数器回绕或重置时应降级"
        );
    }

    #[test]
    fn network_rates_sum_known_interfaces_only() {
        let mut previous = HashMap::new();
        previous.insert(1, [1_000u64, 500]);
        previous.insert(2, [10_000, 2_000]);
        let mut current = HashMap::new();
        current.insert(1, [3_000, 1_500]);
        current.insert(3, [999_999, 999_999]);
        assert_eq!(
            network_rates(&previous, &current, 2.0),
            (Some(1_000), Some(500)),
            "新接口没有基线，不应计入"
        );

        let mut other = HashMap::new();
        other.insert(9, [1, 1]);
        assert_eq!(
            network_rates(&previous, &other, 1.0),
            (None, None),
            "没有共同接口时没有速率"
        );
        assert_eq!(
            network_rates(&previous, &current, 10.0),
            (None, None),
            "间隔过长（休眠唤醒）时降级"
        );
    }

    #[test]
    fn service_publishes_samples_and_refreshes_the_shared_cards() {
        let cards = Arc::new(StatusCardStore::new());
        let service = MetricsService::start(PerformanceSettings::default(), cards.clone());
        let first = service
            .samples
            .recv_timeout(Duration::from_secs(2))
            .expect("启动后应立刻有一条样本");
        assert!(first.cpu_percent.is_none(), "首条样本没有 CPU 基线");
        let second = service
            .samples
            .recv_timeout(Duration::from_secs(2))
            .expect("1 秒后应有第二条样本");
        assert!(second.cpu_percent.is_some(), "第二条样本应带 CPU 占用");

        let snapshot = cards
            .snapshot(Instant::now())
            .expect("采样线程应写入状态卡片");
        assert_eq!(snapshot.cards.len(), 2);
        assert!(snapshot.cards.iter().any(|card| card.id == "performance"));
        assert!(snapshot.cards.iter().any(|card| card.id == "battery"));
    }

    #[test]
    fn refresh_signal_takes_an_extra_sample_without_waiting_for_the_tick() {
        let cards = Arc::new(StatusCardStore::new());
        let service = MetricsService::start(PerformanceSettings::default(), cards);
        service
            .samples
            .recv_timeout(Duration::from_secs(2))
            .expect("启动后应立刻有一条样本");

        let requested_at = Instant::now();
        service.refresher().refresh();
        service
            .samples
            .recv_timeout(Duration::from_millis(700))
            .expect("刷新信号应立即补采一条，而不是等下一次 1 秒节拍");
        assert!(
            requested_at.elapsed() < SAMPLE_INTERVAL,
            "刷新耗时 {:?} 不应达到采样间隔",
            requested_at.elapsed()
        );
    }

    #[test]
    fn subscription_streams_detail_samples_and_stops_after_drop() {
        let cards = Arc::new(StatusCardStore::new());
        let service = MetricsService::start(PerformanceSettings::default(), cards);
        let subscription = service.subscribe();
        let receiver = subscription.receiver.clone();
        let sample = receiver
            .recv_timeout(Duration::from_secs(3))
            .expect("订阅后应收到实时样本");
        assert_eq!(sample.device_id, DeviceSample::LOCAL_ID);
        assert!(
            !sample.processes.is_empty(),
            "默认开启进程排行时，订阅样本应带进程数据"
        );

        drop(subscription);
        std::thread::sleep(Duration::from_millis(1_200));
        assert!(receiver.try_recv().is_err(), "退订后采样线程不应继续投递");
    }

    #[test]
    fn detail_metrics_are_skipped_without_subscribers() {
        let cards = Arc::new(StatusCardStore::new());
        let service = MetricsService::start(PerformanceSettings::default(), cards);
        let sample = service
            .samples
            .recv_timeout(Duration::from_secs(2))
            .expect("启动后应立刻有一条样本");
        assert!(sample.processes.is_empty(), "无订阅者时不应枚举进程");
        assert!(sample.gpus.is_empty(), "无订阅者时不应读取 GPU");
        assert!(sample.cpu_temperature.is_none(), "无订阅者时不应读取温度");
    }

    /// 冒烟：真实读取一次 CPU/内存/磁盘/网络/电量，数值应在合理范围。
    ///
    /// 运行 `cargo test --bin BubbleTool native_sampler_smoke -- --nocapture`
    /// 可打印数值，与任务管理器/资源监视器对照。
    #[test]
    fn native_sampler_smoke_reads_plausible_values() {
        let mut sampler = NativeSampler::default();
        let first = sampler.sample(Instant::now(), false, false, false);
        assert!(first.memory_total > 0, "内存总量应大于 0");
        assert!(first.disk_total > 0, "系统盘总量应大于 0");
        assert!(first.memory_used <= first.memory_total);
        assert!(first.disk_free <= first.disk_total);
        assert!(first.cpu_percent.is_none(), "首次采样没有 CPU 基线");

        std::thread::sleep(Duration::from_millis(1_100));
        // 先采一次建立进程 CPU 基线，否则首帧进程占用全为 0。
        let _warm_up = sampler.sample(Instant::now(), true, true, true);
        std::thread::sleep(Duration::from_millis(1_100));
        // 开启 detail 以顺带冒烟 GPU/温度/进程，与性能控制台实际采集路径一致。
        let second = sampler.sample(Instant::now(), true, true, true);
        let cpu = second.cpu_percent.expect("第二次采样应有 CPU 占用");
        assert!((0.0..=100.0).contains(&cpu), "CPU 占用越界：{cpu}");
        if let Some((rx, tx)) = second.net_rx_bps.zip(second.net_tx_bps) {
            println!("网络速率：↓ {rx} B/s  ↑ {tx} B/s");
        }
        println!(
            "CPU {cpu:.1}% · 内存 {:.1}/{} GiB · 磁盘剩余 {:.1}/{} GiB · 电量 {:?}",
            second.memory_used as f64 / 1024.0 / 1024.0 / 1024.0,
            second.memory_total / 1024 / 1024 / 1024,
            second.disk_free as f64 / 1024.0 / 1024.0 / 1024.0,
            second.disk_total / 1024 / 1024 / 1024,
            second.battery
        );
        println!("CPU 温度：{:?}°C", second.cpu_temperature);
        for gpu in &second.gpus {
            println!(
                "GPU {} · 占用 {:?}% · 显存 {}/{} MiB · 温度 {:?}°C",
                gpu.name,
                gpu.load_percent,
                gpu.memory_used / 1024 / 1024,
                gpu.memory_total / 1024 / 1024,
                gpu.temperature
            );
        }
        for disk in &second.disks {
            println!(
                "分区 {} · 剩余 {:.1}/{:.1} GiB",
                disk.drive,
                disk.free as f64 / 1024.0 / 1024.0 / 1024.0,
                disk.total as f64 / 1024.0 / 1024.0 / 1024.0
            );
        }
        for process in second.processes.iter().take(5) {
            println!(
                "进程 {} (pid {}) · CPU {:.1}% · 内存 {:.0} MiB",
                process.name,
                process.pid,
                process.cpu_percent,
                process.memory_bytes as f64 / 1024.0 / 1024.0
            );
        }
    }
}
