//! WinRT Toast 系统通知通道：AUMID 注册、发送与点击回调（plan.md §5.4）。
//!
//! 非打包（unpackaged）应用无法像 UWP 一样自动注册 AUMID，需要在开始菜单
//! 快捷方式上写入 `System.AppUserModel.ID` 属性：
//!
//! 1. `%APPDATA%\Microsoft\Windows\Start Menu\Programs\BubbleTool.lnk`
//!    指向当前 exe，并通过 `IPropertyStore` 写入 `PKEY_AppUserModel_ID`；
//! 2. `SetCurrentProcessExplicitAppUserModelID` 让本进程的 Toast 归到同一 AUMID；
//! 3. 用 `ToastNotificationManager::CreateToastNotifierWithId` 创建通知器，
//!    发送 `ToastGeneric` XML，并订阅 `Activated` 在应用运行时打开设置窗口。
//!
//! 注册失败不致命：发送侧由 [`ToastSender::available`] 报告不可用，
//! 上层 `FallbackSystemChannel` 会回退托盘 balloon。便携版若无法写入开始菜单
//! 快捷方式，同样走 balloon 回退（明确记录日志，不弹错误框）。
//!
//! 安装器会先创建一个不带属性的普通快捷方式；首次运行时这里发现目标路径
//! 匹配但 AUMID 属性缺失，会就地重建快捷方式补齐属性（`#31`）。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tracing::{debug, info, warn};
use windows::core::{IInspectable, Interface, HSTRING, PCWSTR, PROPVARIANT};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::{EventRegistrationToken, TypedEventHandler};
use windows::Win32::Foundation::{BOOL, RPC_E_CHANGED_MODE};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, SetCurrentProcessExplicitAppUserModelID, ShellLink};
use windows::UI::Notifications::{
    NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotifier,
};

use crate::core::notify::channel::ToastSender;
use crate::core::notify::Notification;

use super::win_util::wide;

/// 应用 AUMID（plan.md §2.1）。
pub const AUMID: &str = "JiangYuan.BubbleTool";
/// 开始菜单快捷方式文件名；AUMID 注册依赖它，通知中心的应用名也取自它。
pub const SHORTCUT_FILE_NAME: &str = "气泡工具 Bubble Tool.lnk";
/// 手工验证回退用的诊断开关：设置任意值后强制 Toast 不可用。
pub const DISABLE_TOAST_ENV: &str = "BUBBLETOOL_DISABLE_TOAST";
/// 保活最近若干条 Toast（点击回调需要事件源存活），避免无限增长。
const MAX_ALIVE_TOASTS: usize = 32;

/// Toast 在应用运行期间被点击的事件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastEvent {
    /// 用户点击了应用发出的 Toast；应打开设置窗口。
    Activated,
}

/// 开始菜单 Programs 目录：`%APPDATA%\Microsoft\Windows\Start Menu\Programs`。
pub fn start_menu_programs_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from).map(|root| {
        root.join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
    })
}

/// 快捷方式完整路径。
pub fn shortcut_path(programs_dir: &Path) -> PathBuf {
    programs_dir.join(SHORTCUT_FILE_NAME)
}

fn same_path(left: &Path, right: &Path) -> bool {
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}

