//! 「待办」页：添加表单、清单（完成/编辑/删除）与通知类型选择。

use crate::ui::theme::{self, TextRole};
use eframe::egui::{self, RichText};

use crate::core::history;
use crate::core::todos::{self, Todo, TodoAlert, TodoLoadOutcome, TodoStore};
use crate::i18n::t;
use crate::ui::settings::widgets::{self, ChipTone};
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
                ui.label(theme::rich(TextRole::Secondary, notice).color(palette.warning));
            }

            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.todos"));
                let title_id = ui.id().with("todo-new-title");
                let mut title = ui
                    .data_mut(|data| data.get_temp::<String>(title_id))
                    .unwrap_or_default();
                widgets::row_control_right(ui, t("settings.todos.title"), "", 360.0, |ui| {
                    title_editor(ui, &mut title);
                });
                ui.data_mut(|data| data.insert_temp(title_id, title.clone()));

                let due_id = ui.id().with("todo-new-due");
                let default_due = todos::default_due_components(now).unwrap_or((2026, 1, 1, 9, 0));
                let mut due = ui
                    .data_mut(|data| data.get_temp::<(u16, u16, u16, u16, u16)>(due_id))
                    .unwrap_or(default_due);
                widgets::row_control_right(ui, t("settings.todos.due"), "", 430.0, |ui| {
                    due_drag_values(ui, &mut due, true);
                });
                ui.data_mut(|data| data.insert_temp(due_id, due));

                let alert_id = ui.id().with("todo-new-alert");
                let mut alert = ui
                    .data_mut(|data| data.get_temp::<TodoAlert>(alert_id))
                    .unwrap_or_default();
                widgets::row_control_right(
                    ui,
                    t("settings.todos.alert"),
                    t("settings.todos.alert_hint"),
                    320.0,
                    |ui| {
                        if alert_segmented(ui, &mut alert, true) {
                            ui.data_mut(|data| data.insert_temp(alert_id, alert));
                        }
                    },
                );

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
                                alert,
                            });
                            ui.data_mut(|data| {
                                data.remove_temp::<String>(title_id);
                                data.remove_temp::<(u16, u16, u16, u16, u16)>(due_id);
                            });
                        }
                    }
                    if due_unix.is_none() {
                        ui.label(
                            theme::rich(TextRole::Secondary, t("settings.todos.invalid_due"))
                                .color(palette.warning),
                        );
                    }
                });
                widgets::hint(ui, t("settings.todos.hint"));
            });

            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        theme::rich(TextRole::Body, t("settings.todos.column.title"))
                            .color(palette.text),
                    );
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
                if store.is_empty() {
                    ui.add_space(10.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            theme::rich(TextRole::Secondary, t("settings.todos.empty"))
                                .color(palette.hint),
                        );
                    });
                    ui.add_space(10.0);
                    return;
                }
                widgets::divider(ui);
                for todo in store.sorted_todos() {
                    let editing = edit_target(ui).is_some_and(|id| id == todo.id);
                    let row_action = if editing {
                        edit_row(ui, todo)
                    } else {
                        todo_row(ui, todo, now)
                    };
                    if let Some(updated) = row_action {
                        action = Some(updated);
                    }
                    widgets::divider(ui);
                }
            });
        });

    action
}

