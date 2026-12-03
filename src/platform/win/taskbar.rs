//! Win11 任务栏嵌入探测（#26，best-effort）。
//!
//! 迷你条要落在任务栏「小组件与开始按钮之间」的左侧空白区，需要三块信息：
//! - `Shell_TrayWnd` 的位置/尺寸/DPI 与是否完整显示（自动隐藏缩回时不算）；
//! - 小组件按钮右缘、开始按钮左缘——两者在 Win11 是 XAML 控件，没有独立
//!   HWND，只能用 UI Automation 按 `AutomationId` 查找；
//! - 任务栏客户区原点，用于把 UIA 的屏幕矩形换算成客户区坐标（嵌入后的
//!   子窗口坐标以客户区为基准）。
//!
//! 探测结果按 [`TaskbarWatcher`] 缓存并限频（UIA 跨进程调用较重）。任何一次
//! 探测失败都只影响本轮：有缓存时继续用上次布局，没有缓存时由 UI 层回退到
//! 悬浮模式（plan.md §2.7、§5.8）。

use std::time::{Duration, Instant};

use tracing::debug;
use windows::core::{PCWSTR, VARIANT};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, POINT, RECT, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
    TreeScope_Descendants, UIA_AutomationIdPropertyId,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetClientRect, GetWindowRect, IsWindow, IsWindowVisible,
};

use crate::platform::win::win_util::wide;
use crate::ui::minibar::{EmbedFallback, TaskbarSlot};

/// 两次 UIA 探测的最小间隔：够跟上任务栏图标/DPI 变化，又不打扰 explorer。
const PROBE_INTERVAL: Duration = Duration::from_secs(2);
/// 开始按钮在 Win11 任务栏 UIA 树中的 AutomationId。
const START_BUTTON_ID: &str = "StartButton";
/// 小组件按钮的 AutomationId（用户关闭小组件时不存在）。
const WIDGETS_BUTTON_ID: &str = "WidgetsButton";

/// 系统对任务栏嵌入的支持程度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedSupport {
    /// Windows 11（build >= 22000），可以尝试嵌入。
    Windows11,
    /// Windows 10 及更早：明确只支持悬浮。
    Older,
    /// 读不到系统版本：按不支持处理（安全回退）。
    Unknown,
}

impl EmbedSupport {
    pub fn is_supported(self) -> bool {
        matches!(self, Self::Windows11)
    }
}

/// 按 Windows build 号判定任务栏嵌入支持（22000 是首个 Win11 正式版）。
pub fn embed_support(build: Option<u32>) -> EmbedSupport {
    match build {
        Some(build) if build >= 22_000 => EmbedSupport::Windows11,
        Some(_) => EmbedSupport::Older,
        None => EmbedSupport::Unknown,
    }
}

/// 任务栏底色明暗，供迷你条文字反色使用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarTone {
    /// 深色底色，文字应使用浅色。
    Dark,
    /// 浅色底色，文字应使用深色。
    Light,
}

/// 任务栏颜色输入快照，缺失字段用 `None` 表示。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaskbarColorInputs {
    /// 系统主题是否浅色，来自 `SystemUsesLightTheme`。
    pub system_uses_light_theme: Option<bool>,
    /// 应用主题是否浅色，主键缺失时作为系统主题回退。
    pub apps_use_light_theme: Option<bool>,
    /// 任务栏是否启用强调色，来自 DWM `ColorPrevalence`。
    pub color_prevalence: Option<bool>,
    /// 强调色 DWORD，低三字节依次为红、绿、蓝。
    pub accent_color: Option<u32>,
}

/// 强调色相对亮度阈值：不低于该值视为浅色。
const ACCENT_LUMINANCE_THRESHOLD: f32 = 0.5;

