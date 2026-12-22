//! 通用 Win32 辅助函数。

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{RedrawWindow, RDW_INVALIDATE, RDW_UPDATENOW};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, GetWindowRect, MessageBoxW, PostMessageW, SetForegroundWindow, SetWindowPos,
    ShowWindow, SystemParametersInfoW, MB_ICONERROR, MB_OK, SM_CXSCREEN, SM_CYSCREEN,
    SPI_GETCLIENTAREAANIMATION, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW,
    SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WM_PAINT,
};

/// 转成以 NUL 结尾的 UTF-16，供 Win32 `PCWSTR` 参数使用。
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 把文本写入定长 UTF-16 数组（如 `NOTIFYICONDATAW::szTip`），截断并补零。
pub fn fill_fixed(dst: &mut [u16], text: &str) {
    if dst.is_empty() {
        return;
    }
    let mut count = 0;
    for unit in text.encode_utf16() {
        if count >= dst.len() - 1 {
            break;
        }
        dst[count] = unit;
        count += 1;
    }
    dst[count..].fill(0);
}

/// Windows「显示动画」开关（设置 → 辅助功能 → 视觉效果 → 动画效果）。
///
/// 供动效偏好「跟随系统」读取；查询失败按开启（完整动效）处理。
pub fn animations_enabled() -> bool {
    let mut enabled = BOOL(1);
    // SAFETY: 只查询当前用户的客户端区域动画开关，写入栈上 BOOL。
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut enabled as *mut BOOL as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if result.is_err() {
        return true;
    }
    enabled.as_bool()
}

/// 用系统默认浏览器打开 http/https 链接（通知动作按钮）。
///
/// 只接受 http(s)，避免通知数据把 ShellExecuteW 引向本地可执行文件。
pub fn open_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(format!("仅支持 http/https 链接：{url}"));
    }
    shell_open(trimmed)
}

/// 用系统默认邮件客户端打开邮箱地址（`mailto:`）。
///
/// 接受裸邮箱或带 `mailto:` 前缀的地址；统一去掉前缀后再校验（单个 `@`、
/// 无空白与控制字符、无 URL 控制符号），避免把 `ShellExecuteW` 引向任意
/// 本地可执行文件。
pub fn open_mailto(address: &str) -> Result<(), String> {
    let bare = normalize_mailto(address).ok_or_else(|| format!("邮箱地址无效：{address}"))?;
    shell_open(&format!("mailto:{bare}"))
}

/// 去掉可选的 `mailto:` 前缀并校验邮箱；返回裸地址，非法时返回 `None`。
fn normalize_mailto(address: &str) -> Option<&str> {
    let trimmed = address.trim();
    let bare = if trimmed.to_ascii_lowercase().starts_with("mailto:") {
        trimmed[7..].trim()
    } else {
        trimmed
    };
    let valid = bare.matches('@').count() == 1
        && !bare.is_empty()
        && !bare.chars().any(|ch| {
            ch.is_whitespace()
                || ch.is_control()
                || matches!(
                    ch,
                    '?' | '#' | '&' | ':' | '/' | '\\' | '"' | '\'' | '<' | '>'
                )
        });
    valid.then_some(bare)
}

/// `ShellExecuteW` 的 `open` 操作；返回值 > 32 视为成功。
fn shell_open(target: &str) -> Result<(), String> {
    let operation = wide("open");
    let target = wide(target);
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecuteW 返回 {}", result.0 as isize))
    }
}

