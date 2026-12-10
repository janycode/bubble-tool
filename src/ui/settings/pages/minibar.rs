//! 「迷你条」页：启用、任务栏嵌入（含停靠侧）、显示项多选与排序。

use eframe::egui::{self, RichText};

use crate::core::config::{
    format_minibar_color, parse_minibar_color, MiniBarItem, MiniBarSettings, TaskbarPosition,
    MINIBAR_FONT_SIZE_MAX, MINIBAR_FONT_SIZE_MIN, MINIBAR_OPACITY_PERCENT_MAX,
    MINIBAR_OPACITY_PERCENT_MIN, MINIBAR_REFRESH_SECS_MAX, MINIBAR_REFRESH_SECS_MIN,
};
use crate::i18n::t;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let minibar = &view.settings.minibar;
    let status = view.minibar_status;
    let palette = widgets::palette(ui);
    let mut action = None;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            widgets::card(ui, |ui| {
                let mut enabled = minibar.enabled;
                widgets::row(
                    ui,
                    t("settings.minibar.enabled"),
                    t("settings.minibar.hint"),
                    |ui| {
                        if widgets::switch(ui, &mut enabled).changed() {
                            action = Some(minibar_action(
                                minibar,
                                enabled,
                                minibar.embed_in_taskbar,
                                minibar.items.clone(),
                            ));
                        }
                    },
                );
            });

            widgets::card(ui, |ui| {
                let mut embed = minibar.embed_in_taskbar;
                ui.add_enabled_ui(status.embed_supported, |ui| {
                    widgets::row(ui, t("settings.minibar.embed"), "", |ui| {
                        if widgets::switch(ui, &mut embed).changed() {
                            action = Some(minibar_action(
                                minibar,
                                minibar.enabled,
                                embed,
                                minibar.items.clone(),
                            ));
                        }
                    });
                });
                if !status.embed_supported {
                    ui.label(
                        RichText::new(t("settings.minibar.embed_unsupported"))
                            .size(11.5)
                            .color(palette.hint),
                    );
                } else if minibar.enabled && minibar.embed_in_taskbar {
                    if let Some(reason) = status.fallback {
                        ui.label(
                            RichText::new(t(reason.message_key()))
                                .size(11.5)
                                .color(palette.warning),
                        );
                    }
                }
                widgets::hint(ui, t("settings.minibar.embed_hint"));
                widgets::divider(ui);
                let mut position = minibar.taskbar_position;
                widgets::row_control(
                    ui,
                    t("settings.minibar.taskbar_position"),
                    t("settings.minibar.taskbar_position_hint"),
                    126.0,
                    |ui| {
                        if widgets::segmented(
                            ui,
                            &mut position,
                            &[
                                (
                                    TaskbarPosition::Left,
                                    t("settings.minibar.taskbar_position.left"),
                                ),
                                (
                                    TaskbarPosition::Right,
                                    t("settings.minibar.taskbar_position.right"),
                                ),
                            ],
                            56.0,
                        ) {
                            let mut next = minibar.clone();
                            next.taskbar_position = position;
                            action = Some(SettingsAction::SetMiniBar(next));
                        }
                    },
                );
            });

            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.minibar.style"));
                let mut auto_color = minibar.minibar_auto_color;
                widgets::row(
                    ui,
                    t("settings.minibar.auto_color"),
                    t("settings.minibar.auto_color_hint"),
                    |ui| {
                        if widgets::switch(ui, &mut auto_color).changed() {
                            let mut next = minibar.clone();
                            next.minibar_auto_color = auto_color;
                            action = Some(SettingsAction::SetMiniBar(next));
                        }
                    },
                );
                widgets::divider(ui);
                if let Some(opacity) = widgets::slider_row(
                    ui,
                    t("settings.minibar.opacity"),
                    t("settings.minibar.opacity_hint"),
                    "minibar-opacity",
                    minibar.minibar_opacity_percent,
                    MINIBAR_OPACITY_PERCENT_MIN..=MINIBAR_OPACITY_PERCENT_MAX,
                    10,
                    t("unit.percent"),
                    280.0,
                ) {
                    let mut next = minibar.clone();
                    next.minibar_opacity_percent = opacity;
                    action = Some(SettingsAction::SetMiniBar(next));
                }
                if let Some(secs) = widgets::slider_row(
                    ui,
                    t("settings.minibar.refresh"),
                    t("settings.minibar.refresh_hint"),
                    "minibar-refresh",
                    minibar.minibar_refresh_secs,
                    MINIBAR_REFRESH_SECS_MIN..=MINIBAR_REFRESH_SECS_MAX,
                    1,
                    t("unit.seconds"),
                    280.0,
                ) {
                    let mut next = minibar.clone();
                    next.minibar_refresh_secs = secs;
                    action = Some(SettingsAction::SetMiniBar(next));
                }
                widgets::divider(ui);

                let families = crate::platform::win::fonts::system_font_families();
                let mut family = minibar.minibar_font_family.clone();
                widgets::row_control(
                    ui,
                    t("settings.minibar.font_family"),
                    t("settings.minibar.font_family_hint"),
                    180.0,
                    |ui| {
                        egui::ComboBox::from_id_salt("minibar-font-family")
                            .selected_text(&family)
                            .width(180.0)
                            .show_ui(ui, |ui| {
                                // 配置的字体可能已被卸载：仍列出来，方便用户改回已安装字体。
                                if !families.iter().any(|name| name == &family) {
                                    let current = family.clone();
                                    ui.selectable_value(&mut family, current.clone(), current);
                                }
                                for name in families {
                                    ui.selectable_value(&mut family, name.clone(), name.as_str());
                                }
                            });
                        if family != minibar.minibar_font_family {
                            let mut next = minibar.clone();
                            next.minibar_font_family = family.clone();
                            action = Some(SettingsAction::SetMiniBar(next));
                        }
                    },
                );

                let mut size = minibar.minibar_font_size;
                widgets::row_control(
                    ui,
                    t("settings.minibar.font_size"),
                    t("settings.minibar.font_size_hint"),
                    // Slider 滑轨固定 200pt，右侧还带数值输入框，控件区需留足。
                    280.0,
                    |ui| {
                        let response = ui.add(
                            egui::Slider::new(
                                &mut size,
                                MINIBAR_FONT_SIZE_MIN..=MINIBAR_FONT_SIZE_MAX,
                            )
                            .step_by(1.0)
                            .suffix(" pt"),
                        );
                        if let Some(next) = widgets::wheel_adjust_f64(
                            ui,
                            &response,
                            size as f64,
                            1.0,
                            MINIBAR_FONT_SIZE_MIN as f64,
                            MINIBAR_FONT_SIZE_MAX as f64,
                        ) {
                            size = next as f32;
                            ui.data_mut(|data| {
                                data.remove_temp::<f32>(crate::ui::minibar::font_size_draft_id())
                            });
                            let mut next_settings = minibar.clone();
                            next_settings.minibar_font_size = size;
                            action = Some(SettingsAction::SetMiniBar(next_settings));
                        } else if response.drag_stopped()
                            || (response.changed() && !response.dragged())
                        {
                            // 松手/键盘改值才落盘；拖动中的草稿已由迷你条实时读取。
                            ui.data_mut(|data| {
                                data.remove_temp::<f32>(crate::ui::minibar::font_size_draft_id())
                            });
                            let mut next = minibar.clone();
                            next.minibar_font_size = size;
                            action = Some(SettingsAction::SetMiniBar(next));
                        } else if response.changed() {
                            ui.data_mut(|data| {
                                data.insert_temp(crate::ui::minibar::font_size_draft_id(), size)
                            });
                        }
                    },
                );

                widgets::divider(ui);
                widgets::section(ui, t("settings.minibar.text_colors"));
                if minibar.items.is_empty() {
                    widgets::hint(ui, t("settings.minibar.text_colors_empty"));
                }
                for item in &minibar.items {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(t(item.label_key()))
                                .size(13.0)
                                .color(palette.text),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mut custom = minibar.minibar_item_colors.contains_key(item.key());
                            if ui
                                .checkbox(&mut custom, t("settings.minibar.color_custom"))
                                .changed()
                            {
                                let mut next = minibar.clone();
                                if custom {
                                    next.minibar_item_colors
                                        .insert(item.key().to_owned(), "#ffffff".to_owned());
                                } else {
                                    next.minibar_item_colors.remove(item.key());
                                }
                                action = Some(SettingsAction::SetMiniBar(next));
                            }
                            if let Some((r, g, b)) = minibar
                                .minibar_item_colors
                                .get(item.key())
                                .and_then(|value| parse_minibar_color(value))
                            {
                                let mut rgb = [r, g, b];
                                if ui.color_edit_button_srgb(&mut rgb).changed() {
                                    let mut next = minibar.clone();
                                    next.minibar_item_colors
                                        .insert(item.key().to_owned(), format_minibar_color(rgb));
                                    action = Some(SettingsAction::SetMiniBar(next));
                                }
                            }
                        });
                    });
                }
                widgets::hint(ui, t("settings.minibar.text_colors_hint"));
            });

            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.minibar.items"));
                // 已选项：按配置顺序展示，可取消或与相邻项换位。
                for (index, item) in minibar.items.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let mut checked = true;
                        if ui.checkbox(&mut checked, t(item.label_key())).changed() && !checked {
                            let items = minibar
                                .items
                                .iter()
                                .enumerate()
                                .filter(|(position, _)| *position != index)
                                .map(|(_, item)| *item)
                                .collect();
                            action = Some(minibar_action(
                                minibar,
                                minibar.enabled,
                                minibar.embed_in_taskbar,
                                items,
                            ));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    index + 1 < minibar.items.len(),
                                    egui::Button::new("↓").small(),
                                )
                                .on_hover_text(t("settings.minibar.move_down"))
                                .clicked()
                            {
                                action = Some(minibar_action(
                                    minibar,
                                    minibar.enabled,
                                    minibar.embed_in_taskbar,
                                    swapped_items(&minibar.items, index, index + 1),
                                ));
                            }
                            if ui
                                .add_enabled(index > 0, egui::Button::new("↑").small())
                                .on_hover_text(t("settings.minibar.move_up"))
                                .clicked()
                            {
                                action = Some(minibar_action(
                                    minibar,
                                    minibar.enabled,
                                    minibar.embed_in_taskbar,
                                    swapped_items(&minibar.items, index, index - 1),
                                ));
                            }
                        });
                    });
                }
                widgets::divider(ui);
                // 未选项：勾选后追加到末尾。
                for item in MiniBarItem::ALL {
                    if minibar.items.contains(&item) {
                        continue;
                    }
                    let mut checked = false;
                    if ui.checkbox(&mut checked, t(item.label_key())).changed() && checked {
                        let mut items = minibar.items.clone();
                        items.push(item);
                        action = Some(minibar_action(
                            minibar,
                            minibar.enabled,
                            minibar.embed_in_taskbar,
                            items,
                        ));
                    }
                }
                widgets::hint(ui, t("settings.minibar.items_hint"));
            });
        });

    action
}

