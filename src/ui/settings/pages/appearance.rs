//! 「外观」页：主题、气泡位置/透明度与系统告警阈值。

use std::collections::BTreeMap;

use eframe::egui::{self, vec2, CornerRadius, Sense, Stroke, StrokeKind};

use crate::core::config::{
    ThemeMode, BATTERY_URGENT_PERCENT_MAX, BATTERY_URGENT_PERCENT_MIN, BATTERY_WARN_PERCENT_MAX,
    BATTERY_WARN_PERCENT_MIN, BUBBLE_SCALE_PERCENT_MAX, BUBBLE_SCALE_PERCENT_MIN,
    DISK_FREE_PERCENT_MAX, DISK_FREE_PERCENT_MIN, OPACITY_PERCENT_MAX, OPACITY_PERCENT_MIN,
    PERFORMANCE_LOAD_PERCENT_MAX, PERFORMANCE_LOAD_PERCENT_MIN, PERFORMANCE_SUSTAIN_MINUTES_MAX,
    PERFORMANCE_SUSTAIN_MINUTES_MIN, WARNING_SECONDS_MAX, WARNING_SECONDS_MIN,
};
use crate::i18n::t;
use crate::ui::bubble::layout::Anchor;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

/// 九宫格选择器的单格边长与格间距（逻辑点）。
const ANCHOR_CELL: f32 = 34.0;
const ANCHOR_GAP: f32 = 6.0;
/// 格内迷你气泡尺寸与内缩，用于预览真实停靠位置。
const ANCHOR_MINI: egui::Vec2 = vec2(12.0, 7.0);
const ANCHOR_MINI_INSET: f32 = 4.0;

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // 预览卡片可见性（只影响展示，不影响采集与提醒）
            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.preview_cards"));
                widgets::hint(ui, t("settings.preview_cards.hint"));
                let rows = preview_card_rows(view);
                let mut effective =
                    effective_preview_visibility(settings.preview_card_visibility.as_ref(), &rows);
                let mut changed = false;
                for (id, label) in &rows {
                    let mut visible = effective.get(id).copied().unwrap_or(false);
                    widgets::row(ui, label, "", |ui| {
                        if widgets::switch(ui, &mut visible).changed() {
                            effective.insert(id.clone(), visible);
                            changed = true;
                        }
                    });
                }
                if changed {
                    action = Some(SettingsAction::SetPreviewCardVisibility(effective));
                }
            });

            // 主题
            widgets::card(ui, |ui| {
                let mut theme = settings.appearance.theme;
                widgets::row_control(
                    ui,
                    t("settings.appearance.theme"),
                    t("settings.appearance.theme_hint"),
                    200.0,
                    |ui| {
                        if widgets::segmented(
                            ui,
                            &mut theme,
                            &[
                                (ThemeMode::System, t("settings.appearance.theme.system")),
                                (ThemeMode::Light, t("settings.appearance.theme.light")),
                                (ThemeMode::Dark, t("settings.appearance.theme.dark")),
                            ],
                            64.0,
                        ) {
                            action = Some(SettingsAction::SetTheme(theme));
                        }
                    },
                );
            });

            // 气泡位置与外观
            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.appearance.anchor"));
                if let Some(anchor) = anchor_picker(ui, settings.appearance.anchor) {
                    action = Some(SettingsAction::SetAnchor(anchor));
                }
                widgets::hint(ui, t("settings.appearance.anchor_hint"));
                widgets::divider(ui);
                let mut follow_cursor = settings.appearance.follow_cursor_monitor;
                widgets::row(
                    ui,
                    t("settings.appearance.follow_cursor_monitor"),
                    t("settings.appearance.follow_cursor_hint"),
                    |ui| {
                        if widgets::switch(ui, &mut follow_cursor).changed() {
                            action = Some(SettingsAction::SetFollowCursorMonitor(follow_cursor));
                        }
                    },
                );
                widgets::divider(ui);
                if let Some(opacity) = widgets::slider_block(
                    ui,
                    t("settings.appearance.opacity"),
                    "opacity",
                    settings.appearance.opacity_percent,
                    OPACITY_PERCENT_MIN..=OPACITY_PERCENT_MAX,
                    t("unit.percent"),
                ) {
                    action = Some(SettingsAction::SetOpacity(opacity));
                }
                widgets::hint(ui, t("settings.appearance.opacity_hint"));
                if let Some(seconds) = widgets::slider_block(
                    ui,
                    t("settings.appearance.warning_duration"),
                    "warning-seconds",
                    settings.appearance.warning_seconds,
                    WARNING_SECONDS_MIN..=WARNING_SECONDS_MAX,
                    &format!(" {}", t("unit.seconds")),
                ) {
                    action = Some(SettingsAction::SetWarningSeconds(seconds));
                }
                widgets::hint(ui, t("settings.appearance.warning_duration_hint"));
                widgets::divider(ui);
                if let Some(scale) = widgets::slider_block(
                    ui,
                    t("settings.appearance.bubble_size"),
                    "bubble-scale",
                    settings.appearance.bubble_scale,
                    BUBBLE_SCALE_PERCENT_MIN..=BUBBLE_SCALE_PERCENT_MAX,
                    t("unit.percent"),
                ) {
                    action = Some(SettingsAction::SetBubbleScale(scale));
                }
                widgets::hint(ui, t("settings.appearance.bubble_size_hint"));
            });

            // 系统告警阈值
            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.performance"));
                widgets::hint(ui, t("settings.performance.hint"));
                let mut performance = settings.performance.clone();
                let mut performance_changed = false;
                performance_changed |= perf_slider(
                    ui,
                    t("settings.performance.cpu_threshold"),
                    "performance-cpu",
                    &mut performance.cpu_percent,
                    PERFORMANCE_LOAD_PERCENT_MIN..=PERFORMANCE_LOAD_PERCENT_MAX,
                    t("unit.percent"),
                );
                performance_changed |= perf_slider(
                    ui,
                    t("settings.performance.memory_threshold"),
                    "performance-memory",
                    &mut performance.memory_percent,
                    PERFORMANCE_LOAD_PERCENT_MIN..=PERFORMANCE_LOAD_PERCENT_MAX,
                    t("unit.percent"),
                );
                performance_changed |= perf_slider(
                    ui,
                    t("settings.performance.sustain"),
                    "performance-sustain",
                    &mut performance.sustain_minutes,
                    PERFORMANCE_SUSTAIN_MINUTES_MIN..=PERFORMANCE_SUSTAIN_MINUTES_MAX,
                    &format!(" {}", t("unit.minutes")),
                );
                performance_changed |= perf_slider(
                    ui,
                    t("settings.performance.disk_free"),
                    "performance-disk",
                    &mut performance.disk_free_percent,
                    DISK_FREE_PERCENT_MIN..=DISK_FREE_PERCENT_MAX,
                    t("unit.percent"),
                );
                performance_changed |= perf_slider(
                    ui,
                    t("settings.performance.battery_warn"),
                    "performance-battery-warn",
                    &mut performance.battery_warn_percent,
                    BATTERY_WARN_PERCENT_MIN..=BATTERY_WARN_PERCENT_MAX,
                    t("unit.percent"),
                );
                performance_changed |= perf_slider(
                    ui,
                    t("settings.performance.battery_urgent"),
                    "performance-battery-urgent",
                    &mut performance.battery_urgent_percent,
                    BATTERY_URGENT_PERCENT_MIN..=BATTERY_URGENT_PERCENT_MAX,
                    t("unit.percent"),
                );
                if performance_changed {
                    action = Some(SettingsAction::SetPerformance(performance));
                }
            });
        });

    action
}

