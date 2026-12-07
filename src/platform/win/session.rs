//! 锁屏与全屏检测（plan.md §2.3、§2.4）。
//!
//! app 每帧调用 [`detect`] 得到 [`EnvironmentState`]，叠加到手动暂停与计划时段
//! 之上（见 `core::dnd`）：
//! - 锁屏：`OpenInputDesktop`/`CloseDesktop` 失败即交互桌面不可用；
//! - 全屏：前台窗口矩形覆盖其所在显示器、且不是 `WS_MAXIMIZE` 最大化窗口，
//!   排除桌面/Shell 类窗口与自身进程窗口。
//!
//! 用显示器矩形而不是工作区：最大化窗口恰好覆盖工作区（任务栏预留区除外），
//! 但用户仍在普通桌面使用程序，气泡也可见，不应按全屏静默；任务栏自动隐藏时
//! 再叠加 `WS_MAXIMIZE` 排除。查询失败一律按「未锁定/不全屏」处理并记 debug
//! 日志，避免一次 API 抖动造成误静默。

use tracing::debug;
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, OpenInputDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS,
    DESKTOP_READOBJECTS, DESKTOP_SWITCHDESKTOP,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUERY_USER_NOTIFICATION_STATE, QUNS_BUSY, QUNS_PRESENTATION_MODE,
    QUNS_QUIET_TIME, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, GA_ROOT, GWL_STYLE, WS_MAXIMIZE,
};

use crate::core::dnd::EnvironmentState;

/// 桌面/Shell 窗口类名：这些窗口铺满屏幕也不代表用户在全屏使用程序。
const SHELL_CLASS_NAMES: &[&str] = &[
    "#32769",
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "ForegroundStaging",
    "MultitaskingViewFrame",
    "TaskSwitcherWnd",
    "TaskSwitcherOverlayWnd",
    "TaskListThumbnailWnd",
    "XamlExplorerHostIslandWindow",
];

/// 系统界面宿主进程：锁屏、输入面板、开始菜单、搜索等持有的 `CoreWindow`
/// 与 UWP 应用同名（`Windows.UI.Core.CoreWindow`）且可能铺满显示器，
/// 但它们不是「用户在全屏使用程序」，误判会静默掉全部通知。
const SYSTEM_SURFACE_PROCESSES: &[&str] = &[
    "lockapp.exe",
    "textinputhost.exe",
    "searchhost.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "shellhost.exe",
    "widgets.exe",
    "widgetservice.exe",
];

/// 物理像素矩形（窗口或显示器）。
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

/// 窗口矩形是否完整覆盖目标区域（含边界）。
pub fn covers_area(window: PixelRect, area: PixelRect) -> bool {
    if area.right <= area.left || area.bottom <= area.top {
        return false;
    }
    window.left <= area.left
        && window.top <= area.top
        && window.right >= area.right
        && window.bottom >= area.bottom
}

/// 是否最大化窗口样式（任务栏自动隐藏时最大化窗口也会铺满整块显示器）。
pub fn is_maximized_style(style: u32) -> bool {
    style & WS_MAXIMIZE.0 != 0
}

/// 全屏判定：覆盖整块显示器且不是最大化窗口。
///
/// 最大化窗口在任务栏可见时只覆盖工作区；任务栏自动隐藏时会铺满显示器，
/// 用 `WS_MAXIMIZE` 样式排除。真正的全屏（F11、视频、游戏）通常是无边框
/// 覆盖显示器的普通窗口。
pub fn is_fullscreen_window(window: PixelRect, monitor: PixelRect, style: u32) -> bool {
    !is_maximized_style(style) && covers_area(window, monitor)
}

/// 是否桌面/Shell 窗口类名（大小写不敏感）。
pub fn is_shell_class(class: &str) -> bool {
    SHELL_CLASS_NAMES
        .iter()
        .any(|known| class.eq_ignore_ascii_case(known))
}

/// 进程映像文件名是否属于系统界面宿主（锁屏、输入面板、开始菜单等）。
pub fn is_system_surface_image(image: &str) -> bool {
    SYSTEM_SURFACE_PROCESSES.contains(&image.to_ascii_lowercase().as_str())
}

/// 窗口是否属于系统界面宿主进程（锁屏、输入面板、开始菜单等）。
///
/// 这些进程的窗口类名与 UWP 应用相同，单看类名会误判成「全屏程序」；
/// 查询失败（受保护进程等）时返回 `false`，让全屏判定照常进行。
pub fn is_system_surface_process(hwnd: HWND) -> bool {
    fn process_image(hwnd: HWND) -> Option<String> {
        let mut process_id = 0u32;
        // SAFETY: 输出指针指向栈上变量；句柄来自前台窗口查询。
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut process_id));
            if process_id == 0 {
                return None;
            }
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id).ok()?;
            let mut buffer = [0u16; 260];
            let mut size = buffer.len() as u32;
            let result = QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_FORMAT(0),
                PWSTR(buffer.as_mut_ptr()),
                &mut size,
            );
            let _ = CloseHandle(handle);
            if result.is_err() {
                return None;
            }
            let path = String::from_utf16_lossy(&buffer[..size as usize]);
            path.rsplit(['\\', '/']).next().map(str::to_ascii_lowercase)
        }
    }

    process_image(hwnd).is_some_and(|image| is_system_surface_image(&image))
}

/// 专注助手/演示模式等系统免打扰状态按「全屏类静默」处理（plan.md §2.3）：
/// 普通通知静默、紧急改走系统通知通道。`SHQueryUserNotificationState` 是
/// 最佳努力探测，失败或返回值不明确时按未静默处理。
pub fn notification_state_is_quiet(state: QUERY_USER_NOTIFICATION_STATE) -> bool {
    matches!(
        state,
        QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE | QUNS_QUIET_TIME
    )
}

