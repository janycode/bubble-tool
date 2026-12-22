//! 「通用」页：启动与通知测试。

use eframe::egui;

use crate::core::config::MotionPreference;
use crate::core::notify::channel::ChannelPreference;
use crate::i18n::t;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;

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
                widgets::divider(ui);
                let mut motion = settings.motion;
                widgets::row_control(
                    ui,
                    t("settings.general.motion"),
                    t("settings.general.motion_hint"),
                    204.0,
                    |ui| {
                        let options = [
                            (
                                MotionPreference::Full,
                                t(MotionPreference::Full.label_key()),
                            ),
                            (
                                MotionPreference::System,
                                t(MotionPreference::System.label_key()),
                            ),
                            (
                                MotionPreference::Reduced,
                                t(MotionPreference::Reduced.label_key()),
                            ),
                        ];
                        if widgets::segmented(ui, &mut motion, &options, 64.0) {
                            action = Some(SettingsAction::SetMotionPreference(motion));
                        }
                    },
                );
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

            widgets::hint(ui, t("settings.close_hint"));
        });

    action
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
        SettingsPage, SettingsView, UpdateView,
    };
    use std::collections::BTreeMap;

    /// 绘制通用页并收集可见文字；传入点击坐标时同时返回按钮产生的操作。
    fn general_page_texts(
        ctx: &egui::Context,
        click: Option<egui::Pos2>,
    ) -> (Vec<(String, egui::Rect)>, Option<SettingsAction>) {
        let dir = TempDir::new("general-page");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let settings = Settings::default();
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
    fn general_page_hides_dnd_card() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _) = general_page_texts(&ctx, None);
        for key in [
            "settings.dnd",
            "settings.dnd.status",
            "settings.dnd.schedule_enabled",
            "settings.dnd.resume",
        ] {
            assert!(
                texts.iter().all(|(text, _)| text.trim() != t(key)),
                "通用页不应再显示免打扰：{key}"
            );
        }
    }

    #[test]
    fn general_page_shows_motion_preference_and_clicking_changes_it() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _) = general_page_texts(&ctx, None);
        for key in [
            "settings.general.motion",
            "settings.general.motion.full",
            "settings.general.motion.system",
            "settings.general.motion.reduced",
        ] {
            assert!(
                texts.iter().any(|(text, _)| text.trim() == t(key)),
                "通用页应显示动效偏好：{key}"
            );
        }
        let (_, rect) = texts
            .iter()
            .find(|(text, _)| text.trim() == t("settings.general.motion.system"))
            .expect("应绘制跟随系统选项");
        let (_, action) = general_page_texts(&ctx, Some(rect.center()));
        assert_eq!(
            action,
            Some(SettingsAction::SetMotionPreference(
                MotionPreference::System
            )),
            "点击未选中的选项应发出动效偏好变更"
        );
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
}
