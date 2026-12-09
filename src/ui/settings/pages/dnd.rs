//! 「免打扰」页：手动暂停状态、计划时段与自动静默提示。

use eframe::egui::{self, RichText};

use crate::core::config::DND_MINUTES_MAX;
use crate::core::dnd;
use crate::i18n::t;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;
    let dnd_state = view.dnd_state;
    let clock = view.clock;
    let palette = widgets::palette(ui);

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.dnd"));
                let status_text = if dnd_state.paused_manual {
                    let until = settings.dnd.manual_until.unwrap_or_default();
                    format!(
                        "{} {}",
                        t("settings.dnd.paused_until"),
                        dnd::format_minutes(dnd::local_minute_of_epoch(clock, until))
                    )
                } else {
                    t("settings.dnd.not_paused").to_owned()
                };
                widgets::row_control(ui, t("settings.dnd.status"), &status_text, 80.0, |ui| {
                    if dnd_state.paused_manual
                        && widgets::primary_button(ui, t("settings.dnd.resume")).clicked()
                    {
                        action = Some(SettingsAction::ResumeDnd);
                    }
                });
                for (flag, key) in [
                    (dnd_state.in_schedule, "settings.dnd.in_schedule"),
                    (dnd_state.locked, "settings.dnd.locked"),
                    (dnd_state.fullscreen, "settings.dnd.fullscreen"),
                ] {
                    if flag {
                        ui.label(RichText::new(t(key)).size(11.5).color(palette.warning));
                    }
                }
                widgets::divider(ui);
                let mut schedule_enabled = settings.dnd.schedule.enabled;
                widgets::row(
                    ui,
                    t("settings.dnd.schedule_enabled"),
                    t("settings.dnd.schedule_hint"),
                    |ui| {
                        if widgets::switch(ui, &mut schedule_enabled).changed() {
                            action = Some(SettingsAction::SetDndScheduleEnabled(schedule_enabled));
                        }
                    },
                );
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t("settings.dnd.schedule_start"))
                            .size(13.0)
                            .color(palette.text),
                    );
                    if let Some(minutes) =
                        time_of_day_editor(ui, "dnd-start", settings.dnd.schedule.start_minutes)
                    {
                        action = Some(SettingsAction::SetDndScheduleStart(minutes));
                    }
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(t("settings.dnd.schedule_end"))
                            .size(13.0)
                            .color(palette.text),
                    );
                    if let Some(minutes) =
                        time_of_day_editor(ui, "dnd-end", settings.dnd.schedule.end_minutes)
                    {
                        action = Some(SettingsAction::SetDndScheduleEnd(minutes));
                    }
                });
            });
            widgets::hint(ui, t("settings.close_hint"));
        });

    action
}