/// 可管理的预览卡片：内建性能/电量 + 已安装且有 manifest 的插件（key 用稳定 id）。
fn preview_card_rows(view: &SettingsView<'_>) -> Vec<(String, String)> {
    let mut rows = vec![
        (
            "performance".to_owned(),
            t("settings.preview_cards.performance").to_owned(),
        ),
        (
            "battery".to_owned(),
            t("settings.preview_cards.battery").to_owned(),
        ),
    ];
    for summary in view.plugins.summaries {
        if summary.manifest.is_some() {
            rows.push((summary.id.clone(), summary.name().to_owned()));
        }
    }
    rows
}

/// 把「旧配置全部可见 / 显式配置缺省隐藏」展开为逐卡状态，供开关与落盘使用。
fn effective_preview_visibility(
    visibility: Option<&BTreeMap<String, bool>>,
    rows: &[(String, String)],
) -> BTreeMap<String, bool> {
    rows.iter()
        .map(|(id, _)| {
            let visible = visibility.is_none_or(|cards| cards.get(id).copied().unwrap_or(false));
            (id.clone(), visible)
        })
        .collect()
}

/// 性能阈值滑块：松手返回新值并写回字段，返回是否变化。
fn perf_slider(
    ui: &mut egui::Ui,
    title: &str,
    id: &str,
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
    suffix: &str,
) -> bool {
    match widgets::slider_block(ui, title, id, *value, range, suffix) {
        Some(updated) => {
            *value = updated;
            true
        }
        None => false,
    }
}

