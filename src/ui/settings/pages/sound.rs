//! 「声音」页：三档提示音、自定义 wav 路径、全局音量与试听。

use crate::ui::theme::{self, TextRole};
use eframe::egui;

use crate::core::config::{SoundChoice, VOLUME_PERCENT_MAX, VOLUME_PERCENT_MIN};
use crate::core::notify::Severity;
use crate::i18n::t;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let mut preview = None;
    let sound = &view.settings.sound;
    let palette = widgets::palette(ui);

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.sound"));
                widgets::hint(ui, t("settings.sound.hint"));
                for severity in [Severity::Reminder, Severity::Warning, Severity::Urgent] {
                    let current = sound.choice(severity);
                    let mut selected = current.clone();
                    widgets::row_control(ui, t(severity_label(severity)), "", 220.0, |ui| {
                        if ui.button(t("settings.sound.preview")).clicked() {
                            preview = Some(severity);
                        }
                        egui::ComboBox::from_id_salt(format!("sound-choice-{severity:?}"))
                            .selected_text(t(current.label_key()))
                            .width(150.0)
                            .show_ui(ui, |ui| {
                                for option in SoundChoice::ALL {
                                    let is_selected = std::mem::discriminant(&selected)
                                        == std::mem::discriminant(&option);
                                    if ui
                                        .selectable_label(is_selected, t(option.label_key()))
                                        .clicked()
                                    {
                                        // 从其他来源切到自定义时保留已填写的路径。
                                        selected = match (&selected, option) {
                                            (SoundChoice::Custom(path), SoundChoice::Custom(_)) => {
                                                SoundChoice::Custom(path.clone())
                                            }
                                            (_, option) => option,
                                        };
                                    }
                                }
                            });
                    });
                    if selected != *current {
                        action = Some(SettingsAction::SetSoundChoice {
                            severity,
                            choice: selected,
                        });
                    }
                    if let Some(path) = current.custom_path() {
                        ui.horizontal(|ui| {
                            ui.label(
                                theme::rich(TextRole::Secondary, t("settings.sound.custom_path"))
                                    .color(palette.text_secondary),
                            );
                            if let Some(updated) = widgets::text_editor(
                                ui,
                                &format!("sound-path-{severity:?}"),
                                path,
                                r"C:\sounds\ping.wav",
                                280.0,
                            ) {
                                action = Some(SettingsAction::SetSoundChoice {
                                    severity,
                                    choice: SoundChoice::Custom(updated),
                                });
                            }
                        });
                        if !path.trim().is_empty() && !std::path::Path::new(path).is_file() {
                            ui.label(
                                theme::rich(
                                    TextRole::Secondary,
                                    t("settings.sound.custom_missing"),
                                )
                                .color(palette.warning),
                            );
                        }
                    }
                    widgets::divider(ui);
                }
                widgets::hint(ui, t("settings.sound.custom_path_hint"));
            });

            widgets::card(ui, |ui| {
                if let Some(volume) = widgets::slider_row(
                    ui,
                    t("settings.sound.volume"),
                    t("settings.sound.volume_hint"),
                    "sound-volume",
                    sound.volume_percent,
                    VOLUME_PERCENT_MIN..=VOLUME_PERCENT_MAX,
                    1,
                    t("unit.percent"),
                    280.0,
                ) {
                    action = Some(SettingsAction::SetSoundVolume(volume));
                }
                widgets::hint(ui, t("settings.sound.preview_hint"));
            });
        });

    // 同一帧里路径提交优先，避免刚输入完就点试听时丢掉修改。
    action.or(preview.map(SettingsAction::PreviewSound))
}

/// 严重级别对应「提醒/警告/紧急提示音」文案 key。
fn severity_label(severity: Severity) -> &'static str {
    match severity {
        Severity::Reminder => "settings.sound.reminder",
        Severity::Warning => "settings.sound.warning",
        Severity::Urgent => "settings.sound.urgent",
    }
}
