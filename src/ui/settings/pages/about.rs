//! 「关于与更新」页：作者、版本、稳定通道、检查节奏、状态与重启安装。

use crate::ui::theme::{self, TextRole};
use eframe::egui;

use crate::core::dnd;
use crate::core::updater::UpdatePhase;
use crate::i18n::t;
use crate::ui::settings::widgets::{self, ChipTone};
use crate::ui::settings::{SettingsAction, SettingsView};

/// 作者名（issue #43）。
pub(crate) const AUTHOR_NAME: &str = "Jerry（姜源）";
/// 作者邮箱；点击后通过 `mailto:` 唤起系统默认邮件客户端。
pub(crate) const AUTHOR_EMAIL: &str = "yuan62387@qq.com";
/// 稳定通道徽标文案 key。
pub(crate) const CHANNEL_BADGE_KEY: &str = "settings.update.channel.badge";

/// 邮箱链接的 `mailto:` 目标。
pub(crate) fn author_mailto() -> String {
    format!("mailto:{AUTHOR_EMAIL}")
}

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;
    let status = view.update.status;
    let palette = widgets::palette(ui);

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::rich(TextRole::CardTitle, t("app.name")).color(palette.text));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        widgets::chip(
                            ui,
                            &format!(
                                "{} {}",
                                t("settings.update.current_version"),
                                view.update.current_version
                            ),
                            ChipTone::Off,
                        );
                    });
                });
                widgets::divider(ui);
                ui.horizontal(|ui| {
                    ui.label(
                        theme::rich(TextRole::Secondary, t("settings.about.author"))
                            .color(palette.hint),
                    );
                    ui.label(theme::rich(TextRole::Body, AUTHOR_NAME).color(palette.text));
                });
                ui.horizontal(|ui| {
                    ui.label(
                        theme::rich(TextRole::Secondary, t("settings.about.email"))
                            .color(palette.hint),
                    );
                    if author_email_link(ui).clicked() {
                        action = Some(SettingsAction::OpenMailto(author_mailto()));
                    }
                });
            });

            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.update"));
                widgets::row_control(
                    ui,
                    t("settings.update.channel"),
                    t("settings.update.channel_hint"),
                    90.0,
                    |ui| {
                        widgets::chip(ui, t(CHANNEL_BADGE_KEY), ChipTone::On);
                    },
                );
                widgets::divider(ui);
                let mut auto_check = settings.update.auto_check;
                widgets::row(
                    ui,
                    t("settings.update.auto_check"),
                    t("settings.update.auto_check_hint"),
                    |ui| {
                        if widgets::switch(ui, &mut auto_check).changed() {
                            action = Some(SettingsAction::SetUpdateAutoCheck(auto_check));
                        }
                    },
                );
                let mut auto_download = settings.update.auto_download;
                widgets::row(
                    ui,
                    t("settings.update.auto_download"),
                    t("settings.update.auto_download_hint"),
                    |ui| {
                        if widgets::switch(ui, &mut auto_download).changed() {
                            action = Some(SettingsAction::SetUpdateAutoDownload(auto_download));
                        }
                    },
                );
            });

            widgets::card(ui, |ui| {
                let (phase_key, tone) = match status.phase {
                    UpdatePhase::Idle => ("settings.update.phase.idle", ChipTone::Off),
                    UpdatePhase::Checking => ("settings.update.phase.checking", ChipTone::Off),
                    UpdatePhase::UpToDate => ("settings.update.phase.up_to_date", ChipTone::On),
                    UpdatePhase::Available => ("settings.update.phase.available", ChipTone::Warn),
                    UpdatePhase::Downloading => {
                        ("settings.update.phase.downloading", ChipTone::Off)
                    }
                    UpdatePhase::Verifying => ("settings.update.phase.verifying", ChipTone::Off),
                    UpdatePhase::Ready => ("settings.update.phase.ready", ChipTone::On),
                    UpdatePhase::Skipped => ("settings.update.phase.skipped", ChipTone::Warn),
                    UpdatePhase::Failed => ("settings.update.phase.failed", ChipTone::Warn),
                };
                // 状态文案最长「新版本已就绪，重启后安装」，徽标约 148pt，控件区需留足。
                widgets::row_control(ui, t("settings.update.status"), "", 170.0, |ui| {
                    widgets::chip(ui, t(phase_key), tone);
                });
                if let Some(progress) = status.download {
                    widgets::progress_bar(ui, progress.fraction(), palette.accent, 6.0);
                    let downloaded = crate::ui::performance::format_bytes(progress.downloaded);
                    let total = crate::ui::performance::format_bytes(progress.total);
                    let percent = (progress.fraction() * 100.0).round() as u64;
                    ui.label(
                        theme::rich(
                            TextRole::Secondary,
                            crate::i18n::fill(
                                "settings.update.download_progress",
                                &[
                                    ("downloaded", &downloaded),
                                    ("total", &total),
                                    ("percent", &percent.to_string()),
                                ],
                            ),
                        )
                        .color(palette.hint),
                    );
                }
                ui.horizontal(|ui| {
                    ui.label(
                        theme::rich(TextRole::Secondary, t("settings.update.latest_version"))
                            .color(palette.hint),
                    );
                    ui.monospace(status.latest_version.as_deref().unwrap_or("—"));
                });
                ui.horizontal(|ui| {
                    ui.label(
                        theme::rich(TextRole::Secondary, t("settings.update.last_checked"))
                            .color(palette.hint),
                    );
                    match status.last_checked_unix {
                        Some(timestamp) => ui.monospace(dnd::format_minutes(
                            dnd::local_minute_of_epoch(view.clock, timestamp),
                        )),
                        None => ui.label(
                            theme::rich(TextRole::Secondary, t("settings.update.never_checked"))
                                .color(palette.hint),
                        ),
                    };
                });

                if !status.notes.is_empty() {
                    widgets::divider(ui);
                    widgets::section(ui, t("settings.update.notes"));
                    ui.label(
                        theme::rich(TextRole::Secondary, &status.notes)
                            .color(palette.text_secondary),
                    );
                } else if matches!(status.phase, UpdatePhase::Available | UpdatePhase::Ready) {
                    widgets::divider(ui);
                    widgets::section(ui, t("settings.update.notes"));
                    widgets::hint(ui, t("settings.update.no_notes"));
                }

                widgets::divider(ui);
                ui.horizontal_wrapped(|ui| {
                    let busy = matches!(
                        status.phase,
                        UpdatePhase::Checking
                            | UpdatePhase::Downloading
                            | UpdatePhase::Verifying
                            | UpdatePhase::Ready
                    );
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("settings.update.check_now")))
                        .clicked()
                    {
                        action = Some(SettingsAction::CheckUpdate);
                    }
                    if status.phase == UpdatePhase::Available
                        && widgets::primary_button(ui, t("settings.update.download_now")).clicked()
                    {
                        action = Some(SettingsAction::DownloadUpdate);
                    }
                    if let Some(version) = status.latest_version.as_deref() {
                        let already_skipped =
                            settings.update.skipped_version.as_deref() == Some(version);
                        if matches!(
                            status.phase,
                            UpdatePhase::Available | UpdatePhase::Ready | UpdatePhase::Skipped
                        ) && !already_skipped
                            && ui
                                .button(format!("{} {version}", t("settings.update.skip_version")))
                                .clicked()
                        {
                            action = Some(SettingsAction::SkipUpdateVersion(version.to_owned()));
                        }
                    }
                    if status.ready.is_some()
                        && ui
                            .add_enabled(
                                !view.update.debug_blocked,
                                egui::Button::new(t("settings.update.restart_install")),
                            )
                            .clicked()
                    {
                        action = Some(SettingsAction::RestartAndInstall);
                    }
                });
                widgets::hint(ui, t("settings.update.restart_hint"));

                if let Some(skipped) = settings.update.skipped_version.as_deref() {
                    ui.horizontal(|ui| {
                        ui.label(
                            theme::rich(
                                TextRole::Secondary,
                                format!("{} {skipped}", t("settings.update.skipped_prefix")),
                            )
                            .color(palette.text_secondary),
                        );
                        if ui.button(t("settings.update.clear_skipped")).clicked() {
                            action = Some(SettingsAction::ClearSkippedUpdateVersion);
                        }
                    });
                }

                if view.update.debug_blocked {
                    ui.label(
                        theme::rich(TextRole::Secondary, t("settings.update.debug_blocked"))
                            .color(palette.warning),
                    );
                }

                if let Some(error) = status.error.as_deref() {
                    ui.label(
                        theme::rich(
                            TextRole::Secondary,
                            format!("{}：{error}", t("settings.update.error")),
                        )
                        .color(palette.danger),
                    );
                }
            });
        });

    action
}

