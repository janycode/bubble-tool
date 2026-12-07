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
    AppPaths, LoadOutcome, SettingsStore, WindowMemory, WINDOW_HEIGHT_MAX, WINDOW_HEIGHT_MIN,
    WINDOW_WIDTH_FIXED, WINDOW_WIDTH_MIN,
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

/// 调试构建：注入一张示例 Nacos 明细卡，便于截图验证预览渲染。
#[cfg(debug_assertions)]
fn inject_debug_card() {
    use crate::core::sources::status_card::{
        shared_store, InstanceCard, ServiceCard, StatusCard, StatusTone,
    };
    let instance = |name: &str, online: bool, healthy: bool, last: &str| InstanceCard {
        name: name.to_owned(),
        online,
        healthy,
        weight: "1".to_owned(),
        cluster: "DEFAULT".to_owned(),
        last_online: last.to_owned(),
    };
    let service =
        |name: &str, port: &str, online: usize, instances: Vec<InstanceCard>| ServiceCard {
            name: name.to_owned(),
            port: port.to_owned(),
            online,
            total: instances.len(),
            instances,
        };
    let card = StatusCard {
        id: "debug.nacos".to_owned(),
        title: "Nacos 监控".to_owned(),
        items: Vec::new(),
        tone: StatusTone::Warning,
        category: Some(crate::core::plugins::manifest::PluginCategory::Middleware),
        services: vec![
            service(
                "demo-service",
                "8080",
                1,
                vec![
                    instance("10.0.0.1:8080", true, true, "10:00:01"),
                    instance("10.0.0.2:8080", false, false, "09:12:44"),
                ],
            ),
            service(
                "order-service",
                "9000",
                2,
                vec![
                    instance("10.0.0.3:9000", true, true, ""),
                    instance("10.0.0.4:9000", true, false, "11:20:10"),
                ],
            ),
        ],
        link: Some("http://127.0.0.1:8848/nacos".to_owned()),
        refreshed_at_unix: Some(crate::core::history::now_unix_seconds()),
    };
    shared_store().upsert(vec![card], std::time::Instant::now());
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

/// 应用 logo，与 exe 资源使用同一文件。
pub(crate) const APP_ICON_ICO: &[u8] = include_bytes!("../assets/icons/bubbletool.ico");

/// 解码应用 logo 为窗口图标。失败时返回 None，回退到默认图标而不影响启动。
pub(crate) fn decode_icon(bytes: &[u8]) -> Option<egui::IconData> {
    let decoded = match image::load_from_memory_with_format(bytes, image::ImageFormat::Ico) {
        Ok(decoded) => decoded.to_rgba8(),
        Err(error) => {
            tracing::warn!(%error, "解码应用图标失败，使用默认图标");
            return None;
        }
    };
    let (width, height) = decoded.dimensions();
    Some(egui::IconData {
        rgba: decoded.into_raw(),
        width,
        height,
    })
}

/// 固定窗口宽度（逻辑点）：默认 [`WINDOW_WIDTH_FIXED`]，屏幕工作区放不下时降级。
pub(crate) fn fixed_window_width_pts() -> f32 {
    let work = crate::platform::win::screen::primary_work_width_pts();
    if work.is_finite() && work > 0.0 {
        (work - 24.0).clamp(WINDOW_WIDTH_MIN as f32, WINDOW_WIDTH_FIXED as f32)
    } else {
        WINDOW_WIDTH_FIXED as f32
    }
}

/// 构建主窗口视口配置，供启动与单元测试复用。
/// 1. 恢复上次的高度与位置，没有记忆时放到屏幕外；宽度固定，不恢复。
/// 2. 窗口初始隐藏，由托盘唤出时再居中。
/// 3. 设置应用 logo，任务栏与 Alt-Tab 与托盘图标保持一致。
fn build_viewport(window: WindowMemory) -> egui::ViewportBuilder {
    let position = match (window.x, window.y) {
        (Some(x), Some(y)) => egui::pos2(x as f32, y as f32),
        _ => egui::pos2(-32_000.0, -32_000.0),
    };
    let width = fixed_window_width_pts();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(format!("{} - {}", t("settings.title"), t("app.name")))
        .with_inner_size([width, window.height as f32])
        // 宽度 min=max 固定，高度可拖；仍保持 resizable，最大化按钮可用。
        .with_min_inner_size([width, WINDOW_HEIGHT_MIN as f32])
        .with_max_inner_size([width, WINDOW_HEIGHT_MAX as f32])
        .with_visible(false)
        .with_position(position);
    if let Some(icon) = decode_icon(APP_ICON_ICO) {
        viewport = viewport.with_icon(icon);
    }
    viewport
}

/// 启动 eframe。窗口初始隐藏，由托盘唤出；托盘不可用时直接显示设置窗口。
fn run_app(paths: AppPaths, store: SettingsStore, test_bubbles: usize, test_toast: bool) {
    let options = eframe::NativeOptions {
        viewport: build_viewport(store.settings().window),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_window_viewport_sets_app_icon() {
        let viewport = build_viewport(WindowMemory::default());
        let icon = viewport.icon.expect("主窗口应设置应用图标");
        assert!(!icon.is_empty(), "应用图标应包含实际 RGBA 数据");
    }

    #[test]
    fn main_window_width_is_fixed_and_height_resizable() {
        let viewport = build_viewport(WindowMemory::default());
        let min = viewport.min_inner_size.expect("应设置最小尺寸");
        let max = viewport.max_inner_size.expect("应设置最大尺寸");
        // 宽度 min=max 固定（默认 1080，工作区不足时降级），高度可拖（min 480）。
        assert!(
            (min.x - max.x).abs() < 0.5,
            "宽度应固定：{min:?} vs {max:?}"
        );
        assert!(min.x <= 1080.0 + 0.5, "宽度不应超过 1080：{}", min.x);
        assert!(min.x >= 720.0 - 0.5, "宽度不应小于 720：{}", min.x);
        assert!((min.y - 480.0).abs() < 0.5, "最小高度 480：{}", min.y);
        assert!(max.y > min.y, "高度应可拖大");
    }

    #[test]
    fn invalid_icon_bytes_fall_back_without_panic() {
        assert!(decode_icon(b"not an icon").is_none());
    }
}
