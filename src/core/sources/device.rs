//! 设备框架：统一性能快照与采集器接口。
//!
//! 本期只实现本机采集（[`LocalDevice`] 在平台层），远程设备仅预留字段与错误类型，
//! 不产生任何可见 UI。所有字段缺失时降级为 `None`/空，采集失败绝不 panic。

use std::time::Instant;

use crate::core::sources::performance::BatterySample;

/// 一次 GPU 采样；无对应硬件时为空列表。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuSample {
    /// 显卡名称。
    pub name: String,
    /// 核心占用百分比；读取失败为 `None`。
    pub load_percent: Option<f32>,
    /// 已用显存字节数。
    pub memory_used: u64,
    /// 显存总量字节数。
    pub memory_total: u64,
    /// 核心温度（摄氏度）；读取失败为 `None`。
    pub temperature: Option<f32>,
}

/// 一个程序（同名进程合并）的采样。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcessSample {
    /// 程序名（同名进程已合并）。
    pub name: String,
    /// 同名进程中内存占用最大的进程号。
    pub pid: u32,
    /// 最近一个采样间隔的 CPU 占用百分比。
    pub cpu_percent: f32,
    /// 私有工作集字节数。
    pub memory_bytes: u64,
}

/// 一个固定磁盘分区。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiskPartition {
    /// 卷标（如 `C:`）。
    pub drive: String,
    /// 剩余字节数。
    pub free: u64,
    /// 总字节数。
    pub total: u64,
}

/// 设备采样失败原因；仅用于日志与界面降级提示。
///
/// 远程设备框架预留，本期本机采集不产生该类型，故允许暂未使用。
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    Unsupported,
    PermissionDenied,
    Disconnected,
    Timeout,
}

/// 统一设备快照。字段已是展示所需的最细粒度，界面不再回查系统。
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceSample {
    /// 设备标识；本机固定 `local`。
    pub device_id: String,
    /// 设备显示名；本机为计算机名。
    pub name: String,
    pub cpu_percent: Option<f32>,
    /// 每个逻辑处理器的占用百分比；采集不支持时为空。
    pub cpu_cores: Vec<f32>,
    /// 当前频率（MHz）；采集不支持时为 `None`。
    pub cpu_frequency_mhz: Option<f32>,
    pub memory_used: u64,
    pub memory_total: u64,
    /// 可用内存字节数（含备用缓存）。
    pub memory_available: u64,
    /// 全部固定磁盘分区；采集失败为空。
    pub disks: Vec<DiskPartition>,
    pub net_rx_bps: Option<u64>,
    pub net_tx_bps: Option<u64>,
    /// 网卡链路速率（比特/秒）；读取失败为 `None`。
    pub net_link_bps: Option<u64>,
    pub gpus: Vec<GpuSample>,
    pub cpu_temperature: Option<f32>,
    /// 进程排行；仅在采集开启且订阅存在时非空。
    pub processes: Vec<ProcessSample>,
    pub battery: Option<BatterySample>,
    /// 采样时刻；持续时长以它为准。
    pub sampled_at: Instant,
}

impl Default for DeviceSample {
    fn default() -> Self {
        Self::empty()
    }
}

/// 百分比换算供性能控制台使用，本期 UI 尚未接入，故允许暂未使用。
#[allow(dead_code)]
impl DeviceSample {
    /// 全空快照；`Default` 只额外填入当前时刻。
    fn empty() -> Self {
        Self {
            device_id: String::new(),
            name: String::new(),
            cpu_percent: None,
            cpu_cores: Vec::new(),
            cpu_frequency_mhz: None,
            memory_used: 0,
            memory_total: 0,
            memory_available: 0,
            disks: Vec::new(),
            net_rx_bps: None,
            net_tx_bps: None,
            net_link_bps: None,
            gpus: Vec::new(),
            cpu_temperature: None,
            processes: Vec::new(),
            battery: None,
            sampled_at: Instant::now(),
        }
    }

    /// 本机设备标识。
    pub const LOCAL_ID: &'static str = "local";

    /// 内存占用百分比；总量为 0 时返回 `None`。
    pub fn memory_percent(&self) -> Option<f32> {
        (self.memory_total > 0).then(|| {
            self.memory_used.min(self.memory_total) as f32 / self.memory_total as f32 * 100.0
        })
    }

    /// 系统盘（首个固定分区）剩余百分比；无分区时返回 `None`。
    pub fn disk_free_percent(&self) -> Option<f32> {
        let partition = self.disks.first()?;
        (partition.total > 0)
            .then(|| partition.free.min(partition.total) as f32 / partition.total as f32 * 100.0)
    }
}

/// 设备采集器：本期只有本机实现，远程预留。
#[allow(dead_code)]
pub trait DeviceRegistry {
    /// 设备显示名。
    fn name(&self) -> &str;
    /// 采集一次；失败字段降级，不返回错误。
    fn sample(&mut self) -> DeviceSample;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::sources::performance::BatterySample;

    #[test]
    fn memory_percent_handles_zero_total() {
        let mut sample = DeviceSample::default();
        assert_eq!(sample.memory_percent(), None);
        sample.memory_total = 10_000;
        sample.memory_used = 2_500;
        assert_eq!(sample.memory_percent(), Some(25.0));
        sample.memory_used = 20_000;
        assert_eq!(
            sample.memory_percent(),
            Some(100.0),
            "已用超过总量按 100% 收敛"
        );
    }

    #[test]
    fn disk_free_percent_uses_the_first_partition() {
        let mut sample = DeviceSample::default();
        assert_eq!(sample.disk_free_percent(), None, "无分区时不可用");
        sample.disks = vec![
            DiskPartition {
                drive: "C:".to_owned(),
                free: 250,
                total: 1_000,
            },
            DiskPartition {
                drive: "D:".to_owned(),
                free: 50,
                total: 100,
            },
        ];
        assert_eq!(sample.disk_free_percent(), Some(25.0));
        sample.disks[0].total = 0;
        assert_eq!(sample.disk_free_percent(), None);
    }

    #[test]
    fn local_device_id_is_stable() {
        assert_eq!(DeviceSample::LOCAL_ID, "local");
    }

    #[test]
    fn battery_sample_is_carried_through() {
        let sample = DeviceSample {
            battery: Some(BatterySample {
                percent: 77,
                charging: false,
            }),
            ..DeviceSample::default()
        };
        assert_eq!(sample.battery.map(|b| b.percent), Some(77));
    }
}
