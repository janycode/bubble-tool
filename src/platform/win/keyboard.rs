//! 全局低级键盘钩子（plan.md §5.9）。
//!
//! 独立线程持有隐藏窗口与 `WH_KEYBOARD_LL` 钩子：
//! - 全局开关关闭时不安装钩子（默认关闭，隐私优先）；
//! - 钩子回调把按键交给规则引擎做组合键匹配，原始按键不离开本线程，
//!   不缓存、不落盘任何按键内容；
//! - 命中规则后只把气泡文案发给 UI 线程并唤醒重绘；
//! - 系统唤醒（`WM_POWERBROADCAST`）与会话解锁/连接（`WM_WTSSESSION_CHANGE`）
//!   后重建钩子，退出时卸载。

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use tracing::{debug, error, info, warn};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::core::config::KeyHintSettings;
use crate::core::keyhint::{Hint, HookAction, HookLifecycle, KeyEvent, KeyHintMachine};

use super::win_util::wide;

const WINDOW_CLASS: &str = "BubbleToolKeyHintHook";
const WM_KEYHOOK_SET_CONFIG: u32 = WM_APP + 20;
const WM_KEYHOOK_REBUILD: u32 = WM_APP + 21;
const WM_KEYHOOK_SHUTDOWN: u32 = WM_APP + 22;
/// 钩子窗口定时器：周期汇报钩子是否仍在被系统回调（只报计数，不报按键）。
const HOOK_HEARTBEAT_TIMER: usize = 1;
const HOOK_HEARTBEAT_MS: u32 = 60_000;

/// 钩子回调被系统调用的累计次数；由定时器心跳写入日志，用于判断「已安装但收不到事件」。
static HOOK_EVENTS: AtomicU64 = AtomicU64::new(0);

/// 键盘钩子服务：持有钩子线程、设置快照与提示通道。
pub struct KeyHintService {
    hwnd: HWND,
    hints: Receiver<Hint>,
    settings: Arc<Mutex<KeyHintSettings>>,
    thread: Option<JoinHandle<()>>,
}

impl KeyHintService {
    /// 启动钩子线程；此时全局开关按默认关闭处理，需再调用 [`Self::apply_settings`]。
    pub fn start(wake: Arc<dyn Fn() + Send + Sync>) -> anyhow::Result<Self> {
        let (hint_tx, hint_rx) = unbounded();
        let (ready_tx, ready_rx) = bounded::<Result<isize, String>>(1);
        let settings = Arc::new(Mutex::new(KeyHintSettings::default()));
        let thread_settings = settings.clone();
        let thread = std::thread::Builder::new()
            .name("bubble-tool-keyhint".into())
            .spawn(move || unsafe {
                let Ok(module) = GetModuleHandleW(None) else {
                    let _ = ready_tx.send(Err("GetModuleHandleW 失败".to_string()));
                    return;
                };
                let hinst = HINSTANCE(module.0);
                let class_name = wide(WINDOW_CLASS);
                let window_name = wide("BubbleTool Key Hint");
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
                        "注册键盘钩子窗口类未成功（可能已注册）"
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
                        let _ = ready_tx.send(Err(format!("创建键盘钩子窗口失败：{error}")));
                        return;
                    }
                };
                let runtime = Runtime {
                    hmod: hinst,
                    hint_tx,
                    wake,
                    machine: KeyHintMachine::new(KeyHintSettings::default()),
                    lifecycle: HookLifecycle::default(),
                    hook: None,
                    settings: thread_settings,
                    // 诊断开关（仅调试构建生效）：放行 SendInput 注入键，
                    // 用于隐藏窗口唤醒的回归验证；release 下恒为 false。
                    allow_injected: cfg!(debug_assertions)
                        && std::env::var("BUBBLETOOL_KEYHINT_ALLOW_INJECTED")
                            .ok()
                            .as_deref()
                            == Some("1"),
                };
                RUNTIME.with(|cell| *cell.borrow_mut() = Some(runtime));
                // 会话解锁/切回本会话后重建钩子；注册失败只影响该重建路径。
                if let Err(error) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
                    warn!(%error, "注册会话通知失败，解锁后将不重建键盘钩子");
                }
                let _ = SetTimer(hwnd, HOOK_HEARTBEAT_TIMER, HOOK_HEARTBEAT_MS, None);
                let _ = ready_tx.send(Ok(hwnd.0 as isize));

                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                // Drop(Runtime) 会卸载仍挂着的钩子；会话通知随窗口销毁失效。
                RUNTIME.with(|cell| {
                    cell.borrow_mut().take();
                });
                info!(
                    target: "keyhint",
                    events = HOOK_EVENTS.load(Ordering::Relaxed),
                    "键盘钩子线程已退出"
                );
            })?;
        let hwnd = match ready_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(hwnd)) => HWND(hwnd as *mut _),
            Ok(Err(error)) => anyhow::bail!("键盘钩子启动失败：{error}"),
            Err(_) => anyhow::bail!("键盘钩子启动超时"),
        };
        Ok(Self {
            hwnd,
            hints: hint_rx,
            settings,
            thread: Some(thread),
        })
    }

    /// 下发最新设置；钩子线程按全局开关安装/卸载钩子并重编译规则表。
    pub fn apply_settings(&self, settings: &KeyHintSettings) {
        *self
            .settings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = settings.clone();
        unsafe {
            let _ = PostMessageW(self.hwnd, WM_KEYHOOK_SET_CONFIG, WPARAM(0), LPARAM(0));
        }
    }

    /// 请求重建钩子（唤醒、会话切换或 UI 侧检测到锁屏状态变化时调用）。
    pub fn rebuild(&self) {
        unsafe {
            let _ = PostMessageW(self.hwnd, WM_KEYHOOK_REBUILD, WPARAM(0), LPARAM(0));
        }
    }

    /// 取出规则引擎命中的提示文案（已通过 2 秒规则节流）。
    pub fn poll(&self) -> Vec<Hint> {
        self.hints.try_iter().collect()
    }
}

