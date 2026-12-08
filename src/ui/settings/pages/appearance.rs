//! 「外观」页：主题、气泡位置/透明度与系统告警阈值。

use eframe::egui::{self, vec2, CornerRadius, Layout, RichText, Sense, Stroke, StrokeKind};

use crate::core::config::{
    ThemeMode, BUBBLE_CAPACITY_MAX, BUBBLE_CAPACITY_MIN, BUBBLE_SCALE_PERCENT_MAX,
    BUBBLE_SCALE_PERCENT_MIN, OPACITY_PERCENT_MAX, OPACITY_PERCENT_MIN, WARNING_SECONDS_MAX,
    WARNING_SECONDS_MIN,
};
use crate::core::notify::Severity;
use crate::i18n::t;
use crate::ui::bubble::layout::Anchor;
use crate::ui::bubble::view::{draw_bubble_card, BubbleCardContent, BubbleCardStyle};
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};
use crate::ui::theme;

/// 九宫格选择器的单格边长与格间距（逻辑点）。
const ANCHOR_CELL: f32 = 34.0;
const ANCHOR_GAP: f32 = 6.0;
/// 格内迷你气泡尺寸与内缩，用于预览真实停靠位置。
const ANCHOR_MINI: egui::Vec2 = vec2(12.0, 7.0);
const ANCHOR_MINI_INSET: f32 = 4.0;

/// 样例气泡的标准宽高比（与真实气泡 380×96 一致）。
const PREVIEW_ASPECT: f32 = 96.0 / 380.0;

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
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
                let mut preview_opacity = settings.appearance.opacity_percent;
                if let Some(opacity) = widgets::slider_row(
                    ui,
                    t("settings.appearance.opacity"),
                    t("settings.appearance.opacity_hint"),
                    "opacity",
                    settings.appearance.opacity_percent,
                    OPACITY_PERCENT_MIN..=OPACITY_PERCENT_MAX,
                    1,
                    t("unit.percent"),
                    280.0,
                ) {
                    action = Some(SettingsAction::SetOpacity(opacity));
                    preview_opacity = opacity;
                }
                if let Some(seconds) = widgets::slider_row(
                    ui,
                    t("settings.appearance.warning_duration"),
                    t("settings.appearance.warning_duration_hint"),
                    "warning-seconds",
                    settings.appearance.warning_seconds,
                    WARNING_SECONDS_MIN..=WARNING_SECONDS_MAX,
                    1,
                    &format!(" {}", t("unit.seconds")),
                    280.0,
                ) {
                    action = Some(SettingsAction::SetWarningSeconds(seconds));
                }
                widgets::divider(ui);
                let mut preview_scale = settings.appearance.bubble_scale;
                if let Some(scale) = widgets::slider_row(
                    ui,
                    t("settings.appearance.bubble_size"),
                    t("settings.appearance.bubble_size_hint"),
                    "bubble-scale",
                    settings.appearance.bubble_scale,
                    BUBBLE_SCALE_PERCENT_MIN..=BUBBLE_SCALE_PERCENT_MAX,
                    1,
                    t("unit.percent"),
                    280.0,
                ) {
                    action = Some(SettingsAction::SetBubbleScale(scale));
                    preview_scale = scale;
                }
                if let Some(capacity) = widgets::slider_row(
                    ui,
                    t("settings.appearance.bubble_capacity"),
                    t("settings.appearance.bubble_capacity_hint"),
                    "bubble-capacity",
                    settings.appearance.bubble_capacity,
                    BUBBLE_CAPACITY_MIN..=BUBBLE_CAPACITY_MAX,
                    1,
                    t("unit.bars"),
                    280.0,
                ) {
                    action = Some(SettingsAction::SetBubbleCapacity(capacity));
                }

                // 气泡实时预览：三条样例只反映外观参数，不进入通知管线。
                widgets::divider(ui);
                widgets::section(ui, t("settings.appearance.preview"));
                widgets::hint(ui, t("settings.appearance.preview.hint"));
                let opacity = live_slider_value(ui, "opacity", preview_opacity);
                let scale = live_slider_value(ui, "bubble-scale", preview_scale);
                preview_samples(ui, opacity, scale);
            });
        });

    action
}

/// 单条样例卡片的显示参数。
#[derive(Clone, Copy, Debug, PartialEq)]
struct PreviewMetrics {
    /// 卡片尺寸（逻辑点）。
    card: egui::Vec2,
    /// 卡片内容（图标、文字）的缩放比例，与真实气泡一致。
    scale: f32,
}

/// 按槽位宽度与气泡大小设置计算样例卡尺寸。
///
/// 气泡大小滑杆的上限 150% 对应「正好填满槽位」，其余比例等比缩小，
/// 保证三条并排在任意窗口宽度下都不会挤压锚点九宫格。
fn preview_metrics(slot_width: f32, bubble_scale: u8) -> PreviewMetrics {
    let scale = (f32::from(bubble_scale) / f32::from(BUBBLE_SCALE_PERCENT_MAX)).clamp(0.0, 1.0);
    let width = (slot_width * scale).max(1.0);
    PreviewMetrics {
        card: vec2(width, width * PREVIEW_ASPECT),
        scale: scale.max(0.01),
    }
}

