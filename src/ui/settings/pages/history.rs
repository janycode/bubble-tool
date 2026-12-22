//! 「通知历史」页：级别筛选、清空（二次确认）、损坏提示与倒序列表。

use crate::ui::theme::{self, TextRole};
use eframe::egui;

use crate::core::history::{self, HistoryEntry, HistoryLoadOutcome, HistoryStore};
use crate::core::notify::Severity;
use crate::i18n::t;
use crate::ui::icons;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let history = &view.history;
    let store = history.store;
    let palette = widgets::palette(ui);

    if let Some(notice) = history_notice(store) {
        ui.label(theme::rich(TextRole::Secondary, notice).color(palette.warning));
    }

    widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(theme::rich(TextRole::Body, t("history.filter")).color(palette.text));
            let mut filter = history.filter;
            if widgets::segmented(
                ui,
                &mut filter,
                &[
                    (None, t("history.filter.all")),
                    (Some(Severity::Reminder), t(Severity::Reminder.label_key())),
                    (Some(Severity::Warning), t(Severity::Warning.label_key())),
                    (Some(Severity::Urgent), t(Severity::Urgent.label_key())),
                ],
                62.0,
            ) {
                action = Some(SettingsAction::SetHistoryFilter(filter));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    theme::rich(
                        TextRole::Secondary,
                        format!(
                            "{} {} {}",
                            t("history.count_prefix"),
                            store.len(),
                            t("history.count_suffix")
                        ),
                    )
                    .color(palette.hint),
                );
            });
        });
        widgets::divider(ui);
        if history.clear_confirm {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    theme::rich(TextRole::Secondary, t("history.clear_confirm"))
                        .color(palette.warning),
                );
                if widgets::danger_button(ui, t("history.clear_yes")).clicked() {
                    action = Some(SettingsAction::ConfirmClearHistory);
                }
                if ui.button(t("history.clear_no")).clicked() {
                    action = Some(SettingsAction::CancelClearHistory);
                }
            });
        } else if ui
            .add_enabled(!store.is_empty(), egui::Button::new(t("history.clear")))
            .clicked()
        {
            action = Some(SettingsAction::RequestClearHistory);
        }
        widgets::hint(ui, t("history.limit_hint"));
    });

    let entries = store.filtered(history.filter);
    if entries.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(theme::rich(TextRole::Secondary, t("history.empty")).color(palette.hint));
        });
        return action;
    }

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            widgets::card(ui, |ui| {
                egui::Grid::new("bubble-tool-history-entries")
                    .num_columns(4)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        widgets::header_cell(ui, t("history.column.time"));
                        widgets::header_cell(ui, t("history.column.severity"));
                        widgets::header_cell(ui, t("history.column.title_source"));
                        widgets::header_cell(ui, t("history.column.status"));
                        ui.end_row();

                        for entry in entries {
                            history_row(ui, entry, &palette);
                        }
                    });
            });
        });
    action
}

fn history_row(
    ui: &mut egui::Ui,
    entry: &HistoryEntry,
    palette: &crate::ui::theme::SettingsPalette,
) {
    ui.label(
        theme::rich(
            TextRole::Caption,
            history::format_timestamp(entry.timestamp),
        )
        .monospace()
        .color(palette.hint),
    );
    ui.label(
        theme::rich(TextRole::Secondary, t(entry.severity.label_key()))
            .color(icons::severity_style(entry.severity).color),
    );
    ui.vertical(|ui| {
        // 让标题列占据剩余宽度，来源作为次要信息放在下一行。
        ui.set_min_width(200.0);
        let title = ui.add(
            egui::Label::new(theme::rich(TextRole::Body, &entry.title).color(palette.text))
                .truncate(),
        );
        if !entry.body.is_empty() {
            title.on_hover_text(&entry.body);
        }
        ui.label(theme::rich(TextRole::Caption, &entry.source).color(palette.hint));
    });
    let status = history_status_text(entry);
    if entry.is_suppressed() {
        ui.label(theme::rich(TextRole::Secondary, status).color(palette.warning));
    } else {
        ui.label(theme::rich(TextRole::Secondary, status).color(palette.text_secondary));
    }
    ui.end_row();
}

/// 抑制记录显示原因，送达记录显示通道。
fn history_status_text(entry: &HistoryEntry) -> String {
    match entry.reason {
        Some(reason) => t(reason.label_key()).to_owned(),
        None => t(entry.delivery.label_key()).to_owned(),
    }
}

/// 历史文件损坏/不可读时返回界面提示文案。
fn history_notice(store: &HistoryStore) -> Option<String> {
    match store.outcome() {
        HistoryLoadOutcome::Repaired { skipped } => Some(format!(
            "{}（{} {}）",
            t("history.corrupt"),
            skipped,
            t("history.skipped_lines")
        )),
        HistoryLoadOutcome::Unreadable(reason) => {
            Some(format!("{}：{reason}", t("history.unreadable")))
        }
        HistoryLoadOutcome::Loaded | HistoryLoadOutcome::Missing => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::notify::Notification;
    use crate::ui::icons;
    use eframe::egui::Color32;

    fn collect_text_colors(shape: &egui::Shape, colors: &mut Vec<Color32>) {
        match shape {
            egui::Shape::Text(text) => {
                for section in &text.galley.job.sections {
                    colors.push(section.format.color);
                }
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_text_colors(shape, colors);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn history_severity_text_uses_the_bubble_severity_colors() {
        let palette = crate::ui::theme::settings_palette(false);
        for severity in [Severity::Reminder, Severity::Warning, Severity::Urgent] {
            let notification = Notification::new(severity, "标题", "正文");
            let entry = HistoryEntry::bubble(&notification, 0);
            let ctx = egui::Context::default();
            let output = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    egui::Grid::new("history-severity-color")
                        .num_columns(4)
                        .show(ui, |ui| history_row(ui, &entry, &palette));
                });
            });
            let mut colors = Vec::new();
            for clipped in &output.shapes {
                collect_text_colors(&clipped.shape, &mut colors);
            }
            assert!(
                colors.contains(&icons::severity_style(severity).color),
                "{severity:?} 历史文字应与气泡配色一致：{colors:?}"
            );
        }
    }
}