/// 3×3 锚点选择器：每格里的迷你气泡贴住对应边/角，预览位置与真实气泡一致。
fn anchor_picker(ui: &mut egui::Ui, selected: Anchor) -> Option<Anchor> {
    let mut picked = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(ANCHOR_GAP, ANCHOR_GAP);
        for row in 0..3 {
            ui.horizontal(|ui| {
                for col in 0..3 {
                    let anchor = Anchor::ALL[row * 3 + col];
                    if anchor_cell(ui, anchor, anchor == selected).clicked() {
                        picked = Some(anchor);
                    }
                }
            });
        }
    });
    picked
}

/// 单个锚点格子：选中态用主题选中色填充，未选中态随 hover 提亮。
fn anchor_cell(ui: &mut egui::Ui, anchor: Anchor, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ANCHOR_CELL, ANCHOR_CELL), Sense::click());
    if ui.is_rect_visible(rect) {
        let palette = widgets::palette(ui);
        let (bg, border, bubble_color) = if selected {
            (palette.accent, palette.accent, palette.on_accent)
        } else if response.hovered() {
            (palette.button_hover, palette.border, palette.text_secondary)
        } else {
            (palette.button, palette.border, palette.text_secondary)
        };

        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(6),
            bg,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
        let (row, col) = anchor.grid_position();
        let bubble_min = egui::pos2(
            match col {
                0 => rect.left() + ANCHOR_MINI_INSET,
                1 => rect.center().x - ANCHOR_MINI.x / 2.0,
                _ => rect.right() - ANCHOR_MINI_INSET - ANCHOR_MINI.x,
            },
            match row {
                0 => rect.top() + ANCHOR_MINI_INSET,
                1 => rect.center().y - ANCHOR_MINI.y / 2.0,
                _ => rect.bottom() - ANCHOR_MINI_INSET - ANCHOR_MINI.y,
            },
        );
        painter.rect_filled(
            egui::Rect::from_min_size(bubble_min, ANCHOR_MINI),
            CornerRadius::same(2),
            bubble_color,
        );
    }

    let label = t(anchor.label_key());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, label)
    });
    response
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<(String, String)> {
        vec![
            ("performance".to_owned(), "性能".to_owned()),
            ("battery".to_owned(), "电量".to_owned()),
        ]
    }

    #[test]
    fn legacy_visibility_expands_to_every_card_visible() {
        let effective = effective_preview_visibility(None, &rows());
        assert_eq!(
            effective,
            BTreeMap::from([
                ("performance".to_owned(), true),
                ("battery".to_owned(), true),
            ]),
            "旧配置缺字段时逐卡开关应全部显示为开"
        );
    }

    #[test]
    fn explicit_visibility_defaults_missing_cards_to_hidden_and_toggles_independently() {
        let explicit = BTreeMap::from([("performance".to_owned(), true)]);
        let mut effective = effective_preview_visibility(Some(&explicit), &rows());
        assert!(effective["performance"]);
        assert!(!effective["battery"], "显式配置未登记的卡片默认隐藏");

        // 用户逐卡开关：只改动目标卡片，其余状态保持。
        effective.insert("battery".to_owned(), true);
        assert!(effective["performance"]);
        assert!(effective["battery"]);
    }
}