/// 普通态一行：完成勾选、标题、类型、到期与编辑/删除图标。
fn todo_row(ui: &mut egui::Ui, todo: &Todo, now: i64) -> Option<SettingsAction> {
    let palette = widgets::palette(ui);
    let mut action = None;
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
        widgets::chip(ui, t(todo.alert.label_key()), ChipTone::Off);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::icon_button(ui, '\u{E70F}', t("settings.todos.edit"), palette.text, 20.0)
                .clicked()
            {
                begin_edit(ui, todo);
            }
            if widgets::icon_button(
                ui,
                '\u{E74D}',
                t("settings.todos.delete"),
                palette.text,
                20.0,
            )
            .clicked()
            {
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
    action
}

/// 编辑态：标题 + 类型 + 保存/取消，下方到期时间；保存产出 `UpdateTodo`。
fn edit_row(ui: &mut egui::Ui, todo: &Todo) -> Option<SettingsAction> {
    let title_id = edit_title_id(todo.id);
    let due_id = edit_due_id(todo.id);
    let alert_id = edit_alert_id(todo.id);
    let mut title = ui
        .data_mut(|data| data.get_temp::<String>(title_id))
        .unwrap_or_else(|| todo.title.clone());
    let mut due = ui
        .data_mut(|data| data.get_temp::<(u16, u16, u16, u16, u16)>(due_id))
        .unwrap_or((2026, 1, 1, 9, 0));
    let mut alert = ui
        .data_mut(|data| data.get_temp::<TodoAlert>(alert_id))
        .unwrap_or(todo.alert);

    let mut action = None;
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut title)
                    .hint_text(t("settings.todos.title_hint"))
                    .desired_width(240.0),
            );
            alert_segmented(ui, &mut alert, false);
            if ui.button(t("settings.todos.edit_save")).clicked() {
                let due_unix = todos::local_datetime_to_unix(due.0, due.1, due.2, due.3, due.4);
                if !title.trim().is_empty() {
                    if let Some(due_unix) = due_unix {
                        clear_edit(ui, todo.id);
                        action = Some(SettingsAction::UpdateTodo {
                            id: todo.id,
                            title: title.trim().to_owned(),
                            due: due_unix,
                            alert,
                        });
                    }
                }
            }
            if ui.button(t("settings.todos.edit_cancel")).clicked() {
                clear_edit(ui, todo.id);
            }
        });
        ui.horizontal(|ui| {
            due_drag_values(ui, &mut due, false);
        });
    });

    ui.data_mut(|data| {
        data.insert_temp(title_id, title);
        data.insert_temp(due_id, due);
        data.insert_temp(alert_id, alert);
    });
    action
}

