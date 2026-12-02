//! 托盘常驻图标：隐藏窗口 + `Shell_NotifyIconW` + 右键菜单。
//!
//! 行为：
//! - 独立线程创建 `WS_POPUP` + `WS_EX_TOOLWINDOW` 的隐藏窗口（**不是**
//!   `HWND_MESSAGE`，否则 `SetForegroundWindow` 无效、菜单一点就消失）；
//! - 左键单击或二次启动唤出预览面板（不显示、不激活设置窗口）；
//! - 右键菜单：监控预览 / 暂停通知（子菜单：1 小时、今天、恢复） /
//!   通知历史 / 设置 / 检查更新 / 退出；预览为占位回调，通知历史直接
//!   唤出设置的历史页；
//! - 暂停状态由 UI 线程通过 [`Tray::apply_state`] 注入，菜单勾选与 tooltip
//!   随之刷新；
//! - `TaskbarCreated` 广播时重建图标，资源管理器重启后自动恢复；
//! - 退出只发事件给 UI 线程，由 UI 线程关闭最后一个窗口结束进程。

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crossbeam_channel::{unbounded, Receiver, Sender};
use tracing::{debug, info, warn};
use windows::core::{w, GUID, PCWSTR};
use windows::Win32::Foundation::{GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP,
    NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::core::notify::channel::BalloonSink;
use crate::core::notify::Notification;
use crate::i18n::t;
use crate::ui::bubble::layout::RectPx;

use super::single_instance::{show_settings_message_id, TRAY_CLASS_NAME};
use super::win_util::{fill_fixed, wide, UiWindow};

const TRAY_UID: u32 = 1;
const WM_TRAY: u32 = WM_APP + 9;
/// 托盘线程内部退出消息，与外部 WM_CLOSE 区分，避免退出瞬间闪现窗口。
const WM_TRAY_SHUTDOWN: u32 = WM_APP + 10;
/// UI 线程更新暂停状态后，提示托盘线程刷新 tooltip。
const WM_TRAY_REFRESH_TIP: u32 = WM_APP + 11;
const TIMER_MENU: usize = 12;

const CMD_PREVIEW: u32 = 1;
const CMD_HISTORY: u32 = 3;
const CMD_SETTINGS: u32 = 4;
const CMD_CHECK_UPDATES: u32 = 5;
const CMD_EXIT: u32 = 6;
const CMD_PAUSE_ONE_HOUR: u32 = 20;
const CMD_PAUSE_TODAY: u32 = 21;
const CMD_PAUSE_RESUME: u32 = 22;

/// 托盘「暂停通知」子菜单的操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseRequest {
    OneHour,
    Today,
    Resume,
}

/// 当前暂停时长的类型；`Active` 表示从设置文件恢复、来源未知。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseKind {
    OneHour,
    Today,
    Active,
}

/// UI 线程算好的托盘展示状态（tooltip 文案 + 勾选状态）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayState {
    /// `None` 表示未暂停；`Some(Active)` 表示暂停中但不知道具体时长。
    pub paused_kind: Option<PauseKind>,
    pub tooltip: String,
}

impl Default for TrayState {
    fn default() -> Self {
        Self {
            paused_kind: None,
            tooltip: t("app.tray_tooltip").to_owned(),
        }
    }
}

/// 单个暂停菜单项的纯状态，便于单测勾选/置灰映射。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PauseMenuItem {
    pub request: PauseRequest,
    pub label: &'static str,
    pub enabled: bool,
    pub checked: bool,
}

/// 暂停子菜单的三项状态：未暂停时「恢复通知」置灰。
pub fn pause_menu_items(state: &TrayState) -> [PauseMenuItem; 3] {
    let paused = state.paused_kind.is_some();
    [
        PauseMenuItem {
            request: PauseRequest::OneHour,
            label: t("tray.menu.pause.one_hour"),
            enabled: true,
            checked: state.paused_kind == Some(PauseKind::OneHour),
        },
        PauseMenuItem {
            request: PauseRequest::Today,
            label: t("tray.menu.pause.today"),
            enabled: true,
            checked: state.paused_kind == Some(PauseKind::Today),
        },
        PauseMenuItem {
            request: PauseRequest::Resume,
            label: t("tray.menu.pause.resume"),
            enabled: paused,
            checked: false,
        },
    ]
}

