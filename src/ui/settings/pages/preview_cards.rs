//! 「托盘监控预览」页：逐卡控制预览面板显示、默认展开与手动拖动排序（只影响展示，不影响采集与提醒）。

use crate::ui::theme::{self, TextRole};
use std::collections::BTreeMap;

use eframe::egui::{self, vec2, Align, Color32, CornerRadius, FontId, Layout, Sense};
use serde_json::Value;

use crate::core::plugins::config::CARD_EXPANDED_KEY;
use crate::core::plugins::manifest::PluginCategory;
use crate::core::plugins::runtime::PluginSummary;
use crate::core::sources::status_card::order_by_custom;
use crate::i18n::t;
use crate::ui::motion;
use crate::ui::settings::reorder::{self, DragReorder, DragUpdate};
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

/// 行高：以开关按钮中心为行中线，提示文字位于其上方。
const PREVIEW_ROW_HEIGHT: f32 = 64.0;
/// 序号列宽。
const INDEX_WIDTH: f32 = 20.0;
/// 开关控件高度（与 widgets::switch 一致）。
const SWITCH_HEIGHT: f32 = 20.0;
/// 单个开关组（提示 + 开关）的宽度。
const SWITCH_GROUP_WIDTH: f32 = 56.0;
/// 两个开关组之间的间距（等于主题 item_spacing.x，不再显式 add_space）。
const SWITCH_GROUP_GAP: f32 = 8.0;
/// 可展开行右侧控件区宽度（两组开关 + 一组间距）。
const EXPANDABLE_ROW_WIDTH: f32 = SWITCH_GROUP_WIDTH * 2.0 + SWITCH_GROUP_GAP;
/// 内建行右侧控件区宽度（单个开关）。
const VISIBILITY_ROW_WIDTH: f32 = 34.0;
/// 把手与卡片名之间的间距。
const DRAG_HANDLE_GAP: f32 = 6.0;

/// 文字行高（按当前字体测量，用于行内垂直居中）。
fn text_height(ui: &egui::Ui, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(
            String::new(),
            egui::FontId::proportional(size),
            egui::Color32::WHITE,
        )
        .size()
        .y
}

/// 固定高度内把内容块垂直居中所需的顶部留白。
fn center_pad(total: f32, content: f32) -> f32 {
    ((total - content) / 2.0).max(0.0)
}

/// 开关组顶部留白：让开关按钮中心落在行中线上，提示文字在其上方。
fn switch_stack_pad(ui: &egui::Ui, hint_height: f32) -> f32 {
    let stack = hint_height + ui.spacing().item_spacing.y + SWITCH_HEIGHT / 2.0;
    (PREVIEW_ROW_HEIGHT / 2.0 - stack).max(0.0)
}

/// 拖拽排序共享模型在 egui 临时数据里的键。
fn drag_model_id() -> egui::Id {
    egui::Id::new("preview-card-drag-model")
}

/// 内容宽度达到阈值时显示右侧「迷你条预览」卡（对应窗口宽度约 ≥1200）。
const MINIBAR_RAIL_MIN_WIDTH: f32 = 900.0;
/// 右侧迷你条预览卡宽度与列间距。
const MINIBAR_RAIL_WIDTH: f32 = 320.0;
const MINIBAR_RAIL_GAP: f32 = 16.0;

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if ui.available_width() >= MINIBAR_RAIL_MIN_WIDTH {
                let total = ui.available_width();
                let left_width = (total - MINIBAR_RAIL_WIDTH - MINIBAR_RAIL_GAP).max(420.0);
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(left_width, 0.0),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_width(left_width);
                            action = card_list_body(ui, view);
                        },
                    );
                    ui.add_space(MINIBAR_RAIL_GAP);
                    ui.allocate_ui_with_layout(
                        vec2(MINIBAR_RAIL_WIDTH, 0.0),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_width(MINIBAR_RAIL_WIDTH);
                            minibar_preview_card(ui);
                        },
                    );
                });
            } else {
                action = card_list_body(ui, view);
            }
        });
    action
}

