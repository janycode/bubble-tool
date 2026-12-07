//! 「气泡提醒」页：列出应用可能产生的全部提醒项，按类控制鬼畜模式。
//!
//! 与「通知历史」平级。鬼畜勾选写入实验性设置的 `burst_kinds`；
//! 按键提示类提醒不支持鬼畜，勾选框灰显。

use eframe::egui::{self, RichText};

use crate::core::notify::catalog::{self, ReminderDef};
use crate::core::notify::Severity;
use crate::i18n::t;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;
    let burst_enabled = settings.experimental.burst;

    let mut reminders = catalog::builtin_reminders();
    reminders.extend(catalog::plugin_reminders(view.plugins.summaries));

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.page.reminders"));
                widgets::hint(ui, t("settings.reminders.hint"));

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t("settings.reminders.column.name"))
                            .size(11.0)
                            .color(widgets::palette(ui).hint),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(t("settings.reminders.column.burst"))
                                .size(11.0)
                                .color(widgets::palette(ui).hint),
                        );
                    });
                });
                widgets::divider(ui);

                let mut last_source: Option<String> = None;
                for reminder in &reminders {
                    let source_label = reminder.source_label.text().to_owned();
                    if last_source.as_deref() != Some(source_label.as_str()) {
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(&source_label)
                                .size(12.0)
                                .color(widgets::palette(ui).text_secondary),
                        );
                        last_source = Some(source_label);
                    }

                    let mut selected = settings.experimental.burst_kinds.contains(&reminder.id);
                    let supported = reminder.burst_supported && burst_enabled;
                    let scenario = scenario_text(reminder);
                    widgets::row(ui, reminder.name.text(), &scenario, |ui| {
                        if !reminder.burst_supported {
                            ui.label(
                                RichText::new(t("settings.reminders.burst_unsupported"))
                                    .size(10.5)
                                    .color(widgets::palette(ui).hint),
                            );
                        }
                        ui.add_enabled_ui(supported, |ui| {
                            if ui.checkbox(&mut selected, "").changed() {
                                action = Some(SettingsAction::ToggleBurstKind(reminder.id.clone()));
                            }
                        });
                    });
                }
            });
        });

    action
}

/// 触发场景 + 级别，作为每行副标题。
fn scenario_text(reminder: &ReminderDef) -> String {
    let severity = match reminder.severity {
        Some(severity) => t(severity.label_key()).to_owned(),
        None => t("settings.reminders.severity.multi").to_owned(),
    };
    format!("{}｜{}", reminder.scenario.text(), severity)
}
