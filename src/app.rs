//! eframe 应用：承载设置窗口，接收托盘事件，管理进程生命周期。

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tracing::{error, info};
use windows::Win32::Foundation::HWND;

use crate::core::config::{AppPaths, SettingsStore};
use crate::i18n::t;
use crate::platform::win::autostart;
use crate::platform::win::tray::{Tray, TrayEvent};
use crate::platform::win::win_util::{self, UiWindow};
use crate::ui::settings::{self, SettingsAction};

/// 从 eframe 创建上下文取得原生窗口句柄，供托盘线程直接显示/关闭窗口。
fn window_handle(cc: &eframe::CreationContext<'_>) -> Option<HWND> {
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut core::ffi::c_void)),
        _ => None,
    }
}

/// 设置页底部的操作结果提示。
struct Status {
    text: String,
    is_error: bool,
}

impl Status {
    fn success(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
        }
    }
}

pub struct BubbleApp {
    paths: AppPaths,
    store: SettingsStore,
    tray: Option<Tray>,
    ui: Arc<UiWindow>,
    quitting: bool,
    show_on_first_frame: bool,
    window_visible: bool,
    status: Option<Status>,
}

impl BubbleApp {
    pub fn new(cc: &eframe::CreationContext<'_>, paths: AppPaths, store: SettingsStore) -> Self {
        let ui = Arc::new(UiWindow::new());
        if let Some(hwnd) = window_handle(cc) {
            ui.set_handle(hwnd);
        } else {
            error!("无法取得设置窗口句柄，托盘将无法直接唤出窗口");
        }
        let ctx = cc.egui_ctx.clone();
        let tray = match Tray::start(Arc::new(move || ctx.request_repaint()), ui.clone()) {
            Ok(tray) => Some(tray),
            Err(error) => {
                error!("托盘启动失败：{error:#}");
                None
            }
        };
        if tray.is_none() {
            error!("托盘不可用，改为直接显示设置窗口");
        }
        let show_on_first_frame = tray.is_none();
        Self {
            paths,
            store,
            tray,
            ui,
            quitting: false,
            show_on_first_frame,
            window_visible: false,
            status: None,
        }
    }

    fn handle_tray_event(&mut self, ctx: &egui::Context, event: TrayEvent) {
        match event {
            TrayEvent::Settings => {
                info!("唤出设置窗口");
                self.show_settings(ctx);
            }
            TrayEvent::Exit => {
                info!("收到退出请求，关闭应用");
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn show_settings(&mut self, ctx: &egui::Context) {
        self.window_visible = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn hide_settings(&mut self, ctx: &egui::Context) {
        self.window_visible = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn set_autostart(&mut self, enabled: bool) {
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                error!(%error, "无法获取当前 exe 路径");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.autostart_failed")
                )));
                return;
            }
        };
        if let Err(error) = autostart::apply(enabled, &exe) {
            error!(%error, enabled, "切换开机自启失败");
            self.status = Some(Status::error(format!(
                "{}：{error}",
                t("settings.autostart_failed")
            )));
            return;
        }
        match self.store.set_autostart(enabled) {
            Ok(()) => {
                info!(enabled, "开机自启设置已保存");
                self.status = Some(Status::success(t("settings.saved")));
            }
            Err(error) => {
                error!(%error, "保存设置失败");
                self.status = Some(Status::error(format!(
                    "{}：{error}",
                    t("settings.persist_failed")
                )));
            }
        }
    }

    fn open_dir(&mut self, path: PathBuf) {
        if let Err(error) = win_util::open_path(&path) {
            error!(%error, path = %path.display(), "打开目录失败");
            self.status = Some(Status::error(format!(
                "{}：{error}",
                t("settings.open_failed")
            )));
        }
    }

    fn handle_action(&mut self, action: SettingsAction) {
        match action {
            SettingsAction::SetAutostart(enabled) => self.set_autostart(enabled),
            SettingsAction::OpenDataDir => self.open_dir(self.paths.data_dir.clone()),
            SettingsAction::OpenLogsDir => self.open_dir(self.paths.logs_dir.clone()),
        }
    }
}

impl eframe::App for BubbleApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let events = self.tray.as_ref().map(Tray::poll).unwrap_or_default();
        for event in events {
            self.handle_tray_event(ctx, event);
        }

        if self.ui.exit_requested() {
            self.quitting = true;
        }

        if self.quitting {
            // 正在退出：不要取消关闭请求，让 eframe 结束事件循环。
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        if self.show_on_first_frame {
            self.show_on_first_frame = false;
            self.ui.show();
            self.show_settings(ctx);
        }

        if ctx.input(|input| input.viewport().close_requested()) && self.tray.is_some() {
            // 托盘常驻：关闭窗口只隐藏，进程继续运行。
            self.hide_settings(ctx);
        }

        // eframe 会在首帧渲染后强制显示窗口；只要逻辑上仍应隐藏就把它压回去。
        if !self.window_visible && !self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        let mut action = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            action = settings::general_page(
                ui,
                self.store.settings(),
                &self.paths,
                self.status
                    .as_ref()
                    .map(|status| (status.text.as_str(), status.is_error)),
            );
        });
        if let Some(action) = action {
            self.handle_action(action);
        }
    }
}
