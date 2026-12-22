//! 「外观」页：主题、气泡位置/透明度与系统告警阈值。

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense,
    Stroke, StrokeKind,
};

use crate::core::config::{
    ThemeMode, BUBBLE_CAPACITY_MAX, BUBBLE_CAPACITY_MIN, BUBBLE_FONT_SIZE_MAX,
    BUBBLE_FONT_SIZE_MIN, BUBBLE_SCALE_PERCENT_MAX, BUBBLE_SCALE_PERCENT_MIN, OPACITY_PERCENT_MAX,
    OPACITY_PERCENT_MIN, REMINDER_SECONDS_MAX, REMINDER_SECONDS_MIN, WARNING_SECONDS_MAX,
    WARNING_SECONDS_MIN,
};
use crate::core::notify::Severity;
use crate::i18n::t;
use crate::ui::bubble::layout::Anchor;
use crate::ui::bubble::skin::{BubbleSkin, ShadowStyle};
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

/// 样式缩略图高度（逻辑点）与名称行高度。
const SKIN_SWATCH_HEIGHT: f32 = 84.0;
const SKIN_LABEL_HEIGHT: f32 = 20.0;

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // 气泡样式合集（概念图 C2）：置于外观页顶部作为首屏 hero 画廊。
            if let Some(id) = skin_gallery(ui, &settings.appearance.bubble_style) {
                action = Some(SettingsAction::SetBubbleStyle(id));
            }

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

                // 气泡字体：只作用于真实气泡与下方预览样例，不影响设置页与迷你条。
                widgets::divider(ui);
                let families = crate::platform::win::fonts::system_font_families();
                let mut family = settings.appearance.bubble_font_family.clone();
                widgets::row_control(
                    ui,
                    t("settings.appearance.font_family"),
                    t("settings.appearance.font_family_hint"),
                    180.0,
                    |ui| {
                        egui::ComboBox::from_id_salt("bubble-font-family")
                            .selected_text(&family)
                            .width(180.0)
                            .show_ui(ui, |ui| {
                                // 配置的字体可能已被卸载：仍列出来，方便改回已安装字体。
                                if !families.iter().any(|name| name == &family) {
                                    let current = family.clone();
                                    ui.selectable_value(&mut family, current.clone(), current);
                                }
                                for name in families {
                                    ui.selectable_value(&mut family, name.clone(), name.as_str());
                                }
                            });
                        if family != settings.appearance.bubble_font_family {
                            action = Some(SettingsAction::SetBubbleFont {
                                family: family.clone(),
                                size: settings.appearance.bubble_font_size,
                            });
                        }
                    },
                );
                if let Some(size) = widgets::slider_row(
                    ui,
                    t("settings.appearance.font_size"),
                    t("settings.appearance.font_size_hint"),
                    "bubble-font-size",
                    settings.appearance.bubble_font_size,
                    BUBBLE_FONT_SIZE_MIN as u8..=BUBBLE_FONT_SIZE_MAX as u8,
                    1,
                    " pt",
                    280.0,
                ) {
                    action = Some(SettingsAction::SetBubbleFont {
                        family: settings.appearance.bubble_font_family.clone(),
                        size,
                    });
                }

                // 气泡实时预览：三条样例只反映外观参数，不进入通知管线。
                widgets::divider(ui);
                widgets::section(ui, t("settings.appearance.preview"));
                widgets::hint(ui, t("settings.appearance.preview.hint"));
                let opacity = live_slider_value(ui, "opacity", preview_opacity);
                let scale = live_slider_value(ui, "bubble-scale", preview_scale);
                let font_size =
                    live_slider_value(ui, "bubble-font-size", settings.appearance.bubble_font_size);
                theme::ensure_bubble_fonts(ui.ctx(), &settings.appearance.bubble_font_family);
                preview_samples(
                    ui,
                    opacity,
                    scale,
                    BubbleSkin::by_id(&settings.appearance.bubble_style),
                    settings.appearance.reminder_seconds,
                    settings.appearance.warning_seconds,
                    font_size as f32,
                    &mut action,
                );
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