/// 注册 AUMID：确保开始菜单快捷方式指向当前 exe 且带 `System.AppUserModel.ID`，
/// 并把进程的显式 AUMID 设为 [`AUMID`]。返回本应用快捷方式路径。
///
/// 除固定文件名的快捷方式外，还会就地改写历史遗留的同 AUMID 条目（如旧版安装位置
/// 或已删除的调试构建）：任务栏图标按 AUMID 归组解析，只要存在目标失效的同 AUMID
/// 快捷方式，Shell 就可能取到占位图标。改写只更新目标与属性，不删除用户文件。
///
/// 失败只表示系统通知通道不可用，调用方记录日志并继续启动（走 balloon 回退）。
pub fn register_aumid() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|error| format!("无法获取当前 exe：{error}"))?;
    let programs = start_menu_programs_dir().ok_or_else(|| "缺少 APPDATA 环境变量".to_owned())?;
    std::fs::create_dir_all(&programs).map_err(|error| format!("创建开始菜单目录失败：{error}"))?;
    let link = shortcut_path(&programs);

    let target = unsafe { shortcut_target(&link) };
    let aumid_property = unsafe { shortcut_aumid(&link) };
    if shortcut_is_current(target.as_deref(), aumid_property.as_deref(), &exe) {
        debug!(shortcut = %link.display(), "开始菜单快捷方式已存在且带 AUMID");
    } else {
        unsafe { create_shortcut(&link, &exe) }?;
        info!(shortcut = %link.display(), "已创建带 AUMID 的开始菜单快捷方式");
    }
    repair_legacy_shortcuts(&programs, &exe);

    let aumid = wide(AUMID);
    unsafe {
        SetCurrentProcessExplicitAppUserModelID(PCWSTR(aumid.as_ptr()))
            .map_err(|error| format!("设置进程 AUMID 失败：{error}"))?;
    }
    register_aumid_identity();
    Ok(link)
}

/// 补写 `HKCU\Software\Classes\AppUserModelId\<AUMID>` 的显示名。
///
/// 该键只影响通知中心的展示名称，任务栏图标由快捷方式与进程 AUMID 决定（实测写入
/// `IconUri` 无效），因此这一步是观感补全，不是图标修复路径。失败只记日志。
fn register_aumid_identity() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Registry::{
            RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE,
            REG_OPTION_NON_VOLATILE, REG_SZ,
        };
        let path = format!(
            r"Software\Classes\AppUserModelId\{}\DisplayName",
            crate::platform::win::toast::AUMID
        );
        let path_wide = wide(&path);
        let value_wide = wide(crate::i18n::t("app.name"));
        unsafe {
            let mut key = HKEY::default();
            let result = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(path_wide.as_ptr()),
                0,
                PCWSTR(std::ptr::null()),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut key,
                None,
            );
            if !result.is_ok() {
                warn!("创建 AppUserModelId 注册表项失败：{}", result.0);
                return;
            }
            let bytes = value_wide
                .iter()
                .flat_map(|unit| u16::to_ne_bytes(*unit))
                .collect::<Vec<u8>>();
            let written = RegSetValueExW(key, PCWSTR(std::ptr::null()), 0, REG_SZ, Some(&bytes));
            let _ = RegCloseKey(key);
            if !written.is_ok() {
                warn!("写入 AppUserModelId 显示名失败：{}", written.0);
            } else {
                info!("已写入 AppUserModelId 显示名");
            }
        }
    }
}

/// 枚举开始菜单 Programs 下的 `.lnk`，把带本 AUMID 但目标不是当前 exe 的条目
/// 就地改写为当前 exe；无法读取属性的条目跳过，不动其它应用的快捷方式。
fn repair_legacy_shortcuts(programs: &Path, exe: &Path) {
    let Ok(entries) = std::fs::read_dir(programs) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("lnk") {
            continue;
        }
        // 本应用自己的快捷方式已在前面处理过。
        if same_path(&path, &shortcut_path(programs)) {
            continue;
        }
        let aumid_property = unsafe { shortcut_aumid(&path) };
        let target = unsafe { shortcut_target(&path) };
        if !needs_legacy_repair(aumid_property.as_deref(), target.as_deref(), exe) {
            continue;
        }
        match unsafe { rewrite_shortcut(&path, exe) } {
            Ok(()) => warn!(
                shortcut = %path.display(),
                to = %exe.display(),
                "历史遗留同 AUMID 快捷方式已改写到当前 exe"
            ),
            Err(error) => warn!(
                shortcut = %path.display(),
                %error,
                "改写历史遗留同 AUMID 快捷方式失败，任务栏可能仍显示占位图标"
            ),
        }
    }
}

/// 是否需要改写：必须带本 AUMID，且目标缺失或不是当前 exe。
fn needs_legacy_repair(aumid: Option<&str>, target: Option<&Path>, exe: &Path) -> bool {
    aumid == Some(AUMID) && !target.is_some_and(|target| same_path(target, exe))
}

