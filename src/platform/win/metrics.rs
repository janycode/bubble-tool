//! 系统指标采样线程：每秒采集 CPU/内存/磁盘/网络/电量（plan.md §5.10）。
//!
//! 采集全部走原生 API，失败只记 debug 并降级为 `None`/0，绝不 panic；
//! 每次采样同时刷新状态卡片缓存，UI 线程通过通道拿到样本做阈值提醒。

use std::collections::HashMap;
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
use crate::core::sources::performance::{BatterySample, PerformanceSample};
use crate::core::sources::status_card::{performance_cards, StatusCardStore};

/// 采样间隔（plan.md §4：系统指标 1 秒刷新）。
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
/// `MIB_IF_ROW2.Type` 中的回环接口，计入会重复统计本机流量。
const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
/// `SYSTEM_POWER_STATUS.BatteryFlag` 的「无电池」位。
const BATTERY_FLAG_NO_BATTERY: u8 = 128;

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

/// 后台指标服务：线程按可配置间隔采样，UI 线程取样本并同步阈值设置。
pub struct MetricsService {
    samples: Receiver<PerformanceSample>,
    settings: Arc<Mutex<PerformanceSettings>>,
    sample_interval: Arc<Mutex<Duration>>,
    stop: Sender<()>,
    /// 预览面板「刷新」：不等待下一次采样节拍，立即补采一条（#14）。
    refresh: Sender<()>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MetricsService {
    /// 启动采样线程；线程创建失败时服务只返回空样本，不影响通知送达。
    pub fn start(settings: PerformanceSettings, cards: Arc<StatusCardStore>) -> Self {
        let (sample_tx, samples) = crossbeam_channel::unbounded();
        let (stop, stop_rx) = crossbeam_channel::bounded(1);
        let (refresh, refresh_rx) = crossbeam_channel::bounded(1);
        let settings = Arc::new(Mutex::new(settings));
        let sample_interval = Arc::new(Mutex::new(SAMPLE_INTERVAL));
        let thread_settings = settings.clone();
        let thread_interval = sample_interval.clone();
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
) {
    let mut sampler = NativeSampler::default();
    loop {
        let now = Instant::now();
        let sample = sampler.sample(now);
        let thresholds = settings
            .lock()
            .map(|settings| settings.clone())
            .unwrap_or_default();
        cards.upsert(performance_cards(&sample, &thresholds), now);
        if samples.send(sample).is_err() {
            break;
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
}

impl NativeSampler {
    fn sample(&mut self, now: Instant) -> PerformanceSample {
        let cpu_percent = self.read_cpu();
        let (net_rx_bps, net_tx_bps) = self.read_network(now);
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
        PerformanceSample {
            sampled_at: now,
            cpu_percent,
            memory_used,
            memory_total,
            disk_free,
            disk_total,
            net_rx_bps,
            net_tx_bps,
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
    fn read_network(&mut self, now: Instant) -> (Option<u64>, Option<u64>) {
        let Some(current) = network_counters() else {
            self.network = None;
            return (None, None);
        };
        let rates = self
            .network
            .as_ref()
            .map(|(at, previous)| {
                let seconds = now.saturating_duration_since(*at).as_secs_f64();
                network_rates(previous, &current, seconds)
            })
            .unwrap_or((None, None));
        self.network = Some((now, current));
        rates
    }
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

    /// 冒烟：真实读取一次 CPU/内存/磁盘/网络/电量，数值应在合理范围。
    ///
    /// 运行 `cargo test --bin BubbleTool native_sampler_smoke -- --nocapture`
    /// 可打印数值，与任务管理器/资源监视器对照。
    #[test]
    fn native_sampler_smoke_reads_plausible_values() {
        let mut sampler = NativeSampler::default();
        let first = sampler.sample(Instant::now());
        assert!(first.memory_total > 0, "内存总量应大于 0");
        assert!(first.disk_total > 0, "系统盘总量应大于 0");
        assert!(first.memory_used <= first.memory_total);
        assert!(first.disk_free <= first.disk_total);
        assert!(first.cpu_percent.is_none(), "首次采样没有 CPU 基线");

        std::thread::sleep(Duration::from_millis(1_100));
        let second = sampler.sample(Instant::now());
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
    }
}