/// 邮箱链接：点击后由应用层交给系统默认邮件客户端。
fn author_email_link(ui: &mut egui::Ui) -> egui::Response {
    let palette = widgets::palette(ui);
    ui.add(egui::Link::new(
        theme::rich(TextRole::Body, AUTHOR_EMAIL).color(palette.accent),
    ))
}

#[cfg(test)]
mod tests {
    use super::{author_mailto, body, AUTHOR_EMAIL, AUTHOR_NAME, CHANNEL_BADGE_KEY};
    use crate::core::config::{AppPaths, Settings};
    use crate::core::dnd::{DndState, LocalClock};
    use crate::core::history::HistoryStore;
    use crate::core::todos::TodoStore;
    use crate::core::updater::UpdateStatus;
    use crate::i18n::t;
    use crate::test_support::TempDir;
    use crate::ui::settings::{
        HistoryView, MarketplaceView, MiniBarStatusView, PluginProbeView, PluginsView,
        SettingsAction, SettingsPage, SettingsView, UpdateView,
    };
    use eframe::egui;
    use std::collections::BTreeMap;

    /// 绘制关于页并收集可见文字；传入点击坐标时同时返回产生的操作。
    fn about_page_texts(
        ctx: &egui::Context,
        click: Option<egui::Pos2>,
    ) -> (Vec<(String, egui::Rect)>, Option<SettingsAction>) {
        about_page_texts_with_update(ctx, click, &UpdateStatus::default())
    }