/// 按 sRGB 相对亮度归类强调色明暗。
fn accent_tone(accent_color: u32) -> TaskbarTone {
    let [r, g, b] = [
        accent_color & 0xFF,
        (accent_color >> 8) & 0xFF,
        (accent_color >> 16) & 0xFF,
    ]
    .map(|channel| {
        let channel = channel as f32 / 255.0;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    let luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    if luminance >= ACCENT_LUMINANCE_THRESHOLD {
        TaskbarTone::Light
    } else {
        TaskbarTone::Dark
    }
}

/// 按颜色输入归类任务栏明暗。
///
/// 系统主题为主判据；仅当启用强调色且读到强调色值时，改用强调色亮度归类。
pub fn classify_taskbar_tone(inputs: TaskbarColorInputs) -> TaskbarTone {
    match (inputs.color_prevalence, inputs.accent_color) {
        (Some(true), Some(accent)) => accent_tone(accent),
        _ => classify_system_tone(inputs),
    }
}

/// 仅按系统主题（`SystemUsesLightTheme`，缺失时回退应用主题）归类明暗。
///
/// 悬浮迷你条没有任务栏背景，按系统主题反色；任务栏覆盖模式才看强调色。
pub fn classify_system_tone(inputs: TaskbarColorInputs) -> TaskbarTone {
    match inputs
        .system_uses_light_theme
        .or(inputs.apps_use_light_theme)
        .unwrap_or(true)
    {
        true => TaskbarTone::Light,
        false => TaskbarTone::Dark,
    }
}

/// 探测当前任务栏明暗，供上层文字反色消费。
///
/// 注册表读取失败或字段缺失时回退到系统主题，不产生异常。
pub fn taskbar_tone() -> TaskbarTone {
    classify_taskbar_tone(read_taskbar_color_inputs())
}

/// 探测系统主题明暗（悬浮迷你条反色用）；读取失败时按浅色处理。
pub fn system_theme_tone() -> TaskbarTone {
    classify_system_tone(read_taskbar_color_inputs())
}

/// 一次任务栏探测的结果（物理像素）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TaskbarProbe {
    /// `Shell_TrayWnd` 句柄；explorer 重启后变化。
    pub hwnd: isize,
    /// 客户区原点在屏幕上的位置。
    pub origin: (i32, i32),
    /// 客户区尺寸。
    pub width: i32,
    pub height: i32,
    /// 小组件按钮右缘（客户区坐标）；任务栏没有小组件按钮时为 `None`。
    pub widgets_right: Option<i32>,
    /// 开始按钮左缘（客户区坐标）；自动隐藏/UIA 繁忙时可能为 `None`。
    pub start_left: Option<i32>,
    /// 任务栏所在显示器的 DPI 缩放。
    pub scale: f32,
    /// 任务栏是否完整显示（自动隐藏缩回时为 false）。
    pub visible: bool,
    /// 本轮是否拿全锚点（开始按钮）；false 时 watcher 沿用上次布局。
    anchors_valid: bool,
}

impl TaskbarProbe {
    /// 转成 UI 层的纯几何输入。
    pub fn slot(&self) -> TaskbarSlot {
        TaskbarSlot {
            taskbar: self.hwnd,
            origin: self.origin,
            width: self.width,
            height: self.height,
            widgets_right: self.widgets_right,
            start_left: self.start_left,
            visible: self.visible,
        }
    }
}

/// 任务栏探测缓存：限频刷新，返回最近一次可用布局。
#[derive(Debug)]
pub struct TaskbarWatcher {
    support: EmbedSupport,
    last: Option<TaskbarProbe>,
    last_attempt: Option<Instant>,
    failure: Option<EmbedFallback>,
}

impl Default for TaskbarWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskbarWatcher {
    pub fn new() -> Self {
        Self {
            support: embed_support(windows_build()),
            last: None,
            last_attempt: None,
            failure: None,
        }
    }

    /// 系统是否支持嵌入（启动时探测一次）。
    pub fn support(&self) -> EmbedSupport {
        self.support
    }

    /// 最近一次探测失败且没有可用缓存的原因。
    pub fn failure(&self) -> Option<EmbedFallback> {
        self.failure
    }

    /// 刷新探测，返回当前可用布局。
    ///
    /// 几何（位置/尺寸/可见性）每次调用都廉价刷新，任务栏移动或自动隐藏缩回时
    /// 迷你条能快速跟随；UIA 锚点仍按 [`PROBE_INTERVAL`] 限频。
    pub fn refresh(&mut self, now: Instant) -> Option<TaskbarProbe> {
        let due = self
            .last_attempt
            .is_none_or(|at| now.saturating_duration_since(at) >= PROBE_INTERVAL);
        if due {
            self.last_attempt = Some(now);
            match probe_taskbar() {
                Ok(probe) => {
                    self.last = Some(merge_probe(probe, self.last));
                    self.failure = None;
                }
                Err(reason) => {
                    debug!(?reason, "任务栏探测失败");
                    let alive = self.last.is_some_and(|last| {
                        // SAFETY: 只读校验缓存的句柄是否仍有效。
                        unsafe { IsWindow(HWND(last.hwnd as *mut _)).as_bool() }
                    });
                    if !alive {
                        self.last = None;
                        self.failure = Some(reason);
                    }
                }
            }
        } else if let Some(last) = self.last {
            // 非限频轮次：只更新几何，锚点沿用上次。
            match probe_geometry() {
                Ok(probe) => {
                    let merged = merge_probe(probe, Some(last));
                    self.last = Some(merged);
                }
                Err(reason) => debug!(?reason, "任务栏几何刷新失败，沿用上次布局"),
            }
        }
        self.last
    }
}

/// 新探测缺少锚点（自动隐藏/UIA 短暂失败）时沿用上次布局，只更新其余字段。
fn merge_probe(new: TaskbarProbe, previous: Option<TaskbarProbe>) -> TaskbarProbe {
    let Some(previous) = previous else {
        return new;
    };
    if new.anchors_valid || !previous.anchors_valid || new.hwnd != previous.hwnd {
        return new;
    }
    TaskbarProbe {
        widgets_right: previous.widgets_right,
        start_left: previous.start_left,
        anchors_valid: true,
        ..new
    }
}

/// 个人化设置键：系统与应用主题的明暗开关。
const PERSONALIZE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
/// 桌面窗口管理器键：任务栏强调色开关与颜色值。
const DWM_KEY: &str = r"Software\Microsoft\Windows\DWM";

/// 读取任务栏颜色输入；任何字段读取失败都按缺失处理。
fn read_taskbar_color_inputs() -> TaskbarColorInputs {
    let boolean = |key: &str, value: &str| read_registry_dword(key, value).map(|raw| raw != 0);
    TaskbarColorInputs {
        system_uses_light_theme: boolean(PERSONALIZE_KEY, "SystemUsesLightTheme"),
        apps_use_light_theme: boolean(PERSONALIZE_KEY, "AppsUseLightTheme"),
        color_prevalence: boolean(DWM_KEY, "ColorPrevalence"),
        accent_color: read_registry_dword(DWM_KEY, "AccentColor"),
    }
}

/// 读取 HKCU 下指定键的 REG_DWORD；键或值不存在时返回 `None`。
fn read_registry_dword(key: &str, value: &str) -> Option<u32> {
    let key = wide(key);
    let value = wide(value);
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: key/value 均以 NUL 结尾且生命周期覆盖调用；data/size 指向栈上有效内存。
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    (status == ERROR_SUCCESS).then_some(data)
}

/// 从注册表读 Windows build 号（`RtlGetVersion` 在 windows crate 里需要额外
/// feature；注册表读取在所有受支持版本上都可用）。
fn windows_build() -> Option<u32> {
    let subkey = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let value = wide("CurrentBuildNumber");
    let mut buffer = [0u16; 32];
    let mut size = std::mem::size_of_val(&buffer) as u32;
    // SAFETY: 输出缓冲区与长度均指向栈上有效内存。
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr() as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let units = (size as usize / 2).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..units]);
    text.trim_matches('\0').trim().parse().ok()
}