/// 只覆盖已有快捷方式的目标、描述与图标，保留其余属性（含 AUMID）。
unsafe fn rewrite_shortcut(link: &Path, exe: &Path) -> Result<(), String> {
    ensure_com()?;
    let link_object: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
        .map_err(|error| format!("创建 IShellLink 失败：{error}"))?;
    let file: IPersistFile = link_object
        .cast()
        .map_err(|error| format!("获取 IPersistFile 失败：{error}"))?;
    let link_wide = wide(&link.to_string_lossy());
    file.Load(PCWSTR(link_wide.as_ptr()), STGM_READ)
        .map_err(|error| format!("读取快捷方式失败：{error}"))?;
    let exe_wide = wide(&exe.to_string_lossy());
    link_object
        .SetPath(PCWSTR(exe_wide.as_ptr()))
        .map_err(|error| format!("设置快捷方式目标失败：{error}"))?;
    let description = wide(crate::i18n::t("app.name"));
    link_object
        .SetDescription(PCWSTR(description.as_ptr()))
        .map_err(|error| format!("设置快捷方式描述失败：{error}"))?;
    link_object
        .SetIconLocation(PCWSTR(exe_wide.as_ptr()), 0)
        .map_err(|error| format!("设置快捷方式图标失败：{error}"))?;
    // 先写同目录临时文件再替换：直接对原文件 Save 会被 Windows 拒绝。
    let temp = link.with_extension("lnk.tmp");
    let temp_wide = wide(&temp.to_string_lossy());
    file.Save(PCWSTR(temp_wide.as_ptr()), BOOL(1))
        .map_err(|error| format!("保存快捷方式副本失败：{error}"))?;
    if let Err(error) = std::fs::rename(&temp, link) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("替换快捷方式失败：{error}"));
    }
    Ok(())
}

/// 已有快捷方式的目标 exe；读取失败返回 None，调用方会重建。
unsafe fn shortcut_target(link: &Path) -> Option<PathBuf> {
    ensure_com().ok()?;
    let link_object: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
    let file: IPersistFile = link_object.cast().ok()?;
    let link_wide = wide(&link.to_string_lossy());
    file.Load(PCWSTR(link_wide.as_ptr()), STGM_READ).ok()?;
    let mut buffer = [0u16; 1024];
    link_object
        .GetPath(&mut buffer, std::ptr::null_mut::<WIN32_FIND_DATAW>(), 0)
        .ok()?;
    let len = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
}

/// 已有快捷方式上的 `System.AppUserModel.ID` 属性；缺失或读取失败返回 None。
///
/// 安装器创建的普通快捷方式没有该属性，首次运行必须重建，否则 Toast 无法归组。
unsafe fn shortcut_aumid(link: &Path) -> Option<String> {
    ensure_com().ok()?;
    let link_object: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
    let file: IPersistFile = link_object.cast().ok()?;
    let link_wide = wide(&link.to_string_lossy());
    file.Load(PCWSTR(link_wide.as_ptr()), STGM_READ).ok()?;
    let store: IPropertyStore = link_object.cast().ok()?;
    let value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
    let aumid = value.to_string();
    (!aumid.is_empty()).then_some(aumid)
}

/// 快捷方式可复用条件：目标 exe 与 AUMID 属性都匹配，缺一都要重建。
fn shortcut_is_current(target: Option<&Path>, aumid: Option<&str>, exe: &Path) -> bool {
    target.is_some_and(|target| same_path(target, exe)) && aumid == Some(AUMID)
}

