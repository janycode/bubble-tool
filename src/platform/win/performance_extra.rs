//! 本机性能扩展采集：GPU、温度、进程排行、多分区、链路速率。
//!
//! 全部采集失败只降级为空值或 `None`，绝不 panic；进程与温度按开关与订阅状态才执行。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use tracing::debug;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::core::sources::device::{DiskPartition, GpuSample, ProcessSample};

/// `GetDriveTypeW` 返回的固定磁盘类型。
const DRIVE_FIXED: u32 = 3;
/// `FILE_MAP_READ` 的底层标志值。
const FILE_MAP_READ_VALUE: u32 = 4;

/// 读取可用物理内存（字节）；失败返回 `None`。
pub fn read_available_memory() -> Option<u64> {
    let mut status = windows::Win32::System::SystemInformation::MEMORYSTATUSEX {
        dwLength: size_of::<windows::Win32::System::SystemInformation::MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe {
        windows::Win32::System::SystemInformation::GlobalMemoryStatusEx(&mut status).ok()?;
    }
    Some(status.ullAvailPhys)
}

/// 全部固定磁盘分区；单个卷读取失败只跳过该卷。
pub fn read_partitions() -> Vec<DiskPartition> {
    let mut partitions = Vec::new();
    let bitmap = unsafe { GetLogicalDrives() };
    if bitmap == 0 {
        debug!("GetLogicalDrives 读取失败，分区列表降级为空");
        return partitions;
    }
    for index in 0..26_u32 {
        if bitmap & (1 << index) == 0 {
            continue;
        }
        let drive = (b'A' + index as u8) as char;
        let root: Vec<u16> = format!("{drive}:\\")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_FIXED {
            continue;
        }
        let (mut free, mut total) = (0_u64, 0_u64);
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(root.as_ptr()),
                None,
                Some(&mut total),
                Some(&mut free),
            )
            .is_ok()
        };
        if ok && total > 0 {
            partitions.push(DiskPartition {
                drive: format!("{drive}:"),
                free,
                total,
            });
        }
    }
    partitions
}

/// GPU 读取器：动态加载 NVML，无 NVIDIA 或加载失败时静默降级为空列表。
pub struct GpuReader {
    nvml: Option<nvml_wrapper::Nvml>,
}

impl Default for GpuReader {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for GpuReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuReader")
            .field("available", &self.nvml.is_some())
            .finish()
    }
}

impl GpuReader {
    pub fn new() -> Self {
        let nvml = match nvml_wrapper::Nvml::init() {
            Ok(nvml) => Some(nvml),
            Err(error) => {
                debug!(%error, "NVML 初始化失败，GPU 监控降级为不可用");
                None
            }
        };
        Self { nvml }
    }

    /// 读取全部 GPU；无硬件或单次读取失败返回空列表。
    pub fn read(&self) -> Vec<GpuSample> {
        let Some(nvml) = self.nvml.as_ref() else {
            return Vec::new();
        };
        let count = match nvml.device_count() {
            Ok(count) => count,
            Err(error) => {
                debug!(%error, "NVML 设备计数失败");
                return Vec::new();
            }
        };
        let mut gpus = Vec::new();
        for index in 0..count {
            let Ok(device) = nvml.device_by_index(index) else {
                continue;
            };
            let name = device.name().unwrap_or_else(|_| "GPU".to_owned());
            let load_percent = device
                .utilization_rates()
                .ok()
                .map(|rates| rates.gpu as f32);
            let (memory_used, memory_total) = device
                .memory_info()
                .map(|info| (info.used, info.total))
                .unwrap_or((0, 0));
            let temperature = device
                .temperature(nvml_wrapper::enum_wrappers::device::TemperatureSensor::Gpu)
                .ok()
                .map(|value| value as f32);
            gpus.push(GpuSample {
                name,
                load_percent,
                memory_used,
                memory_total,
                temperature,
            });
        }
        gpus
    }
}

/// Core Temp 共享内存布局（仅取温度字段）。
#[repr(C)]
struct CoreTempReading {
    _load: [u32; 256],
    tj_max: [u32; 128],
    cores_per_cpu: u32,
    cpu_count: u32,
    temperatures: [f32; 256],
    _speed_and_voltage: [f32; 4],
    _cpu_name: [u8; 100],
    fahrenheit: u8,
    delta_to_tj_max: u8,
}

/// Core Temp 共享内存映射名，按当前会话优先。
const CORE_TEMP_MAPPINGS: [PCWSTR; 4] = [
    windows::core::w!("Local\\CoreTempMappingObjectEx"),
    windows::core::w!("Local\\CoreTempMappingObject"),
    windows::core::w!("Global\\CoreTempMappingObjectEx"),
    windows::core::w!("Global\\CoreTempMappingObject"),
];

/// 读取 CPU 温度；未安装或未运行 Core Temp 时返回 `None`。
pub fn read_cpu_temperature() -> Option<f32> {
    CORE_TEMP_MAPPINGS
        .iter()
        .copied()
        .find_map(read_core_temp_mapping)
}