fn command_for(request: PauseRequest) -> u32 {
    match request {
        PauseRequest::OneHour => CMD_PAUSE_ONE_HOUR,
        PauseRequest::Today => CMD_PAUSE_TODAY,
        PauseRequest::Resume => CMD_PAUSE_RESUME,
    }
}

fn pause_request(command: u32) -> Option<PauseRequest> {
    match command {
        CMD_PAUSE_ONE_HOUR => Some(PauseRequest::OneHour),
        CMD_PAUSE_TODAY => Some(PauseRequest::Today),
        CMD_PAUSE_RESUME => Some(PauseRequest::Resume),
        _ => None,
    }
}

/// 托盘向 UI 线程发送的事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    /// 左键单击或二次启动请求唤出预览面板（#14）。
    Preview,
    /// 右键菜单「设置」请求唤出设置窗口。
    Settings,
    /// 右键菜单「通知历史」：唤出设置窗口并切到历史页。
    History,
    /// 托盘菜单「退出」。
    Exit,
    /// 托盘「暂停通知」子菜单的选择；由 UI 线程持久化并回写状态。
    Pause(PauseRequest),
}

/// 托盘菜单文案，顺序即菜单顺序（退出前有一道分隔线）。
pub fn menu_labels() -> [&'static str; 6] {
    [
        t("tray.menu.preview"),
        t("tray.menu.pause"),
        t("tray.menu.history"),
        t("tray.menu.settings"),
        t("tray.menu.check_updates"),
        t("tray.menu.exit"),
    ]
}

struct Ctx {
    tx: Sender<TrayEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    ui: Arc<UiWindow>,
    icon: HICON,
    taskbar_msg: u32,
    show_msg: u32,
    icon_adds: Arc<AtomicU32>,
    /// UI 线程写入、托盘线程读取的展示状态。
    state: Arc<Mutex<TrayState>>,
}

fn send_event(ctx: &Ctx, event: TrayEvent) -> bool {
    let sent = ctx.tx.send(event).is_ok();
    (ctx.wake)();
    sent
}

/// 左键/二次启动：只投递预览事件并唤醒 UI，不显示或激活设置窗口（#14）。
///
/// 隐藏的根窗口收不到 `WM_PAINT`，必须用 `poke` 让它跑一帧处理本事件；
/// `poke` 不激活窗口，面板自身负责获焦以支持 Esc 与失焦关闭。
fn request_preview(ctx: &Ctx) -> bool {
    let sent = send_event(ctx, TrayEvent::Preview);
    ctx.ui.poke();
    sent
}

/// 唤出设置窗口：先投递事件，再用 Win32 显示窗口（隐藏的 winit 窗口收不到重绘唤醒）。
fn show_settings(ctx: &Ctx) -> bool {
    let sent = send_event(ctx, TrayEvent::Settings);
    ctx.ui.show();
    sent
}

/// 退出：置退出标志并显示窗口，让 egui 跑一帧后关闭事件循环。
fn request_exit(ctx: &Ctx) {
    let _ = send_event(ctx, TrayEvent::Exit);
    ctx.ui.request_exit();
}

fn add_icon(hwnd: HWND, icon: HICON, tip: &str) -> bool {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        ..Default::default()
    };
    fill_fixed(&mut data.szTip, tip);
    unsafe {
        if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            return true;
        }
        // 资源管理器里已有残留时，ADD 会失败，用 MODIFY 顶掉。
        Shell_NotifyIconW(NIM_MODIFY, &data).as_bool()
    }
}

/// 只更新托盘 tooltip（暂停状态变化时由 UI 线程触发）。
fn update_tip(hwnd: HWND, tip: &str) {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        uFlags: NIF_TIP,
        ..Default::default()
    };
    fill_fixed(&mut data.szTip, tip);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
    }
}