/// 左侧卡片排序列表。
fn card_list_body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;
    widgets::card(ui, |ui| {
        widgets::section(ui, t("settings.preview_cards"));
        widgets::hint(ui, t("settings.preview_cards.hint"));
        let palette = widgets::palette(ui);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let reset = egui::Button::new(theme::rich(
                    TextRole::Secondary,
                    t("settings.preview_cards.reset_order"),
                ));
                if ui
                    .add_enabled(!settings.card_order.is_empty(), reset)
                    .clicked()
                {
                    action = Some(SettingsAction::SetPreviewCardOrder(Vec::new()));
                }
            });
        });
        ui.add_space(2.0);

        let drag_id = drag_model_id();
        let now_time = ui.input(|input| input.time);
        let dt = ui.input(|input| input.stable_dt).clamp(0.0, 0.1);
        let reduced = motion::reduced(ui.ctx());
        let mut drag = ui.data(|data| data.get_temp::<DragReorder>(drag_id));
        let pointer = ui.input(|input| input.pointer.interact_pos());
        let primary_down = ui.input(|input| input.pointer.primary_down());
        let mut drop_result: Option<(usize, usize)> = None;
        let mut drag_finished = false;

        // Esc 取消拖动：恢复原顺序且不写盘。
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
                    // 松手：按投影落最近槽位；完整动效下进入落位弹簧。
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

        let mut rows = ordered_preview_card_rows(view.plugins.summaries, &settings.card_order);
        // 落位完成的当帧就地重排渲染顺序并发既有写盘动作，避免一帧回跳。
        if let Some((from, to)) = drop_result {
            if from != to {
                rows = reorder::reordered(&rows, from, to);
                action = Some(SettingsAction::SetPreviewCardOrder(
                    rows.iter().map(|row| row.id.clone()).collect(),
                ));
            }
        }
        let mut effective =
            effective_preview_visibility(settings.preview_card_visibility.as_ref(), &rows);
        let expanded = effective_card_expanded(
            view.plugins.summaries,
            &rows,
            &settings.preview_card_expanded,
        );
        let mut changed = false;
        let mut drag_start: Option<usize> = None;

        let mut render_row_content = |ui: &mut egui::Ui, index: usize, row: &PreviewCardRow| {
            // 1. 左侧序号：随当前排序刷新，拖拽后立即反映新位置。
            ui.allocate_ui_with_layout(
                vec2(INDEX_WIDTH, PREVIEW_ROW_HEIGHT),
                Layout::top_down(Align::Center),
                |ui| {
                    ui.add_space(center_pad(PREVIEW_ROW_HEIGHT, text_height(ui, 11.0)));
                    ui.label(
                        theme::rich(TextRole::Caption, format!("{}", index + 1))
                            .color(palette.text_secondary),
                    );
                },
            );
            ui.add_space(DRAG_HANDLE_GAP);
            // 2. 拖动把手：与序号同轴垂直居中。
            let handle = ui
                .allocate_ui_with_layout(
                    vec2(18.0, PREVIEW_ROW_HEIGHT),
                    Layout::top_down(Align::Center),
                    |ui| {
                        ui.add_space(center_pad(PREVIEW_ROW_HEIGHT, 18.0));
                        widgets::drag_handle(ui, t("settings.preview_cards.drag"))
                    },
                )
                .inner;
            if handle.drag_started() {
                drag_start = Some(index);
            }
            ui.add_space(DRAG_HANDLE_GAP);
            let visible = effective.get_mut(&row.id).expect("行 id 已登记可见性");
            if row.expandable {
                render_expandable_row(ui, row, visible, &expanded, &mut changed, &mut action);
            } else {
                render_visibility_row(ui, row, visible, &mut changed);
            }
        };

        let mut row_rects: Vec<egui::Rect> = Vec::with_capacity(rows.len());
        let mut dragged_overlay: Option<(usize, f32)> = None;
        for (index, row) in rows.iter().enumerate() {
            let is_dragged = drag.as_ref().is_some_and(|model| model.from() == index);
            if is_dragged {
                // 原槽位保留占位；被拖行稍后画在独立覆盖层里（1:1 跟手 + 抬起阴影）。
                let (_, slot) = ui.allocate_space(vec2(ui.available_width(), PREVIEW_ROW_HEIGHT));
                row_rects.push(slot);
                dragged_overlay = drag.as_ref().map(|model| (index, model.dragged_offset()));
            } else {
                let shift = drag.as_ref().map_or(0.0, |model| model.row_shift(index));
                let row_rect = ui
                    .scope(|ui| {
                        ui.with_visual_transform(
                            egui::emath::TSTransform::from_translation(vec2(0.0, shift)),
                            |ui| {
                                ui.allocate_ui_with_layout(
                                    vec2(ui.available_width(), PREVIEW_ROW_HEIGHT),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        render_row_content(ui, index, row);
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
                let overlay_rect = slot_rect.translate(vec2(8.0, offset - 2.0));
                let mut overlay_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .layer_id(reorder::drag_layer_id())
                        .max_rect(overlay_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                reorder::paint_lifted_background(&overlay_ui, overlay_rect, &palette);
                overlay_ui.allocate_ui_with_layout(
                    vec2(overlay_rect.width(), PREVIEW_ROW_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        render_row_content(ui, index, &rows[index]);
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

        if changed && action.is_none() {
            action = Some(SettingsAction::SetPreviewCardVisibility(effective));
        }
    });
    action
}

/// 右侧「迷你条预览」卡（概念图 C6）：以 1:1 胶囊形式展示当前迷你条样例。
fn minibar_preview_card(ui: &mut egui::Ui) {
    let palette = widgets::palette(ui);
    widgets::card(ui, |ui| {
        ui.label(
            theme::rich(
                TextRole::CardTitle,
                t("settings.preview_cards.minibar_preview"),
            )
            .strong()
            .color(palette.text),
        );
        widgets::hint(ui, t("settings.preview_cards.minibar_preview_hint"));
        ui.add_space(2.0);
        let width = ui.available_width();
        let (board, _) = ui.allocate_exact_size(vec2(width, 64.0), Sense::hover());
        ui.painter()
            .rect_filled(board, CornerRadius::same(10), palette.body);
        ui.painter().rect_stroke(
            board.shrink(0.5),
            CornerRadius::same(10),
            egui::Stroke::new(1.0_f32, palette.border),
            egui::StrokeKind::Inside,
        );
        let pill = egui::Rect::from_center_size(board.center(), vec2(width - 28.0, 30.0));
        ui.painter()
            .rect_filled(pill, CornerRadius::same(15), Color32::from_rgb(32, 32, 36));
        ui.painter().rect_stroke(
            pill.shrink(0.5),
            CornerRadius::same(15),
            egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 20)),
            egui::StrokeKind::Inside,
        );
        // 水滴图标 + 四项示意数据。
        let dot = pill.left_center() + vec2(14.0, 0.0);
        ui.painter().circle_filled(dot, 6.0, palette.accent);
        let items = ["CPU 32%", "内存 58%", "待办 3", "Nacos 正常"];
        let usable = pill.width() - 34.0;
        let cell = usable / items.len() as f32;
        for (index, item) in items.iter().enumerate() {
            let center_x = pill.left() + 26.0 + cell * index as f32 + cell / 2.0;
            ui.painter().text(
                egui::pos2(center_x, pill.center().y),
                egui::Align2::CENTER_CENTER,
                *item,
                FontId::proportional(10.5),
                Color32::from_rgb(224, 226, 232),
            );
            if index > 0 {
                ui.painter().circle_filled(
                    egui::pos2(pill.left() + 26.0 + cell * index as f32, pill.center().y),
                    1.5,
                    Color32::from_rgb(112, 114, 122),
                );
            }
        }
        widgets::hint(ui, t("settings.preview_cards.minibar_drag_hint"));
    });
}

/// 可展开插件行：左侧卡片名，右侧「可见性 + 默认展开」两个开关。
fn render_expandable_row(
    ui: &mut egui::Ui,
    row: &PreviewCardRow,
    visible: &mut bool,
    expanded: &BTreeMap<String, bool>,
    changed: &mut bool,
    action: &mut Option<SettingsAction>,
) {
    let mut card_expanded = expanded.get(&row.id).copied().unwrap_or(false);
    let palette = widgets::palette(ui);
    let available = ui.available_width();
    let gap = ui.spacing().item_spacing.x;
    let control_width = EXPANDABLE_ROW_WIDTH.clamp(0.0, (available - gap).max(0.0));
    let label_width = (available - control_width - gap).max(0.0);
    let label_height = text_height(ui, 13.0);
    let hint_height = text_height(ui, 10.5);
    // 卡片名占满整行高度并垂直居中，与右侧开关按钮对齐。
    ui.allocate_ui_with_layout(
        vec2(label_width, PREVIEW_ROW_HEIGHT),
        Layout::top_down(Align::LEFT),
        |ui| {
            ui.add_space(center_pad(PREVIEW_ROW_HEIGHT, label_height));
            ui.add(
                egui::Label::new(
                    theme::rich(TextRole::Body, row.label.clone()).color(palette.text),
                )
                .wrap(),
            );
            // 1. 占满标签区剩余宽度：allocate_ui_with_layout 只按内容实际宽度推进光标，
            //    不占满则右侧开关组会紧跟卡片名，而不是贴行右缘。
            let _ = ui.allocate_exact_size(vec2(ui.available_width(), 0.0), egui::Sense::hover());
        },
    );
    // 2. 控制区：两个开关组，提示在左、开关贴各自组右缘。
    ui.allocate_ui_with_layout(
        vec2(control_width, PREVIEW_ROW_HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            // 1. 可见性开关组：提示在左，开关贴组右缘。
            ui.allocate_ui_with_layout(
                vec2(SWITCH_GROUP_WIDTH, PREVIEW_ROW_HEIGHT),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.add_space(switch_stack_pad(ui, hint_height));
                    ui.label(
                        theme::rich(TextRole::Caption, t("settings.preview_cards.visible"))
                            .color(palette.hint),
                    );
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), SWITCH_HEIGHT),
                        Layout::top_down(Align::RIGHT),
                        |ui| {
                            if widgets::switch(ui, visible).changed() {
                                *changed = true;
                            }
                        },
                    );
                },
            );
            // 2. 默认展开开关组：提示在左，开关贴组右缘。
            ui.allocate_ui_with_layout(
                vec2(SWITCH_GROUP_WIDTH, PREVIEW_ROW_HEIGHT),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.add_space(switch_stack_pad(ui, hint_height));
                    ui.label(
                        theme::rich(
                            TextRole::Caption,
                            t("settings.preview_cards.default_expanded"),
                        )
                        .color(palette.hint),
                    );
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), SWITCH_HEIGHT),
                        Layout::top_down(Align::RIGHT),
                        |ui| {
                            if widgets::switch(ui, &mut card_expanded).changed() {
                                *action = Some(SettingsAction::SetCardExpanded {
                                    id: row.id.clone(),
                                    expanded: card_expanded,
                                });
                            }
                        },
                    );
                },
            );
        },
    );
}

