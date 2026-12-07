//! 「待办」页：添加表单与清单（完成/删除），操作由应用层即时落盘。

use eframe::egui::{self, RichText};

use crate::core::todos::{self, TodoLoadOutcome, TodoStore};
use crate::i18n::t;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let store = view.todos;
    let now = view.clock.epoch_secs;
    let palette = widgets::palette(ui);

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if let Some(notice) = todos_notice(store) {
                ui.label(RichText::new(notice).size(12.0).color(palette.warning));
            }

            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.todos"));
                let title_id = ui.id().with("todo-new-title");
                let mut title = ui
                    .data_mut(|data| data.get_temp::<String>(title_id))
                    .unwrap_or_default();
                title_input(ui, &mut title);
                ui.data_mut(|data| data.insert_temp(title_id, title.clone()));

                let due_id = ui.id().with("todo-new-due");
                let default_due = todos::default_due_components(now).unwrap_or((2026, 1, 1, 9, 0));
                let mut due = ui
                    .data_mut(|data| data.get_temp::<(u16, u16, u16, u16, u16)>(due_id))
                    .unwrap_or(default_due);
                // 5 个 DragValue 并排远宽于开关控件区（34pt），用显式控件宽度，
                // 否则整行会把卡片撑出窗口右缘。
                widgets::row_control(ui, t("settings.todos.due"), "", 430.0, |ui| {
                    ui.add(
                        egui::DragValue::new(&mut due.0)
                            .range(2000..=2100)
                            .suffix(format!(" {}", t("unit.year"))),
                    );
                    ui.add(
                        egui::DragValue::new(&mut due.1)
                            .range(1..=12)
                            .suffix(format!(" {}", t("unit.month"))),
                    );
                    ui.add(
                        egui::DragValue::new(&mut due.2)
                            .range(1..=31)
                            .suffix(format!(" {}", t("unit.day"))),
                    );
                    ui.add(
                        egui::DragValue::new(&mut due.3)
                            .range(0..=23)
                            .suffix(format!(" {}", t("unit.hour"))),
                    );
                    ui.add(
                        egui::DragValue::new(&mut due.4)
                            .range(0..=59)
                            .suffix(format!(" {}", t("unit.minute"))),
                    );
                });
                ui.data_mut(|data| data.insert_temp(due_id, due));

                let due_unix = todos::local_datetime_to_unix(due.0, due.1, due.2, due.3, due.4);
                let valid = !title.trim().is_empty() && due_unix.is_some();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(valid, egui::Button::new(t("settings.todos.add")))
                        .clicked()
                    {
                        if let Some(due_unix) = due_unix {
                            action = Some(SettingsAction::AddTodo {
                                title: title.trim().to_owned(),
                                due: due_unix,
                            });
                            ui.data_mut(|data| {
                                data.remove_temp::<String>(title_id);
                                data.remove_temp::<(u16, u16, u16, u16, u16)>(due_id);
                            });
                        }
                    }
                    if due_unix.is_none() {
                        ui.label(
                            RichText::new(t("settings.todos.invalid_due"))
                                .size(11.5)
                                .color(palette.warning),
                        );
                    }
                });
                widgets::hint(ui, t("settings.todos.hint"));
            });

            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t("settings.todos.column.title"))
                            .size(13.0)
                            .color(palette.text),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} {} {}",
                            t("history.count_prefix"),
                            store.len(),
                            t("history.count_suffix")
                        ))
                        .size(11.5)
                        .color(palette.hint),
                    );
                });
                if store.is_empty() {
                    ui.add_space(10.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(t("settings.todos.empty"))
                                .size(12.0)
                                .color(palette.hint),
                        );
                    });
                    ui.add_space(10.0);
                    return;
                }
                widgets::divider(ui);
                for todo in store.todos() {
                    let mut done = todo.done;
                    ui.horizontal(|ui| {
                        if ui
                            .checkbox(&mut done, "")
                            .on_hover_text(t("settings.todos.column.done"))
                            .changed()
                        {
                            action = Some(SettingsAction::SetTodoDone { id: todo.id, done });
                        }
                        let title = if todo.done {
                            RichText::new(&todo.title).weak().strikethrough()
                        } else {
                            RichText::new(&todo.title).color(palette.text)
                        };
                        ui.label(title);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button(t("settings.todos.delete")).clicked() {
                                action = Some(SettingsAction::DeleteTodo(todo.id));
                            }
                            let due_text = todos::format_due(todo.due);
                            if !todo.done && !todo.reminded && todo.due <= now {
                                ui.label(RichText::new(due_text).color(palette.warning));
                            } else {
                                ui.label(RichText::new(due_text).color(palette.hint));
                            }
                        });
                    });
                    widgets::divider(ui);
                }
            });
        });

    action
}

/// 标题输入控件：独占整行宽度，避免长标题被窄控件区裁切。
fn title_input(ui: &mut egui::Ui, title: &mut String) -> egui::Response {
    let palette = widgets::palette(ui);
    ui.vertical(|ui| {
        ui.label(
            RichText::new(t("settings.todos.title"))
                .size(13.0)
                .color(palette.text),
        );
        ui.add(
            egui::TextEdit::singleline(title)
                .hint_text(t("settings.todos.title_hint"))
                .desired_width(ui.available_width()),
        )
    })
    .inner
}

/// 待办文件损坏/不可读时返回界面提示文案。
fn todos_notice(store: &TodoStore) -> Option<String> {
    match store.outcome() {
        TodoLoadOutcome::Rebuilt { .. } => Some(t("settings.todos.corrupt").to_owned()),
        TodoLoadOutcome::Unreadable(reason) => {
            Some(format!("{}：{reason}", t("settings.todos.unreadable")))
        }
        TodoLoadOutcome::Loaded | TodoLoadOutcome::Missing => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 标题输入框应独占整行宽度，长标题不被左右遮挡。
    #[test]
    fn title_input_spans_the_whole_row() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let long_title = "这是一个用于验证输入框宽度的较长待办标题内容".to_owned();
        let mut title = long_title.clone();
        let mut row_width = 0.0;
        let mut input_rect = egui::Rect::NOTHING;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let palette = widgets::palette(ui);
                widgets::apply_style(ui, &palette);
                row_width = ui.available_width();
                input_rect = title_input(ui, &mut title).rect;
            });
        });
        assert_eq!(title, long_title, "渲染不应改动标题内容");
        // 输入框应占满整行（仅留边框余量），而不是通用行的 40pt 控件区。
        assert!(
            input_rect.width() >= row_width - 20.0,
            "标题输入框宽 {} 未占满整行 {}，长标题会被遮挡",
            input_rect.width(),
            row_width
        );
    }
}