    /// 同上，但可注入更新状态，用于覆盖下载中等状态。
    fn about_page_texts_with_update(
        ctx: &egui::Context,
        click: Option<egui::Pos2>,
        update: &UpdateStatus,
    ) -> (Vec<(String, egui::Rect)>, Option<SettingsAction>) {
        let dir = TempDir::new("about-page");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let settings = Settings::default();
        let mut forms = BTreeMap::new();
        let view = SettingsView {
            page: SettingsPage::About,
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
                status: update,
                current_version: "0.1.0",
                debug_blocked: false,
            },
        };
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 900.0),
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

    fn email_rect(texts: &[(String, egui::Rect)]) -> egui::Rect {
        texts
            .iter()
            .find(|(text, _)| text.trim() == AUTHOR_EMAIL)
            .map(|(_, rect)| *rect)
            .expect("关于页应显示邮箱链接")
    }

    #[test]
    fn about_page_shows_author_name_and_clickable_email() {
        assert_eq!(AUTHOR_NAME, "Jerry（姜源）");
        assert_eq!(AUTHOR_EMAIL, "yuan62387@qq.com");
        assert_eq!(author_mailto(), "mailto:yuan62387@qq.com");

        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, action) = about_page_texts(&ctx, None);
        assert!(action.is_none(), "首帧不应产生操作");
        assert!(
            texts.iter().any(|(text, _)| text.contains(AUTHOR_NAME)),
            "关于页应显示作者名"
        );
        assert!(
            texts.iter().any(|(text, _)| text.trim() == AUTHOR_EMAIL),
            "关于页应显示邮箱"
        );
    }

    #[test]
    fn clicking_email_produces_mailto_action() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _) = about_page_texts(&ctx, None);
        let rect = email_rect(&texts);
        let (_, action) = about_page_texts(&ctx, Some(rect.center()));
        assert_eq!(action, Some(SettingsAction::OpenMailto(author_mailto())));
    }

    #[test]
    fn about_page_has_no_beta_option_and_highlights_stable_badge() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _) = about_page_texts(&ctx, None);
        assert_eq!(t(CHANNEL_BADGE_KEY), "稳定通道");
        assert!(
            texts
                .iter()
                .any(|(text, _)| text.trim() == t(CHANNEL_BADGE_KEY)),
            "关于页应醒目展示稳定通道徽标"
        );
        assert!(
            texts
                .iter()
                .all(|(text, _)| !text.to_ascii_lowercase().contains("beta")),
            "关于页不应再出现 beta 通道选项"
        );
    }

    #[test]
    fn downloading_state_shows_progress_text_not_a_raw_key() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let downloaded = crate::ui::performance::format_bytes(1024 * 1024);
        let total = crate::ui::performance::format_bytes(4 * 1024 * 1024);
        let expected = crate::i18n::fill(
            "settings.update.download_progress",
            &[
                ("downloaded", &downloaded),
                ("total", &total),
                ("percent", "25"),
            ],
        );
        let update = UpdateStatus {
            phase: crate::core::updater::UpdatePhase::Downloading,
            download: Some(crate::core::updater::DownloadProgress {
                downloaded: 1024 * 1024,
                total: 4 * 1024 * 1024,
            }),
            ..UpdateStatus::default()
        };
        let (texts, _) = about_page_texts_with_update(&ctx, None, &update);
        assert!(
            texts.iter().any(|(text, _)| text == &expected),
            "下载中应显示进度文案 {expected:?}，实际 {:?}",
            texts.iter().map(|(text, _)| text).collect::<Vec<_>>()
        );
        assert!(
            texts
                .iter()
                .all(|(text, _)| !text.contains("settings.update.download")),
            "不应把原始键名直接渲染到界面"
        );
    }
}