/// 内建行：只控制可见性。
fn render_visibility_row(
    ui: &mut egui::Ui,
    row: &PreviewCardRow,
    visible: &mut bool,
    changed: &mut bool,
) {
    let palette = widgets::palette(ui);
    let available = ui.available_width();
    let gap = ui.spacing().item_spacing.x;
    let control_width = VISIBILITY_ROW_WIDTH.clamp(0.0, (available - gap).max(0.0));
    let label_width = (available - control_width - gap).max(0.0);
    ui.allocate_ui_with_layout(
        vec2(label_width, PREVIEW_ROW_HEIGHT),
        Layout::top_down(Align::LEFT),
        |ui| {
            ui.add_space(center_pad(PREVIEW_ROW_HEIGHT, text_height(ui, 13.0)));
            ui.add(
                egui::Label::new(
                    theme::rich(TextRole::Body, row.label.clone()).color(palette.text),
                )
                .wrap(),
            );
            // 占满标签区剩余宽度，开关才贴行右缘而不紧跟卡片名。
            let _ = ui.allocate_exact_size(vec2(ui.available_width(), 0.0), egui::Sense::hover());
        },
    );
    ui.allocate_ui_with_layout(
        vec2(control_width, PREVIEW_ROW_HEIGHT),
        Layout::top_down(Align::Center),
        |ui| {
            ui.add_space(center_pad(PREVIEW_ROW_HEIGHT, SWITCH_HEIGHT));
            if widgets::switch(ui, visible).changed() {
                *changed = true;
            }
        },
    );
}

