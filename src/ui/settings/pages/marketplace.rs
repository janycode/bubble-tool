//! 「集市」页：列表、安装/更新/卸载、自动更新开关与权限确认。

use eframe::egui::{self, RichText};

use crate::core::marketplace::InstallState;
use crate::core::plugins::manifest::PluginCategory;
use crate::i18n::{fill, t};
use crate::ui::settings::widgets::{self, ChipTone};
use crate::ui::settings::{marketplace_error_label, SettingsAction, SettingsView};

pub(crate) fn body(ui: &mut egui::Ui, view: &mut SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let marketplace = &view.marketplace;
    let palette = widgets::palette(ui);

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(t("settings.marketplace.refresh")).clicked() {
                        action = Some(SettingsAction::RefreshMarketplace);
                    }
                    if marketplace.busy {
                        ui.spinner();
                    }
                    ui.label(
                        RichText::new(t("settings.marketplace.hint"))
                            .size(11.5)
                            .color(palette.hint),
                    );
                });
            });

            widgets::card(ui, |ui| {
                let mut auto_update = marketplace.auto_update;
                widgets::row(
                    ui,
                    t("settings.marketplace.auto_update"),
                    t("settings.marketplace.auto_update_hint"),
                    |ui| {
                        if widgets::switch(ui, &mut auto_update).changed() {
                            action = Some(SettingsAction::SetMarketplaceAutoUpdate(auto_update));
                        }
                    },
                );
            });

            ui.horizontal_wrapped(|ui| {
                let mut selected = marketplace.filter;
                let mut choose = |ui: &mut egui::Ui, value: Option<PluginCategory>, label: &str| {
                    if ui.selectable_label(selected == value, label).clicked() {
                        selected = value;
                        action = Some(SettingsAction::SetMarketplaceFilter(value));
                    }
                };
                choose(ui, None, t("settings.marketplace.filter.all"));
                // 顺序与插件页一致（PluginCategory::rank）。
                for category in [
                    PluginCategory::Weather,
                    PluginCategory::AiBalance,
                    PluginCategory::Middleware,
                    PluginCategory::Other,
                ] {
                    choose(ui, Some(category), t(category.label_key()));
                }
            });
            if let Some(category) = marketplace.filter {
                let description = t(category.description_key());
                if !description.trim().is_empty() {
                    ui.label(RichText::new(description).size(11.0).color(palette.hint));
                }
            }
            ui.add_space(6.0);

            if let Some(error) = marketplace.error {
                ui.label(
                    RichText::new(format!(
                        "{}：{}",
                        marketplace_error_label(error.code()),
                        error.message()
                    ))
                    .size(12.0)
                    .color(palette.danger),
                );
            }

            if marketplace.listings.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(t("settings.marketplace.empty"))
                            .size(12.0)
                            .color(palette.hint),
                    );
                });
            }

            let filter = marketplace.filter;
            // 与插件页一致：按分类 rank 分组并显示组标题。
            let mut listings: Vec<_> = marketplace
                .listings
                .iter()
                .filter(|listing| filter.is_none_or(|category| listing.entry.category == category))
                .collect();
            listings.sort_by_key(|listing| listing.entry.category.rank());
            let mut last_category: Option<PluginCategory> = None;
            for listing in listings {
                if last_category != Some(listing.entry.category) {
                    widgets::category_header(ui, listing.entry.category, &palette);
                    last_category = Some(listing.entry.category);
                }
                let entry = &listing.entry;
                widgets::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&entry.name).size(13.0).color(palette.text));
                        widgets::chip(
                            ui,
                            &format!("{} {}", t("settings.plugins.version"), entry.version),
                            ChipTone::Off,
                        );
                        widgets::chip(ui, t(entry.kind.label_key()), ChipTone::Off);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            match &listing.state {
                                InstallState::NotInstalled => {
                                    widgets::chip(
                                        ui,
                                        t("settings.marketplace.state.not_installed"),
                                        ChipTone::Off,
                                    );
                                }
                                InstallState::Installed => {
                                    widgets::chip(
                                        ui,
                                        t("settings.marketplace.state.installed"),
                                        ChipTone::On,
                                    );
                                }
                                InstallState::UpdateAvailable { installed_version } => {
                                    widgets::chip(
                                        ui,
                                        &fill(
                                            "settings.marketplace.state.update",
                                            &[("version", installed_version.as_str())],
                                        ),
                                        ChipTone::Warn,
                                    );
                                }
                            }
                        });
                    });
                    if !entry.summary.is_empty() {
                        ui.label(
                            RichText::new(&entry.summary)
                                .size(11.5)
                                .color(palette.text_secondary),
                        );
                    }
                    let permissions = entry.permission_summary();
                    let mut parts = Vec::new();
                    if !permissions.hosts.is_empty() {
                        parts.push(format!(
                            "{}：{}",
                            t("settings.marketplace.hosts"),
                            permissions.hosts.join(", ")
                        ));
                    }
                    if !permissions.dynamic_hosts.is_empty() {
                        parts.push(format!(
                            "{}：{}",
                            t("settings.marketplace.dynamic_hosts"),
                            permissions.dynamic_hosts.join(", ")
                        ));
                    }
                    parts.push(format!(
                        "{}：{}",
                        t("settings.marketplace.methods"),
                        permissions.methods.join(", ")
                    ));
                    widgets::hint(ui, &parts.join("；"));

                    ui.horizontal(|ui| {
                        if listing.can_install() {
                            if widgets::primary_button(ui, t("settings.marketplace.install"))
                                .clicked()
                            {
                                action = Some(SettingsAction::InstallMarketplacePlugin(
                                    entry.id.clone(),
                                ));
                            }
                        } else if listing.can_update()
                            && widgets::primary_button(ui, t("settings.marketplace.update"))
                                .clicked()
                        {
                            action =
                                Some(SettingsAction::InstallMarketplacePlugin(entry.id.clone()));
                        }
                        if listing.can_uninstall()
                            && ui.button(t("settings.marketplace.uninstall")).clicked()
                        {
                            action = Some(SettingsAction::RequestMarketplaceUninstall(
                                entry.id.clone(),
                            ));
                        }
                    });
                });

                // 安装确认（权限）与卸载确认都紧跟在对应插件卡片下方，
                // 长列表里也能一眼看到，不会「点了没反应」。
                if let Some(pending) = marketplace.pending.filter(|pending| pending.id == entry.id)
                {
                    widgets::card(ui, |ui| {
                        ui.label(
                            RichText::new(fill(
                                "settings.marketplace.confirm_title",
                                &[
                                    ("name", pending.name.as_str()),
                                    ("version", pending.version.as_str()),
                                ],
                            ))
                            .size(14.0)
                            .color(palette.text),
                        );
                        widgets::hint(ui, t("settings.marketplace.prepared_hint"));
                        widgets::divider(ui);
                        widgets::section(ui, t("settings.marketplace.permissions"));
                        for (label, value) in [
                            (
                                t("settings.marketplace.hosts"),
                                join_or_none(&pending.hosts, t("settings.marketplace.no_hosts")),
                            ),
                            (
                                t("settings.marketplace.dynamic_hosts"),
                                pending.dynamic_hosts.join(", "),
                            ),
                            (
                                t("settings.marketplace.methods"),
                                pending.methods.join(", "),
                            ),
                            (
                                t("settings.marketplace.password_fields"),
                                join_or_none(
                                    &pending.password_fields,
                                    t("settings.marketplace.no_password_fields"),
                                ),
                            ),
                        ] {
                            if value.is_empty() {
                                continue;
                            }
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(label).size(12.0).color(palette.hint));
                                ui.label(RichText::new(value).size(12.0).color(palette.text));
                            });
                        }
                        ui.horizontal(|ui| {
                            if widgets::primary_button(
                                ui,
                                t("settings.marketplace.confirm_install"),
                            )
                            .clicked()
                            {
                                action = Some(SettingsAction::ConfirmMarketplaceInstall);
                            }
                            if ui.button(t("settings.marketplace.cancel")).clicked() {
                                action = Some(SettingsAction::CancelMarketplaceInstall);
                            }
                        });
                    });
                }

                if marketplace.confirm_uninstall == Some(entry.id.as_str()) {
                    widgets::card(ui, |ui| {
                        ui.label(
                            RichText::new(fill(
                                "settings.marketplace.uninstall_confirm",
                                &[("name", entry.name.as_str())],
                            ))
                            .size(12.5)
                            .color(palette.warning),
                        );
                        ui.horizontal(|ui| {
                            if widgets::danger_button(ui, t("settings.marketplace.uninstall_yes"))
                                .clicked()
                            {
                                action = Some(SettingsAction::ConfirmMarketplaceUninstall);
                            }
                            if ui.button(t("settings.marketplace.cancel")).clicked() {
                                action = Some(SettingsAction::CancelMarketplaceUninstall);
                            }
                        });
                    });
                }
            }
        });

    action
}

/// 列表为空时展示「无」，否则用逗号连接。
fn join_or_none(items: &[String], empty: &str) -> String {
    if items.is_empty() {
        empty.to_owned()
    } else {
        items.join(", ")
    }
}
