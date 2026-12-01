//! 锁屏与全屏检测（plan.md §2.3、§2.4）。
//!
//! app 每帧调用 [`detect`] 得到 [`EnvironmentState`]，叠加到手动暂停与计划时段
//! 之上（见 `core::dnd`）：
//! - 锁屏：`OpenInputDesktop`/`CloseDesktop` 失败即交互桌面不可用；
//! - 全屏：前台窗口矩形覆盖其所在显示器工作区，排除桌面/Shell 类窗口与
//!   自身进程窗口。
//!
//! 查询失败一律按「未锁定/不全屏」处理并记 debug 日志，避免一次 API 抖动
//! 造成误静默；纯矩形与类名判定拆成可单测函数。

use tracing::debug;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, OpenInputDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS,
    DESKTOP_READOBJECTS, DESKTOP_SWITCHDESKTOP,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
    GA_ROOT,
};

use crate::core::dnd::EnvironmentState;

/// 桌面/Shell 窗口类名：这些窗口铺满屏幕也不代表用户在全屏使用程序。
const SHELL_CLASS_NAMES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "ForegroundStaging",
    "MultitaskingViewFrame",
    "TaskSwitcherWnd",
    "TaskSwitcherOverlayWnd",
    "XamlExplorerHostIslandWindow",
];

/// 物理像素矩形（窗口或显示器工作区）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PixelRect {
    fn from_rect(rect: RECT) -> Self {
        Self {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        }
    }
}

/// 窗口矩形是否完整覆盖工作区（含边界）。
///
/// 最大化窗口只覆盖工作区、不覆盖任务栏，按本项目的判定也算全屏：
/// 气泡会落在工作区内，被前台窗口完全遮挡，此时改走静默/系统通道更合适。
pub fn covers_work_area(window: PixelRect, work: PixelRect) -> bool {
    if work.right <= work.left || work.bottom <= work.top {
        return false;
    }
    window.left <= work.left
        && window.top <= work.top
        && window.right >= work.right
        && window.bottom >= work.bottom
}

/// 是否桌面/Shell 窗口类名（大小写不敏感）。
pub fn is_shell_class(class: &str) -> bool {
    SHELL_CLASS_NAMES
        .iter()
        .any(|known| class.eq_ignore_ascii_case(known))
}

/// 检测当前锁屏与全屏状态；`own` 为应用自身窗口，用于排除自身。
///
/// 任何查询失败都按「未锁定/不全屏」处理，只在 debug 日志里留痕。
pub fn detect(own: Option<HWND>) -> EnvironmentState {
    EnvironmentState {
        locked: is_locked(),
        fullscreen: is_fullscreen(own),
    }
}

/// 交互桌面是否不可用（锁屏、UAC 安全桌面等）。
fn is_locked() -> bool {
    let access = DESKTOP_ACCESS_FLAGS(DESKTOP_READOBJECTS.0 | DESKTOP_SWITCHDESKTOP.0);
    // SAFETY: OpenInputDesktop 只查询当前输入桌面；失败返回错误而不修改外部状态。
    unsafe {
        match OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, access) {
            Ok(desktop) => {
                if let Err(error) = CloseDesktop(desktop) {
                    debug!(%error, "关闭输入桌面句柄失败，按锁屏处理");
                    return true;
                }
                false
            }
            Err(error) => {
                debug!(%error, "无法打开输入桌面，按锁屏处理");
                true
            }
        }
    }
}