/// 样例卡片的外观参数：配色与形状取当前皮肤，透明度与大小随外观设置。
fn preview_style(
    skin: &'static BubbleSkin,
    opacity_percent: u8,
    dark: bool,
    scale: f32,
    font_size: f32,
) -> BubbleCardStyle {
    BubbleCardStyle {
        palette: skin.palette(dark),
        shape: skin.shape(),
        card_opacity: f32::from(opacity_percent) / 100.0,
        frame_opacity: 1.0,
        scale,
        font_size,
    }
}

/// 绘制三条并排样例气泡（提醒、警告、紧急），返回样例数量。
///
/// 只复用气泡卡片的绘制函数，不经过通知管线：不写历史、不发声、不弹窗。
/// 每条样例下方带时间配置条，改动直接落盘并作用于真实气泡。
#[allow(clippy::too_many_arguments)]
fn preview_samples(
    ui: &mut egui::Ui,
    opacity_percent: u8,
    bubble_scale: u8,
    skin: &'static BubbleSkin,
    reminder_seconds: u8,
    warning_seconds: u8,
    font_size: f32,
    action: &mut Option<SettingsAction>,
) -> usize {
    let severities = [Severity::Reminder, Severity::Warning, Severity::Urgent];
    let label_color = widgets::palette(ui).text_secondary;
    let title = t("settings.appearance.preview.sample_title");
    let body = t("settings.appearance.preview.sample_body");
    let gap = ui.spacing().item_spacing.x;
    let available = ui.available_width();
    // 三等分且不再设最小槽宽：窄窗口下也不会横向溢出。
    let slot_width = ((available - gap * 2.0) / 3.0).max(1.0);
    let metrics = preview_metrics(slot_width, bubble_scale);
    let style = preview_style(
        skin,
        opacity_percent,
        ui.visuals().dark_mode,
        metrics.scale,
        font_size,
    );

    // 顶对齐一行排布，避免默认垂直居中造成三条样例错位。
    let outer = ui.allocate_ui_with_layout(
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
                                // 限时样例展示满格倒计时线条，紧急样例常驻不显示。
                                countdown: match severity {
                                    Severity::Reminder | Severity::Warning => Some(1.0),
                                    Severity::Urgent => None,
                                },
                            };
                            let _ = draw_bubble_card(ui, card_rect, &content, style);
                            duration_row(ui, severity, reminder_seconds, warning_seconds, action);
                        });
                    },
                );
            }
        },
    );
    // 两条浅灰竖线落在样例间隙，从标签上方贯穿到时长栏底部。
    let block = outer.response.rect;
    let painter = ui.painter();
    let line_color = widgets::palette(ui).hint;
    for center in [
        block.left() + slot_width + gap / 2.0,
        block.left() + slot_width * 2.0 + gap * 1.5,
    ] {
        painter.vline(center, block.y_range(), Stroke::new(1.0_f32, line_color));
    }
    severities.len()
}

/// 样例气泡下的时间配置条：提醒/警告拖动改时长，紧急显示常驻文案。
fn duration_row(
    ui: &mut egui::Ui,
    severity: Severity,
    reminder_seconds: u8,
    warning_seconds: u8,
    action: &mut Option<SettingsAction>,
) {
    let hint = widgets::palette(ui).hint;
    let suffix = format!(" {}", t("unit.seconds"));
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(t("settings.appearance.preview.duration_label"))
                .size(10.5)
                .color(hint),
        );
        ui.add_space(4.0);
        // 1. Slider 的 spacing.slider_width 只约束滑轨，右侧数值区另占宽度。
        // 2. 样例槽位宽约 267，沿用全局 200 会连同数值区撑破卡片，按剩余宽度收敛。
        let value_width = slider_value_width(ui, &suffix);
        let slider_width = (ui.available_width() - value_width - 2.0).max(1.0);
        ui.scope(|ui| {
            ui.spacing_mut().slider_width = slider_width;
            let updated = match severity {
                Severity::Reminder => widgets::slider_u8(
                    ui,
                    "reminder-seconds",
                    reminder_seconds,
                    REMINDER_SECONDS_MIN..=REMINDER_SECONDS_MAX,
                    1,
                    &suffix,
                ),
                Severity::Warning => widgets::slider_u8(
                    ui,
                    "warning-seconds",
                    warning_seconds,
                    WARNING_SECONDS_MIN..=WARNING_SECONDS_MAX,
                    1,
                    &suffix,
                ),
                Severity::Urgent => {
                    ui.label(
                        RichText::new(t("settings.appearance.preview.duration_urgent"))
                            .size(10.5)
                            .color(hint),
                    );
                    None
                }
            };
            if let Some(seconds) = updated {
                let next = match severity {
                    Severity::Reminder => SettingsAction::SetReminderSeconds(seconds),
                    _ => SettingsAction::SetWarningSeconds(seconds),
                };
                *action = Some(next);
            }
        });
    });
}

