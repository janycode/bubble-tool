//! 设置窗口的通用页。

use eframe::egui::{self, RichText};

use crate::core::config::{AppPaths, Settings};
use crate::i18n::t;

/// 设置页返回的操作，由 `BubbleApp` 执行副作用（写注册表、落盘、打开目录、发通知）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsAction {
    SetAutostart(bool),
    OpenDataDir,
    OpenLogsDir,
    SendTestNotification,
}

/// 绘制通用页：应用名与版本、开机自启开关、数据/日志目录与打开按钮。
pub fn general_page(
    ui: &mut egui::Ui,
    settings: &Settings,
    paths: &AppPaths,
    status: Option<(&str, bool)>,
) -> Option<SettingsAction> {
    let mut action = None;

    ui.horizontal(|ui| {
        ui.heading(t("app.name"));
        ui.add_space(8.0);
        ui.label(
            RichText::new(format!(
                "{} {}",
                t("settings.version"),
                env!("CARGO_PKG_VERSION")
            ))
            .weak(),
        );
    });
    ui.separator();
    ui.heading(t("settings.general"));
    ui.add_space(4.0);

    let mut autostart = settings.general.autostart;
    if ui
        .checkbox(&mut autostart, t("settings.general.autostart"))
        .changed()
    {
        action = Some(SettingsAction::SetAutostart(autostart));
    }
    ui.label(
        RichText::new(t("settings.general.autostart_hint"))
            .weak()
            .small(),
    );
    ui.add_space(12.0);

    ui.heading(t("settings.notification"));
    ui.add_space(4.0);
    if ui.button(t("settings.notification.send_test")).clicked() {
        action = Some(SettingsAction::SendTestNotification);
    }
    ui.label(
        RichText::new(t("settings.notification.test_hint"))
            .weak()
            .small(),
    );
    ui.add_space(12.0);

    egui::Grid::new("bubble-tool-settings-paths")
        .num_columns(3)
        .spacing([10.0, 8.0])
        .show(ui, |ui| {
            ui.label(t("settings.general.data_dir"));
            ui.add(
                egui::Label::new(RichText::new(paths.data_dir.display().to_string()).monospace())
                    .truncate(),
            );
            if ui.button(t("settings.open")).clicked() {
                action = Some(SettingsAction::OpenDataDir);
            }
            ui.end_row();

            ui.label(t("settings.general.logs_dir"));
            ui.add(
                egui::Label::new(RichText::new(paths.logs_dir.display().to_string()).monospace())
                    .truncate(),
            );
            if ui.button(t("settings.open")).clicked() {
                action = Some(SettingsAction::OpenLogsDir);
            }
            ui.end_row();
        });

    ui.add_space(12.0);
    if let Some((text, is_error)) = status {
        let color = if is_error {
            egui::Color32::from_rgb(220, 70, 70)
        } else {
            egui::Color32::from_rgb(60, 160, 90)
        };
        ui.colored_label(color, text);
    }

    ui.add_space(16.0);
    ui.separator();
    ui.label(RichText::new(t("settings.close_hint")).weak().small());

    action
}
