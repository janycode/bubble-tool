//! 「迷你条」页：启用、任务栏嵌入（含停靠侧）、显示项多选与排序。

use crate::ui::theme::{self, TextRole};
use eframe::egui;

use crate::core::config::{
    format_minibar_color, parse_minibar_color, MiniBarItem, MiniBarSettings, TaskbarPosition,
    MINIBAR_FONT_SIZE_MAX, MINIBAR_FONT_SIZE_MIN, MINIBAR_OPACITY_PERCENT_MAX,
    MINIBAR_OPACITY_PERCENT_MIN, MINIBAR_REFRESH_SECS_MAX, MINIBAR_REFRESH_SECS_MIN,
};
use crate::i18n::t;
use crate::ui::motion;
use crate::ui::settings::reorder::{self, DragReorder, DragUpdate};
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

/// 迷你条显示项行的固定高度（逻辑点）：拖拽排序槽位需要统一行高。
const ITEM_ROW_HEIGHT: f32 = 28.0;
/// 显示项拖拽排序共享模型在 egui 临时数据里的键。
fn items_drag_model_id() -> egui::Id {
    egui::Id::new("minibar-items-drag-model")
}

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
                        theme::rich(TextRole::Secondary, t("settings.minibar.embed_unsupported"))
                            .color(palette.hint),
                    );
                } else if minibar.enabled && minibar.embed_in_taskbar {
                    if let Some(reason) = status.fallback {
                        ui.label(
                            theme::rich(TextRole::Secondary, t(reason.message_key()))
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
                            theme::rich(TextRole::Body, t(item.label_key())).color(palette.text),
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
                let drag_id = items_drag_model_id();
                let now_time = ui.input(|input| input.time);
                let dt = ui.input(|input| input.stable_dt).clamp(0.0, 0.1);
                let reduced = motion::reduced(ui.ctx());
                let mut items: Vec<MiniBarItem> = minibar.items.clone();
                let mut drag = ui.data(|data| data.get_temp::<DragReorder>(drag_id));
                let pointer = ui.input(|input| input.pointer.interact_pos());
                let primary_down = ui.input(|input| input.pointer.primary_down());
                let mut drop_result: Option<(usize, usize)> = None;
                let mut drag_finished = false;

                // Esc 取消拖动：顺序保持原样且不写盘。
                if drag.is_some() && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                    if let Some(active) = drag.as_mut() {
                        let _ = active.cancel();
                    }
                    drag = None;
                    ui.data_mut(|data| data.remove_temp::<DragReorder>(drag_id));
                }
                if let Some(active) = drag.as_mut() {
                    if active.is_dragging() {
                        if primary_down {
                            if let Some(pos) = pointer {
                                active.update_drag(pos.y, now_time, dt);
                            }
                            ui.ctx().request_repaint();
                        } else {
                            let release_y = pointer.map_or_else(|| active.pointer_y(), |pos| pos.y);
                            if let DragUpdate::Dropped { from, to } =
                                active.release(release_y, now_time, dt)
                            {
                                drop_result = Some((from, to));
                                drag_finished = true;
                            }
                            ui.ctx().request_repaint();
                        }
                    } else {
                        match active.step_animation(dt) {
                            DragUpdate::Dropped { from, to } => {
                                drop_result = Some((from, to));
                                drag_finished = true;
                            }
                            DragUpdate::Active => ui.ctx().request_repaint(),
                            _ => {}
                        }
                    }
                }
                if drag_finished {
                    drag = None;
                    ui.data_mut(|data| data.remove_temp::<DragReorder>(drag_id));
                } else if let Some(active) = drag.as_ref() {
                    // 写回推进后的拖拽状态（跟手位置、让位弹簧、落位弹簧）。
                    ui.data_mut(|data| data.insert_temp(drag_id, active.clone()));
                }
                if let Some((from, to)) = drop_result {
                    if from != to {
                        items = reorder::reordered(&items, from, to);
                        action = Some(minibar_action(
                            minibar,
                            minibar.enabled,
                            minibar.embed_in_taskbar,
                            items.clone(),
                        ));
                    }
                }

                let mut drag_start: Option<usize> = None;
                let mut render_item_row = |ui: &mut egui::Ui, index: usize, item: MiniBarItem| {
                    // 行首拖拽把手：保留右侧 ↑ / ↓ 按钮供键盘与旧习惯使用。
                    let handle = widgets::drag_handle(ui, t("settings.preview_cards.drag"));
                    if handle.drag_started() {
                        drag_start = Some(index);
                    }
                    ui.add_space(4.0);
                    let mut checked = true;
                    if ui.checkbox(&mut checked, t(item.label_key())).changed() && !checked {
                        let remaining = items
                            .iter()
                            .enumerate()
                            .filter(|(position, _)| *position != index)
                            .map(|(_, item)| *item)
                            .collect();
                        action = Some(minibar_action(
                            minibar,
                            minibar.enabled,
                            minibar.embed_in_taskbar,
                            remaining,
                        ));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(index + 1 < items.len(), egui::Button::new("↓").small())
                            .on_hover_text(t("settings.minibar.move_down"))
                            .clicked()
                        {
                            action = Some(minibar_action(
                                minibar,
                                minibar.enabled,
                                minibar.embed_in_taskbar,
                                swapped_items(&items, index, index + 1),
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
                                swapped_items(&items, index, index - 1),
                            ));
                        }
                    });
                };

                let mut row_rects: Vec<egui::Rect> = Vec::with_capacity(items.len());
                let mut dragged_overlay: Option<(usize, f32)> = None;
                for (index, item) in items.iter().enumerate() {
                    let is_dragged = drag.as_ref().is_some_and(|model| model.from() == index);
                    if is_dragged {
                        let (_, slot) =
                            ui.allocate_space(egui::vec2(ui.available_width(), ITEM_ROW_HEIGHT));
                        row_rects.push(slot);
                        dragged_overlay =
                            drag.as_ref().map(|model| (index, model.dragged_offset()));
                    } else {
                        let shift = drag.as_ref().map_or(0.0, |model| model.row_shift(index));
                        let row_rect = ui
                            .scope(|ui| {
                                ui.with_visual_transform(
                                    egui::emath::TSTransform::from_translation(egui::vec2(
                                        0.0, shift,
                                    )),
                                    |ui| {
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(ui.available_width(), ITEM_ROW_HEIGHT),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                render_item_row(ui, index, *item);
                                            },
                                        );
                                    },
                                );
                            })
                            .response
                            .rect;
                        row_rects.push(row_rect);
                    }
                }
                if let Some((index, offset)) = dragged_overlay {
                    if let Some(slot_rect) = row_rects.get(index).copied() {
                        let overlay_rect = slot_rect.translate(egui::vec2(8.0, offset - 2.0));
                        let mut overlay_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .layer_id(reorder::drag_layer_id())
                                .max_rect(overlay_rect)
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        );
                        reorder::paint_lifted_background(&overlay_ui, overlay_rect, &palette);
                        overlay_ui.allocate_ui_with_layout(
                            egui::vec2(overlay_rect.width(), ITEM_ROW_HEIGHT),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                render_item_row(ui, index, items[index]);
                            },
                        );
                    }
                }
                if let Some(from) = drag_start.take() {
                    if drag.is_none() && from < row_rects.len() {
                        let slot_tops: Vec<f32> = row_rects.iter().map(|rect| rect.top()).collect();
                        let row_rect = row_rects[from];
                        let press_y = ui
                            .input(|input| input.pointer.press_origin())
                            .map(|pos| pos.y)
                            .or(pointer.map(|pos| pos.y))
                            .unwrap_or(row_rect.center().y);
                        let model = DragReorder::begin(
                            from,
                            &slot_tops,
                            row_rect.top(),
                            row_rect.height(),
                            press_y,
                            now_time,
                            reduced,
                        );
                        ui.data_mut(|data| data.insert_temp(drag_id, model));
                        ui.ctx().request_repaint();
                    }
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

    // -----------------------------------------------------------------------
    // 显示项跟手拖拽排序（共享模型接入迷你条页），↑ / ↓ 按钮保留
    // -----------------------------------------------------------------------

    use crate::core::config::{AppPaths, Settings};
    use crate::core::dnd::{DndState, LocalClock};
    use crate::core::history::HistoryStore;
    use crate::core::todos::TodoStore;
    use crate::core::updater::UpdateStatus;
    use crate::test_support::TempDir;
    use crate::ui::plugin_form::FormDraft;
    use crate::ui::settings::{
        HistoryView, MarketplaceView, MiniBarStatusView, PluginProbeView, PluginsView,
        SettingsPage, UpdateView,
    };
    use std::collections::BTreeMap;

    struct MiniBarFixture {
        _dir: TempDir,
        history: HistoryStore,
        todos: TodoStore,
        update: UpdateStatus,
        forms: BTreeMap<String, FormDraft>,
    }

    impl MiniBarFixture {
        fn new() -> Self {
            let dir = TempDir::new("minibar-drag");
            let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
            let (history, _) = HistoryStore::load(&paths.history_file);
            let (todos, _) = TodoStore::load(&paths.todos_file);
            Self {
                _dir: dir,
                history,
                todos,
                update: UpdateStatus::default(),
                forms: BTreeMap::new(),
            }
        }
    }

    struct MinibarFrame {
        action: Option<SettingsAction>,
        handles: Vec<egui::Pos2>,
        texts: Vec<(String, egui::Pos2)>,
    }

    fn minibar_frame(
        ctx: &egui::Context,
        fixture: &mut MiniBarFixture,
        settings: &Settings,
        events: Vec<egui::Event>,
    ) -> MinibarFrame {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1080.0, 1500.0));
        let mut action = None;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let view = SettingsView {
                        page: SettingsPage::MiniBar,
                        settings,
                        status: None,
                        dnd_state: DndState::OFF,
                        clock: LocalClock::new(1_000_000, 18 * 60, 0),
                        plugins: PluginsView {
                            summaries: &[],
                            forms: &mut fixture.forms,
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
                            store: &fixture.history,
                            filter: None,
                            clear_confirm: false,
                        },
                        todos: &fixture.todos,
                        minibar_status: MiniBarStatusView::default(),
                        update: UpdateView {
                            status: &fixture.update,
                            current_version: "0.1.0",
                            debug_blocked: false,
                        },
                    };
                    action = body(ui, &view);
                });
            },
        );
        let mut handles: Vec<(f32, egui::Pos2)> = Vec::new();
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(text) = &clipped.shape {
                let rect = text.galley.rect.translate(text.pos.to_vec2());
                let center = rect.center();
                texts.push((text.galley.text().to_owned(), center));
                if text.galley.text() == crate::ui::icons::DRAG_HANDLE_GLYPH.to_string() {
                    handles.push((center.y, center));
                }
            }
        }
        handles.sort_by(|a, b| a.0.total_cmp(&b.0));
        MinibarFrame {
            action,
            handles: handles.into_iter().map(|(_, pos)| pos).collect(),
            texts,
        }
    }

    fn pointer_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn minibar_settings(items: Vec<MiniBarItem>) -> Settings {
        let mut settings = Settings::default();
        settings.minibar.items = items;
        settings
    }

    fn minibar_items(action: Option<SettingsAction>) -> Vec<MiniBarItem> {
        match action {
            Some(SettingsAction::SetMiniBar(minibar)) => minibar.items,
            other => panic!("应返回 SetMiniBar：{other:?}"),
        }
    }

    /// 迷你条显示项：行首把手可拖动排序，松手落位后发 SetMiniBar 新顺序。
    #[test]
    fn minibar_items_drag_reorders_and_keeps_arrow_buttons() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let settings = minibar_settings(vec![
            MiniBarItem::Cpu,
            MiniBarItem::Memory,
            MiniBarItem::Network,
        ]);
        let mut fixture = MiniBarFixture::new();
        let first = minibar_frame(&ctx, &mut fixture, &settings, vec![]);
        assert_eq!(first.handles.len(), 3, "每个已选显示项行首都应有拖拽把手");
        assert!(
            first.texts.iter().any(|(text, _)| text == "↑"),
            "上移按钮应保留"
        );
        assert!(
            first.texts.iter().any(|(text, _)| text == "↓"),
            "下移按钮应保留"
        );
        let press = first.handles[0];
        let target = first.handles[2];

        let _ = minibar_frame(
            &ctx,
            &mut fixture,
            &settings,
            vec![
                egui::Event::PointerMoved(press),
                pointer_button(press, true),
            ],
        );
        let _ = minibar_frame(
            &ctx,
            &mut fixture,
            &settings,
            vec![egui::Event::PointerMoved(press + egui::vec2(0.0, 12.0))],
        );
        let model = ctx
            .data(|data| data.get_temp::<DragReorder>(items_drag_model_id()))
            .expect("应进入拖动状态");
        assert_eq!(model.from(), 0);
        // 拖到第三行位置并停稳。
        let drag_pos = egui::pos2(press.x, target.y);
        for _ in 0..8 {
            let _ = minibar_frame(
                &ctx,
                &mut fixture,
                &settings,
                vec![egui::Event::PointerMoved(drag_pos)],
            );
        }
        let _ = minibar_frame(
            &ctx,
            &mut fixture,
            &settings,
            vec![pointer_button(drag_pos, false)],
        );
        let mut action = None;
        for _ in 0..240 {
            let frame = minibar_frame(&ctx, &mut fixture, &settings, vec![]);
            if frame.action.is_some() {
                action = frame.action;
                break;
            }
        }
        assert_eq!(
            minibar_items(action),
            vec![MiniBarItem::Memory, MiniBarItem::Network, MiniBarItem::Cpu],
            "拖到末行后应发新顺序"
        );
    }

    /// ↑ / ↓ 按钮仍可排序：点击首行「↓」交换前两项。
    #[test]
    fn minibar_arrow_buttons_still_reorder() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let settings = minibar_settings(vec![
            MiniBarItem::Cpu,
            MiniBarItem::Memory,
            MiniBarItem::Network,
        ]);
        let mut fixture = MiniBarFixture::new();
        let first = minibar_frame(&ctx, &mut fixture, &settings, vec![]);
        let down = first
            .texts
            .iter()
            .filter(|(text, _)| text == "↓")
            .map(|(_, pos)| *pos)
            .min_by(|a, b| a.y.total_cmp(&b.y))
            .expect("应渲染下移按钮");
        let frame = minibar_frame(
            &ctx,
            &mut fixture,
            &settings,
            vec![
                egui::Event::PointerMoved(down),
                pointer_button(down, true),
                pointer_button(down, false),
            ],
        );
        assert_eq!(
            minibar_items(frame.action),
            vec![MiniBarItem::Memory, MiniBarItem::Cpu, MiniBarItem::Network],
            "↓ 按钮应把首项与下一项交换"
        );
    }
}