/// 迷你条页返回的动作：只更换开关与显示项，其余文字样式保持现状。
fn minibar_action(
    minibar: &MiniBarSettings,
    enabled: bool,
    embed_in_taskbar: bool,
    items: Vec<MiniBarItem>,
) -> SettingsAction {
    SettingsAction::SetMiniBar(MiniBarSettings {
        enabled,
        embed_in_taskbar,
        items,
        ..minibar.clone()
    })
}

/// 交换两项位置；越界返回原顺序（按钮禁用时不应发生）。
fn swapped_items(items: &[MiniBarItem], from: usize, to: usize) -> Vec<MiniBarItem> {
    let mut next = items.to_vec();
    if from < next.len() && to < next.len() {
        next.swap(from, to);
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reorder_swaps_adjacent_items_and_ignores_invalid_indices() {
        let items = [MiniBarItem::Cpu, MiniBarItem::Memory, MiniBarItem::Network];
        assert_eq!(
            swapped_items(&items, 0, 1),
            vec![MiniBarItem::Memory, MiniBarItem::Cpu, MiniBarItem::Network]
        );
        assert_eq!(
            swapped_items(&items, 2, 1),
            vec![MiniBarItem::Cpu, MiniBarItem::Network, MiniBarItem::Memory]
        );
        assert_eq!(swapped_items(&items, 2, 3), items.to_vec(), "越界保持原样");
    }

    #[test]
    fn action_keeps_each_toggle_independent() {
        let base = MiniBarSettings {
            enabled: true,
            embed_in_taskbar: true,
            taskbar_position: TaskbarPosition::Left,
            items: vec![MiniBarItem::Cpu],
            ..MiniBarSettings::default()
        };
        match minibar_action(&base, true, true, vec![MiniBarItem::Battery]) {
            SettingsAction::SetMiniBar(minibar) => {
                assert!(minibar.enabled);
                assert!(minibar.embed_in_taskbar);
                assert_eq!(
                    minibar.taskbar_position,
                    TaskbarPosition::Left,
                    "排序/勾选不应改变停靠侧"
                );
                assert_eq!(minibar.items, vec![MiniBarItem::Battery]);
            }
            other => panic!("应返回 SetMiniBar：{other:?}"),
        }
    }
}