/// 一行可管理的预览卡片：内建性能/电量 + 已安装且有 manifest 的插件（key 用稳定 id）。
#[derive(Clone)]
struct PreviewCardRow {
    id: String,
    label: String,
    /// 是否提供「默认展开」开关：内建与插件卡片都支持。
    expandable: bool,
    /// 插件分类，用于默认排序；内建卡片为 `None`。
    category: Option<PluginCategory>,
}

fn preview_card_rows(summaries: &[PluginSummary]) -> Vec<PreviewCardRow> {
    let mut rows = vec![
        PreviewCardRow {
            id: "performance".to_owned(),
            label: t("settings.preview_cards.performance").to_owned(),
            expandable: true,
            category: None,
        },
        PreviewCardRow {
            id: "battery".to_owned(),
            label: t("settings.preview_cards.battery").to_owned(),
            expandable: true,
            category: None,
        },
    ];
    for summary in summaries {
        if summary.manifest.is_some() {
            rows.push(PreviewCardRow {
                id: summary.id.clone(),
                label: summary.name().to_owned(),
                expandable: true,
                category: summary.manifest.as_ref().map(|manifest| manifest.category),
            });
        }
    }
    rows
}

/// 按自定义顺序重排卡片行；顺序为空时退化为默认排序（内建在前、分类、名称）。
fn ordered_preview_card_rows(
    summaries: &[PluginSummary],
    custom_order: &[String],
) -> Vec<PreviewCardRow> {
    let mut rows = preview_card_rows(summaries);
    order_by_custom(
        &mut rows,
        |row| row.id.as_str(),
        |row| {
            let rank = row.category.map(PluginCategory::rank).unwrap_or(0);
            (rank, row.label.clone(), row.id.clone())
        },
        custom_order,
    );
    rows
}