impl Drop for KeyHintService {
    fn drop(&mut self) {
        unsafe {
            let _ = PostMessageW(self.hwnd, WM_KEYHOOK_SHUTDOWN, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// 钩子线程内使用的运行期状态（只在钩子线程访问）。
struct Runtime {
    hmod: HINSTANCE,
    hint_tx: Sender<Hint>,
    wake: Arc<dyn Fn() + Send + Sync>,
    machine: KeyHintMachine,
    lifecycle: HookLifecycle,
    hook: Option<HHOOK>,
    settings: Arc<Mutex<KeyHintSettings>>,
    /// 诊断开关（仅调试构建生效）：放行注入键，用于回归测试。
    allow_injected: bool,
}

impl Runtime {
    fn apply_config(&mut self) {
        let settings = self
            .settings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let enabled = settings.enabled;
        self.machine.apply_settings(settings);
        debug!(enabled = self.machine.enabled(), "按键提示规则已更新");
        let action = self.lifecycle.set_enabled(enabled);
        self.perform(action);
    }

    fn rebuild(&mut self) {
        let action = self.lifecycle.rebuild();
        self.perform(action);
    }

    fn perform(&mut self, action: HookAction) {
        match action {
            HookAction::None => {}
            HookAction::Install => self.install(),
            HookAction::Uninstall => self.uninstall(),
            HookAction::Reinstall => {
                self.remove_hook();
                self.install();
            }
        }
    }

    fn install(&mut self) {
        // 已有句柄时先卸下，避免重建路径留下重复钩子。
        self.remove_hook();
        match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), self.hmod, 0) } {
            Ok(hook) => {
                self.hook = Some(hook);
                // 重建后丢弃睡眠/锁屏期间可能残留的按键状态，再同步切换键真实状态。
                self.machine.reset_transient();
                self.machine.set_caps_lock(current_caps_lock());
                self.lifecycle.install_result(true);
                info!("全局键盘钩子已安装");
            }
            Err(error) => {
                self.lifecycle.install_result(false);
                error!(%error, "安装全局键盘钩子失败");
            }
        }
    }

    fn uninstall(&mut self) {
        let success = self.remove_hook();
        self.lifecycle.uninstall_result(success);
        if success {
            info!("全局键盘钩子已卸载");
        }
        debug!(phase = ?self.lifecycle.phase(), "键盘钩子状态");
    }

    /// 卸载钩子；返回是否已不再挂钩（本来没有也视为成功）。
    fn remove_hook(&mut self) -> bool {
        match self.hook.take() {
            Some(hook) => match unsafe { UnhookWindowsHookEx(hook) } {
                Ok(()) => true,
                Err(error) => {
                    error!(%error, "卸载全局键盘钩子失败");
                    false
                }
            },
            None => true,
        }
    }

    fn shutdown(&mut self) {
        self.remove_hook();
        self.lifecycle = HookLifecycle::default();
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // 线程意外退出时也保证钩子被卸载。
        self.remove_hook();
    }
}

thread_local! {
    static RUNTIME: RefCell<Option<Runtime>> = const { RefCell::new(None) };
}

fn with_runtime(action: impl FnOnce(&mut Runtime)) {
    RUNTIME.with(|cell| {
        if let Some(runtime) = cell.borrow_mut().as_mut() {
            action(runtime);
        }
    });
}

/// Caps Lock 当前是否开启（钩子安装时同步给规则引擎）。
fn current_caps_lock() -> bool {
    unsafe { GetKeyState(i32::from(VK_CAPITAL.0)) & 1 != 0 }
}

unsafe extern "system" fn keyboard_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    HOOK_EVENTS.fetch_add(1, Ordering::Relaxed);
    // code 为负时应直接交给下一个钩子；code 0 表示一次按键动作。
    if code == 0 && lp.0 != 0 {
        let data = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        let vk = data.vkCode as u16;
        let down = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let injected = data.flags.contains(LLKHF_INJECTED);
        // 低级钩子在系统处理按键前回调：Caps Lock 的当前状态还没翻转，
        // 由平台层读出当前状态并取反，规则引擎据此生成「开/关」文案。
        let toggle_on = if down && vk == VK_CAPITAL.0 {
            Some(GetKeyState(i32::from(VK_CAPITAL.0)) & 1 == 0)
        } else {
            None
        };
        with_runtime(|runtime| {
            let event = KeyEvent {
                vk,
                down,
                injected: injected && !runtime.allow_injected,
                toggle_on,
            };
            if let Some(hint) = runtime.machine.handle_event(event, Instant::now()) {
                info!(target: "keyhint", rule = %hint.rule_id, "按键提示命中");
                if runtime.hint_tx.send(hint).is_ok() {
                    (runtime.wake)();
                }
            }
        });
    }
    CallNextHookEx(None, code, wp, lp)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_KEYHOOK_SET_CONFIG => {
            with_runtime(Runtime::apply_config);
            LRESULT(0)
        }
        WM_KEYHOOK_REBUILD => {
            with_runtime(Runtime::rebuild);
            LRESULT(0)
        }
        WM_KEYHOOK_SHUTDOWN => {
            with_runtime(Runtime::shutdown);
            let _ = WTSUnRegisterSessionNotification(hwnd);
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            if matches!(
                wp.0 as u32,
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMECRITICAL | PBT_APMRESUMESUSPEND
            ) {
                debug!("系统唤醒，重建键盘钩子并唤醒界面");
                with_runtime(|runtime| {
                    runtime.rebuild();
                    (runtime.wake)();
                });
            }
            LRESULT(0)
        }
        WM_WTSSESSION_CHANGE => {
            if matches!(wp.0 as u32, WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT) {
                debug!(
                    event = wp.0,
                    "会话解锁/切换回本会话，重建键盘钩子并唤醒界面"
                );
                with_runtime(|runtime| {
                    runtime.rebuild();
                    (runtime.wake)();
                });
            }
            LRESULT(0)
        }
        WM_TIMER => {
            // 心跳只报「系统是否仍在回调钩子」，不报任何按键内容。
            info!(target: "keyhint", events = HOOK_EVENTS.load(Ordering::Relaxed), "键盘钩子心跳");
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_starts_with_the_hook_disabled_and_stops_cleanly() {
        let service = KeyHintService::start(Arc::new(|| {})).expect("键盘钩子服务应能启动");
        service.apply_settings(&KeyHintSettings::default());
        assert!(service.poll().is_empty(), "默认关闭时不会产生提示");
        service.rebuild();
    }
}