/// 读取 UI 线程写入的展示状态；锁中毒时仍取回最近一次写入的值。
fn current_state(state: &Arc<Mutex<TrayState>>) -> TrayState {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn remove_icon(hwnd: HWND) {
    let data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        ..Default::default()
    };
    unsafe {
        if Shell_NotifyIconW(NIM_DELETE, &data).as_bool() {
            debug!("托盘图标已移除");
        }
    }
}

/// 托盘气泡提示，用于占位菜单项的可观察反馈。
fn notify(hwnd: HWND, title: &str, body: &str) {
    let _ = BalloonHandle {
        hwnd,
        uid: TRAY_UID,
    }
    .show_balloon(title, body);
}

/// 托盘图标的 balloon 句柄：系统通知回退需要从 UI 线程直接发 `NIF_INFO`。
#[derive(Clone, Copy, Debug)]
pub struct BalloonHandle {
    hwnd: HWND,
    uid: u32,
}

impl BalloonHandle {
    /// 在托盘图标上弹一条系统 balloon；返回 `Shell_NotifyIconW` 是否成功。
    pub fn show_balloon(&self, title: &str, body: &str) -> bool {
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.uid,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        fill_fixed(&mut data.szInfoTitle, title);
        fill_fixed(&mut data.szInfo, body);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() }
    }
}

/// 系统通知回退用的托盘 balloon；托盘不可用（`None`）时发送即失败。
#[derive(Clone, Copy, Debug)]
pub struct TrayBalloon {
    handle: Option<BalloonHandle>,
}

impl TrayBalloon {
    pub fn new(tray: Option<&Tray>) -> Self {
        Self {
            handle: tray.map(Tray::balloon_handle),
        }
    }

    pub fn is_available(&self) -> bool {
        self.handle.is_some()
    }
}

impl BalloonSink for TrayBalloon {
    fn show(&mut self, notification: &Notification) -> Result<(), String> {
        let handle = self
            .handle
            .ok_or_else(|| "托盘不可用，无法发送 balloon".to_owned())?;
        if handle.show_balloon(&notification.title, &notification.body) {
            Ok(())
        } else {
            Err("Shell_NotifyIconW NIF_INFO 失败".to_owned())
        }
    }
}

/// 托盘鼠标动作：左键切换预览面板，右键弹出菜单。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayMouseAction {
    Preview,
    ContextMenu,
}

/// 托盘回传的鼠标消息 → 面板动作；纯映射便于单测（#14）。
fn tray_mouse_action(message: u32) -> Option<TrayMouseAction> {
    match message {
        WM_LBUTTONUP => Some(TrayMouseAction::Preview),
        WM_RBUTTONUP => Some(TrayMouseAction::ContextMenu),
        _ => None,
    }
}

fn popup_menu(state: &TrayState) -> windows::core::Result<HMENU> {
    let labels = menu_labels();
    let labels: Vec<Vec<u16>> = labels.iter().map(|label| wide(label)).collect();
    let pause_label = wide(t("tray.menu.pause"));
    let items = pause_menu_items(state);
    let item_labels: Vec<Vec<u16>> = items.iter().map(|item| wide(item.label)).collect();
    unsafe {
        let menu = CreatePopupMenu()?;
        let submenu = CreatePopupMenu()?;
        let append = |flags: MENU_ITEM_FLAGS, id: u32, label: PCWSTR| {
            let _ = AppendMenuW(menu, flags, id as usize, label);
        };
        // 暂停子菜单：勾选当前时长；未暂停时「恢复通知」置灰。
        for (index, item) in items.iter().enumerate() {
            let mut flags = MF_STRING;
            if item.checked {
                flags |= MF_CHECKED;
            }
            if !item.enabled {
                flags |= MF_GRAYED;
            }
            let _ = AppendMenuW(
                submenu,
                flags,
                command_for(item.request) as usize,
                PCWSTR(item_labels[index].as_ptr()),
            );
        }
        append(MF_STRING, CMD_PREVIEW, PCWSTR(labels[0].as_ptr()));
        let _ = AppendMenuW(
            menu,
            MF_POPUP | MF_STRING,
            submenu.0 as usize,
            PCWSTR(pause_label.as_ptr()),
        );
        append(MF_STRING, CMD_HISTORY, PCWSTR(labels[2].as_ptr()));
        append(MF_STRING, CMD_SETTINGS, PCWSTR(labels[3].as_ptr()));
        append(MF_STRING, CMD_CHECK_UPDATES, PCWSTR(labels[4].as_ptr()));
        append(MF_SEPARATOR, 0, PCWSTR::null());
        append(MF_STRING, CMD_EXIT, PCWSTR(labels[5].as_ptr()));
        Ok(menu)
    }
}