/// 探测任务栏：几何、DPI、可见性与两个 UIA 锚点。
fn probe_taskbar() -> Result<TaskbarProbe, EmbedFallback> {
    let mut probe = probe_geometry()?;
    let (widgets, start) = uia_anchors(HWND(probe.hwnd as *mut _));
    probe.widgets_right = widgets.map(|rect| rect.right - probe.origin.0);
    probe.start_left = start.map(|rect| rect.left - probe.origin.0);
    probe.anchors_valid = probe.start_left.is_some();
    Ok(probe)
}

/// 廉价几何探测：位置/尺寸/DPI/可见性，不含 UIA 锚点。
fn probe_geometry() -> Result<TaskbarProbe, EmbedFallback> {
    let class = wide("Shell_TrayWnd");
    // SAFETY: 类名以 NUL 结尾，生命周期覆盖调用。
    let hwnd = unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) }
        .map_err(|_| EmbedFallback::TaskbarUnavailable)?;
    if hwnd.is_invalid() {
        return Err(EmbedFallback::TaskbarUnavailable);
    }
    let mut window_rect = RECT::default();
    let mut client_rect = RECT::default();
    // SAFETY: 输出 RECT 指向栈上有效内存。
    unsafe {
        GetWindowRect(hwnd, &mut window_rect).map_err(|_| EmbedFallback::TaskbarUnavailable)?;
        GetClientRect(hwnd, &mut client_rect).map_err(|_| EmbedFallback::TaskbarUnavailable)?;
    }
    let width = client_rect.right - client_rect.left;
    let height = client_rect.bottom - client_rect.top;
    if width <= 0 || height <= 0 {
        return Err(EmbedFallback::TaskbarUnavailable);
    }
    let mut origin = POINT { x: 0, y: 0 };
    // SAFETY: 只读查询；失败时退回窗口左上角。
    let origin = if unsafe { ClientToScreen(hwnd, &mut origin) }.as_bool() {
        (origin.x, origin.y)
    } else {
        (window_rect.left, window_rect.top)
    };
    // SAFETY: 普通查询；0 表示失败，按 100% 缩放处理。
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    let visible = taskbar_fully_shown(hwnd, &window_rect);
    Ok(TaskbarProbe {
        hwnd: hwnd.0 as isize,
        origin,
        width,
        height,
        widgets_right: None,
        start_left: None,
        scale,
        visible,
        anchors_valid: false,
    })
}

