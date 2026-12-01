//! 本地时钟采样：一次性取得 Unix 秒与本地墙钟，供免打扰判定使用。
//!
//! `GetLocalTime` 返回本地时间，`SystemTime` 返回 UTC 秒；两者在同一帧内读取，
//! 秒级误差不影响分钟粒度的判定。

use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::core::dnd::LocalClock;

/// 当前本地时钟；系统时间早于 Unix 纪元时钳到 0。
pub fn now() -> LocalClock {
    let epoch_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0);
    let local = unsafe { GetLocalTime() };
    LocalClock::new(
        epoch_secs,
        local.wHour * 60 + local.wMinute,
        local.wSecond as u8,
    )
}