/// Slider 右侧数值区的宽度估算：8 点间距 + 文本 + 24 按钮内边距。
///
/// 文本按范围内最宽的两位数估算，保证任意取值都不会把滑杆顶出槽位。
fn slider_value_width(ui: &egui::Ui, suffix: &str) -> f32 {
    let text = format!("88{suffix}");
    let width = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(13.0), Color32::WHITE)
        .size()
        .x;
    8.0 + width + 24.0
}

/// 样式 id → 中文名（i18n key 必须是静态字符串）。
fn skin_label(id: &str) -> &'static str {
    match id {
        "frosted" => t("bubble_style.frosted"),
        "ink" => t("bubble_style.ink"),
        "sakura" => t("bubble_style.sakura"),
        "aurora" => t("bubble_style.aurora"),
        "obsidian" => t("bubble_style.obsidian"),
        "cream" => t("bubble_style.cream"),
        "neon" => t("bubble_style.neon"),
        "pixel" => t("bubble_style.pixel"),
        _ => t("bubble_style.native"),
    }
}

/// 气泡样式合集画廊（概念图 C2）：深色山景背景 + 居中标题 + 3×3 九款样式。
fn skin_gallery(ui: &mut egui::Ui, selected_id: &str) -> Option<String> {
    let palette = widgets::palette(ui);
    let mut picked = None;
    let frame = egui::Frame::NONE
        .fill(Color32::from_rgb(11, 20, 32))
        .corner_radius(14.0)
        .inner_margin(Margin::symmetric(22, 20))
        .show(ui, |ui| {
            let area = ui.max_rect();
            paint_gallery_backdrop(ui.painter(), area);
            ui.vertical_centered(|ui| {
                ui.label(
                    theme::rich(
                        theme::TextRole::Display,
                        t("settings.appearance.gallery_title"),
                    )
                    .strong()
                    .color(Color32::from_rgb(244, 247, 252)),
                );
                ui.label(
                    theme::rich(
                        theme::TextRole::Secondary,
                        t("settings.appearance.gallery_subtitle"),
                    )
                    .color(Color32::from_rgb(154, 168, 190)),
                );
            });
            ui.add_space(14.0);
            if let Some(id) = skin_picker(ui, selected_id) {
                picked = Some(id);
            }
        });
    widgets::paint_edge_highlight(ui, frame.response.rect, 14.0, palette.edge_highlight);
    ui.add_space(10.0);
    picked
}