/// 前台窗口是否全屏。
fn is_fullscreen(own: Option<HWND>) -> bool {
    // SAFETY: 以下全部是只读查询；句柄只在本函数内使用。
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground.is_invalid() {
            debug!("没有前台窗口，按非全屏处理");
            return false;
        }
        let root = GetAncestor(foreground, GA_ROOT);
        let hwnd = if root.is_invalid() { foreground } else { root };
        if own.is_some_and(|own| own == hwnd) || is_current_process(hwnd) {
            return false;
        }

        let Some(class) = window_class(hwnd) else {
            debug!("读取前台窗口类名失败，按非全屏处理");
            return false;
        };
        if is_shell_class(&class) {
            return false;
        }

        let mut rect = RECT::default();
        if let Err(error) = GetWindowRect(hwnd, &mut rect) {
            debug!(%class, %error, "读取前台窗口矩形失败，按非全屏处理");
            return false;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if monitor.is_invalid() {
            debug!(%class, "前台窗口没有所属显示器，按非全屏处理");
            return false;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            debug!(%class, "读取显示器工作区失败，按非全屏处理");
            return false;
        }

        covers_work_area(
            PixelRect::from_rect(rect),
            PixelRect::from_rect(info.rcWork),
        )
    }
}

/// 前台窗口是否属于当前进程（设置窗口、气泡等自身窗口）。
fn is_current_process(hwnd: HWND) -> bool {
    let mut process_id = 0u32;
    // SAFETY: 输出指针指向栈上变量；窗口句柄来自前台查询。
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut process_id));
        process_id != 0 && process_id == GetCurrentProcessId()
    }
}

/// 读取窗口类名；失败返回 `None`。
fn window_class(hwnd: HWND) -> Option<String> {
    let mut buffer = [0u16; 256];
    // SAFETY: 缓冲区长度与传入的 nmaxcount 一致，GetClassNameW 只写入该范围。
    let len = unsafe { GetClassNameW(hwnd, &mut buffer) };
    if len <= 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buffer[..len as usize]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> PixelRect {
        PixelRect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn exact_cover_counts_as_fullscreen() {
        let work = rect(0, 0, 1920, 1040);
        assert!(covers_work_area(work, work));
    }

    #[test]
    fn overscan_on_every_side_still_covers_the_work_area() {
        let work = rect(0, 0, 1920, 1040);
        assert!(covers_work_area(rect(-8, -8, 1928, 1048), work));
        assert!(covers_work_area(rect(-1920, 0, 3840, 1080), work));
    }

    #[test]
    fn partial_cover_is_not_fullscreen() {
        let work = rect(0, 0, 1920, 1040);
        assert!(
            !covers_work_area(rect(0, 0, 1920, 1039), work),
            "底部差一像素"
        );
        assert!(
            !covers_work_area(rect(1, 0, 1920, 1040), work),
            "左侧差一像素"
        );
        assert!(!covers_work_area(rect(0, 30, 1920, 1040), work), "顶部下移");
        assert!(!covers_work_area(rect(0, 0, 1280, 1040), work), "宽度不足");
    }

    #[test]
    fn window_on_a_secondary_monitor_covers_that_work_area() {
        let secondary = rect(-1920, 0, 0, 1040);
        assert!(covers_work_area(rect(-1920, 0, 0, 1080), secondary));
        assert!(!covers_work_area(rect(0, 0, 1920, 1080), secondary));
    }

    #[test]
    fn invalid_work_area_is_never_covered() {
        let empty = rect(100, 100, 100, 100);
        assert!(!covers_work_area(rect(0, 0, 1920, 1080), empty));
        assert!(!covers_work_area(
            rect(0, 0, 1920, 1080),
            rect(0, 0, 0, 1080)
        ));
    }

    #[test]
    fn shell_window_classes_are_excluded() {
        for class in [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "NotifyIconOverflowWindow",
            "XamlExplorerHostIslandWindow",
        ] {
            assert!(is_shell_class(class), "{class}");
        }
        assert!(is_shell_class("shell_traywnd"), "大小写不敏感");
        for class in [
            "Chrome_WidgetWin_1",
            "ApplicationFrameWindow",
            "",
            "Progman2",
        ] {
            assert!(!is_shell_class(class), "{class}");
        }
    }

    #[test]
    fn detect_returns_without_panicking() {
        // 交互桌面下只是只读查询；锁屏/全屏本体是手工验证项。
        let state = detect(None);
        let _ = state;
    }
}
