//! 迷你条窗口的原生补丁（#25、#26）。
//!
//! egui deferred viewport（winit）已经负责无边框与不进任务栏；这里在
//! 窗口创建后补三件事：
//! - `WS_EX_NOACTIVATE`：点击迷你条只打开预览，不把前台从用户应用抢走；
//! - 以物理像素定位（winit 的 viewport 位置按逻辑点换算，跨 DPI 有舍入误差）；
//! - 嵌入任务栏：把窗口改成 `Shell_TrayWnd` 的 `WS_CHILD` 子窗口并按客户区
//!   坐标摆放，跟随任务栏显隐/自动隐藏/移动；失败时还原顶层窗口回落悬浮。
//!
//! 窗口标题为「前缀-序号」，通过 `FindWindowW` 找到（只在顶层阶段可找到，
//! 找到后缓存句柄）；补丁在每次 viewport 回调里重申，避免 winit 在 DPI
//! 变化时重写扩展样式。

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowLongPtrW, IsWindow, SetParent, SetWindowLongPtrW, SetWindowPos,
    GWL_EXSTYLE, GWL_STYLE, HWND_TOP, HWND_TOPMOST, MA_NOACTIVATE, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WM_MOUSEACTIVATE, WS_CHILD,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE, WS_POPUP,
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
    /// 嵌入任务栏失败；调用方应回落悬浮并提示用户。
    EmbedFailed(EmbedFallback),
}

/// 迷你条窗口的原生桥：首次 attach 时按标题查找并接管窗口，之后重申样式与位置。
#[derive(Debug)]
pub struct MiniBarWindow {
    /// UTF-16 窗口标题（每次 viewport 重建都带新序号，避免命中旧窗口）。
    title: Vec<u16>,
    hwnd: AtomicIsize,
    subclass_installed: AtomicBool,
    /// 当前嵌入的任务栏句柄；0 表示顶层窗口（悬浮）。
    parented_to: AtomicIsize,
}

impl MiniBarWindow {
    pub fn new(title: &str) -> Self {
        Self {
            title: wide(title),
            hwnd: AtomicIsize::new(0),
            subclass_installed: AtomicBool::new(false),
            parented_to: AtomicIsize::new(0),
        }
    }

    /// 按放置方式摆放窗口：悬浮用屏幕坐标，嵌入用任务栏客户区坐标。
    pub fn attach(&self, placement: &MiniBarPlacement) -> AttachOutcome {
        let Some(hwnd) = self.handle() else {
            return AttachOutcome::Pending;
        };
        self.install_subclass(hwnd);
        self.apply_extended_style(hwnd);
        match *placement {
            MiniBarPlacement::Floating(rect) => {
                if self.unparent(hwnd).is_err() {
                    return AttachOutcome::Pending;
                }
                // SAFETY: hwnd 仍属于本进程；只调整位置与大小，不改变可见性。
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
                    AttachOutcome::Ready
                } else {
                    AttachOutcome::Pending
                }
            }
            MiniBarPlacement::Embedded { taskbar, rect } => {
                let taskbar = HWND(taskbar as *mut _);
                // SAFETY: 只读校验句柄；任务栏属于 explorer 进程。
                if !unsafe { IsWindow(taskbar).as_bool() } {
                    return AttachOutcome::EmbedFailed(EmbedFallback::TaskbarUnavailable);
                }
                if let Err(reason) = self.embed(hwnd, taskbar) {
                    return AttachOutcome::EmbedFailed(reason);
                }
                // SAFETY: 子窗口坐标相对任务栏客户区；HWND_TOP 置于同级最上层。
                if unsafe {
                    SetWindowPos(
                        hwnd,
                        HWND_TOP,
                        rect.x,
                        rect.y,
                        rect.width,
                        rect.height,
                        SWP_NOACTIVATE,
                    )
                }
                .is_ok()
                {
                    AttachOutcome::Ready
                } else {
                    let _ = self.unparent(hwnd);
                    AttachOutcome::EmbedFailed(EmbedFallback::AttachFailed)
                }
            }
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

    /// 改成任务栏子窗口；`SetParent` 不自动改样式，需要自己去 `WS_POPUP` 加 `WS_CHILD`。
    fn embed(&self, hwnd: HWND, taskbar: HWND) -> Result<(), EmbedFallback> {
        if self.parented_to.load(Ordering::SeqCst) == taskbar.0 as isize && self.is_child(hwnd) {
            return Ok(());
        }
        if self.parented_to.load(Ordering::SeqCst) != 0 || self.is_child(hwnd) {
            self.unparent(hwnd)?;
        }
        // SAFETY: hwnd 仍属于本进程；样式位读写是幂等的。
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let desired = (style | WS_CHILD.0) & !WS_POPUP.0;
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_STYLE, desired as isize);
            // SetParent 要求父/子窗口的 DPI 感知一致；不一致会返回错误，由调用方回落。
            if let Err(error) = SetParent(hwnd, taskbar) {
                tracing::warn!(%error, "迷你条嵌入任务栏失败（SetParent）");
                SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
                return Err(EmbedFallback::AttachFailed);
            }
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        self.parented_to.store(taskbar.0 as isize, Ordering::SeqCst);
        Ok(())
    }

    /// 还原成顶层悬浮窗口；未嵌入时是空操作。
    fn unparent(&self, hwnd: HWND) -> Result<(), EmbedFallback> {
        if self.parented_to.load(Ordering::SeqCst) == 0 && !self.is_child(hwnd) {
            return Ok(());
        }
        // SAFETY: hwnd 仍属于本进程；只调整父子关系与样式。
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        unsafe {
            if let Err(error) = SetParent(hwnd, HWND::default()) {
                tracing::warn!(%error, "迷你条脱离任务栏失败（SetParent）");
                return Err(EmbedFallback::AttachFailed);
            }
            let desired = (style & !WS_CHILD.0) | WS_POPUP.0;
            SetWindowLongPtrW(hwnd, GWL_STYLE, desired as isize);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        self.parented_to.store(0, Ordering::SeqCst);
        Ok(())
    }

    fn is_child(&self, hwnd: HWND) -> bool {
        // SAFETY: hwnd 仍属于本进程；只读样式位。
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        style & WS_CHILD.0 != 0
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