/// 任务栏是否完整落在所在显示器内（自动隐藏缩回时只剩屏幕外/一两个像素）。
fn taskbar_fully_shown(hwnd: HWND, rect: &RECT) -> bool {
    // SAFETY: 只读查询。
    if !unsafe { IsWindowVisible(hwnd).as_bool() } {
        return false;
    }
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: monitor 由系统返回；info.cbSize 已按结构体大小填写。
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return false;
    }
    let bounds = info.rcMonitor;
    rect.right > rect.left
        && rect.bottom > rect.top
        && rect.left >= bounds.left
        && rect.top >= bounds.top
        && rect.right <= bounds.right
        && rect.bottom <= bounds.bottom
}

/// 用 UI Automation 找开始/小组件按钮的屏幕矩形；失败时返回 `(None, None)`。
fn uia_anchors(taskbar: HWND) -> (Option<RECT>, Option<RECT>) {
    let Some(automation) = ui_automation() else {
        return (None, None);
    };
    // SAFETY: taskbar 是有效窗口句柄；UIA 调用不转移所有权。
    let Some(root) = (unsafe { automation.ElementFromHandle(taskbar) }).ok() else {
        return (None, None);
    };
    (
        find_element_rect(&automation, &root, WIDGETS_BUTTON_ID),
        find_element_rect(&automation, &root, START_BUTTON_ID),
    )
}

/// COM 初始化 + 创建 UIA 客户端。主线程通常已由 winit 以 STA 初始化，
/// 重复调用返回 S_FALSE；已是 MTA（RPC_E_CHANGED_MODE）也视为可用。
fn ui_automation() -> Option<IUIAutomation> {
    // SAFETY: 常规 COM 初始化/创建，失败返回 None。
    unsafe {
        let result = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if result.is_err() && result != RPC_E_CHANGED_MODE {
            debug!(?result, "UIA 初始化 COM 失败");
            return None;
        }
        CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()
    }
}