unsafe fn create_shortcut(link: &Path, exe: &Path) -> Result<(), String> {
    ensure_com()?;
    let link_object: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
        .map_err(|error| format!("创建 IShellLink 失败：{error}"))?;
    let exe_wide = wide(&exe.to_string_lossy());
    link_object
        .SetPath(PCWSTR(exe_wide.as_ptr()))
        .map_err(|error| format!("设置快捷方式目标失败：{error}"))?;
    let description = wide(crate::i18n::t("app.name"));
    link_object
        .SetDescription(PCWSTR(description.as_ptr()))
        .map_err(|error| format!("设置快捷方式描述失败：{error}"))?;
    link_object
        .SetIconLocation(PCWSTR(exe_wide.as_ptr()), 0)
        .map_err(|error| format!("设置快捷方式图标失败：{error}"))?;

    // 关键一步：System.AppUserModel.ID，通知中心按它归组与激活。
    let store: IPropertyStore = link_object
        .cast()
        .map_err(|error| format!("获取 IPropertyStore 失败：{error}"))?;
    let aumid = PROPVARIANT::from(AUMID);
    store
        .SetValue(&PKEY_AppUserModel_ID, &aumid)
        .map_err(|error| format!("写入 AUMID 属性失败：{error}"))?;
    store
        .Commit()
        .map_err(|error| format!("提交快捷方式属性失败：{error}"))?;

    let file: IPersistFile = link_object
        .cast()
        .map_err(|error| format!("获取 IPersistFile 失败：{error}"))?;
    let link_wide = wide(&link.to_string_lossy());
    file.Save(PCWSTR(link_wide.as_ptr()), BOOL(1))
        .map_err(|error| format!("保存快捷方式失败：{error}"))?;
    Ok(())
}

/// COM 初始化：主线程通常已由 winit 以 STA 初始化，重复调用返回 S_FALSE；
/// 若已是 MTA（RPC_E_CHANGED_MODE）也视为可用。
fn ensure_com() -> Result<(), String> {
    let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if result.is_ok() || result == RPC_E_CHANGED_MODE {
        Ok(())
    } else {
        Err(format!("CoInitializeEx 失败：{result:?}"))
    }
}

struct AliveToast {
    toast: ToastNotification,
    /// 事件处理器与 token 一起保活，退出时注销。
    #[allow(dead_code)]
    handler: TypedEventHandler<ToastNotification, IInspectable>,
    token: EventRegistrationToken,
}

/// WinRT Toast 发送器。
///
/// `activation` 在用户点击运行中应用发出的 Toast 时调用（由 App 注入
/// 「打开设置窗口」的回调）；回调在 WinRT 线程上执行，必须 `Send + Sync`。
pub struct WinToastSender {
    notifier: Option<ToastNotifier>,
    enabled: bool,
    activation: Arc<dyn Fn() + Send + Sync>,
    alive: Vec<AliveToast>,
}

impl std::fmt::Debug for WinToastSender {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WinToastSender")
            .field("available", &self.available())
            .field("alive", &self.alive.len())
            .finish()
    }
}

impl WinToastSender {
    /// 创建通知器并读取系统通知开关。失败不 panic，`available()` 返回 false。
    pub fn new(activation: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (notifier, enabled) = match create_notifier() {
            Ok(notifier) => {
                info!(aumid = AUMID, "Toast 通知器已就绪");
                (Some(notifier), true)
            }
            Err(error) => {
                warn!(%error, "Toast 不可用，系统通知将回退托盘 balloon");
                (None, false)
            }
        };
        Self {
            notifier,
            enabled,
            activation,
            alive: Vec::new(),
        }
    }

    /// 保活中的 Toast 数（诊断用）。
    #[allow(dead_code)]
    pub fn alive_count(&self) -> usize {
        self.alive.len()
    }

    fn send_toast(&mut self, title: &str, body: &str, silent: bool) -> Result<(), String> {
        let notifier = self
            .notifier
            .clone()
            .ok_or_else(|| "Toast 不可用".to_owned())?;
        let document =
            XmlDocument::new().map_err(|error| format!("创建 Toast XML 失败：{error}"))?;
        document
            .LoadXml(&HSTRING::from(toast_xml(title, body, silent)))
            .map_err(|error| format!("加载 Toast XML 失败：{error}"))?;
        let toast = ToastNotification::CreateToastNotification(&document)
            .map_err(|error| format!("创建 Toast 失败：{error}"))?;

        let activation = self.activation.clone();
        let handler =
            TypedEventHandler::<ToastNotification, IInspectable>::new(move |_sender, _args| {
                debug!("Toast 被点击，请求打开设置窗口");
                activation();
                Ok(())
            });
        let token = toast
            .Activated(&handler)
            .map_err(|error| format!("订阅 Toast 点击事件失败：{error}"))?;
        if let Err(error) = notifier.Show(&toast) {
            let _ = toast.RemoveActivated(token);
            return Err(format!("显示 Toast 失败：{error}"));
        }
        if self.alive.len() >= MAX_ALIVE_TOASTS {
            self.alive.remove(0);
        }
        self.alive.push(AliveToast {
            toast,
            handler,
            token,
        });
        Ok(())
    }
}