fn show_menu(hwnd: HWND, ctx: &Ctx) {
    let state = current_state(&ctx.state);
    let Ok(menu) = popup_menu(&state) else {
        warn!("创建托盘菜单失败");
        return;
    };
    let mut point = POINT::default();
    let command = unsafe {
        let _ = GetCursorPos(&mut point);
        // 不先给前台，菜单会因焦点切换立刻消失。
        let _ = SetForegroundWindow(hwnd);
        let _ = SetTimer(hwnd, TIMER_MENU, 16, None);
        let command = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            point.x,
            point.y,
            0,
            hwnd,
            None,
        )
        .0 as u32;
        let _ = KillTimer(hwnd, TIMER_MENU);
        // 收尾：让菜单彻底消失。
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        command
    };
    if let Some(request) = pause_request(command) {
        info!(?request, "托盘菜单请求切换暂停状态");
        send_event(ctx, TrayEvent::Pause(request));
        return;
    }
    match command {
        CMD_SETTINGS => {
            show_settings(ctx);
        }
        CMD_EXIT => {
            request_exit(ctx);
        }
        CMD_HISTORY => {
            let _ = send_event(ctx, TrayEvent::History);
            ctx.ui.show();
        }
        CMD_PREVIEW => {
            request_preview(ctx);
        }
        CMD_CHECK_UPDATES => placeholder(hwnd, "检查更新"),
        _ => {}
    }
}

fn placeholder(hwnd: HWND, item: &str) {
    info!(item, "占位菜单项被点击，等待后续工单实现");
    notify(
        hwnd,
        t("tray.placeholder_title"),
        t("tray.placeholder_body"),
    );
}

