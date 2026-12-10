//! 显示器工作区与 DPI 查询。
//!
//! 气泡的落点只取决于两块信息：目标显示器的工作区（物理像素、已排除任务栏）
//! 与该显示器的有效 DPI 缩放。工作区交给 `layout::place` 计算几何，缩放在
//! 绘制换算逻辑点时复用。

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN,
};

use crate::ui::bubble::layout::WorkAreaPx;

/// 气泡落点所在显示器：工作区（物理像素）与有效 DPI 缩放（1.0 = 96 DPI）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetDisplay {
    pub work: WorkAreaPx,
    pub scale: f32,
}

/// 选择气泡落点所在的显示器。
///
/// `follow_cursor` 关闭时固定主屏；开启时取系统光标最近的显示器，
/// `MONITOR_DEFAULTTONEAREST` 保证光标落在屏幕间隙等位置时也能归属到某块屏。
pub fn target_display(follow_cursor: bool) -> TargetDisplay {
    let (point, flags) = if follow_cursor {
        let mut point = POINT::default();
        // SAFETY: 只读取系统光标位置，失败时退回主屏。
        match unsafe { GetCursorPos(&mut point) } {
            Ok(()) => (point, MONITOR_DEFAULTTONEAREST),
            Err(_) => (POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY),
        }
    } else {
        (POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
    };

    // SAFETY: 参数是普通值；MonitorFromPoint 与 GetMonitorInfoW 都不修改外部状态。
    unsafe {
        let monitor = MonitorFromPoint(point, flags);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if monitor.is_invalid() || !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return TargetDisplay {
                work: WorkAreaPx {
                    left: 0,
                    top: 0,
                    right: GetSystemMetrics(SM_CXSCREEN),
                    bottom: GetSystemMetrics(SM_CYSCREEN),
                    taskbar: 0,
                },
                scale: 1.0,
            };
        }
        // 任务栏占用边缘的尺寸：四边取最大，作为气泡靠边时的安全距离。
        let taskbar = (info.rcMonitor.bottom - info.rcWork.bottom)
            .max(info.rcWork.top - info.rcMonitor.top)
            .max(info.rcWork.left - info.rcMonitor.left)
            .max(info.rcMonitor.right - info.rcWork.right)
            .max(0);
        TargetDisplay {
            work: WorkAreaPx {
                left: info.rcWork.left,
                top: info.rcWork.top,
                right: info.rcWork.right,
                bottom: info.rcWork.bottom,
                taskbar,
            },
            scale: monitor_scale(monitor),
        }
    }
}

/// 显示器有效 DPI 缩放；查询失败（如 8.1 以前的非 DPI 感知环境）退回 1.0。
///
/// # Safety
///
/// `monitor` 必须是来自 `MonitorFromPoint`/`MonitorFromWindow` 的有效句柄。
unsafe fn monitor_scale(monitor: windows::Win32::Graphics::Gdi::HMONITOR) -> f32 {
    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    // SAFETY: monitor 由调用方保证有效；两个输出指针都指向栈上变量。
    match unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } {
        Ok(()) => scale_from_dpi(dpi_x),
        Err(_) => 1.0,
    }
}

/// DPI → 缩放比例；0 视为无效，退回 1.0。
fn scale_from_dpi(dpi: u32) -> f32 {
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_dpi_to_scale() {
        assert_eq!(scale_from_dpi(96), 1.0);
        assert_eq!(scale_from_dpi(120), 1.25);
        assert_eq!(scale_from_dpi(144), 1.5);
        assert_eq!(scale_from_dpi(192), 2.0);
        assert_eq!(scale_from_dpi(0), 1.0);
    }

    #[test]
    fn primary_display_has_sane_work_area_and_scale() {
        let target = target_display(false);
        assert!(target.work.right > target.work.left, "{:?}", target.work);
        assert!(target.work.bottom > target.work.top, "{:?}", target.work);
        assert!(
            (0.5..=4.0).contains(&target.scale),
            "scale {}",
            target.scale
        );
    }

    #[test]
    fn cursor_display_matches_the_monitor_containing_the_cursor() {
        use windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONULL;

        // 光标可能在任何一块屏上；只验证「光标所在那块的候选」这一不变量。
        // SAFETY: 全部是只读查询。
        unsafe {
            let mut point = POINT::default();
            if GetCursorPos(&mut point).is_err() {
                return; // 无输入桌面（服务、锁屏）时跳过
            }
            let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONULL);
            if monitor.is_invalid() {
                return; // 光标落在屏幕之间的空隙
            }
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return;
            }
            assert_eq!(
                target_display(true).work,
                WorkAreaPx {
                    left: info.rcWork.left,
                    top: info.rcWork.top,
                    right: info.rcWork.right,
                    bottom: info.rcWork.bottom,
                    taskbar: (info.rcMonitor.bottom - info.rcWork.bottom)
                        .max(info.rcWork.top - info.rcMonitor.top)
                        .max(info.rcWork.left - info.rcMonitor.left)
                        .max(info.rcMonitor.right - info.rcWork.right)
                        .max(0),
                }
            );
        }
    }
}
