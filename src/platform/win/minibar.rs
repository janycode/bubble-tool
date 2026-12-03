//! 迷你条窗口的原生补丁（#25、#26）。
//!
//! egui deferred viewport（winit）已经负责无边框与不进任务栏；这里在
//! 窗口创建后补三件事：
//! - `WS_EX_NOACTIVATE`：点击迷你条只打开预览，不把前台从用户应用抢走；
//! - 以物理像素定位（winit 的 viewport 位置按逻辑点换算，跨 DPI 有舍入误差）；
//! - 覆盖任务栏：Win11 任务栏的 XAML 内容层会盖住 `Shell_TrayWnd` 的子窗口，
//!   因此改用顶层置顶窗口浮在任务栏空白区上（与 TrafficMonitor 同款），
//!   通过 `GWLP_HWNDPARENT` 关联任务栏；任务栏缩回/全屏应用时隐藏。
//!
//! 窗口标题为「前缀-序号」，通过 `FindWindowW` 找到（只在顶层阶段可找到，
//! 找到后缓存句柄）；补丁在每次 viewport 回调里重申，避免 winit 在 DPI
//! 变化时重写扩展样式。

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowLongPtrW, IsWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GWLP_HWNDPARENT, GWL_EXSTYLE, GWL_STYLE, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_MOUSEACTIVATE, WS_CHILD, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE, WS_POPUP,
};

use crate::platform::win::win_util::wide;
use crate::ui::minibar::{EmbedFallback, MiniBarPlacement};

const SUBCLASS_ID: usize = 0x4D42_4152; // "MBAR"

/// 无激活双保险：即使样式位被 winit 重写，点击也不激活窗口。
unsafe extern "system" fn minibar_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    // SAFETY: 由 Windows 在子类化窗口的消息处理中调用，句柄与消息参数均有效。
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// 一帧摆放后的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachOutcome {
    /// 原生窗口尚未创建或暂不可用；下一帧重试。
    Pending,
    /// 已应用样式并完成摆放。
    Ready,
    /// 嵌入任务栏失败；调用方应回退悬浮并提示用户。
    EmbedFailed(EmbedFallback),
}

/// 迷你条窗口的原生桥：首次 attach 时按标题查找并接管窗口，之后重申样式与位置。
#[derive(Debug)]
pub struct MiniBarWindow {
    /// UTF-16 窗口标题（每次 viewport 重建都带新序号，避免命中旧窗口）。
    title: Vec<u16>,
    hwnd: AtomicIsize,
    subclass_installed: AtomicBool,
}

impl MiniBarWindow {
    pub fn new(title: &str) -> Self {
        Self {
            title: wide(title),
            hwnd: AtomicIsize::new(0),
            subclass_installed: AtomicBool::new(false),
        }
    }

    /// 按放置方式摆放窗口：悬浮/覆盖用屏幕坐标，隐藏则收起窗口。
    pub fn attach(&self, placement: &MiniBarPlacement) -> AttachOutcome {
        let Some(hwnd) = self.handle() else {
            return AttachOutcome::Pending;
        };
        self.install_subclass(hwnd);
        self.apply_extended_style(hwnd);
        match *placement {
            MiniBarPlacement::Floating(rect) => {
                self.set_owner(hwnd, None);
                self.place(hwnd, rect)
            }
            MiniBarPlacement::Embedded { taskbar, rect } => {
                let taskbar = HWND(taskbar as *mut _);
                // SAFETY: 只读校验句柄；任务栏属于 explorer 进程。
                if !unsafe { IsWindow(taskbar) }.as_bool() {
                    return AttachOutcome::EmbedFailed(EmbedFallback::TaskbarUnavailable);
                }
                self.set_owner(hwnd, Some(taskbar));
                self.place(hwnd, rect)
            }
            MiniBarPlacement::Hidden => {
                // SAFETY: hwnd 属于本进程；隐藏不影响内容，恢复时重新显示。
                let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
                AttachOutcome::Ready
            }
        }
    }

    /// 置顶摆放并显示；失败时由调用方回退悬浮。
    fn place(&self, hwnd: HWND, rect: crate::ui::bubble::layout::RectPx) -> AttachOutcome {
        // 顶层 popup：清掉可能残留的 WS_CHILD（历史版本嵌入时设置过）。
        // SAFETY: 样式位读写是幂等的。
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let desired = (style & !WS_CHILD.0) | WS_POPUP.0;
        if desired != style {
            unsafe { SetWindowLongPtrW(hwnd, GWL_STYLE, desired as isize) };
        }
        // SAFETY: hwnd 仍属于本进程；HWND_TOPMOST 保证压在任务栏 XAML 内容之上。
        if unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_NOACTIVATE,
            )
        }
        .is_ok()
        {
            // SAFETY: 从隐藏恢复时重新显示，不激活。
            let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
            AttachOutcome::Ready
        } else {
            AttachOutcome::EmbedFailed(EmbedFallback::AttachFailed)
        }
    }

    /// 设置/清除 owner（任务栏句柄）：owned 窗口始终显示在 owner 之上。
    fn set_owner(&self, hwnd: HWND, owner: Option<HWND>) {
        let target = owner.map(|hwnd| hwnd.0 as isize).unwrap_or(0);
        // SAFETY: hwnd 属于本进程；只改 owner 关系。
        let current = unsafe { GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT) };
        if current != target {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, target) };
        }
    }

    /// 找到 eframe 创建的迷你条窗口；找到后记住句柄，后续调用不再查找。
    fn handle(&self) -> Option<HWND> {
        let cached = self.hwnd.load(Ordering::SeqCst);
        if cached != 0 {
            return Some(HWND(cached as *mut _));
        }
        // SAFETY: 标题缓冲区以 NUL 结尾且生命周期覆盖调用。
        let found = unsafe { FindWindowW(PCWSTR::null(), PCWSTR(self.title.as_ptr())) };
        match found {
            Ok(hwnd) if !hwnd.is_invalid() => {
                self.hwnd.store(hwnd.0 as isize, Ordering::SeqCst);
                Some(hwnd)
            }
            _ => None,
        }
    }

    fn install_subclass(&self, hwnd: HWND) {
        if self.subclass_installed.load(Ordering::SeqCst) {
            return;
        }
        // SAFETY: hwnd 是本进程的顶层窗口；子类化只拦截一个只读消息。
        let installed =
            unsafe { SetWindowSubclass(hwnd, Some(minibar_subclass_proc), SUBCLASS_ID, 0) };
        if installed.as_bool() {
            self.subclass_installed.store(true, Ordering::SeqCst);
        }
    }

    /// 无激活 + 工具窗口，不进任务栏；每次 attach 重申，防止 winit 重写。
    fn apply_extended_style(&self, hwnd: HWND) {
        // SAFETY: hwnd 仍属于本进程；只调整扩展样式，不改变可见性。
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let desired = (current | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0)
                & !WS_EX_APPWINDOW.0
                & !WS_EX_WINDOWEDGE.0;
            if desired != current {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired as isize);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::minibar::{window_title, MINIBAR_WINDOW_TITLE};

    #[test]
    fn window_titles_are_unique_per_viewport_instance() {
        let first = window_title(1);
        let second = window_title(2);
        assert!(first.starts_with(MINIBAR_WINDOW_TITLE));
        assert_ne!(first, second, "标题必须唯一，FindWindowW 才能命中新窗口");
        assert!(!first.contains(' '), "窗口标题用于 FindWindowW");
    }
}
