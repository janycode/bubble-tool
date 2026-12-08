//! 「气泡提醒」页：列出应用可能产生的全部提醒项，按类控制鬼畜与提醒免打扰。
//!
//! 与「通知历史」平级。鬼畜勾选写入实验性设置的 `burst_kinds`，静音写入
//! `muted_kinds`；按键提示类提醒不支持鬼畜，勾选框灰显。

use eframe::egui::{self, RichText};

use crate::core::notify::catalog::{self, ReminderDef};
use crate::i18n::t;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;
    let burst_enabled = settings.experimental.burst;

    let mut reminders = catalog::builtin_reminders();
    reminders.extend(catalog::plugin_reminders(view.plugins.summaries));

    let search_id = egui::Id::new("settings-reminders-search");
    let mut query = ui
        .data_mut(|data| data.get_temp::<String>(search_id))
        .unwrap_or_default();
    let needle = query.trim().to_lowercase();

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.page.reminders"));
                widgets::hint(ui, t("settings.reminders.hint"));
                widgets::hint(ui, t("settings.reminders.mute_hint"));

                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut query)
                            .hint_text(t("settings.reminders.search_hint"))
                            .desired_width(260.0),
                    );
                    if ui.button(t("settings.reminders.search_clear")).clicked() {
                        query.clear();
                    }
                });
                ui.data_mut(|data| data.insert_temp(search_id, query.clone()));

                let filtered: Vec<&ReminderDef> = reminders
                    .iter()
                    .filter(|reminder| reminder_matches(reminder, &needle))
                    .collect();
                if filtered.is_empty() {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(t("settings.reminders.no_match"))
                            .size(12.0)
                            .color(widgets::palette(ui).hint),
                    );
                    return;
                }

                let mut last_source: Option<String> = None;
                for reminder in filtered {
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
                    let mut muted = settings.experimental.muted_kinds.contains(&reminder.id);
                    let supported = reminder.burst_supported && burst_enabled;
                    let scenario = scenario_text(reminder);
                    widgets::row_control(ui, reminder.name.text(), &scenario, 130.0, |ui| {
                        ui.add_enabled_ui(supported, |ui| {
                            if ui
                                .checkbox(&mut selected, t("settings.reminders.column.burst"))
                                .changed()
                            {
                                action = Some(SettingsAction::ToggleBurstKind(reminder.id.clone()));
                            }
                        });
                        if ui
                            .checkbox(&mut muted, t("settings.reminders.column.mute"))
                            .changed()
                        {
                            action = Some(SettingsAction::ToggleMutedKind(reminder.id.clone()));
                        }
                    });
                }
            });
        });

    action
}

/// 搜索匹配：名称 / 来源 / 触发场景，忽略大小写与首尾空格。
fn reminder_matches(reminder: &ReminderDef, needle: &str) -> bool {
    let needle = needle.trim().to_lowercase();
    let needle = needle.as_str();
    if needle.is_empty() {
        return true;
    }
    reminder.name.text().to_lowercase().contains(needle)
        || reminder.source_label.text().to_lowercase().contains(needle)
        || scenario_text(reminder).to_lowercase().contains(needle)
}

/// 触发场景 + 级别，作为每行副标题。
fn scenario_text(reminder: &ReminderDef) -> String {
    let severity = match reminder.severity {
        Some(severity) => t(severity.label_key()).to_owned(),
        None => t("settings.reminders.severity.multi").to_owned(),
    };
    let mut text = format!("{}｜{}", reminder.scenario.text(), severity);
    if !reminder.burst_supported {
        text.push_str(&format!("｜{}", t("settings.reminders.burst_unsupported")));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_matches_name_source_and_scenario_case_insensitively() {
        let reminders = catalog::builtin_reminders();
        assert!(!reminders.is_empty());
        let first = &reminders[0];

        let name = first.name.text();
        assert!(reminder_matches(first, name));
        assert!(reminder_matches(first, &name.to_lowercase()));
        assert!(reminder_matches(first, first.source_label.text()));
        assert!(reminder_matches(first, "   "), "空白搜索应匹配全部");
        assert!(!reminder_matches(first, "不存在的提醒项 xyz"));
    }
}
