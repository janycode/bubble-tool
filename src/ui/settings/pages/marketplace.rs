//! 「集市」页：卡片网格（每行 3 个）、安装/更新/卸载、自动更新开关与权限确认弹窗。

use eframe::egui::{self, vec2, Align, Layout, Margin};

use crate::core::marketplace::{InstallPermissionView, InstallState, MarketplaceListing};
use crate::core::plugins::manifest::PluginCategory;
use crate::i18n::{fill, t};
use crate::ui::motion;
use crate::ui::settings::widgets::{self, ChipTone};
use crate::ui::settings::{marketplace_error_label, MarketplaceView, SettingsAction, SettingsView};
use crate::ui::theme::{self, SettingsPalette, TextRole};

/// 网格单元最小宽度：低于此宽自动降列。
const GRID_MIN_CELL_WIDTH: f32 = 250.0;
/// 网格横向与纵向间距。
const GRID_GAP: f32 = 10.0;
/// 卡片固定高度：名称 + 标签行 + 摘要两行 + 权限 + 按钮行。
const CARD_HEIGHT: f32 = 190.0;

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
                        theme::rich(TextRole::Secondary, t("settings.marketplace.hint"))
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
                    ui.label(theme::rich(TextRole::Caption, description).color(palette.hint));
                }
            }
            ui.add_space(6.0);

            if let Some(error) = marketplace.error {
                ui.label(
                    theme::rich(
                        TextRole::Secondary,
                        format!(
                            "{}：{}",
                            marketplace_error_label(error.code()),
                            error.message()
                        ),
                    )
                    .color(palette.danger),
                );
            }

            if marketplace.listings.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        theme::rich(TextRole::Secondary, t("settings.marketplace.empty"))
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
            if listings.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        theme::rich(TextRole::Secondary, t("settings.marketplace.empty"))
                            .color(palette.hint),
                    );
                });
            }
            let mut index = 0;
            while index < listings.len() {
                let category = listings[index].entry.category;
                let group_end = listings[index + 1..]
                    .iter()
                    .position(|listing| listing.entry.category != category)
                    .map(|offset| index + 1 + offset)
                    .unwrap_or(listings.len());
                widgets::category_header(ui, category, &palette);
                render_marketplace_grid(
                    ui,
                    &listings[index..group_end],
                    marketplace,
                    &palette,
                    &mut action,
                );
                index = group_end;
            }
        });

    // 权限确认与卸载确认都改为弹窗：网格行内无法插入整宽确认卡。
    if let Some(pending) = marketplace.pending {
        marketplace_install_confirm_modal(ui, pending, &mut action);
    }
    if let Some(id) = marketplace.confirm_uninstall {
        marketplace_uninstall_confirm_modal(ui, id, marketplace, &mut action);
    }

    action
}

/// 渲染一组集市卡片网格：每行最多 3 张，行内卡片等宽等高。
fn render_marketplace_grid(
    ui: &mut egui::Ui,
    group: &[&MarketplaceListing],
    marketplace: &MarketplaceView<'_>,
    palette: &SettingsPalette,
    action: &mut Option<SettingsAction>,
) {
    let available = ui.available_width();
    let columns = widgets::grid_columns(available, GRID_MIN_CELL_WIDTH, GRID_GAP);
    let gap_count = (columns as f32 - 1.0).max(0.0);
    let cell_width = ((available - GRID_GAP * gap_count) / columns as f32).max(0.0);
    for chunk in group.chunks(columns) {
        ui.horizontal(|ui| {
            for listing in chunk {
                ui.allocate_ui_with_layout(
                    vec2(cell_width, CARD_HEIGHT),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        marketplace_grid_card(ui, listing, marketplace, palette, action);
                    },
                );
            }
        });
        ui.add_space(GRID_GAP);
    }
}

/// 单张集市卡片：名称 + 版本 + 类型/状态标签 + 摘要 + 权限 + 操作按钮。
fn marketplace_grid_card(
    ui: &mut egui::Ui,
    listing: &MarketplaceListing,
    marketplace: &MarketplaceView<'_>,
    palette: &SettingsPalette,
    action: &mut Option<SettingsAction>,
) {
    let entry = &listing.entry;
    egui::Frame::NONE
        .fill(palette.card)
        .corner_radius(10.0)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                ui.label(theme::rich(TextRole::Body, &entry.name).color(palette.text));
                ui.add_space(4.0);
                widgets::chip(
                    ui,
                    &format!("{} {}", t("settings.plugins.version"), entry.version),
                    ChipTone::Off,
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 2.0);
                widgets::chip(ui, t(entry.kind.label_key()), ChipTone::Off);
                match &listing.state {
                    InstallState::NotInstalled => {
                        widgets::chip(
                            ui,
                            t("settings.marketplace.state.not_installed"),
                            ChipTone::Off,
                        );
                    }
                    InstallState::Installed => {
                        widgets::chip(ui, t("settings.marketplace.state.installed"), ChipTone::On);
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
            if !entry.summary.is_empty() {
                ui.add(
                    egui::Label::new(
                        theme::rich(TextRole::Secondary, truncate_chars(&entry.summary, 70))
                            .color(palette.text_secondary),
                    )
                    .wrap(),
                );
            }
            widgets::hint(ui, &truncate_chars(&permission_summary(entry), 90));
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let install_label = if listing.can_install() {
                    Some(t("settings.marketplace.install"))
                } else if listing.can_update() {
                    Some(t("settings.marketplace.update"))
                } else {
                    None
                };
                if let Some(label) = install_label {
                    let response = widgets::primary_button(ui, label);
                    if response.clicked() {
                        widgets::prepare_modal_open(
                            ui.ctx(),
                            marketplace_install_modal_id(&entry.id),
                            Some(response.rect.center()),
                        );
                        *action = Some(SettingsAction::InstallMarketplacePlugin(entry.id.clone()));
                    }
                }
                if listing.can_uninstall() {
                    let response = ui.button(t("settings.marketplace.uninstall"));
                    if response.clicked() {
                        widgets::prepare_modal_open(
                            ui.ctx(),
                            marketplace_uninstall_modal_id(&entry.id),
                            Some(response.rect.center()),
                        );
                        *action = Some(SettingsAction::RequestMarketplaceUninstall(
                            entry.id.clone(),
                        ));
                    }
                }
            });
            let _ = marketplace;
        });
}