/// 按 AutomationId 找第一个有非空矩形的后代元素。
fn find_element_rect(
    automation: &IUIAutomation,
    root: &IUIAutomationElement,
    automation_id: &str,
) -> Option<RECT> {
    // SAFETY: 条件与查找都是只读 UIA 调用。
    unsafe {
        let condition: IUIAutomationCondition = automation
            .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(automation_id))
            .ok()?;
        let element = root.FindFirst(TreeScope_Descendants, &condition).ok()?;
        let rect = element.CurrentBoundingRectangle().ok()?;
        (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_number_thresholds_map_to_support() {
        assert_eq!(embed_support(Some(19_045)), EmbedSupport::Older);
        assert_eq!(embed_support(Some(21_999)), EmbedSupport::Older);
        assert_eq!(embed_support(Some(22_000)), EmbedSupport::Windows11);
        assert_eq!(embed_support(Some(26_300)), EmbedSupport::Windows11);
        assert_eq!(embed_support(None), EmbedSupport::Unknown);
        assert!(EmbedSupport::Windows11.is_supported());
        assert!(!EmbedSupport::Older.is_supported());
        assert!(!EmbedSupport::Unknown.is_supported());
    }

    #[test]
    fn system_theme_determines_taskbar_tone() {
        let light = TaskbarColorInputs {
            system_uses_light_theme: Some(true),
            ..TaskbarColorInputs::default()
        };
        let dark = TaskbarColorInputs {
            system_uses_light_theme: Some(false),
            ..TaskbarColorInputs::default()
        };
        assert_eq!(classify_taskbar_tone(light), TaskbarTone::Light);
        assert_eq!(classify_taskbar_tone(dark), TaskbarTone::Dark);
    }

    #[test]
    fn system_theme_only_tone_ignores_accent_color() {
        let light_with_dark_accent = TaskbarColorInputs {
            system_uses_light_theme: Some(true),
            color_prevalence: Some(true),
            accent_color: Some(0xFFD7_7800),
            ..TaskbarColorInputs::default()
        };
        assert_eq!(
            classify_system_tone(light_with_dark_accent),
            TaskbarTone::Light,
            "悬浮反色只看系统主题，不看强调色"
        );
        assert_eq!(
            classify_taskbar_tone(light_with_dark_accent),
            TaskbarTone::Dark,
            "任务栏覆盖仍按强调色归类"
        );
    }

    #[test]
    fn accent_brightness_overrides_system_theme() {
        // ABGR：亮黄 RGB(255,255,0)，深色主题 + 强调色也应归为浅色。
        let bright_on_dark = TaskbarColorInputs {
            system_uses_light_theme: Some(false),
            color_prevalence: Some(true),
            accent_color: Some(0xFF00_FFFF),
            ..TaskbarColorInputs::default()
        };
        // ABGR：Windows 蓝 RGB(0,120,215)，浅色主题 + 强调色也应归为深色。
        let dark_on_light = TaskbarColorInputs {
            system_uses_light_theme: Some(true),
            color_prevalence: Some(true),
            accent_color: Some(0xFFD7_7800),
            ..TaskbarColorInputs::default()
        };
        assert_eq!(classify_taskbar_tone(bright_on_dark), TaskbarTone::Light);
        assert_eq!(classify_taskbar_tone(dark_on_light), TaskbarTone::Dark);
    }

    #[test]
    fn accent_luminance_threshold_splits_gray() {
        let gray = |level: u32| TaskbarColorInputs {
            system_uses_light_theme: Some(false),
            color_prevalence: Some(true),
            accent_color: Some((level << 16) | (level << 8) | level),
            ..TaskbarColorInputs::default()
        };
        // 相对亮度约 0.50 的边界：0xBC 略高于阈值，0xBB 略低于阈值。
        assert_eq!(classify_taskbar_tone(gray(0xBC)), TaskbarTone::Light);
        assert_eq!(classify_taskbar_tone(gray(0xBB)), TaskbarTone::Dark);
    }

    #[test]
    fn disabled_or_missing_accent_falls_back_to_system_theme() {
        let disabled = TaskbarColorInputs {
            system_uses_light_theme: Some(false),
            color_prevalence: Some(false),
            accent_color: Some(0xFFFF_FFFF),
            ..TaskbarColorInputs::default()
        };
        // ColorPrevalence 缺失、强调色值缺失都视为未启用。
        let no_prevalence = TaskbarColorInputs {
            system_uses_light_theme: Some(true),
            accent_color: Some(0xFF00_0000),
            ..TaskbarColorInputs::default()
        };
        let no_accent = TaskbarColorInputs {
            system_uses_light_theme: Some(true),
            color_prevalence: Some(true),
            ..TaskbarColorInputs::default()
        };
        assert_eq!(classify_taskbar_tone(disabled), TaskbarTone::Dark);
        assert_eq!(classify_taskbar_tone(no_prevalence), TaskbarTone::Light);
        assert_eq!(classify_taskbar_tone(no_accent), TaskbarTone::Light);
    }

    #[test]
    fn missing_theme_fields_fall_back_safely() {
        let apps_only = TaskbarColorInputs {
            apps_use_light_theme: Some(false),
            ..TaskbarColorInputs::default()
        };
        let nothing = TaskbarColorInputs::default();
        assert_eq!(classify_taskbar_tone(apps_only), TaskbarTone::Dark);
        assert_eq!(classify_taskbar_tone(nothing), TaskbarTone::Light);
    }

    #[test]
    fn current_system_reports_a_build_number() {
        let build = windows_build();
        assert!(build.is_some(), "应能从注册表读取 Windows build");
        assert!(build.unwrap() > 1000);
    }

    /// 真实注册表冒烟：主题键通常存在，读取失败也应安全回退而不是 panic。
    #[test]
    fn live_taskbar_tone_reads_theme_inputs() {
        let inputs = read_taskbar_color_inputs();
        assert!(
            inputs.system_uses_light_theme.is_some() || inputs.apps_use_light_theme.is_some(),
            "{inputs:?}"
        );
        let _ = taskbar_tone();
    }

    #[test]
    fn stale_anchor_probes_keep_the_previous_layout() {
        let previous = TaskbarProbe {
            hwnd: 1,
            origin: (0, 1392),
            width: 2560,
            height: 48,
            widgets_right: Some(158),
            start_left: Some(818),
            scale: 1.5,
            visible: false,
            anchors_valid: true,
        };
        // 自动隐藏缩回时 UIA 可能拿不到锚点：保留上次布局。
        let probe = TaskbarProbe {
            anchors_valid: false,
            start_left: None,
            widgets_right: None,
            ..previous
        };
        let merged = merge_probe(probe, Some(previous));
        assert_eq!(merged.start_left, Some(818));
        assert_eq!(merged.widgets_right, Some(158));
        assert!(merged.anchors_valid);

        // explorer 重启换新句柄时不能沿用旧布局。
        let restarted = TaskbarProbe {
            hwnd: 2,
            start_left: None,
            widgets_right: None,
            anchors_valid: false,
            ..previous
        };
        let merged = merge_probe(restarted, Some(previous));
        assert_eq!(merged.hwnd, 2);
        assert_eq!(merged.start_left, None);
        assert!(!merged.anchors_valid);
    }

    #[test]
    fn slot_converts_screen_anchors_to_client_coordinates() {
        let probe = TaskbarProbe {
            hwnd: 7,
            origin: (0, 1392),
            width: 2560,
            height: 48,
            widgets_right: Some(158),
            start_left: Some(818),
            scale: 1.5,
            visible: true,
            anchors_valid: true,
        };
        let slot = probe.slot();
        assert_eq!(slot.taskbar, 7);
        assert_eq!(slot.origin, (0, 1392));
        assert_eq!(slot.width, 2560);
        assert_eq!(slot.height, 48);
        assert_eq!(slot.widgets_right, Some(158));
        assert_eq!(slot.start_left, Some(818));
    }

    /// 真实任务栏冒烟：本机（Win11）应能通过 UIA 拿到两个锚点；无桌面会话时跳过。
    #[test]
    fn live_taskbar_probe_reads_a_usable_layout() {
        let Ok(probe) = probe_taskbar() else {
            return; // 无任务栏（服务会话/无输入桌面）时跳过
        };
        assert!(probe.width > 0 && probe.height > 0, "{probe:?}");
        assert!(probe.scale >= 0.5, "{probe:?}");
        if probe.anchors_valid {
            let start = probe.start_left.expect("anchors_valid 时必有开始按钮");
            assert!(start > 0 && start <= probe.width, "{probe:?}");
            if let Some(widgets) = probe.widgets_right {
                assert!(widgets < start, "小组件应在开始按钮左侧：{probe:?}");
            }
        }
    }
}