/// 把「旧配置全部可见 / 显式配置缺省隐藏」展开为逐卡状态，供开关与落盘使用。
fn effective_preview_visibility(
    visibility: Option<&BTreeMap<String, bool>>,
    rows: &[PreviewCardRow],
) -> BTreeMap<String, bool> {
    rows.iter()
        .map(|row| {
            let visible =
                visibility.is_none_or(|cards| cards.get(&row.id).copied().unwrap_or(false));
            (row.id.clone(), visible)
        })
        .collect()
}

/// 卡片默认展开的初始状态：内建卡读应用设置，插件卡读各实例配置的 `cardExpanded`。
fn effective_card_expanded(
    summaries: &[PluginSummary],
    rows: &[PreviewCardRow],
    builtin_expanded: &BTreeMap<String, bool>,
) -> BTreeMap<String, bool> {
    rows.iter()
        .filter(|row| row.expandable)
        .map(|row| {
            let expanded = if crate::ui::preview::is_plugin_card(&row.id) {
                summaries
                    .iter()
                    .find(|summary| summary.id == row.id)
                    .and_then(|summary| summary.config.get(CARD_EXPANDED_KEY))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            } else {
                builtin_expanded.get(&row.id).copied().unwrap_or(false)
            };
            (row.id.clone(), expanded)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plugins::manifest::Manifest;
    use std::collections::BTreeSet;

    fn manifest(id: &str) -> Manifest {
        Manifest::from_json(
            format!(
                r#"{{"id":"{id}","kind":"declarative","apiVersion":1,"name":"{id}",
                   "config":{{"fields":[]}},"pipeline":{{"steps":[]}}}}"#
            )
            .as_bytes(),
        )
        .expect("manifest")
    }

    fn summary(
        id: &str,
        manifest: Option<Manifest>,
        config: BTreeMap<String, Value>,
    ) -> PluginSummary {
        PluginSummary {
            id: id.to_owned(),
            instance_name: None,
            manifest,
            enabled: true,
            config,
            secret_present: BTreeSet::new(),
            last_error: None,
            last_poll_unix: None,
            config_warning: None,
            load_error: None,
        }
    }

    fn summaries() -> Vec<PluginSummary> {
        vec![
            summary("demo.ui", Some(manifest("demo.ui")), BTreeMap::new()),
            summary("demo.broken", None, BTreeMap::new()),
        ]
    }

    fn row_ids(rows: &[PreviewCardRow]) -> Vec<&str> {
        rows.iter().map(|row| row.id.as_str()).collect()
    }

    #[test]
    fn legacy_visibility_expands_to_every_card_visible() {
        let rows = preview_card_rows(&summaries());
        let effective = effective_preview_visibility(None, &rows);
        assert_eq!(
            effective,
            BTreeMap::from([
                ("performance".to_owned(), true),
                ("battery".to_owned(), true),
                ("demo.ui".to_owned(), true),
            ]),
            "旧配置缺字段时逐卡开关应全部显示为开"
        );
    }

    #[test]
    fn explicit_visibility_defaults_missing_cards_to_hidden_and_toggles_independently() {
        let rows = preview_card_rows(&summaries());
        let explicit = BTreeMap::from([("performance".to_owned(), true)]);
        let mut effective = effective_preview_visibility(Some(&explicit), &rows);
        assert!(effective["performance"]);
        assert!(!effective["battery"], "显式配置未登记的卡片默认隐藏");
        assert!(!effective["demo.ui"]);

        effective.insert("battery".to_owned(), true);
        assert!(effective["performance"]);
        assert!(effective["battery"]);
    }

    #[test]
    fn built_in_and_plugin_cards_are_all_expandable() {
        let rows = preview_card_rows(&summaries());
        let row = |id: &str| {
            rows.iter()
                .find(|row| row.id == id)
                .unwrap_or_else(|| panic!("缺少卡片行 {id}"))
        };
        assert!(row("performance").expandable, "内建性能卡提供默认展开开关");
        assert!(row("battery").expandable, "内建电量卡提供默认展开开关");
        assert!(row("demo.ui").expandable, "插件卡片提供默认展开开关");
        assert!(
            !rows.iter().any(|row| row.id == "demo.broken"),
            "无 manifest 的插件不显示"
        );
    }

    #[test]
    fn card_expanded_reads_plugin_config_and_builtin_settings() {
        let mut config = BTreeMap::new();
        config.insert(CARD_EXPANDED_KEY.to_owned(), Value::Bool(true));
        let expanded_summaries = vec![summary("demo.ui", Some(manifest("demo.ui")), config)];
        let rows = preview_card_rows(&expanded_summaries);
        let builtin = BTreeMap::from([("performance".to_owned(), true)]);
        let expanded = effective_card_expanded(&expanded_summaries, &rows, &builtin);
        assert!(expanded["demo.ui"], "读取实例配置的 cardExpanded");
        assert!(expanded["performance"], "内建卡读取应用设置");
        assert!(!expanded["battery"], "未登记的内建卡缺省折叠");

        let collapsed_summaries = vec![summary(
            "demo.ui",
            Some(manifest("demo.ui")),
            BTreeMap::new(),
        )];
        let rows = preview_card_rows(&collapsed_summaries);
        let expanded = effective_card_expanded(&collapsed_summaries, &rows, &BTreeMap::new());
        assert!(!expanded["demo.ui"], "缺省折叠");
    }

    #[test]
    fn rows_keep_default_order_when_custom_order_is_empty() {
        let rows = ordered_preview_card_rows(&summaries(), &[]);
        assert_eq!(row_ids(&rows), vec!["performance", "battery", "demo.ui"]);
    }

    #[test]
    fn custom_order_reorders_rows_and_appends_unknown_plugins_last() {
        let rows = ordered_preview_card_rows(&summaries(), &["demo.ui".to_owned()]);
        assert_eq!(row_ids(&rows), vec!["demo.ui", "performance", "battery"]);
    }

    #[test]
    fn hidden_cards_stay_in_the_sortable_rows() {
        let rows = ordered_preview_card_rows(&summaries(), &["demo.ui".to_owned()]);
        let effective = effective_preview_visibility(Some(&BTreeMap::new()), &rows);
        assert_eq!(row_ids(&rows), vec!["demo.ui", "performance", "battery"]);
        assert!(!effective["demo.ui"], "隐藏卡仍参与排序，只是默认折叠");
    }

    /// 行内序号、拖动图标、卡片名与开关按钮应共用同一垂直中线。
    #[test]
    fn row_elements_are_vertically_centered() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let row = PreviewCardRow {
            id: "performance".to_owned(),
            label: "性能".to_owned(),
            expandable: true,
            category: None,
        };
        let mut visible = true;
        let mut changed = false;
        let mut action = None;
        let expanded = BTreeMap::new();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(800.0, 600.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let palette = widgets::palette(ui);
                    widgets::apply_style(ui, &palette);
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), PREVIEW_ROW_HEIGHT),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.allocate_ui_with_layout(
                                vec2(INDEX_WIDTH, PREVIEW_ROW_HEIGHT),
                                Layout::top_down(Align::Center),
                                |ui| {
                                    ui.add_space(center_pad(
                                        PREVIEW_ROW_HEIGHT,
                                        text_height(ui, 11.0),
                                    ));
                                    ui.label(
                                        theme::rich(TextRole::Caption, "1")
                                            .color(palette.text_secondary),
                                    );
                                },
                            );
                            ui.add_space(DRAG_HANDLE_GAP);
                            ui.allocate_ui_with_layout(
                                vec2(18.0, PREVIEW_ROW_HEIGHT),
                                Layout::top_down(Align::Center),
                                |ui| {
                                    ui.add_space(center_pad(PREVIEW_ROW_HEIGHT, 18.0));
                                    widgets::drag_handle(ui, t("settings.preview_cards.drag"));
                                },
                            );
                            ui.add_space(DRAG_HANDLE_GAP);
                            render_expandable_row(
                                ui,
                                &row,
                                &mut visible,
                                &expanded,
                                &mut changed,
                                &mut action,
                            );
                        },
                    );
                });
            },
        );

        let mut text_centers: Vec<(String, f32)> = Vec::new();
        let mut switch_centers: Vec<f32> = Vec::new();
        for clipped in &output.shapes {
            match &clipped.shape {
                egui::Shape::Text(text) => {
                    let center = text.pos.y + text.galley.size().y / 2.0;
                    text_centers.push((text.galley.text().to_owned(), center));
                }
                egui::Shape::Rect(rect)
                    if (rect.rect.width() - 34.0).abs() < 0.1
                        && (rect.rect.height() - 20.0).abs() < 0.1 =>
                {
                    switch_centers.push(rect.rect.center().y);
                }
                _ => {}
            }
        }
        assert!(!switch_centers.is_empty(), "应绘制开关按钮");
        let baseline = switch_centers[0];
        for (name, center) in &text_centers {
            // 提示文字在开关上方，允许与开关中心错开；其余元素必须对齐。
            if *name == t("settings.preview_cards.visible")
                || *name == t("settings.preview_cards.default_expanded")
            {
                continue;
            }
            assert!(
                (center - baseline).abs() < 2.5,
                "行内元素 {name:?} 中心 {center} 与开关中心 {baseline} 不齐"
            );
        }
    }

    /// 两个开关组并排时，各自开关本体贴组右缘，最右开关贴齐行尾。
    #[test]
    fn expandable_row_switches_hug_their_group_right_edges() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let row = PreviewCardRow {
            id: "performance".to_owned(),
            label: "性能".to_owned(),
            expandable: true,
            category: None,
        };
        let mut visible = true;
        let mut changed = false;
        let mut action = None;
        let mut row_right = 0.0_f32;
        let expanded = BTreeMap::new();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(800.0, 600.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let palette = widgets::palette(ui);
                    widgets::apply_style(ui, &palette);
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), PREVIEW_ROW_HEIGHT),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            row_right = ui.cursor().left() + ui.available_width();
                            render_expandable_row(
                                ui,
                                &row,
                                &mut visible,
                                &expanded,
                                &mut changed,
                                &mut action,
                            );
                        },
                    );
                });
            },
        );

        let mut switch_rights: Vec<f32> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect)
                    if (rect.rect.width() - 34.0).abs() < 0.1
                        && (rect.rect.height() - 20.0).abs() < 0.1 =>
                {
                    Some(rect.rect.right())
                }
                _ => None,
            })
            .collect();
        assert_eq!(switch_rights.len(), 2, "应绘制两个开关");
        switch_rights.sort_by(|a, b| a.total_cmp(b));
        assert!(
            row_right - switch_rights[1] < 0.5,
            "最右开关右缘 {} 未贴齐行尾 {}",
            switch_rights[1],
            row_right
        );
        assert!(
            switch_rights[1] - switch_rights[0] >= SWITCH_GROUP_WIDTH,
            "两开关组右缘间距 {} 小于组宽，分组重叠",
            switch_rights[1] - switch_rights[0]
        );
    }

    // -----------------------------------------------------------------------
    // 跟手拖拽排序（共享模型接入预览卡片页）
    // -----------------------------------------------------------------------

    use crate::core::config::AppPaths;
    use crate::core::config::Settings;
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

    struct PageFixture {
        _dir: TempDir,
        history: HistoryStore,
        todos: TodoStore,
        update: UpdateStatus,
        forms: BTreeMap<String, FormDraft>,
    }

    impl PageFixture {
        fn new() -> Self {
            let dir = TempDir::new("preview-cards-drag");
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

    /// 渲染一帧预览卡片页，返回（动作, 拖拽把手中心的屏幕坐标列表按行序）。
    fn preview_cards_frame(
        ctx: &egui::Context,
        fixture: &mut PageFixture,
        settings: &Settings,
        summaries: &[PluginSummary],
        events: Vec<egui::Event>,
    ) -> (Option<SettingsAction>, Vec<egui::Pos2>) {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1080.0, 900.0));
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
                        page: SettingsPage::PreviewCards,
                        settings,
                        status: None,
                        dnd_state: DndState::OFF,
                        clock: LocalClock::new(1_000_000, 18 * 60, 0),
                        plugins: PluginsView {
                            summaries,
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
        let mut handles: Vec<(f32, egui::Pos2)> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text)
                    if text.galley.text() == crate::ui::icons::DRAG_HANDLE_GLYPH.to_string() =>
                {
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    Some((rect.center().y, rect.center()))
                }
                _ => None,
            })
            .collect();
        handles.sort_by(|a, b| a.0.total_cmp(&b.0));
        (action, handles.into_iter().map(|(_, pos)| pos).collect())
    }

    fn pointer_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn row_order(rows: &[PreviewCardRow]) -> Vec<String> {
        rows.iter().map(|row| row.id.clone()).collect()
    }

    /// 预览卡片拖拽：按下把手 → 拖动 1:1 跟手 → 松手落位后发 SetPreviewCardOrder 新顺序。
    #[test]
    fn preview_card_drag_reorders_after_settle() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let settings = Settings::default();
        let summaries = summaries();
        let mut fixture = PageFixture::new();

        let (_, handles) = preview_cards_frame(&ctx, &mut fixture, &settings, &summaries, vec![]);
        assert_eq!(handles.len(), 3, "应有性能 / 电量 / 插件三行把手");
        let press = handles[0];
        let target = handles[2];

        // 按下（未超过拖动阈值）。
        let _ = preview_cards_frame(
            &ctx,
            &mut fixture,
            &settings,
            &summaries,
            vec![
                egui::Event::PointerMoved(press),
                pointer_button(press, true),
            ],
        );
        // 移动超过阈值：本帧记下拖动起点。
        let _ = preview_cards_frame(
            &ctx,
            &mut fixture,
            &settings,
            &summaries,
            vec![egui::Event::PointerMoved(press + egui::vec2(0.0, 20.0))],
        );
        let model = ctx
            .data(|data| data.get_temp::<DragReorder>(drag_model_id()))
            .expect("应进入拖动状态");
        assert_eq!(model.from(), 0);
        assert!(model.is_dragging(), "松手前应处于拖动（非落位）状态");
        // 拖动到第三行位置并停住若干帧（释放速度衰减为 0）。
        let drag_pos = egui::pos2(press.x, target.y);
        let mut max_offset = 0.0_f32;
        for _ in 0..8 {
            let _ = preview_cards_frame(
                &ctx,
                &mut fixture,
                &settings,
                &summaries,
                vec![egui::Event::PointerMoved(drag_pos)],
            );
            let model = ctx
                .data(|data| data.get_temp::<DragReorder>(drag_model_id()))
                .expect("拖动状态应保持");
            max_offset = model.dragged_offset();
        }
        // 指针位移 = 目标行 y − 按下 y；被拖行绘制位移应与指针 1:1。
        assert!(
            (max_offset - (drag_pos.y - press.y)).abs() < 0.5,
            "被拖行绘制位移应与指针 1:1：offset={max_offset} expected={}",
            drag_pos.y - press.y
        );

        // 松手：开始落位弹簧；随后逐帧推进直到落位完成并发动作。
        let mut action = None;
        let _ = preview_cards_frame(
            &ctx,
            &mut fixture,
            &settings,
            &summaries,
            vec![pointer_button(drag_pos, false)],
        );
        for _ in 0..240 {
            let (frame_action, _) =
                preview_cards_frame(&ctx, &mut fixture, &settings, &summaries, vec![]);
            if frame_action.is_some() {
                action = frame_action;
                break;
            }
        }
        let expected = reorder::reordered(
            &row_order(&ordered_preview_card_rows(&summaries, &[])),
            0,
            2,
        );
        assert_eq!(
            action,
            Some(SettingsAction::SetPreviewCardOrder(expected)),
            "松手落位后应发新顺序"
        );
    }

    /// 拖动中按 Esc：清空拖拽态、顺序保持原样且不写盘。
    #[test]
    fn preview_card_drag_escape_cancels_without_action() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let settings = Settings::default();
        let summaries = summaries();
        let mut fixture = PageFixture::new();
        let (_, handles) = preview_cards_frame(&ctx, &mut fixture, &settings, &summaries, vec![]);
        let press = handles[0];
        let _ = preview_cards_frame(
            &ctx,
            &mut fixture,
            &settings,
            &summaries,
            vec![
                egui::Event::PointerMoved(press),
                pointer_button(press, true),
            ],
        );
        let _ = preview_cards_frame(
            &ctx,
            &mut fixture,
            &settings,
            &summaries,
            vec![egui::Event::PointerMoved(press + egui::vec2(0.0, 80.0))],
        );
        assert!(ctx
            .data(|data| data.get_temp::<DragReorder>(drag_model_id()))
            .is_some());
        // Esc 取消。
        let (action, _) = preview_cards_frame(
            &ctx,
            &mut fixture,
            &settings,
            &summaries,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(action, None, "Esc 取消不应产生写盘动作");
        assert!(
            ctx.data(|data| data.get_temp::<DragReorder>(drag_model_id()))
                .is_none(),
            "Esc 应清空拖拽态"
        );
        // 松开指针也不应有任何写盘动作。
        for _ in 0..20 {
            let (action, _) = preview_cards_frame(
                &ctx,
                &mut fixture,
                &settings,
                &summaries,
                vec![pointer_button(press + egui::vec2(0.0, 80.0), false)],
            );
            assert_eq!(action, None, "取消后松手不应写盘");
        }
        assert_eq!(
            row_order(&ordered_preview_card_rows(&summaries, &settings.card_order)),
            vec!["performance", "battery", "demo.ui"],
            "顺序应保持原样"
        );
    }
}