/// 拖动中的滑杆值保存在 egui 临时数据里；预览据此实时刷新，无需等松手落盘。
fn live_slider_value(ui: &egui::Ui, id_salt: &str, committed: u8) -> u8 {
    ui.data(|data| data.get_temp::<u8>(ui.id().with(id_salt)))
        .unwrap_or(committed)
}

/// 样例卡片的外观参数：配色随主题，透明度与大小随外观设置。
fn preview_style(opacity_percent: u8, dark: bool, scale: f32) -> BubbleCardStyle {
    BubbleCardStyle {
        palette: theme::bubble_palette(dark),
        card_opacity: f32::from(opacity_percent) / 100.0,
        frame_opacity: 1.0,
        scale,
    }
}

/// 绘制三条并排样例气泡（提醒、警告、紧急），返回样例数量。
///
/// 只复用气泡卡片的绘制函数，不经过通知管线：不写历史、不发声、不弹窗。
fn preview_samples(ui: &mut egui::Ui, opacity_percent: u8, bubble_scale: u8) -> usize {
    let severities = [Severity::Reminder, Severity::Warning, Severity::Urgent];
    let label_color = widgets::palette(ui).text_secondary;
    let title = t("settings.appearance.preview.sample_title");
    let body = t("settings.appearance.preview.sample_body");
    let gap = ui.spacing().item_spacing.x;
    let available = ui.available_width();
    // 三等分且不再设最小槽宽：窄窗口下也不会横向溢出。
    let slot_width = ((available - gap * 2.0) / 3.0).max(1.0);
    let metrics = preview_metrics(slot_width, bubble_scale);
    let style = preview_style(opacity_percent, ui.visuals().dark_mode, metrics.scale);

    // 顶对齐一行排布，避免默认垂直居中造成三条样例错位。
    ui.allocate_ui_with_layout(
        vec2(available, 0.0),
        Layout::left_to_right(egui::Align::Min),
        |ui| {
            for severity in severities {
                ui.allocate_ui_with_layout(
                    vec2(slot_width, 0.0),
                    egui::Layout::top_down(egui::Align::Center),
                    |ui| {
                        // 每个槽位是独立的 card 绘制上下文：draw_bubble_card 用 ui.id()
                        // 作为关闭/动作按钮的 ID 源，槽位不隔离会跨样例撞 ID。
                        ui.push_id(severity.label_key(), |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.label(
                                RichText::new(t(severity.label_key()))
                                    .size(11.5)
                                    .color(label_color),
                            );
                            let (card_rect, _) =
                                ui.allocate_exact_size(metrics.card, Sense::hover());
                            let content = BubbleCardContent {
                                title,
                                body,
                                severity,
                                actions: &[],
                                title_tint: None,
                            };
                            let _ = draw_bubble_card(ui, card_rect, &content, style);
                        });
                    },
                );
            }
        },
    );
    severities.len()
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
    use crate::core::config::{AppPaths, Settings};
    use crate::core::dnd::{DndState, LocalClock};
    use crate::core::history::HistoryStore;
    use crate::core::todos::TodoStore;
    use crate::core::updater::UpdateStatus;
    use crate::test_support::TempDir;
    use crate::ui::settings::{
        HistoryView, MarketplaceView, MiniBarStatusView, PluginsView, SettingsPage, UpdateView,
    };
    use std::collections::BTreeMap;

    /// 无头渲染整页并收集可见文字。
    fn render_page(settings: &Settings) -> Vec<String> {
        let dir = TempDir::new("appearance-page");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let update = UpdateStatus::default();
        let mut forms = BTreeMap::new();
        let view = SettingsView {
            page: SettingsPage::Appearance,
            settings,
            status: None,
            dnd_state: DndState::OFF,
            clock: LocalClock::new(1_000_000, 18 * 60, 0),
            plugins: PluginsView {
                summaries: &[],
                forms: &mut forms,
                selected: None,
                scroll_to_selected: false,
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
                store: &history,
                filter: None,
                clear_confirm: false,
            },
            todos: &todos,
            minibar_status: MiniBarStatusView::default(),
            update: UpdateView {
                status: &update,
                current_version: "0.1.0",
                debug_blocked: false,
            },
        };
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    vec2(1080.0, 720.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = body(ui, &view);
                });
            },
        );
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) => Some(shape.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn appearance_page_hides_performance_thresholds() {
        let texts = render_page(&Settings::default());
        for key in [
            "settings.performance",
            "settings.performance.cpu_threshold",
            "settings.performance.memory_threshold",
            "settings.performance.sustain",
            "settings.performance.disk_free",
            "settings.performance.battery_warn",
            "settings.performance.battery_urgent",
        ] {
            assert!(
                texts.iter().all(|text| text.trim() != t(key)),
                "外观页不应再显示性能与电量阈值：{key}"
            );
        }
    }

    fn collect_preview_shapes(
        shape: &egui::Shape,
        texts: &mut Vec<String>,
        colors: &mut Vec<egui::Color32>,
    ) {
        match shape {
            egui::Shape::Text(text) => texts.push(text.galley.text().to_owned()),
            egui::Shape::Rect(rect) => {
                colors.push(rect.fill);
                colors.push(rect.stroke.color);
            }
            egui::Shape::Circle(circle) => {
                colors.push(circle.fill);
                colors.push(circle.stroke.color);
            }
            egui::Shape::Path(path) => colors.push(path.fill),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_preview_shapes(shape, texts, colors);
                }
            }
            _ => {}
        }
    }

    /// 无头渲染样例区，收集文字与颜色，并返回绘制的样例数量。
    fn render_samples(
        opacity_percent: u8,
        bubble_scale: u8,
        dark: bool,
    ) -> (Vec<String>, Vec<egui::Color32>, usize) {
        let ctx = egui::Context::default();
        ctx.set_visuals(if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        });
        let mut rendered = 0;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                vec2(700.0, 600.0),
            )),
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                widgets::apply_style(ui, &widgets::palette(ui));
                widgets::card(ui, |ui| {
                    rendered = preview_samples(ui, opacity_percent, bubble_scale);
                });
            });
        });
        let mut texts = Vec::new();
        let mut colors = Vec::new();
        for clipped in &output.shapes {
            collect_preview_shapes(&clipped.shape, &mut texts, &mut colors);
        }
        (texts, colors, rendered)
    }

    #[test]
    fn samples_grow_with_bubble_scale_and_fit_the_slot() {
        let slot = 200.0;
        let small = preview_metrics(slot, BUBBLE_SCALE_PERCENT_MIN);
        let normal = preview_metrics(slot, crate::core::config::BUBBLE_SCALE_PERCENT_DEFAULT);
        let large = preview_metrics(slot, BUBBLE_SCALE_PERCENT_MAX);

        assert!(small.card.x < normal.card.x, "样例卡片应随气泡大小增大");
        assert!(normal.card.x < large.card.x);
        assert!(small.scale < normal.scale && normal.scale < large.scale);
        assert!(
            (large.card.x - slot).abs() < 0.01,
            "150% 时样例应恰好填满槽位"
        );
        for metrics in [small, normal, large] {
            assert!(metrics.card.x <= slot + 0.01);
            assert!(metrics.card.y > 0.0);
        }
    }

    #[test]
    fn sample_style_follows_opacity_and_theme() {
        assert!((preview_style(40, false, 1.0).card_opacity - 0.4).abs() < 1e-6);
        let light = preview_style(40, false, 1.0).palette.card;
        let dark = preview_style(40, true, 1.0).palette.card;
        assert_ne!(light, dark, "深浅主题的样例配色应不同");
        assert!((preview_style(100, false, 1.0).card_opacity - 1.0).abs() < 1e-6);
    }

    #[test]
    fn preview_reads_the_in_flight_slider_draft() {
        let ctx = egui::Context::default();
        let mut live = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.data_mut(|data| data.insert_temp(ui.id().with("opacity"), 55u8));
                live = Some((
                    live_slider_value(ui, "opacity", 96),
                    live_slider_value(ui, "bubble-scale", 100),
                ));
            });
        });
        assert_eq!(
            live,
            Some((55, 100)),
            "拖动中的草稿应立即反映到样例，未拖动时使用已保存值"
        );
    }

    #[test]
    fn preview_draws_three_labelled_samples_with_severity_colors() {
        let (texts, colors, count) = render_samples(96, 100, false);
        assert_eq!(count, 3, "外观页应绘制三条样例气泡");
        for severity in [Severity::Reminder, Severity::Warning, Severity::Urgent] {
            let label = t(severity.label_key());
            assert!(
                texts.iter().any(|text| text == label),
                "缺少级别标注：{label}"
            );
            let color = crate::ui::icons::severity_style(severity).color;
            assert!(
                colors.contains(&color),
                "{severity:?} 样例应使用对应级别配色：{color:?}"
            );
        }
    }

    #[test]
    fn preview_rendering_does_not_write_history() {
        use crate::core::history::HistoryStore;
        use crate::test_support::TempDir;

        let dir = TempDir::new("appearance-preview");
        let (store, _) = HistoryStore::load(&dir.path().join("history.jsonl"));
        let before = store.len();
        let (_, _, count) = render_samples(96, 100, false);
        assert_eq!(count, 3);
        assert_eq!(store.len(), before, "样例渲染不应进入通知历史");
    }
}