fn rebuild_icon(hwnd: HWND, ctx: &Ctx) {
    let tip = current_state(&ctx.state).tooltip;
    let added = add_icon(hwnd, ctx.icon, &tip);
    ctx.icon_adds.fetch_add(1, Ordering::Relaxed);
    if added {
        info!("资源管理器重启后已恢复托盘图标");
    } else {
        warn!("资源管理器重启后恢复托盘图标失败");
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Ctx;
    if ctx_ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let ctx = &*ctx_ptr;
    if msg == WM_TRAY {
        match tray_mouse_action((lp.0 as u32) & 0xffff) {
            Some(TrayMouseAction::Preview) => {
                request_preview(ctx);
            }
            Some(TrayMouseAction::ContextMenu) => show_menu(hwnd, ctx),
            None => {}
        }
        return LRESULT(0);
    }
    if ctx.show_msg != 0 && msg == ctx.show_msg {
        // 二次启动：与左键一致，唤出预览面板而不是设置窗口（plan.md §2.1）。
        return LRESULT(request_preview(ctx) as isize);
    }
    if msg == WM_TRAY_REFRESH_TIP {
        let tip = current_state(&ctx.state).tooltip;
        update_tip(hwnd, &tip);
        return LRESULT(0);
    }
    if ctx.taskbar_msg != 0 && msg == ctx.taskbar_msg {
        rebuild_icon(hwnd, ctx);
        return LRESULT(0);
    }
    match msg {
        WM_CLOSE => {
            // 外部关闭托盘窗口时一并退出应用，避免留下没有托盘的幽灵进程。
            info!("托盘窗口收到 WM_CLOSE，请求退出应用");
            request_exit(ctx);
            remove_icon(hwnd);
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_TRAY_SHUTDOWN => {
            remove_icon(hwnd);
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// 托盘句柄与事件通道。Drop 时移除图标并结束托盘线程。
pub struct Tray {
    hwnd: HWND,
    events: Receiver<TrayEvent>,
    thread: Option<JoinHandle<()>>,
    icon_adds: Arc<AtomicU32>,
    state: Arc<Mutex<TrayState>>,
}

impl Tray {
    /// 启动托盘线程。
    ///
    /// `wake` 用于窗口可见时唤醒 egui 重绘；`ui` 是隐藏状态下真正操作窗口的桥。
    pub fn start(wake: Arc<dyn Fn() + Send + Sync>, ui: Arc<UiWindow>) -> anyhow::Result<Self> {
        let (event_tx, event_rx) = unbounded();
        let (ready_tx, ready_rx) = crossbeam_channel::bounded(1);
        let icon_adds = Arc::new(AtomicU32::new(0));
        let thread_icon_adds = icon_adds.clone();
        let state = Arc::new(Mutex::new(TrayState::default()));
        let thread_state = state.clone();
        let thread = std::thread::Builder::new()
            .name("bubble-tool-tray".into())
            .spawn(move || unsafe {
                let Ok(module) = GetModuleHandleW(None) else {
                    let _ = ready_tx.send(Err("GetModuleHandleW 失败".to_string()));
                    return;
                };
                let hinst = HINSTANCE(module.0);
                let class_name = wide(TRAY_CLASS_NAME);
                let window_name = wide(t("app.name"));
                let window_class = WNDCLASSW {
                    style: WNDCLASS_STYLES(0),
                    lpfnWndProc: Some(wndproc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinst,
                    hIcon: HICON::default(),
                    hCursor: HCURSOR::default(),
                    hbrBackground: HBRUSH::default(),
                    lpszMenuName: PCWSTR::null(),
                    lpszClassName: PCWSTR(class_name.as_ptr()),
                };
                if RegisterClassW(&window_class) == 0 {
                    debug!(
                        error = GetLastError().0,
                        "RegisterClassW 未成功（可能已注册）"
                    );
                }
                let hwnd = match CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    PCWSTR(class_name.as_ptr()),
                    PCWSTR(window_name.as_ptr()),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    hinst,
                    None,
                ) {
                    Ok(hwnd) => hwnd,
                    Err(error) => {
                        let _ = ready_tx.send(Err(format!("创建托盘窗口失败：{error}")));
                        return;
                    }
                };
                // 托盘图标来自 exe 内嵌资源（build.rs / winres，资源 id 1）。
                const APP_ICON_RESOURCE: u16 = 1;
                let icon = match LoadIconW(hinst, PCWSTR(APP_ICON_RESOURCE as usize as *const u16))
                {
                    Ok(icon) => icon,
                    Err(error) => {
                        warn!("加载应用图标资源失败，回退系统默认图标：{error}");
                        match LoadIconW(HINSTANCE::default(), IDI_APPLICATION) {
                            Ok(icon) => icon,
                            Err(error) => {
                                let _ =
                                    ready_tx.send(Err(format!("加载占位托盘图标失败：{error}")));
                                return;
                            }
                        }
                    }
                };
                let ctx = Box::new(Ctx {
                    tx: event_tx,
                    wake,
                    ui,
                    icon,
                    taskbar_msg: RegisterWindowMessageW(w!("TaskbarCreated")),
                    show_msg: show_settings_message_id(),
                    icon_adds: thread_icon_adds,
                    state: thread_state,
                });
                let ctx_ptr = Box::into_raw(ctx);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);
                let added = add_icon(hwnd, icon, &current_state(&(*ctx_ptr).state).tooltip);
                (*ctx_ptr).icon_adds.fetch_add(1, Ordering::Relaxed);
                if added {
                    info!("托盘图标已添加");
                } else {
                    warn!("Shell_NotifyIconW 添加托盘图标失败，窗口仍继续服务");
                }
                let _ = ready_tx.send(Ok(hwnd.0 as isize));

                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                remove_icon(hwnd);
                drop(Box::from_raw(ctx_ptr));
            })?;
        let hwnd = match ready_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(hwnd)) => HWND(hwnd as *mut _),
            Ok(Err(error)) => anyhow::bail!("托盘启动失败：{error}"),
            Err(_) => anyhow::bail!("托盘启动超时"),
        };
        Ok(Self {
            hwnd,
            events: event_rx,
            thread: Some(thread),
            icon_adds,
            state,
        })
    }

    /// 更新暂停展示状态并刷新 tooltip；菜单在下次右键时按新状态构建。
    pub fn apply_state(&self, state: TrayState) {
        *self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
        unsafe {
            let _ = PostMessageW(self.hwnd, WM_TRAY_REFRESH_TIP, WPARAM(0), LPARAM(0));
        }
    }

    /// 取出当前所有待处理事件。
    pub fn poll(&self) -> Vec<TrayEvent> {
        self.events.try_iter().collect()
    }

    /// 供系统通知回退使用的 balloon 句柄。
    pub fn balloon_handle(&self) -> BalloonHandle {
        BalloonHandle {
            hwnd: self.hwnd,
            uid: TRAY_UID,
        }
    }

    /// 托盘图标的屏幕矩形（物理像素），用于把预览面板贴到图标旁边（#14）。
    ///
    /// 图标被折叠进溢出区或任务栏尚未就绪时返回 `None`，调用方回退到主屏右下。
    pub fn icon_rect(&self) -> Option<RectPx> {
        let identifier = NOTIFYICONIDENTIFIER {
            cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_UID,
            guidItem: GUID::zeroed(),
        };
        let rect = unsafe { Shell_NotifyIconGetRect(&identifier).ok()? };
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        (width > 0 && height > 0).then_some(RectPx {
            x: rect.left,
            y: rect.top,
            width,
            height,
        })
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        debug!(
            icon_adds = self.icon_adds.load(Ordering::Relaxed),
            "托盘即将退出"
        );
        unsafe {
            let _ = PostMessageW(self.hwnd, WM_TRAY_SHUTDOWN, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_labels_follow_ticket_order() {
        assert_eq!(
            menu_labels(),
            [
                "监控预览",
                "暂停通知",
                "通知历史",
                "设置",
                "检查更新",
                "退出"
            ]
        );
    }

    fn state(paused_kind: Option<PauseKind>) -> TrayState {
        TrayState {
            paused_kind,
            tooltip: "托盘".to_owned(),
        }
    }

    #[test]
    fn pause_menu_disables_resume_while_not_paused() {
        let items = pause_menu_items(&state(None));
        assert_eq!(
            items.map(|item| item.request),
            [
                PauseRequest::OneHour,
                PauseRequest::Today,
                PauseRequest::Resume
            ]
        );
        assert!(items[0].enabled && items[1].enabled, "暂停项始终可点");
        assert!(!items[0].checked && !items[1].checked);
        assert!(!items[2].enabled, "未暂停时恢复通知置灰");
    }

    #[test]
    fn pause_menu_checks_the_one_hour_duration() {
        let items = pause_menu_items(&state(Some(PauseKind::OneHour)));
        assert!(items[0].checked, "暂停 1 小时应立即勾选");
        assert!(!items[1].checked);
        assert!(items[2].enabled, "暂停期间可恢复");
    }

    #[test]
    fn pause_menu_checks_the_today_duration() {
        let items = pause_menu_items(&state(Some(PauseKind::Today)));
        assert!(!items[0].checked);
        assert!(items[1].checked, "暂停今天应立即勾选");
        assert!(items[2].enabled);
    }

    #[test]
    fn pause_menu_after_restart_resumes_without_a_specific_check() {
        // 重启后只知道仍在暂停，不知道用户当初选的是哪种时长。
        let items = pause_menu_items(&state(Some(PauseKind::Active)));
        assert!(!items[0].checked && !items[1].checked);
        assert!(items[2].enabled, "从磁盘恢复的暂停仍可立即恢复");
    }

    #[test]
    fn pause_commands_roundtrip() {
        for request in [
            PauseRequest::OneHour,
            PauseRequest::Today,
            PauseRequest::Resume,
        ] {
            assert_eq!(pause_request(command_for(request)), Some(request));
        }
        assert_eq!(pause_request(0), None, "非暂停命令不映射");
        assert_eq!(pause_request(CMD_SETTINGS), None);
    }

    #[test]
    fn pause_menu_labels_are_i18n() {
        let items = pause_menu_items(&state(None));
        assert_eq!(items[0].label, "暂停 1 小时");
        assert_eq!(items[1].label, "暂停今天");
        assert_eq!(items[2].label, "恢复通知");
    }

    #[test]
    fn apply_state_publishes_the_tooltip_and_check_state() {
        let ui = Arc::new(UiWindow::new());
        let tray = Tray::start(Arc::new(|| {}), ui).expect("托盘应能启动");
        let state = TrayState {
            paused_kind: Some(PauseKind::Today),
            tooltip: "已暂停至 00:00".to_owned(),
        };
        tray.apply_state(state.clone());
        assert_eq!(current_state(&tray.state), state, "状态应写入共享槽位");
        assert_eq!(
            pause_menu_items(&state)[1],
            PauseMenuItem {
                request: PauseRequest::Today,
                label: "暂停今天",
                enabled: true,
                checked: true,
            }
        );
    }

    #[test]
    fn tray_mouse_messages_map_left_to_preview_and_right_to_the_menu() {
        assert_eq!(
            tray_mouse_action(WM_LBUTTONUP),
            Some(TrayMouseAction::Preview),
            "左键应唤出预览面板"
        );
        assert_eq!(
            tray_mouse_action(WM_RBUTTONUP),
            Some(TrayMouseAction::ContextMenu),
            "右键菜单保持不变"
        );
        assert_eq!(tray_mouse_action(WM_MOUSEMOVE), None, "其他消息不触发动作");
    }

    #[test]
    fn tray_serves_activation_and_recovers_after_taskbar_created() {
        let ui = Arc::new(UiWindow::new());
        let tray = Tray::start(Arc::new(|| {}), ui).expect("托盘应能启动");

        // 直投唤出消息，避免其他运行中的实例占用同名窗口类导致误判。
        let message = super::super::single_instance::show_settings_message_id();
        assert_ne!(message, 0);
        let mut reply = 0usize;
        let sent = unsafe {
            SendMessageTimeoutW(
                tray.hwnd,
                message,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                1500,
                Some(&mut reply),
            )
        };
        assert!(
            sent.0 != 0 && reply == 1,
            "托盘窗口应响应唤出消息：reply={reply}"
        );
        let events = tray.poll();
        assert!(
            events.contains(&TrayEvent::Preview),
            "二次启动应唤出预览面板：{events:?}"
        );

        let before = tray.icon_adds.load(Ordering::Relaxed);
        let taskbar = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        assert_ne!(taskbar, 0);
        unsafe {
            SendMessageW(tray.hwnd, taskbar, WPARAM(0), LPARAM(0));
        }
        assert!(
            tray.icon_adds.load(Ordering::Relaxed) > before,
            "TaskbarCreated 后应重建托盘图标"
        );
    }

    #[test]
    fn tray_balloon_reports_unavailable_without_a_tray() {
        let mut balloon = TrayBalloon::new(None);
        assert!(!balloon.is_available());
        assert!(
            balloon
                .show(&Notification::reminder("标题", "正文"))
                .is_err(),
            "托盘不可用时 balloon 应返回错误而不是 panic"
        );
    }
}
