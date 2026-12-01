//! 气泡窗口的原生补丁。
//!
//! egui viewport（winit）已经负责透明、无边框、置顶与不进任务栏；这里在窗口
//! 创建后补三件事：
//! - `WS_EX_NOACTIVATE` + `WM_MOUSEACTIVATE → MA_NOACTIVATE`：点击气泡不抢前台；
//! - 子类化 `WM_NCHITTEST`：卡片区域返回 `HTCLIENT`，阴影留白返回 `HTTRANSPARENT`，
//!   让点击穿透到下层应用；
//! - 用物理像素精确摆放窗口（winit 的 viewport 位置按逻辑点换算，跨 DPI 有舍入误差）。
//!
//! 公开给 UI 的只有 [`BubbleWindow`]；命中矩形按 HWND 存在进程级注册表里，
//! 子类化回调只读它，避免与 winit 自己的 `GWLP_USERDATA` 冲突。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use tracing::{debug, warn};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmEnableBlurBehindWindow, DwmExtendFrameIntoClientArea, DWM_BB_BLURREGION, DWM_BB_ENABLE,
    DWM_BLURBEHIND,
};
use windows::Win32::Graphics::Gdi::{ClientToScreen, CreateRectRgn, DeleteObject};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetCursorPos, GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GWL_EXSTYLE, GWL_STYLE, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, MA_NOACTIVATE, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE, WM_MOUSEACTIVATE, WM_NCDESTROY,
    WM_NCHITTEST, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

use crate::platform::win::screen;
use crate::platform::win::win_util::wide;
use crate::ui::bubble::layout::{Placement, RectPx, WorkAreaPx};

const SUBCLASS_ID: usize = 0x4255_4242; // "BUBB"

fn hit_rects() -> &'static Mutex<HashMap<isize, RectPx>> {
    static HIT_RECTS: OnceLock<Mutex<HashMap<isize, RectPx>>> = OnceLock::new();
    HIT_RECTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn store_hit_rect(hwnd: HWND, rect: RectPx) {
    if let Ok(mut map) = hit_rects().lock() {
        map.insert(hwnd.0 as isize, rect);
    }
}

fn forget_hit_rect(hwnd: HWND) {
    if let Ok(mut map) = hit_rects().lock() {
        map.remove(&(hwnd.0 as isize));
    }
}

fn hit_rect_for(hwnd: HWND) -> Option<RectPx> {
    hit_rects()
        .lock()
        .ok()
        .and_then(|map| map.get(&(hwnd.0 as isize)).copied())
}

/// 从 `WM_NCHITTEST` 的 lParam 取出屏幕坐标（低 16 位 x、高 16 位 y，带符号扩展）。
fn decode_hit_test_coords(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xffff) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32;
    (x, y)
}

unsafe extern "system" fn bubble_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => {
            if let Some(hit) = hit_rect_for(hwnd) {
                // lParam 是屏幕坐标；命中矩形是客户区坐标，需换算客户区原点。
                let mut origin = POINT::default();
                if ClientToScreen(hwnd, &mut origin).as_bool() {
                    let (screen_x, screen_y) = decode_hit_test_coords(lparam);
                    let (x, y) = (screen_x - origin.x, screen_y - origin.y);
                    if !hit.contains(x, y) {
                        // 阴影留白：交给下层窗口（跨进程直接穿透）。
                        return LRESULT(HTTRANSPARENT as isize);
                    }
                    return LRESULT(HTCLIENT as isize);
                }
            }
        }
        WM_MOUSEACTIVATE => {
            // 双保险：即使样式位被 winit 重写，也不要激活。
            return LRESULT(MA_NOACTIVATE as isize);
        }
        WM_NCDESTROY => {
            forget_hit_rect(hwnd);
        }
        _ => {}
    }
    // SAFETY: 由 Windows 在子类化窗口的消息处理中调用，句柄与消息参数均有效。
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// 打开逐像素 alpha 合成（空区域 blur-behind + DWM 整窗玻璃），GL 画布的 alpha 才会生效。
unsafe fn enable_alpha_composition(hwnd: HWND) {
    unsafe {
        let region = CreateRectRgn(0, 0, -1, -1);
        if !region.is_invalid() {
            let blur = DWM_BLURBEHIND {
                dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
                fEnable: true.into(),
                hRgnBlur: region,
                ..Default::default()
            };
            let _ = DwmEnableBlurBehindWindow(hwnd, &blur);
            let _ = DeleteObject(region);
        }
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
}

/// 给窗口补上无激活、工具窗口样式，并以物理像素置顶摆放。
unsafe fn apply_style(hwnd: HWND, placement: Option<&Placement>, frame_changed: bool) {
    unsafe {
        // 去掉 winit 保留的标题栏/厚边框：否则客户区比窗口小，定位与命中都会偏。
        let current_style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let chrome =
            WS_CAPTION.0 | WS_THICKFRAME.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0;
        let desired_style = (current_style | WS_POPUP.0) & !chrome;
        if desired_style != current_style {
            SetWindowLongPtrW(hwnd, GWL_STYLE, desired_style as isize);
        }

        let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let desired = (current | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0)
            & !WS_EX_APPWINDOW.0
            & !WS_EX_WINDOWEDGE.0;
        if desired != current {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired as isize);
        }

        if let Some(placement) = placement {
            let mut position_flags = SWP_NOACTIVATE;
            if frame_changed {
                position_flags |= SWP_FRAMECHANGED;
            } else {
                position_flags |= SWP_NOMOVE | SWP_NOSIZE;
            }
            if let Err(error) = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                placement.window.x,
                placement.window.y,
                placement.window.width,
                placement.window.height,
                position_flags,
            ) {
                warn!(%error, "气泡窗口定位失败");
            }
        }
    }
}