/// 5 个日期时间数字输入，支持悬停滚轮增减。
///
/// `rtl` 用于贴右行：`right_to_left` 会反转添加顺序，故反序添加以保持从左到右的年→分。
fn due_drag_values(ui: &mut egui::Ui, due: &mut (u16, u16, u16, u16, u16), rtl: bool) {
    let fields: [(&mut u16, std::ops::RangeInclusive<u16>, &'static str); 5] = [
        (&mut due.0, 2000..=2100, "unit.year"),
        (&mut due.1, 1..=12, "unit.month"),
        (&mut due.2, 1..=31, "unit.day"),
        (&mut due.3, 0..=23, "unit.hour"),
        (&mut due.4, 0..=59, "unit.minute"),
    ];
    let iter = fields.into_iter();
    let ordered: Vec<(&mut u16, std::ops::RangeInclusive<u16>, &'static str)> = if rtl {
        iter.rev().collect()
    } else {
        iter.collect()
    };
    for (value, range, unit) in ordered {
        let min = *range.start() as f64;
        let max = *range.end() as f64;
        let response = ui.add(
            egui::DragValue::new(value)
                .range(range)
                .suffix(format!(" {}", t(unit))),
        );
        if let Some(next) = widgets::wheel_adjust_f64(ui, &response, *value as f64, 1.0, min, max) {
            *value = next as u16;
        }
    }
}

/// 通知类型四选一（提醒 / 警告 / 紧急 / 强烈）；返回是否变化。
///
/// `rtl` 用于贴右行：反序添加使视觉顺序仍为提醒→强烈。
fn alert_segmented(ui: &mut egui::Ui, alert: &mut TodoAlert, rtl: bool) -> bool {
    let mut options = [
        (TodoAlert::Reminder, t(TodoAlert::Reminder.label_key())),
        (TodoAlert::Warning, t(TodoAlert::Warning.label_key())),
        (TodoAlert::Urgent, t(TodoAlert::Urgent.label_key())),
        (TodoAlert::Intense, t(TodoAlert::Intense.label_key())),
    ];
    if rtl {
        options.reverse();
    }
    widgets::segmented(ui, alert, &options, 72.0)
}

fn edit_target_id() -> egui::Id {
    egui::Id::new("todo-edit-target")
}

fn edit_title_id(id: u64) -> egui::Id {
    egui::Id::new(("todo-edit-title", id))
}

fn edit_due_id(id: u64) -> egui::Id {
    egui::Id::new(("todo-edit-due", id))
}

fn edit_alert_id(id: u64) -> egui::Id {
    egui::Id::new(("todo-edit-alert", id))
}

fn edit_target(ui: &egui::Ui) -> Option<u64> {
    ui.data(|data| data.get_temp::<u64>(edit_target_id()))
}

fn begin_edit(ui: &mut egui::Ui, todo: &Todo) {
    let due = history::local_datetime_components(todo.due).unwrap_or((2026, 1, 1, 9, 0));
    ui.data_mut(|data| {
        data.insert_temp(edit_target_id(), todo.id);
        data.insert_temp(edit_title_id(todo.id), todo.title.clone());
        data.insert_temp(edit_due_id(todo.id), due);
        data.insert_temp(edit_alert_id(todo.id), todo.alert);
    });
}

fn clear_edit(ui: &mut egui::Ui, id: u64) {
    ui.data_mut(|data| {
        data.remove_temp::<u64>(edit_target_id());
        data.remove_temp::<String>(edit_title_id(id));
        data.remove_temp::<(u16, u16, u16, u16, u16)>(edit_due_id(id));
        data.remove_temp::<TodoAlert>(edit_alert_id(id));
    });
}

/// 标题输入控件：限制 20 个字符（一个汉字算 1 个），超出部分直接丢弃。
fn title_editor(ui: &mut egui::Ui, title: &mut String) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(title)
            .hint_text(t("settings.todos.title_hint"))
            .desired_width(ui.available_width())
            .char_limit(20),
    )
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

    /// 标题输入框应位于右侧控件区，且最多接受 20 个字符。
    #[test]
    fn title_editor_sits_right_and_limits_to_20_chars() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
        let mut title = String::new();
        let mut row_width = 0.0;
        let mut input_rect = egui::Rect::NOTHING;
        let mut editor_id = None;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let palette = widgets::palette(ui);
                    widgets::apply_style(ui, &palette);
                    row_width = ui.available_width();
                    widgets::row_control_right(ui, t("settings.todos.title"), "", 360.0, |ui| {
                        let response = title_editor(ui, &mut title);
                        input_rect = response.rect;
                        editor_id = Some(response.id);
                    });
                });
            },
        );
        assert!(
            input_rect.left() > row_width * 0.5,
            "标题输入框应位于右侧控件区：left={} row={}",
            input_rect.left(),
            row_width
        );

        // 聚焦后输入超长文本，验证 20 字符上限。
        ctx.memory_mut(|memory| memory.request_focus(editor_id.unwrap()));
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::Text(
                    "一二三四五六七八九十甲乙丙丁戊己庚辛壬癸子丑".to_owned(),
                )],
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    widgets::row_control_right(ui, t("settings.todos.title"), "", 360.0, |ui| {
                        title_editor(ui, &mut title);
                    });
                });
            },
        );
        assert_eq!(title.chars().count(), 20, "标题最多 20 个字符：{title}");
    }

    #[test]
    fn alert_labels_are_distinct() {
        let labels = [
            TodoAlert::Reminder,
            TodoAlert::Warning,
            TodoAlert::Urgent,
            TodoAlert::Intense,
        ];
        let mut seen: Vec<&'static str> = labels.iter().map(|alert| alert.label_key()).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), labels.len(), "通知类型文案不得重复");
    }
}