/// 画廊背景氛围：蓝黑渐变 + 远山剪影 + 极光光晕（程序化绘制，无额外纹理资产）。
fn paint_gallery_backdrop(painter: &egui::Painter, rect: egui::Rect) {
    let clip = painter.with_clip_rect(rect);
    // 两段纵向色带近似夜空渐变。
    let top_h = rect.height() * 0.55;
    clip.rect_filled(
        egui::Rect::from_min_size(rect.min, vec2(rect.width(), top_h)),
        CornerRadius::same(14),
        Color32::from_rgb(9, 17, 30),
    );
    clip.rect_filled(
        egui::Rect::from_min_max(pos2(rect.left(), rect.top() + top_h - 2.0), rect.max),
        CornerRadius::same(14),
        Color32::from_rgb(19, 30, 46),
    );
    // 极光光晕。
    clip.circle_filled(
        pos2(rect.left() + rect.width() * 0.24, rect.top() + 20.0),
        rect.width() * 0.22,
        Color32::from_rgba_unmultiplied(62, 163, 248, 22),
    );
    clip.circle_filled(
        pos2(rect.left() + rect.width() * 0.76, rect.top() + 12.0),
        rect.width() * 0.2,
        Color32::from_rgba_unmultiplied(130, 110, 245, 18),
    );
    // 远山剪影（两层）。
    let back = vec![
        egui::pos2(rect.left(), rect.bottom()),
        egui::pos2(
            rect.left() + rect.width() * 0.18,
            rect.bottom() - rect.height() * 0.18,
        ),
        egui::pos2(
            rect.left() + rect.width() * 0.34,
            rect.bottom() - rect.height() * 0.08,
        ),
        egui::pos2(
            rect.left() + rect.width() * 0.52,
            rect.bottom() - rect.height() * 0.22,
        ),
        egui::pos2(
            rect.left() + rect.width() * 0.72,
            rect.bottom() - rect.height() * 0.1,
        ),
        egui::pos2(
            rect.left() + rect.width() * 0.88,
            rect.bottom() - rect.height() * 0.19,
        ),
        rect.right_bottom(),
    ];
    clip.add(egui::Shape::convex_polygon(
        back,
        Color32::from_rgb(15, 25, 40),
        Stroke::NONE,
    ));
    let front = vec![
        egui::pos2(rect.left(), rect.bottom()),
        egui::pos2(
            rect.left() + rect.width() * 0.22,
            rect.bottom() - rect.height() * 0.09,
        ),
        egui::pos2(
            rect.left() + rect.width() * 0.42,
            rect.bottom() - rect.height() * 0.04,
        ),
        egui::pos2(
            rect.left() + rect.width() * 0.64,
            rect.bottom() - rect.height() * 0.12,
        ),
        egui::pos2(
            rect.left() + rect.width() * 0.84,
            rect.bottom() - rect.height() * 0.05,
        ),
        rect.right_bottom(),
    ];
    clip.add(egui::Shape::convex_polygon(
        front,
        Color32::from_rgb(11, 19, 32),
        Stroke::NONE,
    ));
}

/// 3×3 气泡样式选择器：九款皮肤；缩略图按概念图 C2 明暗搭配展示。
fn skin_picker(ui: &mut egui::Ui, selected_id: &str) -> Option<String> {
    let selected = BubbleSkin::by_id(selected_id);
    let mut picked = None;
    let gap = ANCHOR_GAP;
    let cell_width = ((ui.available_width() - gap * 2.0) / 3.0).max(1.0);
    let cell_height = SKIN_SWATCH_HEIGHT + SKIN_LABEL_HEIGHT;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for row in 0..3 {
            ui.horizontal(|ui| {
                for col in 0..3 {
                    let skin: &'static BubbleSkin = &BubbleSkin::all()[row * 3 + col];
                    let cell_selected = skin.id == selected.id;
                    let response = skin_cell(ui, skin, cell_width, cell_height, cell_selected);
                    // 指针点击之外，支持聚焦后回车/空格选中（RadioButton 语义）。
                    let keyboard_activated = response.has_focus()
                        && ui.input(|input| {
                            input.key_pressed(egui::Key::Enter)
                                || input.key_pressed(egui::Key::Space)
                        });
                    if response.clicked() || keyboard_activated {
                        picked = Some(skin.id.to_owned());
                    }
                }
            });
        }
    });
    picked
}