/// 阻塞式错误对话框，用于没有窗口可依托的启动期失败。
pub fn message_box_error(title: &str, text: &str) {
    let title = wide(title);
    let text = wide(text);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// 托盘线程与 egui 窗口之间的桥。
///
/// 隐藏的 winit 窗口收不到重绘，`egui::Context::request_repaint` 无法唤醒
/// 事件循环；因此唤出/退出都由托盘线程直接操作 egui 窗口的 HWND。
#[derive(Debug, Default)]
pub struct UiWindow {
    hwnd: AtomicIsize,
    exit_requested: AtomicBool,
}

impl UiWindow {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_handle(&self, hwnd: HWND) {
        self.hwnd.store(hwnd.0 as isize, Ordering::SeqCst);
    }

    pub fn handle(&self) -> Option<HWND> {
        let raw = self.hwnd.load(Ordering::SeqCst);
        (raw != 0).then_some(HWND(raw as *mut _))
    }

    /// 把窗口从屏幕外移到主屏中央并激活；返回是否找到窗口。
    pub fn show(&self) -> bool {
        let Some(hwnd) = self.handle() else {
            return false;
        };
        unsafe {
            let mut rect = RECT::default();
            let offscreen = GetWindowRect(hwnd, &mut rect).is_ok() && rect.left <= -30_000;
            if offscreen {
                let width = rect.right - rect.left;
                let height = rect.bottom - rect.top;
                let x = ((GetSystemMetrics(SM_CXSCREEN) - width) / 2).max(0);
                let y = ((GetSystemMetrics(SM_CYSCREEN) - height) / 2).max(0);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        true
    }

    /// 唤醒隐藏窗口跑一帧，但不激活、不置于前台，也不改变设置窗口的可见状态。
    ///
    /// winit 的隐藏窗口收不到 `WM_PAINT`，`egui::Context::request_repaint` 无法
    /// 驱动 `update`；托盘事件（预览、二次启动、Toast 点击）需要先让窗口可见
    /// 一瞬。唤醒前把窗口移到屏幕外，下一帧的 `Visible(false)` 会再次隐藏。
    pub fn poke(&self) -> bool {
        let Some(hwnd) = self.handle() else {
            return false;
        };
        unsafe {
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_ok() && rect.left > -30_000 {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    -32_000,
                    -32_000,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = RedrawWindow(hwnd, None, None, RDW_INVALIDATE | RDW_UPDATENOW);
            // 给 egui 一次在可见窗口上跑完 `update` 的机会，再原生恢复隐藏。
            // winit 内部仍认为窗口不可见，`Visible(false)` 不会重复生效，
            // 因此必须在这里自己收起，否则窗口会一直留在屏幕外可见状态。
            std::thread::sleep(std::time::Duration::from_millis(50));
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        true
    }

    /// 直接投递一条 `WM_PAINT`，让隐藏窗口也能跑一帧。
    ///
    /// winit 的隐藏窗口收不到系统生成的 `WM_PAINT`，`request_redraw` /
    /// `request_repaint` 都无法驱动 `update`；winit 的 `WM_PAINT` 处理会无条件
    /// 发出 `RedrawRequested`，eframe 据此执行一帧。仅唤醒，不改变可见性。
    pub fn nudge(&self) -> bool {
        let Some(hwnd) = self.handle() else {
            return false;
        };
        unsafe { PostMessageW(hwnd, WM_PAINT, WPARAM(0), LPARAM(0)).is_ok() }
    }

    /// 请求退出：置标志并异步唤醒隐藏窗口跑一帧，把退出请求变成关闭命令。
    ///
    /// 不能用同步的 `ShowWindow`：托盘线程调用时 UI 线程可能已退出事件循环，
    /// 同步窗口消息无人处理会永久阻塞托盘线程，导致退出卡死（只能结束进程）。
    pub fn request_exit(&self) {
        self.exit_requested.store(true, Ordering::SeqCst);
        let _ = self.nudge();
    }

    pub fn exit_requested(&self) -> bool {
        self.exit_requested.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_terminates_with_nul() {
        let wide = wide("气泡");
        assert_eq!(wide.last(), Some(&0));
        assert_eq!(wide[0], '气' as u16);
        assert_eq!(wide.len(), 3);
    }

    #[test]
    fn fill_fixed_truncates_and_terminates() {
        let mut buffer = [1u16; 8];
        fill_fixed(&mut buffer, "abcdefghij");
        assert_eq!(&buffer[..8], &[97, 98, 99, 100, 101, 102, 103, 0]);
    }

    #[test]
    fn fill_fixed_zeroes_rest_of_buffer_for_short_text() {
        let mut buffer = [1u16; 6];
        fill_fixed(&mut buffer, "abc");
        assert_eq!(&buffer[..], &[97, 98, 99, 0, 0, 0]);
    }

    #[test]
    fn open_url_rejects_non_http_schemes_without_touching_the_shell() {
        for url in [
            "",
            "   ",
            "file:///C:/Windows/System32/cmd.exe",
            "javascript:alert(1)",
        ] {
            assert!(open_url(url).is_err(), "{url:?} 应被拒绝");
        }
    }

    #[test]
    fn open_mailto_rejects_invalid_addresses_without_touching_the_shell() {
        for address in [
            "",
            "   ",
            "no-at-sign",
            "a b@example.com",
            "a@example.com?subject=hi",
            "file:///C:/Windows/System32/cmd.exe",
            "mailto:file:///C:/Windows/System32/cmd.exe",
            "mailto:",
            "mailto:a@b@c",
            "a@b@c",
        ] {
            assert!(open_mailto(address).is_err(), "{address:?} 应被拒绝");
        }
    }

    #[test]
    fn mailto_normalization_accepts_bare_and_prefixed_addresses() {
        assert_eq!(normalize_mailto("a@example.com"), Some("a@example.com"));
        assert_eq!(
            normalize_mailto("  MailTo:a@example.com  "),
            Some("a@example.com"),
            "带 mailto: 前缀（大小写不敏感）应规范化为裸地址"
        );
        assert_eq!(
            normalize_mailto("mailto: a@example.com "),
            Some("a@example.com"),
            "前缀后的空白应被裁剪"
        );
    }

    #[test]
    fn ui_window_without_handle_is_safe_and_tracks_exit() {
        let ui = UiWindow::new();
        assert!(!ui.show(), "没有句柄时 show 应返回 false");
        assert!(!ui.poke(), "没有句柄时 poke 应返回 false");
        assert!(!ui.nudge(), "没有句柄时 nudge 应返回 false");
        assert!(!ui.exit_requested());
        ui.request_exit();
        assert!(ui.exit_requested());
    }
}
