//! 「托盘监控预览」页：逐卡控制预览面板显示、默认展开与手动拖动排序（只影响展示，不影响采集与提醒）。

use std::collections::BTreeMap;

use eframe::egui::{self, RichText, Stroke, StrokeKind};
use serde_json::Value;

use crate::core::plugins::config::CARD_EXPANDED_KEY;
use crate::core::plugins::manifest::PluginCategory;
use crate::core::plugins::runtime::PluginSummary;
use crate::core::sources::status_card::order_by_custom;
use crate::i18n::t;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

/// 插件行两个开关（可见性 + 默认展开）所需控件区宽度。
const EXPANDABLE_ROW_WIDTH: f32 = 96.0;
/// 把手与卡片名之间的间距。
const DRAG_HANDLE_GAP: f32 = 6.0;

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
                        let reset = egui::Button::new(
                            RichText::new(t("settings.preview_cards.reset_order")).size(12.0),
                        );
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
                let expanded = effective_card_expanded(view.plugins.summaries, &rows);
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
                            ui.horizontal(|ui| {
                                let handle =
                                    widgets::drag_handle(ui, t("settings.preview_cards.drag"));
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
                            });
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
    widgets::row_control(ui, &row.label, "", EXPANDABLE_ROW_WIDTH, |ui| {
        let hint = widgets::palette(ui).hint;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(t("settings.preview_cards.visible"))
                        .size(10.5)
                        .color(hint),
                );
                if widgets::switch(ui, visible).changed() {
                    *changed = true;
                }
            });
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(t("settings.preview_cards.default_expanded"))
                        .size(10.5)
                        .color(hint),
                );
                if widgets::switch(ui, &mut card_expanded).changed() {
                    *action = Some(SettingsAction::SetCardExpanded {
                        id: row.id.clone(),
                        expanded: card_expanded,
                    });
                }
            });
        });
    });
}

/// 内建行：只控制可见性。
fn render_visibility_row(
    ui: &mut egui::Ui,
    row: &PreviewCardRow,
    visible: &mut bool,
    changed: &mut bool,
) {
    widgets::row(ui, &row.label, "", |ui| {
        if widgets::switch(ui, visible).changed() {
            *changed = true;
        }
    });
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
    /// 是否提供「默认展开」开关：内建性能/电量只控制可见性。
    expandable: bool,
    /// 插件分类，用于默认排序；内建卡片为 `None`。
    category: Option<PluginCategory>,
}

fn preview_card_rows(summaries: &[PluginSummary]) -> Vec<PreviewCardRow> {
    let mut rows = vec![
        PreviewCardRow {
            id: "performance".to_owned(),
            label: t("settings.preview_cards.performance").to_owned(),
            expandable: false,
            category: None,
        },
        PreviewCardRow {
            id: "battery".to_owned(),
            label: t("settings.preview_cards.battery").to_owned(),
            expandable: false,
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

/// 插件卡默认展开的初始状态：读取各实例配置的 `cardExpanded`，缺省折叠。
fn effective_card_expanded(
    summaries: &[PluginSummary],
    rows: &[PreviewCardRow],
) -> BTreeMap<String, bool> {
    rows.iter()
        .filter(|row| row.expandable)
        .map(|row| {
            let expanded = summaries
                .iter()
                .find(|summary| summary.id == row.id)
                .and_then(|summary| summary.config.get(CARD_EXPANDED_KEY))
                .and_then(Value::as_bool)
                .unwrap_or(false);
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
    fn built_in_cards_are_visibility_only_and_plugins_are_expandable() {
        let rows = preview_card_rows(&summaries());
        let row = |id: &str| {
            rows.iter()
                .find(|row| row.id == id)
                .unwrap_or_else(|| panic!("缺少卡片行 {id}"))
        };
        assert!(!row("performance").expandable, "内建性能卡只显示可见性");
        assert!(!row("battery").expandable, "内建电量卡只显示可见性");
        assert!(row("demo.ui").expandable, "插件卡片提供默认展开开关");
        assert!(
            !rows.iter().any(|row| row.id == "demo.broken"),
            "无 manifest 的插件不显示"
        );
    }

    #[test]
    fn card_expanded_reads_plugin_instance_config_defaulting_to_collapsed() {
        let mut config = BTreeMap::new();
        config.insert(CARD_EXPANDED_KEY.to_owned(), Value::Bool(true));
        let expanded_summaries = vec![summary("demo.ui", Some(manifest("demo.ui")), config)];
        let rows = preview_card_rows(&expanded_summaries);
        let expanded = effective_card_expanded(&expanded_summaries, &rows);
        assert!(expanded["demo.ui"], "读取实例配置的 cardExpanded");

        let collapsed_summaries = vec![summary(
            "demo.ui",
            Some(manifest("demo.ui")),
            BTreeMap::new(),
        )];
        let rows = preview_card_rows(&collapsed_summaries);
        let expanded = effective_card_expanded(&collapsed_summaries, &rows);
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
}