/// 安装权限确认弹窗 id：按集市条目区分。
fn marketplace_install_modal_id(id: &str) -> egui::Id {
    egui::Id::new(("marketplace-install-confirm", id))
}

/// 卸载确认弹窗 id：按集市条目区分。
fn marketplace_uninstall_modal_id(id: &str) -> egui::Id {
    egui::Id::new(("marketplace-uninstall-confirm", id))
}

/// 安装权限确认弹窗：字段与原来的确认卡一致。
///
/// 以 `egui::Modal` 展示：遮罩拦截背景、点遮罩不关闭；Esc / 取消 / 确认先播退场动画，
/// 动画结束后再发对应动作。
fn marketplace_install_confirm_modal(
    ui: &mut egui::Ui,
    pending: &InstallPermissionView,
    action: &mut Option<SettingsAction>,
) {
    let ctx = ui.ctx().clone();
    let palette = widgets::palette(ui);
    let modal_id = marketplace_install_modal_id(&pending.id);
    let anim = widgets::modal_animation(&ctx, modal_id, motion::reduced(&ctx));
    if anim.finished {
        *action = Some(match anim.close_kind {
            widgets::ModalCloseKind::Confirm => SettingsAction::ConfirmMarketplaceInstall,
            widgets::ModalCloseKind::Cancel => SettingsAction::CancelMarketplaceInstall,
        });
        return;
    }
    let title = fill(
        "settings.marketplace.confirm_title",
        &[
            ("name", pending.name.as_str()),
            ("version", pending.version.as_str()),
        ],
    );
    widgets::modal_show(&ctx, modal_id, &anim, &palette, |ui| {
        ui.set_width(480.0);
        ui.label(
            theme::rich(TextRole::CardTitle, &title)
                .strong()
                .color(palette.text),
        );
        ui.add_space(8.0);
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
                ui.label(theme::rich(TextRole::Secondary, label).color(palette.hint));
                ui.label(theme::rich(TextRole::Secondary, value).color(palette.text));
            });
        }
        ui.horizontal(|ui| {
            if widgets::primary_button(ui, t("settings.marketplace.confirm_install")).clicked() {
                widgets::request_modal_close(&ctx, modal_id, widgets::ModalCloseKind::Confirm);
            }
            if ui.button(t("settings.marketplace.cancel")).clicked() {
                widgets::request_modal_close(&ctx, modal_id, widgets::ModalCloseKind::Cancel);
            }
        });
    });
}

/// 卸载确认弹窗：点击卸载后二次确认。
fn marketplace_uninstall_confirm_modal(
    ui: &mut egui::Ui,
    id: &str,
    marketplace: &MarketplaceView<'_>,
    action: &mut Option<SettingsAction>,
) {
    let ctx = ui.ctx().clone();
    let palette = widgets::palette(ui);
    let modal_id = marketplace_uninstall_modal_id(id);
    let anim = widgets::modal_animation(&ctx, modal_id, motion::reduced(&ctx));
    if anim.finished {
        *action = Some(match anim.close_kind {
            widgets::ModalCloseKind::Confirm => SettingsAction::ConfirmMarketplaceUninstall,
            widgets::ModalCloseKind::Cancel => SettingsAction::CancelMarketplaceUninstall,
        });
        return;
    }
    let name = marketplace
        .listings
        .iter()
        .find(|listing| listing.entry.id == id)
        .map(|listing| listing.entry.name.clone())
        .unwrap_or_default();
    let title = fill(
        "settings.marketplace.uninstall_confirm",
        &[("name", name.as_str())],
    );
    widgets::modal_show(&ctx, modal_id, &anim, &palette, |ui| {
        ui.set_width(420.0);
        ui.label(
            theme::rich(TextRole::CardTitle, &title)
                .strong()
                .color(palette.text),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if widgets::danger_button(ui, t("settings.marketplace.uninstall_yes")).clicked() {
                widgets::request_modal_close(&ctx, modal_id, widgets::ModalCloseKind::Confirm);
            }
            if ui.button(t("settings.marketplace.cancel")).clicked() {
                widgets::request_modal_close(&ctx, modal_id, widgets::ModalCloseKind::Cancel);
            }
        });
    });
}

/// 权限摘要：主机 / 动态主机 / 方法，用分号连接。
fn permission_summary(entry: &crate::core::marketplace::MarketplaceEntry) -> String {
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
    parts.join("；")
}

/// 按字符数截断（一个汉字算 1 个），超出加省略号。
fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        let mut out: String = text.chars().take(max).collect();
        out.push('…');
        out
    }
}

/// 列表为空时展示「无」，否则用逗号连接。
fn join_or_none(items: &[String], empty: &str) -> String {
    if items.is_empty() {
        empty.to_owned()
    } else {
        items.join(", ")
    }
}
