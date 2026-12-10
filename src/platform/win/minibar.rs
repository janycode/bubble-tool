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
use std::sync::Mutex;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmEnableBlurBehindWindow, DwmExtendFrameIntoClientArea, DWM_BB_ENABLE, DWM_BLURBEHIND,
};
use windows::Win32::Graphics::Gdi::HRGN;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowLongPtrW, IsWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GWLP_HWNDPARENT, GWL_EXSTYLE, GWL_STYLE, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_MOUSEACTIVATE, WS_BORDER, WS_CAPTION, WS_CHILD, WS_DLGFRAME,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX,
    WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

use crate::ui::bubble::layout::RectPx;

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
    /// 本窗口是否已启用 DWM 背景穿透；窗口重建即新实例，需重新启用。
    transparent_enabled: AtomicBool,
    /// 上一次摆放的矩形；几何未变时跳过 `SetWindowPos`，避免惊动任务栏其他窗口。
    last_rect: Mutex<Option<RectPx>>,
    /// 窗口当前是否已显示；已显示时不再重复 `ShowWindow`。
    shown: AtomicBool,
}

impl MiniBarWindow {
    pub fn new(title: &str) -> Self {
        Self {
            title: wide(title),
            hwnd: AtomicIsize::new(0),
            subclass_installed: AtomicBool::new(false),
            transparent_enabled: AtomicBool::new(false),
            last_rect: Mutex::new(None),
            shown: AtomicBool::new(false),
        }
    }

    /// 按放置方式摆放窗口：悬浮/覆盖用屏幕坐标，隐藏则收起窗口。
    pub fn attach(&self, placement: &MiniBarPlacement) -> AttachOutcome {
        let Some(hwnd) = self.handle() else {
            return AttachOutcome::Pending;
        };
        self.install_subclass(hwnd);
        self.apply_window_style(hwnd);
        self.apply_extended_style(hwnd);
        self.enable_transparent_background(hwnd);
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
                self.shown.store(false, Ordering::SeqCst);
                *lock_rect(&self.last_rect) = None;
                AttachOutcome::Ready
            }
        }
    }

    /// 置顶摆放并显示；几何未变化时直接复用，不再调用 Win32 摆放接口。
    fn place(&self, hwnd: HWND, rect: RectPx) -> AttachOutcome {
        if !should_place(self.shown.load(Ordering::SeqCst), &self.last_rect, rect) {
            return AttachOutcome::Ready;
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
            self.shown.store(true, Ordering::SeqCst);
            *lock_rect(&self.last_rect) = Some(rect);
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

    /// 清除标题栏、边框与系统菜单按钮；每次 attach 重申，防止 winit 重写。
    fn apply_window_style(&self, hwnd: HWND) {
        // SAFETY: hwnd 仍属于本进程；只调整基础样式，不改变可见性。
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let desired = desired_window_style(current);
            if desired != current {
                SetWindowLongPtrW(hwnd, GWL_STYLE, desired as isize);
            }
        }
    }

    /// 启用 DWM 背景穿透：嵌入任务栏时去掉窗口底色，只保留迷你条文字。
    ///
    /// 窗口创建后默认由 DWM 填充不透明底色；仅启用模糊而不扩展边框，
    /// 四周边缘仍会残留底色，因此两项都要设置且只做一次。
    fn enable_transparent_background(&self, hwnd: HWND) {
        if self.transparent_enabled.swap(true, Ordering::SeqCst) {
            return;
        }
        let margins = frame_margins();
        // SAFETY: hwnd 属于本进程，margins 为栈上只读结构。
        let _ = unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) };
        let blur = blur_behind();
        // SAFETY: 同上；启用模糊穿透后 DWM 不再为窗口填充底色。
        let _ = unsafe { DwmEnableBlurBehindWindow(hwnd, &blur) };
    }
}

/// 客户区四边全部扩展：消除 DWM 边框残余底色。
fn frame_margins() -> MARGINS {
    MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    }
}

/// 启用整窗模糊穿透：不带区域限制，窗口内容由 egui 自行绘制。
fn blur_behind() -> DWM_BLURBEHIND {
    DWM_BLURBEHIND {
        dwFlags: DWM_BB_ENABLE,
        fEnable: BOOL(1),
        hRgnBlur: HRGN::default(),
        fTransitionOnMaximized: BOOL(0),
    }
}