fn read_core_temp_mapping(name: PCWSTR) -> Option<f32> {
    unsafe {
        let mapping = OpenFileMappingW(FILE_MAP_READ_VALUE, false, name).ok()?;
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, size_of::<CoreTempReading>());
        let _ = CloseHandle(mapping);
        if view.Value.is_null() {
            return None;
        }
        let reading = view.Value.cast::<CoreTempReading>().read_volatile();
        let _ = UnmapViewOfFile(view);
        highest_celsius(&reading)
    }
}

/// 取所有核心温度最大值，过滤明显异常读数。
fn highest_celsius(reading: &CoreTempReading) -> Option<f32> {
    let cores = reading.cores_per_cpu as usize;
    let cpus = reading.cpu_count as usize;
    let total = cores.checked_mul(cpus)?;
    if total == 0
        || cpus > reading.tj_max.len()
        || reading.fahrenheit > 1
        || reading.delta_to_tj_max > 1
    {
        return None;
    }
    reading
        .temperatures
        .get(..total)?
        .iter()
        .enumerate()
        .filter_map(|(index, &reported)| {
            let mut temperature = if reading.delta_to_tj_max != 0 {
                let limit = reading.tj_max[index / cores];
                if limit == 0 || reported < 0.0 {
                    return None;
                }
                limit as f32 - reported
            } else {
                if reported == 0.0 {
                    return None;
                }
                reported
            };
            if reading.fahrenheit != 0 {
                temperature = (temperature - 32.0) * 5.0 / 9.0;
            }
            (-60.0..=150.0)
                .contains(&temperature)
                .then_some(temperature)
        })
        .reduce(f32::max)
}

/// 进程采样器：按采样间隔差分计算 CPU 占用，同名进程合并。
#[derive(Debug, Default)]
pub struct ProcessSampler {
    previous: HashMap<u32, (u64, Instant)>,
    /// 上次真正枚举进程的时刻，用于按 `PROCESS_SAMPLE_INTERVAL` 限流。
    last_sample_at: Option<Instant>,
    /// 最近一次采集结果，限流期间复用，避免界面闪空。
    last: Vec<ProcessSample>,
}

impl ProcessSampler {
    /// 采集一次进程排行；未到间隔时复用上次结果。
    pub fn sample(&mut self, now: Instant) -> Vec<ProcessSample> {
        if let Some(at) = self.last_sample_at {
            if now.saturating_duration_since(at) < PROCESS_SAMPLE_INTERVAL {
                return self.last.clone();
            }
        }
        let Some(entries) = enum_processes() else {
            self.previous.clear();
            self.last_sample_at = Some(now);
            self.last.clear();
            return Vec::new();
        };
        let elapsed = self
            .previous
            .values()
            .next()
            .map(|(_, at)| now.saturating_duration_since(*at).as_nanos())
            .unwrap_or(0);
        let mut merged: HashMap<String, ProcessAccumulator> = HashMap::new();
        let mut still_alive = HashMap::new();
        for entry in entries {
            still_alive.insert(entry.pid, (entry.kernel_plus_user, now));
            let cpu_percent = if elapsed == 0 {
                0.0
            } else {
                let previous = self.previous.get(&entry.pid).map(|(ticks, _)| *ticks);
                previous
                    .map(|previous| {
                        let delta = entry.kernel_plus_user.saturating_sub(previous);
                        // 1. FILETIME 刻度为 100ns，elapsed 为纳秒，故总刻度为 elapsed/100。
                        // 2. 占比乘 100 转百分比，多线程进程可超过 100%。
                        delta as f64 * 100.0 / (elapsed as f64 / 100.0)
                    })
                    .unwrap_or(0.0)
            };
            let accumulator =
                merged
                    .entry(entry.name.clone())
                    .or_insert_with(|| ProcessAccumulator {
                        pid: entry.pid,
                        cpu_percent: 0.0,
                        memory_bytes: 0,
                    });
            accumulator.cpu_percent += cpu_percent as f32;
            accumulator.memory_bytes = accumulator.memory_bytes.max(entry.memory_bytes);
        }
        self.previous = still_alive;
        self.last_sample_at = Some(now);
        let mut samples: Vec<ProcessSample> = merged
            .into_iter()
            .map(|(name, accumulator)| ProcessSample {
                name,
                pid: accumulator.pid,
                cpu_percent: accumulator.cpu_percent.clamp(0.0, max_cpu_percent()),
                memory_bytes: accumulator.memory_bytes,
            })
            .collect();
        samples.sort_by(|a, b| b.cpu_percent.total_cmp(&a.cpu_percent));
        self.last = samples.clone();
        samples
    }
}

/// 同名进程的合并累加器。
struct ProcessAccumulator {
    pid: u32,
    cpu_percent: f32,
    memory_bytes: u64,
}

/// 单进程 CPU 占用上限：逻辑处理器数乘 100%，多线程程序允许超过 100%。
fn max_cpu_percent() -> f32 {
    std::thread::available_parallelism()
        .map(|cpus| cpus.get() as f32 * 100.0)
        .unwrap_or(100.0)
}