impl ToastSender for WinToastSender {
    fn available(&self) -> bool {
        self.enabled && self.notifier.is_some()
    }

    fn send(&mut self, notification: &Notification, silent: bool) -> Result<(), String> {
        self.send_toast(&notification.title, &notification.body, silent)
    }
}

impl Drop for WinToastSender {
    fn drop(&mut self) {
        // 应用退出前注销点击处理器，避免通知中心里的历史 Toast 在退出后触发。
        for alive in &self.alive {
            let _ = alive.toast.RemoveActivated(alive.token);
        }
        self.alive.clear();
    }
}

fn create_notifier() -> Result<ToastNotifier, String> {
    if std::env::var_os(DISABLE_TOAST_ENV).is_some() {
        return Err(format!("诊断开关 {DISABLE_TOAST_ENV} 已启用"));
    }
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))
        .map_err(|error| format!("CreateToastNotifierWithId 失败：{error}"))?;
    match notifier.Setting() {
        Ok(setting) if setting == NotificationSetting::Enabled => {}
        Ok(setting) => return Err(format!("系统通知未启用：{setting:?}")),
        // 未打包应用的 AUMID 在首次 Toast 前可能返回 E_ELEMENT_NOT_FOUND，
        // 这不代表通知被关闭；按启用处理并尝试发送，失败由回退链兜底。
        Err(error) => debug!(%error, "读取通知开关失败，按启用处理并尝试发送"),
    }
    Ok(notifier)
}

/// Toast XML：`ToastGeneric` 模板，标题 + 正文，默认提示音。
///
/// 静音选项属声音工单（#8/#10 之后的声音设置），本工单固定默认音。
fn toast_xml(title: &str, body: &str, silent: bool) -> String {
    let audio = if silent {
        "<audio silent=\"true\"/>"
    } else {
        ""
    };
    format!(
        "<toast activationType=\"foreground\" scenario=\"default\">\
         <visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual>\
         {}</toast>",
        escape_xml(title),
        escape_xml(body),
        audio
    )
}

