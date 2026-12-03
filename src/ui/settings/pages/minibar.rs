//! 「迷你条」页：启用、任务栏嵌入（含停靠侧）、显示项多选与排序。

use eframe::egui::{self, RichText};

use crate::core::config::{MiniBarItem, MiniBarSettings, TaskbarPosition};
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

/// 迷你条页返回的动作：保留停靠侧，更换开关与显示项。
fn minibar_action(
    minibar: &MiniBarSettings,
    enabled: bool,
    embed_in_taskbar: bool,
    items: Vec<MiniBarItem>,
) -> SettingsAction {
    SettingsAction::SetMiniBar(MiniBarSettings {
        enabled,
        embed_in_taskbar,
        taskbar_position: minibar.taskbar_position,
        items,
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
