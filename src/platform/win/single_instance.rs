//! 单实例：命名互斥体。
//!
//! 使用 `Local\` 命名空间（每个登录会话一个实例）。互斥体句柄故意持有到
//! 进程退出，由 `InstanceGuard::drop` 负责关闭；进程崩溃时系统也会释放。

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;

use super::win_util::wide;

pub const MUTEX_NAME: &str = "Local\\BubbleTool.SingleInstance";

/// 持有命名互斥体；Drop 时关闭句柄。
pub struct InstanceGuard {
    handle: HANDLE,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// 尝试成为唯一实例。
///
/// - `Ok(Some(guard))`：当前进程是第一个实例，需持有 guard 直到退出；
/// - `Ok(None)`：已有实例在运行；
/// - `Err`：创建互斥体失败，调用方应记录后继续启动（避免把用户锁在门外）。
pub fn acquire(name: &str) -> windows::core::Result<Option<InstanceGuard>> {
    let name = wide(name);
    unsafe {
        let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr()))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            Ok(None)
        } else {
            Ok(Some(InstanceGuard { handle }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SERIAL: AtomicU64 = AtomicU64::new(0);

    fn unique_name(tag: &str) -> String {
        format!(
            "Local\\BubbleTool.Test.{tag}.{}.{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        )
    }

    #[test]
    fn mutex_name_is_stable_and_session_local() {
        assert_eq!(MUTEX_NAME, "Local\\BubbleTool.SingleInstance");
    }

    #[test]
    fn second_acquire_reports_already_running_until_first_is_dropped() {
        let name = unique_name("acquire");
        let first = acquire(&name).expect("创建互斥体").expect("首次应能持有");
        assert!(
            acquire(&name).expect("第二次创建互斥体").is_none(),
            "已有实例时应报告已运行"
        );
        drop(first);
        assert!(
            acquire(&name).expect("释放后创建互斥体").is_some(),
            "释放后应能重新持有"
        );
    }

    #[test]
    fn distinct_names_are_independent() {
        let a = acquire(&unique_name("a"))
            .expect("创建互斥体 a")
            .expect("名称 a 应可持有");
        let b = acquire(&unique_name("b"))
            .expect("创建互斥体 b")
            .expect("名称 b 应可持有");
        drop(a);
        drop(b);
    }
}