/// XML 文本节点转义：标题/正文来自通知源，必须防止破坏 XML 结构。
fn escape_xml(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn created_shortcut_reads_back_target_and_aumid() {
        let dir = TempDir::new("toast-shortcut");
        let link = dir.path().join(SHORTCUT_FILE_NAME);
        let exe = std::env::current_exe().expect("当前测试 exe");
        unsafe { create_shortcut(&link, &exe) }.expect("创建快捷方式");

        assert_eq!(unsafe { shortcut_target(&link) }, Some(exe));
        assert_eq!(unsafe { shortcut_aumid(&link) }, Some(AUMID.to_owned()));
    }

    #[test]
    fn toast_xml_contains_generic_binding_and_text() {
        let xml = toast_xml("标题", "正文", false);
        assert!(xml.contains("template=\"ToastGeneric\""));
        assert!(xml.contains("<text>标题</text>"));
        assert!(xml.contains("<text>正文</text>"));
        assert!(!xml.contains("silent=\"true\""), "默认应保留系统提示音");
    }

    #[test]
    fn toast_xml_can_request_silent_audio() {
        let xml = toast_xml("标题", "正文", true);
        assert!(xml.contains("<audio silent=\"true\"/>"));
    }

    #[test]
    fn toast_xml_escapes_user_text() {
        let xml = toast_xml("a&b<c>\"d\"'e'", "x<y>", false);
        assert!(xml.contains("<text>a&amp;b&lt;c&gt;&quot;d&quot;&apos;e&apos;</text>"));
        assert!(xml.contains("<text>x&lt;y&gt;</text>"));
        assert!(!xml.contains("<script>"));
    }

    #[test]
    fn escape_xml_leaves_plain_text_untouched() {
        assert_eq!(escape_xml("普通文本 123"), "普通文本 123");
    }

    #[test]
    fn shortcut_path_uses_the_registered_file_name() {
        let path = shortcut_path(Path::new(
            r"C:\Users\me\AppData\Roaming\Microsoft\Windows\Start Menu\Programs",
        ));
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some(SHORTCUT_FILE_NAME)
        );
        assert!(path
            .to_string_lossy()
            .ends_with("Programs\\气泡工具 Bubble Tool.lnk"));
    }

    #[test]
    fn same_path_ignores_ascii_case() {
        assert!(same_path(
            Path::new(r"C:\Tools\BubbleTool.exe"),
            Path::new(r"c:\tools\bubbletool.exe")
        ));
        assert!(!same_path(
            Path::new(r"C:\Tools\BubbleTool.exe"),
            Path::new(r"C:\Tools\Other.exe")
        ));
    }

    #[test]
    fn shortcut_is_reused_only_when_target_and_aumid_match() {
        let exe = Path::new(r"C:\Users\me\AppData\Local\Programs\BubbleTool\BubbleTool.exe");
        assert!(shortcut_is_current(Some(exe), Some(AUMID), exe));
        assert!(
            !shortcut_is_current(Some(exe), None, exe),
            "安装器创建的普通快捷方式缺少 AUMID，首次运行必须重建"
        );
        assert!(!shortcut_is_current(Some(exe), Some("Other.App"), exe));
        assert!(!shortcut_is_current(
            Some(Path::new(r"C:\Old\BubbleTool.exe")),
            Some(AUMID),
            exe
        ));
    }

    /// 历史遗留条目按「目标失效」判定：带本 AUMID 但指向已删除路径即需改写。
    #[test]
    fn legacy_shortcut_detection_checks_aumid_then_target() {
        let exe = Path::new(r"D:\staging\BubbleTool-0.1.8.exe");
        // 无 AUMID 的普通快捷方式不动。
        assert!(!needs_legacy_repair(None, None, exe));
        assert!(!needs_legacy_repair(Some("Other.App"), None, exe));
        // 同 AUMID 且目标已是当前 exe 不动。
        assert!(!needs_legacy_repair(Some(AUMID), Some(exe), exe));
        // 同 AUMID 但目标缺失或过期才改写。
        assert!(needs_legacy_repair(
            Some(AUMID),
            Some(Path::new(
                r"D:\gone\.qoder\worktrees\agent\target\debug\BubbleTool.exe"
            )),
            exe
        ));
    }

    #[test]
    fn rewritten_shortcut_keeps_aumid_and_points_to_new_exe() {
        let dir = TempDir::new("toast-rewrite");
        let old_exe = std::env::current_exe().expect("当前测试 exe");
        let link = dir.path().join("遗留 BubbleTool.lnk");
        unsafe { create_shortcut(&link, &old_exe) }.expect("创建旧快捷方式");

        // 模拟版本升级后 exe 换了位置。
        let new_exe = dir.path().join("BubbleTool-0.1.9.exe");
        std::fs::write(&new_exe, b"placeholder").expect("写入占位 exe");
        unsafe { rewrite_shortcut(&link, &new_exe) }.expect("改写目标");

        // Shell 写回的是短文件名形式（8.3），目录可能被截断；只比对 exe 名。
        let target = unsafe { shortcut_target(&link) }.expect("读回目标");
        assert!(
            target
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with("bubbletool-0.1.9.exe"),
            "目标应指向新 exe：{target:?}"
        );
        assert!(
            target
                .to_string_lossy()
                .to_ascii_lowercase()
                .contains("bubble-tool-test-toast-rewrite"),
            "目标应仍在本测试临时目录下：{target:?}"
        );
        assert_eq!(
            unsafe { shortcut_aumid(&link) },
            Some(AUMID.to_owned()),
            "改写目标不得丢掉 AUMID 属性，否则通知归组会失效"
        );
    }
}
