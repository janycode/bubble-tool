//! 单实例：命名互斥体。
//!
//! 使用 `Local\` 命名空间（每个登录会话一个实例）。互斥体句柄故意持有到
//! 进程退出，由 `InstanceGuard::drop` 负责关闭；进程崩溃时系统也会释放。

use std::time::Duration;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, RegisterWindowMessageW,
    SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT,
};

use super::win_util::wide;

pub const MUTEX_NAME: &str = "Local\\BubbleTool.SingleInstance";
/// 诊断/并行冒烟用：环境变量改写互斥体名后缀，允许隔离的实例同时运行。
pub const INSTANCE_SUFFIX_ENV: &str = "BUBBLETOOL_INSTANCE_SUFFIX";
/// 托盘隐藏窗口的窗口类名。
pub const TRAY_CLASS_NAME: &str = "BubbleToolTray";
/// 二次启动投递的注册消息；两个进程通过同一字符串得到同一消息 ID。
pub const SHOW_SETTINGS_MESSAGE: &str = "BubbleTool.ShowSettings";
const ACTIVATE_ATTEMPTS: usize = 30;
const ACTIVATE_RETRY_DELAY: Duration = Duration::from_millis(100);
const SEND_TIMEOUT_MS: u32 = 1500;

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

/// 按后缀生成互斥体名；空后缀等同不设置。
pub fn mutex_name(suffix: Option<&str>) -> String {
    match suffix.map(str::trim).filter(|suffix| !suffix.is_empty()) {
        Some(suffix) => format!("{MUTEX_NAME}.{suffix}"),
        None => MUTEX_NAME.to_owned(),
    }
}

/// 当前进程应使用的互斥体名（默认即 [`MUTEX_NAME`]）。
pub fn current_mutex_name() -> String {
    mutex_name(std::env::var(INSTANCE_SUFFIX_ENV).ok().as_deref())
}

/// 注册消息 ID；同一字符串在所有进程中返回同一 ID，0 表示注册失败。
pub fn show_settings_message_id() -> u32 {
    let name = wide(SHOW_SETTINGS_MESSAGE);
    unsafe { RegisterWindowMessageW(PCWSTR(name.as_ptr())) }
}

fn find_tray_window() -> Option<HWND> {
    let class = wide(TRAY_CLASS_NAME);
    unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()).ok() }
}

fn send_show_settings(hwnd: HWND) -> bool {
    let message = show_settings_message_id();
    if message == 0 {
        return false;
    }
    let mut reply = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            message,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            SEND_TIMEOUT_MS,
            Some(&mut reply),
        )
    };
    sent.0 != 0 && reply == 1
}

/// 第二个进程调用：找到现有实例的托盘隐藏窗口，请求它显示设置窗口。
///
/// 首次安装/冷启动时托盘窗口可能还没建好，短暂重试；把前台激活权限交给
/// 已有进程，避免依赖模拟按键。
pub fn activate_existing() -> bool {
    for attempt in 0..ACTIVATE_ATTEMPTS {
        if let Some(hwnd) = find_tray_window() {
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            if pid != 0 {
                unsafe {
                    let _ = AllowSetForegroundWindow(pid);
                }
            }
            if send_show_settings(hwnd) {
                return true;
            }
        }
        if attempt + 1 < ACTIVATE_ATTEMPTS {
            std::thread::sleep(ACTIVATE_RETRY_DELAY);
        }
    }
    false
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
    fn mutex_name_suffix_isolates_parallel_smoke_instances() {
        assert_eq!(mutex_name(None), MUTEX_NAME);
        assert_eq!(mutex_name(Some("  ")), MUTEX_NAME, "空后缀等同不设置");
        assert_eq!(
            mutex_name(Some("smoke-1")),
            "Local\\BubbleTool.SingleInstance.smoke-1"
        );
    }

    #[test]
    fn registered_show_settings_message_id_is_stable() {
        let first = show_settings_message_id();
        assert_ne!(first, 0, "注册消息应能取得非零 ID");
        assert_eq!(first, show_settings_message_id());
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
