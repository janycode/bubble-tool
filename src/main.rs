#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
compile_error!("BubbleTool 仅支持 Windows");

mod app;
mod core;
mod i18n;
mod platform;
#[cfg(test)]
mod test_support;
mod ui;

use eframe::egui;

use crate::app::BubbleApp;
use crate::core::config::{
    AppPaths, LoadOutcome, SettingsStore, WINDOW_HEIGHT_MIN, WINDOW_WIDTH_MIN,
};
use crate::core::logging;
use crate::i18n::t;
use crate::platform::win::single_instance::{self, InstanceGuard};
use crate::platform::win::{autostart, win_util};

fn main() {
    let paths = AppPaths::discover();
    if let Err(error) = paths.ensure() {
        win_util::message_box_error(
            t("app.fatal"),
            &format!("无法创建数据目录 {}：{error}", paths.data_dir.display()),
        );
        return;
    }
    let _log_guard = logging::init(&paths.logs_dir);
    match logging::cleanup_old_logs(&paths.logs_dir) {
        Ok(removed) if removed > 0 => {
            tracing::info!(removed, "已清理过期日志");
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(%error, "清理过期日志失败");
        }
    }
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        data_dir = %paths.data_dir.display(),
        "BubbleTool 启动"
    );

    let _instance: Option<InstanceGuard> =
        match single_instance::acquire(&single_instance::current_mutex_name()) {
            Ok(Some(guard)) => Some(guard),
            Ok(None) => {
                tracing::info!("已有实例在运行，请求唤出预览面板");
                if single_instance::activate_existing() {
                    tracing::info!("已唤出已有实例的预览面板");
                } else {
                    tracing::warn!("未能唤出已有实例的预览面板");
                    win_util::message_box_error(t("app.fatal"), t("single_instance.failed"));
                }
                return;
            }
            Err(error) => {
                tracing::error!(%error, "创建单实例互斥体失败，继续启动");
                None
            }
        };

    let (store, outcome) = SettingsStore::load(&paths.settings_file);
    match outcome {
        LoadOutcome::Loaded => {}
        LoadOutcome::Missing => {
            if let Err(error) = store.save() {
                tracing::warn!(%error, "写入默认设置失败");
            } else {
                tracing::info!(path = %paths.settings_file.display(), "已创建设置文件");
            }
        }
        LoadOutcome::Invalid(reason) => {
            tracing::warn!(%reason, "设置文件无效，使用默认值");
        }
    }

    match std::env::current_exe() {
        Ok(exe) => {
            if let Err(error) = autostart::apply(store.settings().general.autostart, &exe) {
                tracing::error!(
                    %error,
                    autostart = store.settings().general.autostart,
                    "同步开机自启失败"
                );
            }
        }
        Err(error) => {
            tracing::error!(%error, "无法获取当前 exe 路径，跳过同步开机自启");
        }
    }

    run_app(
        paths,
        store,
        test_bubbles_requested(),
        test_toast_requested(),
    );
}

/// 调试构建专用的启动参数：启动后立即显示测试气泡（发布构建忽略）。
///
/// `--test-stack` 发送提醒/警告/紧急三条，用于验证三条堆叠与紧急常驻。
fn test_bubbles_requested() -> usize {
    #[cfg(debug_assertions)]
    {
        if std::env::args().any(|arg| arg == "--test-stack") {
            3
        } else if std::env::args().any(|arg| arg == "--test-bubble") {
            1
        } else {
            0
        }
    }
    #[cfg(not(debug_assertions))]
    {
        0
    }
}

/// 调试构建专用：`--test-toast` 启动后立即发一条仅系统通道的测试通知。
fn test_toast_requested() -> bool {
    #[cfg(debug_assertions)]
    {
        std::env::args().any(|arg| arg == "--test-toast")
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

/// 启动 eframe。窗口初始隐藏，由托盘唤出；托盘不可用时直接显示设置窗口。
fn run_app(paths: AppPaths, store: SettingsStore, test_bubbles: usize, test_toast: bool) {
    // 恢复上次的窗口尺寸/位置；没有记忆时放到屏幕外，唤出时再居中。
    let window = store.settings().window;
    let position = match (window.x, window.y) {
        (Some(x), Some(y)) => egui::pos2(x as f32, y as f32),
        _ => egui::pos2(-32_000.0, -32_000.0),
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("{} - {}", t("settings.title"), t("app.name")))
            .with_inner_size([window.width as f32, window.height as f32])
            .with_min_inner_size([WINDOW_WIDTH_MIN as f32, WINDOW_HEIGHT_MIN as f32])
            .with_visible(false)
            .with_position(position),
        ..Default::default()
    };
    let result = eframe::run_native(
        t("app.name"),
        options,
        Box::new(move |cc| {
            Ok(Box::new(BubbleApp::new(
                cc,
                paths,
                store,
                test_bubbles,
                test_toast,
            )))
        }),
    );
    if let Err(error) = result {
        tracing::error!(%error, "eframe 运行失败");
        win_util::message_box_error(t("app.fatal"), &format!("{}：{error}", t("app.fatal")));
        std::process::exit(1);
    }
}
