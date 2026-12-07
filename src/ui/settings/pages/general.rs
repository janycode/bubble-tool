//! 「通用」页：启动、免打扰与通知测试。

use eframe::egui::{self, RichText};

use crate::core::config::DND_MINUTES_MAX;
use crate::core::dnd;
use crate::core::notify::channel::ChannelPreference;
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
            // 启动
            widgets::card(ui, |ui| {
                let mut autostart = settings.general.autostart;
                widgets::row(
                    ui,
                    t("settings.general.autostart"),
                    t("settings.general.autostart_hint"),
                    |ui| {
                        if widgets::switch(ui, &mut autostart).changed() {
                            action = Some(SettingsAction::SetAutostart(autostart));
                        }
                    },
                );
            });

            // 免打扰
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

            // 通知测试
            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.group.test"));
                let mut channel = settings.notification.test_channel;
                widgets::row_control(
                    ui,
                    t("settings.notification.channel"),
                    t("settings.notification.channel_hint"),
                    170.0,
                    |ui| {
                        egui::ComboBox::from_id_salt("test-source-channel")
                            .selected_text(t(channel.label_key()))
                            .width(170.0)
                            .show_ui(ui, |ui| {
                                for option in ChannelPreference::ALL {
                                    ui.selectable_value(
                                        &mut channel,
                                        option,
                                        t(option.label_key()),
                                    );
                                }
                            });
                    },
                );
                if channel != settings.notification.test_channel {
                    action = Some(SettingsAction::SetTestChannel(channel));
                }
                let mut toast_silent = settings.notification.toast_silent;
                widgets::row(
                    ui,
                    t("settings.notification.toast_silent"),
                    t("settings.notification.toast_silent_hint"),
                    |ui| {
                        if widgets::switch(ui, &mut toast_silent).changed() {
                            action = Some(SettingsAction::SetToastSilent(toast_silent));
                        }
                    },
                );
                widgets::divider(ui);
                ui.horizontal_wrapped(|ui| {
                    if ui.button(t("settings.notification.send_test")).clicked() {
                        action = Some(SettingsAction::SendTestNotification);
                    }
                });
                widgets::hint(ui, t("settings.notification.test_hint"));
            });

            // 实验性功能
            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.experimental.title"));
                let mut burst = settings.experimental.burst;
                widgets::row(
                    ui,
                    t("settings.experimental.burst"),
                    t("settings.experimental.burst_hint"),
                    |ui| {
                        if widgets::switch(ui, &mut burst).changed() {
                            action = Some(SettingsAction::SetBurstEnabled(burst));
                        }
                    },
                );
                if settings.experimental.burst {
                    widgets::divider(ui);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(t("settings.experimental.send_burst_test")).clicked() {
                            action = Some(SettingsAction::SendBurstTest);
                        }
                    });
                    widgets::hint(ui, t("settings.experimental.send_burst_hint"));
                }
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
    let hour_response = ui.add(
        egui::DragValue::new(&mut hour)
            .range(0..=23)
            .suffix(format!(" {}", t("unit.hour"))),
    );
    let minute_response = ui.add(
        egui::DragValue::new(&mut minute)
            .range(0..=59)
            .suffix(format!(" {}", t("unit.minute"))),
    );
    let value = (hour * 60 + minute).min(DND_MINUTES_MAX);
    let changed = hour_response.changed() || minute_response.changed();
    let released = hour_response.drag_stopped()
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
        HistoryView, MarketplaceView, MiniBarStatusView, PluginsView, SettingsPage, SettingsView,
        UpdateView,
    };
    use std::collections::BTreeMap;

    /// 绘制通用页并收集可见文字；传入点击坐标时同时返回按钮产生的操作。
    fn general_page_texts(
        ctx: &egui::Context,
        click: Option<egui::Pos2>,
    ) -> (Vec<(String, egui::Rect)>, Option<SettingsAction>) {
        general_page_texts_with(ctx, click, Settings::default())
    }

    fn general_page_texts_with(
        ctx: &egui::Context,
        click: Option<egui::Pos2>,
        settings: Settings,
    ) -> (Vec<(String, egui::Rect)>, Option<SettingsAction>) {
        let dir = TempDir::new("general-page");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let update = UpdateStatus::default();
        let mut forms = BTreeMap::new();
        let view = SettingsView {
            page: SettingsPage::General,
            settings: &settings,
            status: None,
            dnd_state: DndState::OFF,
            clock: LocalClock::new(1_000_000, 18 * 60, 0),
            plugins: PluginsView {
                summaries: &[],
                forms: &mut forms,
                selected: None,
                scroll_to_selected: false,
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
    fn general_page_shows_only_one_test_notification_button() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _) = general_page_texts(&ctx, None);
        let count = |key: &'static str| {
            texts
                .iter()
                .filter(|(text, _)| text.trim() == t(key))
                .count()
        };
        assert_eq!(
            count("settings.notification.send_test"),
            1,
            "通用页只保留一个发送测试通知按钮"
        );
        for label in ["系统通知测试", "合并演示", "冷却演示", "排队/溢出演示"] {
            assert_eq!(
                texts
                    .iter()
                    .filter(|(text, _)| text.trim() == label)
                    .count(),
                0,
                "通用页不应显示演示入口：{label}"
            );
        }
    }

    #[test]
    fn general_page_hides_data_and_logs_paths() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _) = general_page_texts(&ctx, None);
        for label in ["数据与日志", "数据目录", "日志目录", "打开"] {
            assert!(
                texts.iter().all(|(text, _)| text.trim() != label),
                "通用页不应显示目录入口：{label}"
            );
        }
    }

    #[test]
    fn test_notification_button_sends_test_notification() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _) = general_page_texts(&ctx, None);
        let (_, rect) = texts
            .iter()
            .find(|(text, _)| text.trim() == t("settings.notification.send_test"))
            .expect("应绘制发送测试通知按钮");
        let (_, action) = general_page_texts(&ctx, Some(rect.center()));
        assert_eq!(
            action,
            Some(SettingsAction::SendTestNotification),
            "点击按钮应发出测试通知"
        );
    }

    #[test]
    fn experimental_burst_section_shows_test_button_only_when_enabled() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);

        let (texts, _) = general_page_texts(&ctx, None);
        assert!(texts
            .iter()
            .any(|(text, _)| text.trim() == t("settings.experimental.burst")));
        assert!(!texts
            .iter()
            .any(|(text, _)| text.trim() == t("settings.experimental.send_burst_test")));

        let mut settings = Settings::default();
        settings.experimental.burst = true;
        let (texts, _) = general_page_texts_with(&ctx, None, settings.clone());
        let (_, rect) = texts
            .iter()
            .find(|(text, _)| text.trim() == t("settings.experimental.send_burst_test"))
            .expect("开启鬼畜模式后应显示测试按钮");
        let (_, action) = general_page_texts_with(&ctx, Some(rect.center()), settings);
        assert_eq!(action, Some(SettingsAction::SendBurstTest));
    }
}