/// 进程排行采集的最小间隔：全系统进程快照成本高（进程数多时单次数十毫秒），
/// 排行不需要跟随 2 秒的采样节拍，故独立限流以压低额外 CPU 占用。
const PROCESS_SAMPLE_INTERVAL: Duration = Duration::from_secs(4);

/// 单个进程的原始读数。
struct ProcessEntry {
    pid: u32,
    name: String,
    kernel_plus_user: u64,
    memory_bytes: u64,
}

/// 枚举进程并读取 CPU 时间与私有内存；失败返回 `None`。
fn enum_processes() -> Option<Vec<ProcessEntry>> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let _guard = SnapshotGuard(snapshot);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot, &mut entry).is_err() {
            return None;
        }
        let mut entries = Vec::new();
        loop {
            if let Some(process) = read_process(entry.th32ProcessID, &entry.szExeFile) {
                entries.push(process);
            }
            entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32NextW(snapshot, &mut entry).is_err() {
                break;
            }
        }
        Some(entries)
    }
}

/// 快照句柄守卫：离开作用域即关闭。
struct SnapshotGuard(HANDLE);

impl Drop for SnapshotGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// 读取单个进程的 CPU 时间与私有内存；无权限访问时返回 `None`。
fn read_process(pid: u32, name: &[u16]) -> Option<ProcessEntry> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let _guard = HandleGuard(handle);
        let (mut creation, mut exit, mut kernel, mut user) = Default::default();
        GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user).ok()?;
        let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
        let cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        counters.cb = cb;
        GetProcessMemoryInfo(
            handle,
            &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
            cb,
        )
        .ok()?;
        Some(ProcessEntry {
            pid,
            name: decode_name(name),
            kernel_plus_user: filetime_ticks(kernel) + filetime_ticks(user),
            memory_bytes: counters.PrivateUsage as u64,
        })
    }
}

/// 进程句柄守卫：离开作用域即关闭。
struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// `FILETIME` 转 100 纳秒刻度。
fn filetime_ticks(value: FILETIME) -> u64 {
    (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
}

/// 从 UTF-16 缓冲区取出进程名。
fn decode_name(raw: &[u16]) -> String {
    let end = raw.iter().position(|unit| *unit == 0).unwrap_or(raw.len());
    String::from_utf16_lossy(&raw[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partitions_are_fixed_drives_with_positive_total() {
        let partitions = read_partitions();
        assert!(!partitions.is_empty(), "本机应至少有一个固定分区");
        for partition in partitions {
            assert!(partition.total > 0, "{} 总量应大于 0", partition.drive);
            assert!(
                partition.free <= partition.total,
                "{} 剩余不应超过总量",
                partition.drive
            );
        }
    }

    #[test]
    fn available_memory_is_plausible() {
        let available = read_available_memory().expect("本机应能读取可用内存");
        assert!(available > 0);
    }

    #[test]
    fn gpu_reader_degrades_without_nvidia() {
        let reader = GpuReader::new();
        let gpus = reader.read();
        for gpu in gpus {
            assert!(!gpu.name.is_empty());
            if let Some(load) = gpu.load_percent {
                assert!((0.0..=100.0).contains(&load));
            }
        }
    }

    #[test]
    fn process_sampler_merges_same_name_and_sorts_by_cpu() {
        let mut sampler = ProcessSampler::default();
        let first = sampler.sample(Instant::now());
        let second = sampler.sample(Instant::now());
        for samples in [first, second] {
            let mut sorted = samples.clone();
            sorted.sort_by(|a, b| b.cpu_percent.total_cmp(&a.cpu_percent));
            assert_eq!(samples, sorted, "进程排行应按 CPU 占用降序");
            let mut names = samples
                .iter()
                .map(|sample| sample.name.clone())
                .collect::<Vec<_>>();
            names.dedup();
            assert_eq!(names.len(), samples.len(), "同名进程应合并");
        }
    }

    #[test]
    fn process_sampler_reuses_last_result_within_interval() {
        let mut sampler = ProcessSampler::default();
        let first = sampler.sample(Instant::now());
        let reused = sampler.sample(Instant::now());
        assert_eq!(first, reused, "间隔内应复用上次结果");
        let later = sampler.sample(Instant::now() + PROCESS_SAMPLE_INTERVAL);
        let mut sorted = later.clone();
        sorted.sort_by(|a, b| b.cpu_percent.total_cmp(&a.cpu_percent));
        assert_eq!(later, sorted, "超过间隔后应重新枚举并保持降序");
    }

    #[test]
    fn cpu_temperature_degrades_gracefully() {
        let _ = read_cpu_temperature();
    }

    #[test]
    fn decode_name_stops_at_nul() {
        assert_eq!(decode_name(&[114, 115, 0, 116]), "rs");
        assert_eq!(decode_name(&[114, 115]), "rs");
    }
}
