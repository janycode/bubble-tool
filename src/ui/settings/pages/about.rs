//! 「关于与更新」页：版本、频道、检查节奏、状态与重启安装。

use eframe::egui::{self, RichText};

use crate::core::dnd;
use crate::core::updater::{UpdateChannel, UpdatePhase};
use crate::i18n::t;
use crate::ui::settings::widgets::{self, ChipTone};
use crate::ui::settings::{SettingsAction, SettingsView};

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
                    ui.label(RichText::new(t("app.name")).size(14.0).color(palette.text));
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
            });

            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.update"));
                let mut channel = settings.update.channel;
                widgets::row_control(
                    ui,
                    t("settings.update.channel"),
                    t("settings.update.channel_hint"),
                    182.0,
                    |ui| {
                        if widgets::segmented(
                            ui,
                            &mut channel,
                            &UpdateChannel::ALL
                                .iter()
                                .map(|option| (*option, t(option.label_key())))
                                .collect::<Vec<_>>(),
                            84.0,
                        ) {
                            action = Some(SettingsAction::SetUpdateChannel(channel));
                        }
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
                    UpdatePhase::Ready => ("settings.update.phase.ready", ChipTone::On),
                    UpdatePhase::Skipped => ("settings.update.phase.skipped", ChipTone::Warn),
                    UpdatePhase::Failed => ("settings.update.phase.failed", ChipTone::Warn),
                };
                widgets::row_control(ui, t("settings.update.status"), "", 90.0, |ui| {
                    widgets::chip(ui, t(phase_key), tone);
                });
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t("settings.update.latest_version"))
                            .size(12.0)
                            .color(palette.hint),
                    );
                    ui.monospace(status.latest_version.as_deref().unwrap_or("—"));
                });
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t("settings.update.last_checked"))
                            .size(12.0)
                            .color(palette.hint),
                    );
                    match status.last_checked_unix {
                        Some(timestamp) => ui.monospace(dnd::format_minutes(
                            dnd::local_minute_of_epoch(view.clock, timestamp),
                        )),
                        None => ui.label(
                            RichText::new(t("settings.update.never_checked"))
                                .size(12.0)
                                .color(palette.hint),
                        ),
                    };
                });

                if !status.notes.is_empty() {
                    widgets::divider(ui);
                    widgets::section(ui, t("settings.update.notes"));
                    ui.label(
                        RichText::new(&status.notes)
                            .size(12.0)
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
                        UpdatePhase::Checking | UpdatePhase::Downloading | UpdatePhase::Ready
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
                            RichText::new(format!(
                                "{} {skipped}",
                                t("settings.update.skipped_prefix")
                            ))
                            .size(12.0)
                            .color(palette.text_secondary),
                        );
                        if ui.button(t("settings.update.clear_skipped")).clicked() {
                            action = Some(SettingsAction::ClearSkippedUpdateVersion);
                        }
                    });
                }

                if view.update.debug_blocked {
                    ui.label(
                        RichText::new(t("settings.update.debug_blocked"))
                            .size(11.5)
                            .color(palette.warning),
                    );
                }

                if let Some(error) = status.error.as_deref() {
                    ui.label(
                        RichText::new(format!("{}：{error}", t("settings.update.error")))
                            .size(11.5)
                            .color(palette.danger),
                    );
                }
            });
        });

    action
}

#[cfg(test)]
mod tests {
    use super::{author_mailto, CHANNEL_BADGE_KEY, AUTHOR_EMAIL, AUTHOR_NAME};
    use crate::i18n::t;

    #[test]
    fn about_page_shows_author_name_and_clickable_email() {
        assert_eq!(AUTHOR_NAME, "Jerry（姜源）");
        assert_eq!(AUTHOR_EMAIL, "yuan62387@qq.com");
        assert_eq!(author_mailto(), "mailto:yuan62387@qq.com");
    }

    #[test]
    fn about_page_channel_badge_uses_stable_copy() {
        assert_eq!(t(CHANNEL_BADGE_KEY), "稳定通道");
    }
}
