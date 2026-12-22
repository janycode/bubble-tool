//! 「托盘监控预览」页：逐卡控制预览面板显示、默认展开与手动拖动排序（只影响展示，不影响采集与提醒）。

use crate::ui::theme::{self, TextRole};
use std::collections::BTreeMap;

use eframe::egui::{self, vec2, Align, Layout, Stroke, StrokeKind};
use serde_json::Value;

use crate::core::plugins::config::CARD_EXPANDED_KEY;
use crate::core::plugins::manifest::PluginCategory;
use crate::core::plugins::runtime::PluginSummary;
use crate::core::sources::status_card::order_by_custom;
use crate::i18n::t;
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

/// 拖拽起点行号，跨帧存于 egui 临时数据。
fn drag_state_id() -> egui::Id {
    egui::Id::new("preview-card-drag-from")
}

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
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

                let rows = ordered_preview_card_rows(view.plugins.summaries, &settings.card_order);
                let mut effective =
                    effective_preview_visibility(settings.preview_card_visibility.as_ref(), &rows);
                let expanded = effective_card_expanded(
                    view.plugins.summaries,
                    &rows,
                    &settings.preview_card_expanded,
                );
                let mut changed = false;

                let drag_id = drag_state_id();
                let mut drag_from = ui
                    .data(|data| data.get_temp::<Option<usize>>(drag_id))
                    .unwrap_or(None);
                let pointer = ui.input(|input| input.pointer.interact_pos());
                let mut released: Option<usize> = None;
                let mut row_rects: Vec<egui::Rect> = Vec::with_capacity(rows.len());

                for (index, row) in rows.iter().enumerate() {
                    let row_rect = ui
                        .scope(|ui| {
                            // 固定行高 + 垂直居中：序号、把手、卡片名与开关组都对齐行中线。
                            ui.allocate_ui_with_layout(
                                vec2(ui.available_width(), PREVIEW_ROW_HEIGHT),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    // 1. 左侧序号：随当前排序刷新，拖拽后立即反映新位置。
                                    ui.allocate_ui_with_layout(
                                        vec2(INDEX_WIDTH, PREVIEW_ROW_HEIGHT),
                                        Layout::top_down(Align::Center),
                                        |ui| {
                                            ui.add_space(center_pad(
                                                PREVIEW_ROW_HEIGHT,
                                                text_height(ui, 11.0),
                                            ));
                                            ui.label(
                                                theme::rich(
                                                    TextRole::Caption,
                                                    format!("{}", index + 1),
                                                )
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
                                                widgets::drag_handle(
                                                    ui,
                                                    t("settings.preview_cards.drag"),
                                                )
                                            },
                                        )
                                        .inner;
                                    if handle.drag_started() {
                                        drag_from = Some(index);
                                    }
                                    if handle.drag_stopped() {
                                        released = Some(index);
                                    }
                                    ui.add_space(DRAG_HANDLE_GAP);
                                    let visible =
                                        effective.get_mut(&row.id).expect("行 id 已登记可见性");
                                    if row.expandable {
                                        render_expandable_row(
                                            ui,
                                            row,
                                            visible,
                                            &expanded,
                                            &mut changed,
                                            &mut action,
                                        );
                                    } else {
                                        render_visibility_row(ui, row, visible, &mut changed);
                                    }
                                },
                            );
                            let rect = ui.min_rect();
                            if drag_from.is_some()
                                && pointer
                                    .is_some_and(|pos| rect.top() <= pos.y && pos.y < rect.bottom())
                            {
                                ui.painter().rect_stroke(
                                    rect,
                                    4.0,
                                    Stroke::new(1.0_f32, palette.accent),
                                    StrokeKind::Inside,
                                );
                            }
                            rect
                        })
                        .response
                        .rect;
                    row_rects.push(row_rect);
                }

                if let Some(from) = released {
                    if drag_from == Some(from) {
                        if let Some(pos) = pointer {
                            let order: Vec<String> =
                                rows.iter().map(|row| row.id.clone()).collect();
                            let target = target_index(&row_rects, pos.y);
                            let order = reorder_on_drop(order, from, target);
                            action = Some(SettingsAction::SetPreviewCardOrder(order));
                        }
                    }
                    drag_from = None;
                }
                // 拖出窗口或指针异常释放时收尾，避免残留拖动态。
                if drag_from.is_some() && !ui.input(|input| input.pointer.primary_down()) {
                    drag_from = None;
                }
                ui.data_mut(|data| data.insert_temp(drag_id, drag_from));

                if changed && action.is_none() {
                    action = Some(SettingsAction::SetPreviewCardVisibility(effective));
                }
            });
        });

    action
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

/// 释放位置对应的插入行号：指针落在某行下缘之前即归入该行，否则为末行。
fn target_index(rects: &[egui::Rect], y: f32) -> usize {
    for (index, rect) in rects.iter().enumerate() {
        if y < rect.bottom() {
            return index;
        }
    }
    rects.len().saturating_sub(1)
}

/// 拖放重排：把 from 行移动到 target 行；target 为释放时指针所在行，向下移动时自动前移一位。
fn reorder_on_drop(mut order: Vec<String>, from: usize, target: usize) -> Vec<String> {
    let mut target = target;
    if from < target {
        target -= 1;
    }
    let item = order.remove(from);
    order.insert(target.clamp(0, order.len()), item);
    order
}

/// 一行可管理的预览卡片：内建性能/电量 + 已安装且有 manifest 的插件（key 用稳定 id）。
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
    fn target_index_picks_the_row_under_pointer() {
        let rects = [
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 40.0)),
            egui::Rect::from_min_size(egui::pos2(0.0, 40.0), egui::vec2(100.0, 40.0)),
        ];
        assert_eq!(target_index(&rects, 10.0), 0);
        assert_eq!(target_index(&rects, 50.0), 1);
        assert_eq!(target_index(&rects, 999.0), 1, "指针在末行之后归末行");
    }

    #[test]
    fn reorder_on_drop_inserts_before_the_target_row() {
        let order = || {
            vec![
                "performance".to_owned(),
                "battery".to_owned(),
                "demo.ui".to_owned(),
            ]
        };
        assert_eq!(
            reorder_on_drop(order(), 0, 2),
            vec![
                "battery".to_owned(),
                "performance".to_owned(),
                "demo.ui".to_owned()
            ],
            "下移插入到目标行之前，目标行号自动前移一位"
        );
        assert_eq!(
            reorder_on_drop(order(), 0, 1),
            order(),
            "拖到相邻下一行等于原位"
        );
        assert_eq!(
            reorder_on_drop(order(), 2, 0),
            vec![
                "demo.ui".to_owned(),
                "performance".to_owned(),
                "battery".to_owned()
            ],
            "上移直接插入目标行之前"
        );
        assert_eq!(reorder_on_drop(order(), 1, 1), order(), "同位置不动");
    }

    #[test]
    fn reorder_on_drop_clamps_out_of_range_target() {
        let order = vec!["a".to_owned(), "b".to_owned()];
        assert_eq!(
            reorder_on_drop(order.clone(), 0, 99),
            vec!["b".to_owned(), "a".to_owned()],
            "超界目标钳制到末尾"
        );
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
}