/// 目标基础样式：只保留 popup 与裁剪样式，去掉标题栏、边框、系统菜单和缩放边框。
fn desired_window_style(current: u32) -> u32 {
    const DECOR: u32 = WS_CAPTION.0
        | WS_THICKFRAME.0
        | WS_SYSMENU.0
        | WS_MINIMIZEBOX.0
        | WS_MAXIMIZEBOX.0
        | WS_BORDER.0
        | WS_DLGFRAME.0;
    (current & !DECOR & !WS_CHILD.0) | WS_POPUP.0
}

/// 已显示且矩形未变时跳过摆放，避免每帧 `SetWindowPos` 惊动任务栏其他窗口。
fn should_place(shown: bool, last_rect: &Mutex<Option<RectPx>>, rect: RectPx) -> bool {
    if !shown {
        return true;
    }
    *lock_rect(last_rect) != Some(rect)
}

/// 读取矩形缓存；锁中毒时按已 PoisonError 处理，不 panic。
fn lock_rect(lock: &Mutex<Option<RectPx>>) -> std::sync::MutexGuard<'_, Option<RectPx>> {
    lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::minibar::{window_title, MINIBAR_WINDOW_TITLE};

    #[test]
    fn window_titles_are_unique_per_viewport_instance() {
        let first = window_title(1);
        let second = window_title(2);
        assert!(first.starts_with(MINIBAR_WINDOW_TITLE));
        assert_ne!(first, second, "标题必须唯一，FindWindowW 才能命中新窗口");
        assert!(!first.contains(' '), "窗口标题用于 FindWindowW");
    }

    /// 透明参数：四边全部扩展 + 启用整窗模糊，缺一项都会残留底色。
    #[test]
    fn transparent_frame_extends_all_edges_and_enables_blur() {
        let margins = frame_margins();
        assert_eq!(
            (
                margins.cxLeftWidth,
                margins.cxRightWidth,
                margins.cyTopHeight,
                margins.cyBottomHeight
            ),
            (-1, -1, -1, -1),
            "客户区四边都要扩展到窗口外"
        );
        let blur = blur_behind();
        let flags = blur.dwFlags;
        let enabled = blur.fEnable;
        assert_eq!(flags, DWM_BB_ENABLE);
        assert_eq!(enabled, BOOL(1));
        assert!(blur.hRgnBlur.0.is_null(), "不限定区域，整窗穿透");
    }

    /// 未找到窗口时应返回 Pending，由调用方下一帧重试。
    #[test]
    fn attach_reports_pending_before_the_window_exists() {
        let window = MiniBarWindow::new(&window_title(404));
        assert_eq!(
            window.attach(&MiniBarPlacement::Hidden),
            AttachOutcome::Pending,
            "句柄未就绪时不能继续样式补丁"
        );
    }

    /// 实测窗口样式 0x86CB0000 带标题栏与系统按钮，补丁后必须只留 popup 与裁剪位。
    #[test]
    fn window_style_strips_caption_border_and_system_boxes() {
        let desired = desired_window_style(0x86CB_0000);
        for bit in [
            WS_CAPTION.0,
            WS_THICKFRAME.0,
            WS_SYSMENU.0,
            WS_MINIMIZEBOX.0,
            WS_MAXIMIZEBOX.0,
            WS_BORDER.0,
            WS_DLGFRAME.0,
            WS_CHILD.0,
        ] {
            assert_eq!(desired & bit, 0, "装饰位 0x{bit:08X} 应被清除");
        }
        assert_ne!(desired & WS_POPUP.0, 0, "保留 popup 顶层样式");
        assert_eq!(
            desired & (0x0400_0000 | 0x0200_0000),
            0x0400_0000 | 0x0200_0000,
            "保留子窗口裁剪样式"
        );
    }

    #[test]
    fn place_is_skipped_only_when_shown_and_rect_unchanged() {
        let rect = RectPx {
            x: 1,
            y: 2,
            width: 3,
            height: 4,
        };
        let last = Mutex::new(None);
        assert!(should_place(false, &last, rect), "未显示时必须摆放");
        *lock_rect(&last) = Some(rect);
        assert!(!should_place(true, &last, rect), "已显示且矩形未变应跳过");
        assert!(should_place(false, &last, rect), "隐藏后再次显示需要摆放");
        let moved = RectPx { x: 9, ..rect };
        assert!(should_place(true, &last, moved), "矩形变化需要重新摆放");
    }
}
