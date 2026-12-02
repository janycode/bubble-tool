//! 迷你条窗口的原生补丁（#25）。
//!
//! egui deferred viewport（winit）已经负责无边框、置顶与不进任务栏；这里在
//! 窗口创建后补两件事：
//! - `WS_EX_NOACTIVATE`：点击迷你条只打开预览，不把前台从用户应用抢走；
//! - 以物理像素定位（winit 的 viewport 位置按逻辑点换算，跨 DPI 有舍入误差）。
//!
//! 窗口标题固定为 [`MINIBAR_WINDOW_TITLE`]，通过 `FindWindowW` 找到；补丁在
//! 每次 viewport 回调里重申，避免 winit 在 DPI 变化时重写扩展样式。

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_TOPMOST,
    MA_NOACTIVATE, SWP_NOACTIVATE, WM_MOUSEACTIVATE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE,
};

use crate::platform::win::win_util::wide;
use crate::ui::bubble::layout::RectPx;
use crate::ui::minibar::MINIBAR_WINDOW_TITLE;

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

/// 迷你条窗口的原生桥：首次 attach 时查找并接管窗口，之后每帧重申样式与位置。
#[derive(Debug, Default)]
pub struct MiniBarWindow {
    hwnd: AtomicIsize,
    subclass_installed: AtomicBool,
}

impl MiniBarWindow {
    pub fn new() -> Self {
        Self::default()
    }

    /// 找到 eframe 创建的迷你条窗口并补样式、按物理像素置顶摆放；返回是否就绪。
    pub fn attach(&self, rect: RectPx) -> bool {
        let Some(hwnd) = self.handle() else {
            return false;
        };
        if !self.subclass_installed.load(Ordering::SeqCst) {
            // SAFETY: hwnd 是本进程的顶层窗口；子类化只拦截一个只读消息。
            let installed =
                unsafe { SetWindowSubclass(hwnd, Some(minibar_subclass_proc), SUBCLASS_ID, 0) };
            if installed.as_bool() {
                self.subclass_installed.store(true, Ordering::SeqCst);
            }
        }
        // SAFETY: hwnd 仍属于本进程；只调整扩展样式与位置，不改变可见性。
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let desired = (current | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0)
                & !WS_EX_APPWINDOW.0
                & !WS_EX_WINDOWEDGE.0;
            if desired != current {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired as isize);
            }
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_NOACTIVATE,
            );
        }
        true
    }

    /// 按固定标题查找窗口；找到后记住句柄，后续调用不再查找。
    fn handle(&self) -> Option<HWND> {
        let cached = self.hwnd.load(Ordering::SeqCst);
        if cached != 0 {
            return Some(HWND(cached as *mut _));
        }
        let title = wide(MINIBAR_WINDOW_TITLE);
        // SAFETY: 标题缓冲区以 NUL 结尾且生命周期覆盖调用。
        let found = unsafe { FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr())) };
        match found {
            Ok(hwnd) if !hwnd.is_invalid() => {
                self.hwnd.store(hwnd.0 as isize, Ordering::SeqCst);
                Some(hwnd)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_title_is_stable_and_unique_to_the_minibar() {
        assert_eq!(MINIBAR_WINDOW_TITLE, "BubbleTool-MiniBar");
        assert!(
            !MINIBAR_WINDOW_TITLE.contains(' '),
            "窗口标题用于 FindWindowW"
        );
    }
}