fn quiet_notification_state() -> bool {
    // SAFETY: 只查询当前会话的 Shell 通知状态，无外部副作用。
    unsafe {
        SHQueryUserNotificationState()
            .map(notification_state_is_quiet)
            .unwrap_or(false)
    }
}

/// 检测当前锁屏与全屏状态；`own` 为应用自身窗口，用于排除自身。
///
/// 锁屏以交互桌面不可用为准；全屏的其余查询失败按「不全屏」处理，
/// 只在 debug 日志里留痕。专注助手/演示模式并入全屏类规则。
pub fn detect(own: Option<HWND>) -> EnvironmentState {
    let fullscreen_app = is_fullscreen(own);
    EnvironmentState {
        locked: is_locked(),
        fullscreen: fullscreen_app || quiet_notification_state(),
        fullscreen_app,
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
        if is_system_surface_process(hwnd) {
            debug!(%class, "前台窗口属于系统界面宿主，按非全屏处理");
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
            debug!(%class, "读取显示器矩形失败，按非全屏处理");
            return false;
        }
        // GetWindowLongW 失败返回 0，按「非最大化」处理；矩形覆盖判定仍会兜底。
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        is_fullscreen_window(
            PixelRect::from_rect(rect),
            PixelRect::from_rect(info.rcMonitor),
            style,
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
    use windows::Win32::UI::Shell::{QUNS_ACCEPTS_NOTIFICATIONS, QUNS_NOT_PRESENT};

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
        let monitor = rect(0, 0, 1920, 1080);
        assert!(covers_area(monitor, monitor));
        assert!(is_fullscreen_window(monitor, monitor, 0x8000_0000));
    }

    #[test]
    fn overscan_on_every_side_still_covers_the_monitor() {
        let monitor = rect(0, 0, 1920, 1080);
        assert!(covers_area(rect(-8, -8, 1928, 1088), monitor));
        assert!(covers_area(rect(-1920, 0, 3840, 1080), monitor));
    }

    #[test]
    fn partial_cover_is_not_fullscreen() {
        let monitor = rect(0, 0, 1920, 1080);
        assert!(
            !covers_area(rect(0, 0, 1920, 1079), monitor),
            "底部差一像素"
        );
        assert!(
            !covers_area(rect(1, 0, 1920, 1080), monitor),
            "左侧差一像素"
        );
        assert!(!covers_area(rect(0, 30, 1920, 1080), monitor), "顶部下移");
        assert!(!covers_area(rect(0, 0, 1280, 1080), monitor), "宽度不足");
    }

    #[test]
    fn maximized_window_is_not_fullscreen() {
        let monitor = rect(0, 0, 1920, 1080);
        // 任务栏可见时最大化窗口只覆盖工作区，仍按普通窗口处理。
        let work = rect(0, 0, 1920, 1040);
        assert!(!is_fullscreen_window(work, monitor, WS_MAXIMIZE.0));
        // 任务栏自动隐藏时最大化窗口铺满显示器，仍靠 WS_MAXIMIZE 排除。
        assert!(!is_fullscreen_window(monitor, monitor, WS_MAXIMIZE.0));
        assert!(is_maximized_style(0x17CF_0000), "真实最大化窗口样式");
        assert!(!is_maximized_style(0x8000_0000), "普通可见窗口不会命中");
    }

    #[test]
    fn window_on_a_secondary_monitor_covers_that_monitor() {
        let secondary = rect(-1920, 0, 0, 1080);
        assert!(covers_area(rect(-1920, 0, 0, 1080), secondary));
        assert!(!covers_area(rect(0, 0, 1920, 1080), secondary));
    }

    #[test]
    fn invalid_area_is_never_covered() {
        let empty = rect(100, 100, 100, 100);
        assert!(!covers_area(rect(0, 0, 1920, 1080), empty));
        assert!(!covers_area(rect(0, 0, 1920, 1080), rect(0, 0, 0, 1080)));
    }

    #[test]
    fn shell_window_classes_are_excluded() {
        for class in [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "NotifyIconOverflowWindow",
            "TaskListThumbnailWnd",
            "XamlExplorerHostIslandWindow",
            "#32769",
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
    fn system_surface_process_images_are_excluded() {
        for image in [
            "LockApp.exe",
            "TextInputHost.exe",
            "SearchHost.exe",
            "StartMenuExperienceHost.exe",
            "ShellExperienceHost.exe",
            "lockapp.EXE",
        ] {
            assert!(
                is_system_surface_image(image),
                "{image} 是系统界面宿主，应排除"
            );
        }
        for image in [
            "explorer.exe",
            "chrome.exe",
            "BubbleTool.exe",
            "idea64.exe",
            "winword.exe",
            "TextInputHostx.exe",
        ] {
            assert!(!is_system_surface_image(image), "{image} 不应被排除");
        }
    }

    #[test]
    fn notification_quiet_states_map_to_fullscreen_rules() {
        for quiet in [
            QUNS_BUSY,
            QUNS_RUNNING_D3D_FULL_SCREEN,
            QUNS_PRESENTATION_MODE,
            QUNS_QUIET_TIME,
        ] {
            assert!(notification_state_is_quiet(quiet), "{quiet:?}");
        }
        assert!(!notification_state_is_quiet(QUNS_ACCEPTS_NOTIFICATIONS));
        assert!(!notification_state_is_quiet(QUNS_NOT_PRESENT));
    }

    #[test]
    fn detect_returns_without_panicking() {
        // 交互桌面下只是只读查询；锁屏/全屏本体是手工验证项。
        let state = detect(None);
        let _ = state;
    }
}
