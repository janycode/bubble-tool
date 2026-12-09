//! 「实验性功能」页：鬼畜模式等尚未稳定的能力（与常规/界面同级）。

use eframe::egui;

use crate::i18n::t;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.experimental.title"));
                widgets::hint(ui, t("settings.experimental.hint"));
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
                        if ui
                            .button(t("settings.experimental.send_burst_test"))
                            .clicked()
                        {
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

    fn page_texts(
        ctx: &egui::Context,
        click: Option<egui::Pos2>,
        settings: Settings,
    ) -> (Vec<(String, egui::Rect)>, Option<SettingsAction>) {
        let dir = TempDir::new("experimental-page");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let update = UpdateStatus::default();
        let mut forms = BTreeMap::new();
        let view = SettingsView {
            page: SettingsPage::Experimental,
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
    fn burst_controls_are_hidden_until_enabled() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);

        let (texts, _) = page_texts(&ctx, None, Settings::default());
        assert!(texts
            .iter()
            .any(|(text, _)| text.trim() == t("settings.experimental.burst")));
        assert!(!texts
            .iter()
            .any(|(text, _)| text.trim() == t("settings.experimental.send_burst_test")));

        let mut settings = Settings::default();
        settings.experimental.burst = true;
        let (texts, _) = page_texts(&ctx, None, settings.clone());
        let (_, rect) = texts
            .iter()
            .find(|(text, _)| text.trim() == t("settings.experimental.send_burst_test"))
            .expect("开启鬼畜模式后应显示测试按钮");
        let (_, action) = page_texts(&ctx, Some(rect.center()), settings);
        assert_eq!(action, Some(SettingsAction::SendBurstTest));
    }
}