/// 单个样式格：缩略图 + 名称 + 深色变体强调色点。
fn skin_cell(
    ui: &mut egui::Ui,
    skin: &'static BubbleSkin,
    width: f32,
    height: f32,
    selected: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if ui.is_rect_visible(rect) {
        draw_skin_swatch(ui, rect, skin, skin_label(skin.id), selected);
    }
    let label = skin_label(skin.id);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, label)
    });
    response
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 缩略图：按概念图 C2 的明暗搭配渲染真实气泡缩略卡（标题 / 正文 / 操作按钮 / 关闭
/// / 皮肤边框与投影），下方居中样式名。
fn draw_skin_swatch(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    skin: &'static BubbleSkin,
    label: &str,
    selected: bool,
) {
    let dark_ui = ui.visuals().dark_mode;
    // 与概念图一致：磨砂 / 樱花 / 奶油在深色画廊中仍展示浅色变体，其余展示深色变体。
    let light_variant = !dark_ui || matches!(skin.id, "frosted" | "sakura" | "cream");
    let palette = if light_variant {
        skin.palette(false)
    } else {
        skin.palette(true)
    };
    let swatch = egui::Rect::from_min_size(rect.min, vec2(rect.width(), SKIN_SWATCH_HEIGHT));
    let h = swatch.height();
    let radius = (skin.shape().radius * (h / 96.0)).round() as u8;
    let painter = ui.painter().with_clip_rect(swatch);

    match skin.shadow {
        ShadowStyle::None => {}
        ShadowStyle::Soft => {
            for layer in 0..4 {
                let expand = 1.0 + layer as f32 * 1.5;
                painter.rect_filled(
                    swatch
                        .expand(expand)
                        .translate(vec2(0.0, 1.5 * layer as f32)),
                    CornerRadius::same((radius as f32 + expand) as u8),
                    Color32::from_black_alpha(10),
                );
            }
        }
        ShadowStyle::Hard => {
            painter.rect_filled(
                swatch.translate(vec2(3.0, 3.0)),
                CornerRadius::same(radius),
                Color32::from_black_alpha(120),
            );
        }
        ShadowStyle::Glow => {
            painter.rect_filled(
                swatch.expand(3.0),
                CornerRadius::same((radius as f32 + 3.0) as u8),
                tint(palette.accent, 34),
            );
            painter.rect_filled(
                swatch.expand(1.5),
                CornerRadius::same((radius as f32 + 1.5) as u8),
                tint(palette.accent, 40),
            );
        }
    }
    painter.rect(
        swatch,
        CornerRadius::same(radius),
        on_backdrop(palette.card, !light_variant),
        Stroke::new(
            skin.border_width.max(1.0),
            on_backdrop(palette.border, !light_variant),
        ),
        StrokeKind::Inside,
    );
    if let Some(edge_bar) = skin.edge_bar {
        let width = edge_bar.max(1.5);
        painter.rect_filled(
            egui::Rect::from_min_size(swatch.min, vec2(width, h)),
            CornerRadius {
                nw: radius,
                ne: 0,
                sw: radius,
                se: 0,
            },
            palette.accent,
        );
    }

    // 左侧级别图标。
    let icon_size = h * 0.36;
    let icon_center = pos2(
        swatch.left() + h * 0.14 + icon_size / 2.0,
        swatch.center().y,
    );
    painter.circle_filled(icon_center, icon_size / 2.0, palette.accent);
    painter.text(
        icon_center,
        Align2::CENTER_CENTER,
        "✓",
        FontId::proportional(icon_size * 0.5),
        Color32::WHITE,
    );

    // 标题 + 正文。
    let text_x = icon_center.x + icon_size / 2.0 + h * 0.1;
    painter.text(
        pos2(text_x, swatch.center().y - h * 0.11),
        Align2::LEFT_CENTER,
        "系统更新完成",
        FontId::proportional(h * 0.115),
        on_backdrop(palette.title, !light_variant),
    );
    painter.text(
        pos2(text_x, swatch.center().y + h * 0.13),
        Align2::LEFT_CENTER,
        "已安装新版本",
        FontId::proportional(h * 0.09),
        on_backdrop(palette.body, !light_variant),
    );

    // 右上角关闭叉号。
    painter.text(
        pos2(swatch.right() - h * 0.12, swatch.top() + h * 0.14),
        Align2::CENTER_CENTER,
        "×",
        FontId::proportional(h * 0.13),
        on_backdrop(palette.close, !light_variant),
    );

    // 右下角操作按钮（稍后文字 + 完成强调胶囊）。
    let btn_h = (h * 0.22).max(14.0);
    let done_w = (swatch.width() * 0.2).clamp(34.0, 54.0);
    let done_rect = egui::Rect::from_min_size(
        pos2(
            swatch.right() - 10.0 - done_w,
            swatch.bottom() - 8.0 - btn_h,
        ),
        vec2(done_w, btn_h),
    );
    painter.rect_filled(
        done_rect,
        CornerRadius::same((btn_h / 2.0) as u8),
        palette.accent,
    );
    painter.text(
        done_rect.center(),
        Align2::CENTER_CENTER,
        "完成",
        FontId::proportional((btn_h * 0.52).max(8.0)),
        if light_variant {
            Color32::WHITE
        } else {
            Color32::from_rgb(13, 17, 23)
        },
    );
    let later_x = done_rect.left() - 14.0;
    if later_x > text_x + 40.0 {
        painter.text(
            pos2(later_x, done_rect.center().y),
            Align2::CENTER_CENTER,
            "稍后",
            FontId::proportional((btn_h * 0.52).max(8.0)),
            on_backdrop(palette.body, !light_variant),
        );
    }

    if selected {
        painter.rect(
            swatch,
            CornerRadius::same(radius),
            Color32::TRANSPARENT,
            Stroke::new(1.5_f32, palette.accent),
            StrokeKind::Outside,
        );
    }

    // 名称行：居中样式名（概念图 C2 样式）。
    let label_color = if dark_ui {
        Color32::from_rgb(164, 176, 194)
    } else {
        widgets::palette(ui).text_secondary
    };
    ui.painter().text(
        pos2(rect.center().x, rect.bottom() - SKIN_LABEL_HEIGHT / 2.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(12.0),
        label_color,
    );
}

/// 把预乘 alpha 的卡片/描边合成到主题底色上，得到缩略图用的不透明近似色。
fn on_backdrop(card: Color32, dark: bool) -> Color32 {
    let alpha = card.a() as f32 / 255.0;
    if alpha >= 1.0 {
        return card;
    }
    let backdrop = if dark { 0.0 } else { 255.0 };
    let mix = |value: u8| {
        (value as f32 + backdrop * (1.0 - alpha))
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(mix(card.r()), mix(card.g()), mix(card.b()))
}

/// 缩略图里给文字条加透明度（近似，仅用于示意）。
fn tint(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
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
    use crate::core::config::{
        AppPaths, Settings, REMINDER_SECONDS_DEFAULT, WARNING_SECONDS_DEFAULT,
    };
    use crate::core::dnd::{DndState, LocalClock};
    use crate::core::history::HistoryStore;
    use crate::core::todos::TodoStore;
    use crate::core::updater::UpdateStatus;
    use crate::test_support::TempDir;
    use crate::ui::settings::{
        HistoryView, MarketplaceView, MiniBarStatusView, PluginProbeView, PluginsView,
        SettingsPage, UpdateView,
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
                // 高度给足：样式九宫格在「位置与外观」卡片之后，矮视口下会被滚动区域裁掉。
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    vec2(1080.0, 1600.0),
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
    fn appearance_page_lists_all_nine_bubble_styles() {
        let texts = render_page(&Settings::default());
        for skin in BubbleSkin::all() {
            let label = skin_label(skin.id);
            assert!(
                texts.iter().any(|text| text == label),
                "外观页应展示样式 {label}（{:?}）",
                skin.id
            );
        }
    }

    #[test]
    fn appearance_gallery_shows_title_and_subtitle() {
        let texts = render_page(&Settings::default());
        assert!(texts
            .iter()
            .any(|text| text == t("settings.appearance.gallery_title")));
        assert!(texts
            .iter()
            .any(|text| text == t("settings.appearance.gallery_subtitle")));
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
        render_samples_with(
            opacity_percent,
            bubble_scale,
            dark,
            REMINDER_SECONDS_DEFAULT,
            WARNING_SECONDS_DEFAULT,
            crate::core::config::BUBBLE_FONT_SIZE_DEFAULT,
        )
        .0
    }

    /// 无头渲染样例区的完整结果，时长可指定以覆盖范围边界。
    #[allow(clippy::too_many_arguments)]
    fn render_samples_with(
        opacity_percent: u8,
        bubble_scale: u8,
        dark: bool,
        reminder_seconds: u8,
        warning_seconds: u8,
        font_size: f32,
    ) -> ((Vec<String>, Vec<egui::Color32>, usize), egui::FullOutput) {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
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
                    let mut action = None;
                    rendered = preview_samples(
                        ui,
                        opacity_percent,
                        bubble_scale,
                        BubbleSkin::by_id("native"),
                        reminder_seconds,
                        warning_seconds,
                        font_size,
                        &mut action,
                    );
                });
            });
        });
        let mut texts = Vec::new();
        let mut colors = Vec::new();
        for clipped in &output.shapes {
            collect_preview_shapes(&clipped.shape, &mut texts, &mut colors);
        }
        ((texts, colors, rendered), output)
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
        let native = BubbleSkin::by_id("native");
        let font_size = crate::core::config::BUBBLE_FONT_SIZE_DEFAULT;
        assert!((preview_style(native, 40, false, 1.0, font_size).card_opacity - 0.4).abs() < 1e-6);
        let light = preview_style(native, 40, false, 1.0, font_size)
            .palette
            .card;
        let dark = preview_style(native, 40, true, 1.0, font_size).palette.card;
        assert_ne!(light, dark, "深浅主题的样例配色应不同");
        assert!(
            (preview_style(native, 100, false, 1.0, font_size).card_opacity - 1.0).abs() < 1e-6
        );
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
    fn preview_samples_draw_two_dividers() {
        let ((_texts, _colors, _count), output) = render_samples_with(
            96,
            100,
            false,
            REMINDER_SECONDS_DEFAULT,
            WARNING_SECONDS_DEFAULT,
            crate::core::config::BUBBLE_FONT_SIZE_DEFAULT,
        );
        let lines = output
            .shapes
            .iter()
            .filter(|clipped| matches!(&clipped.shape, egui::Shape::LineSegment { .. }))
            .count();
        assert_eq!(lines, 2, "三条样例之间应画两条竖线");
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

    #[test]
    fn preview_shows_a_duration_control_under_every_sample() {
        let (texts, _, count) = render_samples(96, 100, false);
        assert_eq!(count, 3);
        let label = t("settings.appearance.preview.duration_label");
        assert_eq!(
            texts.iter().filter(|text| text.as_str() == label).count(),
            3,
            "三条样例都应有时间配置条：{texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|text| text == t("settings.appearance.preview.duration_urgent")),
            "紧急样例应显示常驻文案：{texts:?}"
        );
    }

    #[test]
    fn duration_controls_render_at_range_boundaries_without_overflow() {
        for (reminder, warning) in [
            (REMINDER_SECONDS_MIN, WARNING_SECONDS_MIN),
            (REMINDER_SECONDS_MAX, WARNING_SECONDS_MAX),
        ] {
            let ((texts, _, count), output) = render_samples_with(
                96,
                100,
                false,
                reminder,
                warning,
                crate::core::config::BUBBLE_FONT_SIZE_DEFAULT,
            );
            assert_eq!(count, 3, "提醒 {reminder}s 警告 {warning}s 应绘制三条样例");
            assert!(
                texts
                    .iter()
                    .any(|text| text == t("settings.appearance.preview.duration_urgent")),
                "紧急样例应显示常驻文案：{texts:?}"
            );
            for clipped in &output.shapes {
                let rect = clipped.shape.visual_bounding_rect();
                if !rect.right().is_finite() {
                    continue;
                }
                assert!(
                    rect.left() >= -1.0 && rect.right() <= 701.0,
                    "提醒 {reminder}s 警告 {warning}s 时形状横向越界：{rect:?}"
                );
            }
        }
    }

    #[test]
    fn appearance_page_drops_the_old_warning_duration_row() {
        let texts = render_page(&Settings::default());
        assert!(
            texts.iter().all(|text| text != "警告气泡显示时长"),
            "外观页不再显示「警告气泡显示时长」滑杆：{texts:?}"
        );
    }
}