/// 单条气泡对应的原生窗口桥。
///
/// 窗口由 eframe 创建，UI 侧通过唯一标题找到它；找到后补样式并安装子类化回调。
#[derive(Debug)]
pub struct BubbleWindow {
    title: String,
    wide_title: Vec<u16>,
    hwnd: isize,
    work_area: Option<WorkAreaPx>,
    placement: Option<Placement>,
    hit: Option<RectPx>,
}

impl BubbleWindow {
    pub fn new(serial: u64) -> Self {
        // 标题只用于 FindWindowW，不会展示在任务栏/Alt-Tab。
        let title = format!("BubbleTool-Bubble-{serial}");
        debug!(title, "创建气泡窗口桥");
        Self {
            wide_title: wide(&title),
            title,
            hwnd: 0,
            work_area: None,
            placement: None,
            hit: None,
        }
    }

    /// viewport 的标题，用于 `ViewportBuilder::with_title` 与窗口查找。
    pub fn title(&self) -> &str {
        &self.title
    }

    fn handle(&self) -> Option<HWND> {
        (self.hwnd != 0).then_some(HWND(self.hwnd as *mut _))
    }

    /// 是否已找到并接管气泡窗口。
    pub fn attached(&self) -> bool {
        self.hwnd != 0
    }

    /// 主屏工作区；首次查询后缓存。
    pub fn work_area(&mut self) -> WorkAreaPx {
        *self.work_area.get_or_insert_with(screen::primary_work_area)
    }

    /// 找到窗口后补样式并按 `placement` 摆放到物理像素位置；返回是否已就绪。
    pub fn attach(&mut self, placement: &Placement) -> bool {
        if self.hwnd == 0 {
            // SAFETY: 标题缓冲区以 NUL 结尾且生命周期覆盖调用。
            let found = unsafe { FindWindowW(PCWSTR::null(), PCWSTR(self.wide_title.as_ptr())) };
            match found {
                Ok(hwnd) if !hwnd.is_invalid() => {
                    self.hwnd = hwnd.0 as isize;
                    // SAFETY: hwnd 是刚查找到的有效顶层窗口。
                    unsafe {
                        let installed =
                            SetWindowSubclass(hwnd, Some(bubble_subclass_proc), SUBCLASS_ID, 0);
                        if !installed.as_bool() {
                            warn!("气泡窗口子类化失败，阴影留白仍会拦截鼠标");
                        }
                        enable_alpha_composition(hwnd);
                    }
                    debug!(hwnd = ?hwnd, "已找到气泡窗口");
                }
                _ => return false,
            }
        }

        let Some(hwnd) = self.handle() else {
            return false;
        };
        let needs_place = self.placement != Some(*placement);
        // SAFETY: hwnd 属于本进程、由 eframe 创建且仍然存活。
        unsafe {
            apply_style(hwnd, needs_place.then_some(placement), needs_place);
            if needs_place {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            } else {
                // 每帧兜底：winit 在显示/属性变化时可能重写扩展样式。
                apply_style(hwnd, None, false);
            }
        }
        if needs_place {
            self.placement = Some(*placement);
        }
        true
    }

    /// 更新命中矩形（窗口内物理像素坐标）。
    pub fn set_hit_rect(&mut self, rect: RectPx) {
        if self.hit == Some(rect) {
            return;
        }
        if let Some(hwnd) = self.handle() {
            store_hit_rect(hwnd, rect);
            self.hit = Some(rect);
        }
    }

    /// 用系统光标位置判断是否悬停在给定矩形（客户区物理像素）内。
    ///
    /// 无激活窗口可能收不到鼠标离开事件，原生轮询更可靠；窗口未就绪时返回 false。
    pub fn cursor_in_rect(&self, rect: RectPx) -> bool {
        let Some(hwnd) = self.handle() else {
            return false;
        };
        // SAFETY: hwnd 仍属于本进程；两个查询都不改变窗口状态。
        unsafe {
            let mut cursor = POINT::default();
            if GetCursorPos(&mut cursor).is_err() {
                return false;
            }
            let mut origin = POINT::default();
            if !ClientToScreen(hwnd, &mut origin).as_bool() {
                return false;
            }
            rect.contains(cursor.x - origin.x, cursor.y - origin.y)
        }
    }

    /// 隐藏窗口（退场动画结束后调用）。
    pub fn hide(&mut self) {
        if let Some(hwnd) = self.handle() {
            // SAFETY: 句柄仍指向本进程的窗口。
            unsafe {
                let _ = ShowWindow(hwnd, windows::Win32::UI::WindowsAndMessaging::SW_HIDE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_negative_hit_test_coordinates() {
        // x = -5, y = 10 → 低 16 位 0xFFFB，高 16 位 0x000A。
        let lparam = LPARAM((0x000A_FFFBi64) as isize);
        assert_eq!(decode_hit_test_coords(lparam), (-5, 10));
    }

    #[test]
    fn decodes_positive_hit_test_coordinates() {
        let lparam = LPARAM(((120i64 << 16) | 340) as isize);
        assert_eq!(decode_hit_test_coords(lparam), (340, 120));
    }

    #[test]
    fn bubble_window_titles_are_unique_per_serial() {
        let first = BubbleWindow::new(1);
        let second = BubbleWindow::new(2);
        assert_ne!(first.title(), second.title());
        assert!(first.title().starts_with("BubbleTool-Bubble-"));
    }

    #[test]
    fn work_area_is_sane_on_the_current_desktop() {
        let mut window = BubbleWindow::new(99);
        let work = window.work_area();
        assert!(work.right > work.left, "{work:?}");
        assert!(work.bottom > work.top, "{work:?}");
        assert_eq!(work, window.work_area(), "工作区应缓存");
    }
}