/// 小时:分钟编辑器：拖动中用临时草稿，松手后才返回新值（避免每帧落盘）。
fn time_of_day_editor(ui: &mut egui::Ui, id_salt: &str, minutes: u16) -> Option<u16> {
    let id = ui.id().with(id_salt);
    let draft = ui
        .data_mut(|data| data.get_temp::<u16>(id))
        .unwrap_or(minutes);
    let mut hour = draft / 60;
    let mut minute = draft % 60;
    let mut wheel_changed = false;
    let hour_response = ui.add(
        egui::DragValue::new(&mut hour)
            .range(0..=23)
            .suffix(format!(" {}", t("unit.hour"))),
    );
    if let Some(next) = widgets::wheel_adjust_f64(ui, &hour_response, hour as f64, 1.0, 0.0, 23.0) {
        hour = next as u16;
        wheel_changed = true;
    }
    let minute_response = ui.add(
        egui::DragValue::new(&mut minute)
            .range(0..=59)
            .suffix(format!(" {}", t("unit.minute"))),
    );
    if let Some(next) =
        widgets::wheel_adjust_f64(ui, &minute_response, minute as f64, 1.0, 0.0, 59.0)
    {
        minute = next as u16;
        wheel_changed = true;
    }
    let value = (hour * 60 + minute).min(DND_MINUTES_MAX);
    let changed = wheel_changed || hour_response.changed() || minute_response.changed();
    // 滚轮是离散步进，直接提交，避免下一帧从旧草稿重算导致调整丢失。
    let released = wheel_changed
        || hour_response.drag_stopped()
        || minute_response.drag_stopped()
        || (changed && !hour_response.dragged() && !minute_response.dragged());
    if released {
        ui.data_mut(|data| data.remove_temp::<u16>(id));
        (value != minutes).then_some(value)
    } else {
        if changed {
            ui.data_mut(|data| data.insert_temp(id, value));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::{AppPaths, Settings};
    use crate::core::dnd::{DndState, LocalClock};
    use crate::core::history::HistoryStore;
    use crate::core::todos::TodoStore;
    use crate::core::updater::UpdateStatus;
    use crate::test_support::TempDir;
    use crate::ui::settings::{
        HistoryView, MarketplaceView, MiniBarStatusView, PluginProbeView, PluginsView,
        SettingsPage, UpdateView,
    };
    use std::collections::BTreeMap;

    /// 绘制免打扰页并收集可见文字；传入点击坐标时同时返回按钮产生的操作。
    fn dnd_page_texts(
        ctx: &egui::Context,
        click: Option<egui::Pos2>,
        settings: Settings,
        dnd_state: DndState,
    ) -> (Vec<(String, egui::Rect)>, Option<SettingsAction>) {
        let dir = TempDir::new("dnd-page");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let update = UpdateStatus::default();
        let mut forms = BTreeMap::new();
        let view = SettingsView {
            page: SettingsPage::Dnd,
            settings: &settings,
            status: None,
            dnd_state,
            clock: LocalClock::new(1_000_000, 18 * 60, 0),
            plugins: PluginsView {
                summaries: &[],
                forms: &mut forms,
                selected: None,
                scroll_to_selected: false,
                probe: PluginProbeView::default(),
            },
            marketplace: MarketplaceView {
                listings: &[],
                auto_update: false,
                busy: false,
                error: None,
                pending: None,
                confirm_uninstall: None,
                filter: None,
            },
            history: HistoryView {
                store: &history,
                filter: None,
                clear_confirm: false,
            },
            todos: &todos,
            minibar_status: MiniBarStatusView::default(),
            update: UpdateView {
                status: &update,
                current_version: "0.1.0",
                debug_blocked: false,
            },
        };
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(520.0, 900.0),
            )),
            ..Default::default()
        };
        if let Some(pos) = click {
            input.events.push(egui::Event::PointerMoved(pos));
            for pressed in [true, false] {
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                });
            }
        }
        let mut action = None;
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                action = body(ui, &view);
            });
        });
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(shape) = &clipped.shape {
                texts.push((
                    shape.galley.text().to_owned(),
                    shape.galley.rect.translate(shape.pos.to_vec2()),
                ));
            }
        }
        (texts, action)
    }

    #[test]
    fn dnd_page_shows_status_and_schedule() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _) = dnd_page_texts(&ctx, None, Settings::default(), DndState::OFF);
        for key in [
            "settings.dnd",
            "settings.dnd.status",
            "settings.dnd.schedule_enabled",
            "settings.dnd.schedule_start",
            "settings.dnd.schedule_end",
        ] {
            assert!(
                texts.iter().any(|(text, _)| text.trim() == t(key)),
                "免打扰页缺少：{key}"
            );
        }
    }

    #[test]
    fn resume_button_resumes_dnd() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let mut settings = Settings::default();
        settings.dnd.manual_until = Some(1_000_000 + 3_600);
        let dnd_state = DndState {
            paused_manual: true,
            ..DndState::OFF
        };
        let (texts, _) = dnd_page_texts(&ctx, None, settings.clone(), dnd_state);
        let (_, rect) = texts
            .iter()
            .find(|(text, _)| text.trim() == t("settings.dnd.resume"))
            .expect("暂停期间应显示恢复通知按钮");
        let (_, action) = dnd_page_texts(&ctx, Some(rect.center()), settings, dnd_state);
        assert_eq!(action, Some(SettingsAction::ResumeDnd));
    }
}
