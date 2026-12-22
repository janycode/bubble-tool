//! 设置窗口的共享组件：卡片、行式设置项、开关、分段控件、芯片与提示条。

use eframe::egui::{
    self, vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Label, Layout, Margin,
    Response, Sense, Stroke, StrokeKind, Ui,
};

use crate::core::plugins::manifest::PluginCategory;
use crate::i18n::t;
use crate::ui::anim::{MotionPreset, Spring};
use crate::ui::icons::CategoryIcon;
use crate::ui::motion;
use crate::ui::theme::{self, SettingsPalette, TextRole};

/// 成功提示条的展示秒数。
pub const STATUS_SUCCESS_SECONDS: f64 = 3.0;
/// 失败提示条的展示秒数（留更久方便阅读）。
pub const STATUS_ERROR_SECONDS: f64 = 6.0;

/// 开关胶囊宽度：行式设置项以它为控件区宽度，保证贴齐行尾。
pub const SWITCH_WIDTH: f32 = 34.0;

/// 悬停 / 按压反馈的过渡时长（秒）：100–120ms 短淡化，不依赖弹簧。
pub const FEEDBACK_TRANSITION_SECONDS: f32 = 0.11;

/// 图标按钮最小命中边长（逻辑点）：视觉尺寸可更小，热区用交互矩形补足。
pub const MIN_HIT_TARGET: f32 = 24.0;

pub fn palette(ui: &Ui) -> SettingsPalette {
    theme::settings_palette(ui.visuals().dark_mode)
}

/// 指针按下当帧即为真（不等松开）；按下后移出再松开由 egui 点击语义取消。
pub fn press_down(response: &Response) -> bool {
    response.is_pointer_button_down_on()
}

/// 把 `rect` 以中心向外扩展到至少 `min` 见方（只扩热区，不改视觉与布局）。
pub fn expand_hit_rect(rect: egui::Rect, min: f32) -> egui::Rect {
    let size = rect.size();
    egui::Rect::from_center_size(rect.center(), vec2(size.x.max(min), size.y.max(min)))
}

/// 以中心为原点缩放绘制矩形（仅绘制层，不改布局矩形与命中几何）。
pub fn scaled_rect(rect: egui::Rect, factor: f32) -> egui::Rect {
    egui::Rect::from_center_size(rect.center(), rect.size() * factor)
}

/// 悬停 / 按压反馈过渡系数（0..=1）：从当前值平滑过渡，可打断。
pub fn feedback_t(ui: &Ui, id: egui::Id, target: bool) -> f32 {
    ui.ctx()
        .animate_bool_with_time(id, target, FEEDBACK_TRANSITION_SECONDS)
}

/// 以 `t`（0..=1）把 `color` 的透明度渐显出来，用于悬停 / 按压底色过渡。
pub fn fade_in_color(color: Color32, t: f32) -> Color32 {
    let alpha = (color.a() as f32 * t.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// 把颜色按比例压暗（按压态底色加深）。
pub fn darken(color: Color32, factor: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        (color.r() as f32 * factor).round() as u8,
        (color.g() as f32 * factor).round() as u8,
        (color.b() as f32 * factor).round() as u8,
        color.a(),
    )
}

/// 应用设置窗口的全局样式：字体层级、按钮/输入框/选中色。
pub fn apply_style(ui: &mut Ui, palette: &SettingsPalette) {
    let style = ui.style_mut();
    style.spacing.button_padding = vec2(12.0, 5.0);
    style.spacing.interact_size.y = 28.0;
    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.slider_width = 200.0;
    // 悬浮滚动条浮在内容右缘，会盖住贴齐行尾的开关；为它预留同宽的右侧留白。
    let scroll = &mut style.spacing.scroll;
    scroll.floating_allocated_width = scroll.bar_width + scroll.bar_inner_margin;
    style
        .text_styles
        .insert(egui::TextStyle::Heading, TextRole::PageTitle.font());
    style
        .text_styles
        .insert(egui::TextStyle::Body, TextRole::Body.font());
    style
        .text_styles
        .insert(egui::TextStyle::Button, TextRole::Secondary.font());
    style
        .text_styles
        .insert(egui::TextStyle::Small, TextRole::Secondary.font());

    let visuals = &mut style.visuals;
    visuals.selection.bg_fill = palette.accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, palette.on_accent);
    visuals.extreme_bg_color = palette.input_bg;
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(7);
        widget.bg_stroke = Stroke::NONE;
    }
    visuals.widgets.inactive.bg_fill = palette.button;
    visuals.widgets.inactive.weak_bg_fill = palette.button;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, palette.text);
    visuals.widgets.hovered.bg_fill = palette.button_hover;
    visuals.widgets.hovered.weak_bg_fill = palette.button_hover;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, palette.text);
    visuals.widgets.active.bg_fill = palette.button_hover;
    visuals.widgets.active.weak_bg_fill = palette.button_hover;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, palette.text);
    visuals.widgets.open.bg_fill = palette.button;
    visuals.widgets.open.weak_bg_fill = palette.button;
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, palette.text);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, palette.text_secondary);
}

/// 按可用宽度计算卡片网格列数：优先 3 列，窗口过窄时自动降列。
pub fn grid_columns(available: f32, min_cell: f32, gap: f32) -> usize {
    if min_cell <= 0.0 {
        return 1;
    }
    let fits = ((available + gap) / (min_cell + gap)).floor() as usize;
    fits.clamp(1, 3)
}

/// 页面内容卡片：圆角 10、内边距 16×12、条目间距 8；顶缘 1px 高光 + 卡片级柔和投影。
pub fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let palette = palette(ui);
    let inner = Frame::NONE
        .fill(palette.card)
        .corner_radius(theme::radius::CARD)
        .shadow(theme::shadow::card())
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui);
        });
    paint_edge_highlight(
        ui,
        inner.response.rect,
        theme::radius::CARD,
        palette.edge_highlight,
    );
    ui.add_space(10.0);
}

/// 浮层卡片：浮层表面 + 浮层圆角 + 浮层阴影 + 顶缘高光（右侧预览栏、预览卡使用）。
pub fn raised_card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let palette = palette(ui);
    let inner = Frame::NONE
        .fill(palette.surface_raised)
        .corner_radius(theme::radius::RAISED)
        .shadow(theme::shadow::float())
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui);
        });
    paint_edge_highlight(
        ui,
        inner.response.rect,
        theme::radius::RAISED,
        palette.edge_highlight,
    );
}

/// 在指定矩形里画彩色圆角方形图标容器（供自绘列表 / 预览缓存复用）。
pub fn paint_icon_badge(painter: &egui::Painter, rect: egui::Rect, glyph: &str, color: Color32) {
    painter.rect_filled(rect, CornerRadius::same(8), tint(color, 44));
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional((rect.height() * 0.48).max(10.0)),
        color,
    );
}

/// 状态胶囊：圆点 + 文案，底色为状态色低透明度铺底（预览卡、控制台状态用）。
pub fn status_pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), TextRole::Caption.font(), color);
    let width = galley.size().x + 28.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(10), tint(color, 36));
    ui.painter()
        .circle_filled(egui::pos2(rect.left() + 9.0, rect.center().y), 2.5, color);
    ui.painter().text(
        egui::pos2(rect.left() + 16.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        TextRole::Caption.font(),
        color,
    );
    response
}

/// 在圆角表面顶缘画 1px 高光：让不透明表面在深色下仍有材质层级。
pub fn paint_edge_highlight(ui: &Ui, rect: egui::Rect, radius: f32, color: Color32) {
    if color.a() == 0 || rect.width() <= 2.0 {
        return;
    }
    let inset = radius.max(0.0) + 2.0;
    let line = egui::Rect::from_min_max(
        egui::pos2(rect.left() + inset, rect.top() + 0.5),
        egui::pos2(rect.right() - inset, rect.top() + 1.5),
    );
    ui.painter().rect_filled(line, CornerRadius::same(0), color);
}

/// 卡片内的区块小标题。
pub fn section(ui: &mut Ui, title: &str) {
    let palette = palette(ui);
    ui.add_space(2.0);
    ui.label(theme::rich(TextRole::Secondary, title).color(palette.section));
    ui.add_space(0.0);
}

/// 弱化说明文字（11.5 灰）。
pub fn hint(ui: &mut Ui, text: &str) {
    let palette = palette(ui);
    ui.label(theme::rich(TextRole::Secondary, text).color(palette.hint));
}

/// 分类分组标题：分类图标 + 名称 + 说明小字（插件页与集市页共用，保证分组一致）。
pub fn category_header(ui: &mut Ui, category: PluginCategory, palette: &SettingsPalette) {
    ui.horizontal(|ui| {
        ui.label(
            theme::rich(
                TextRole::Secondary,
                CategoryIcon::from_category(category).glyph(),
            )
            .color(palette.hint),
        );
        ui.label(
            theme::rich(TextRole::Secondary, t(category.label_key()))
                .strong()
                .color(palette.section),
        );
    });
    let description = t(category.description_key());
    if !description.trim().is_empty() {
        ui.label(theme::rich(TextRole::Caption, description).color(palette.hint));
    }
    ui.add_space(4.0);
}

/// 行式设置项：左侧标题 + 说明（限宽换行），右侧开关控件贴齐行尾。
pub fn row(ui: &mut Ui, title: &str, description: &str, controls: impl FnOnce(&mut Ui)) {
    row_control(ui, title, description, SWITCH_WIDTH, controls);
}

/// 行式设置项（固定两行网格）：无说明时仍占说明行高度，保证同组预设行高一致。
pub fn row_control_grid(
    ui: &mut Ui,
    title: &str,
    description: &str,
    control_width: f32,
    controls: impl FnOnce(&mut Ui),
) {
    row_layout(ui, title, description, control_width, true, false, controls);
}

/// 行式设置项（控件区显式预留宽度）：左侧文字限宽换行，长说明不会顶开控件。
pub fn row_control(
    ui: &mut Ui,
    title: &str,
    description: &str,
    control_width: f32,
    controls: impl FnOnce(&mut Ui),
) {
    row_layout(
        ui,
        title,
        description,
        control_width,
        false,
        false,
        controls,
    );
}

/// 行式设置项（控件区贴右）：控件组整体靠右，调用方需按从右到左的顺序添加控件。
///
/// egui 没有「保序右对齐」的布局，右对齐只能靠 `right_to_left`，会反转添加顺序；
/// 因此仅用于明确知道顺序代价的行（如待办的到期时间、通知类型）。
pub fn row_control_right(
    ui: &mut Ui,
    title: &str,
    description: &str,
    control_width: f32,
    controls: impl FnOnce(&mut Ui),
) {
    row_layout(ui, title, description, control_width, false, true, controls);
}

/// 行式设置项的公共布局。
/// 1. 网格模式用占位说明行对齐同组预设。
/// 2. 普通模式保持原有紧凑布局。
/// 3. `right_align` 时控件区贴右（添加顺序即从右到左）。
fn row_layout(
    ui: &mut Ui,
    title: &str,
    description: &str,
    control_width: f32,
    grid: bool,
    right_align: bool,
    controls: impl FnOnce(&mut Ui),
) {
    let palette = palette(ui);
    let available = ui.available_width();
    let gap = ui.spacing().item_spacing.x;
    let control_width = control_width.clamp(0.0, (available - gap).max(0.0));
    let label_width = (available - control_width - gap).max(0.0);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(label_width, 0.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                // 左侧文字必须限宽换行：不换行的 label 会按文字实际宽度撑开子
                // Ui，把右侧控件区推出可用区，导致开关超出设置窗口右缘被裁剪。
                ui.set_max_width(label_width);
                ui.add(Label::new(theme::rich(TextRole::Body, title).color(palette.text)).wrap());
                if description.is_empty() {
                    if grid {
                        // 占位说明行高度用同一 role 的真实 galley 量出，与说明文字逐像素一致。
                        let line = egui::WidgetText::from(theme::rich(TextRole::Secondary, "测"))
                            .into_galley(
                                ui,
                                Some(egui::TextWrapMode::Wrap),
                                label_width,
                                egui::TextStyle::Body,
                            )
                            .size()
                            .y;
                        ui.allocate_space(vec2(0.0, line));
                    }
                } else {
                    ui.add(
                        Label::new(
                            theme::rich(TextRole::Secondary, description).color(palette.hint),
                        )
                        .wrap(),
                    );
                }
                // 子布局按实际内容收缩，显式撑到预设宽度才能把控件区推到行尾。
                ui.set_min_width(label_width);
            },
        );
        let control_layout = if right_align {
            Layout::right_to_left(Align::Center)
        } else {
            Layout::left_to_right(Align::Center)
        };
        ui.allocate_ui_with_layout(vec2(control_width, 0.0), control_layout, |ui| {
            // 子 Ui 宽度已由 allocate_ui_with_layout 固定；不能再 set_min_width，
            // 否则会抵消对齐，把右缘多撑出一个控件宽。
            controls(ui);
        });
    });
}

/// 细横线分隔（卡片内章节之间使用）。
pub fn divider(ui: &mut Ui) {
    let palette = palette(ui);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::ZERO, palette.border);
}

/// 进度条：底色轨道 + 按比例填充，用于下载进度展示。
pub fn progress_bar(ui: &mut Ui, fraction: f32, color: Color32, height: f32) {
    let palette = palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().rect_filled(
        rect,
        CornerRadius::same((height / 2.0) as u8),
        palette.border,
    );
    let fill_width = (rect.width() * fraction.clamp(0.0, 1.0)).max(height);
    let fill_rect = egui::Rect::from_min_size(rect.min, vec2(fill_width, rect.height()));
    ui.painter()
        .rect_filled(fill_rect, CornerRadius::same((height / 2.0) as u8), color);
}

/// 自绘开关：34×20 胶囊，滑块用标准弹簧（临界阻尼）过渡；减少动效档位直接到位。
pub fn switch(ui: &mut Ui, value: &mut bool) -> Response {
    let palette = palette(ui);
    let enabled = ui.is_enabled();
    let (rect, mut response) = ui.allocate_exact_size(vec2(SWITCH_WIDTH, 20.0), Sense::click());
    if response.clicked() && enabled {
        *value = !*value;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let spring_id = response.id.with("switch-spring");
        let target = if *value { 1.0 } else { 0.0 };
        let mut spring = ui
            .data(|data| data.get_temp::<Spring>(spring_id))
            .unwrap_or_else(|| Spring::preset(target, MotionPreset::Standard));
        spring.target = target;
        if motion::reduced(ui.ctx()) {
            spring.pos = target;
            spring.vel = 0.0;
        } else {
            spring.step(ui.input(|input| input.stable_dt).min(0.1));
            if !spring.settled(1.0) {
                ui.ctx().request_repaint();
            }
        }
        ui.data_mut(|data| data.insert_temp(spring_id, spring));
        // 临界阻尼不过冲；clamp 防御数值误差与阻尼变化。
        let t = spring.pos.clamp(0.0, 1.0);
        let off = if enabled {
            palette.switch_off
        } else {
            palette.switch_off.gamma_multiply(0.6)
        };
        let on = if enabled {
            palette.accent
        } else {
            palette.accent.gamma_multiply(0.5)
        };
        let pressed = enabled && press_down(&response);
        let paint = if pressed {
            scaled_rect(rect, 0.96)
        } else {
            rect
        };
        ui.painter()
            .rect_filled(paint, CornerRadius::same(10), lerp_color(off, on, t));
        let knob_x = egui::lerp((paint.left() + 10.0)..=(paint.right() - 10.0), t);
        ui.painter()
            .circle_filled(egui::pos2(knob_x, paint.center().y), 7.0, Color32::WHITE);
    }
    if enabled {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    response
}

/// 无边框图标按钮：私用区字形 + 悬停提示（图标按钮的可发现性靠 tooltip）。
///
/// 视觉尺寸可小于 24px，命中区用交互矩形补足到至少 24×24；按下当帧即缩放并加深。
pub fn icon_button(ui: &mut Ui, glyph: char, tooltip: &str, color: Color32, size: f32) -> Response {
    let (id, rect) = ui.allocate_space(vec2(size, size));
    let response = ui.interact(expand_hit_rect(rect, MIN_HIT_TARGET), id, Sense::click());
    let pressed = press_down(&response);
    if ui.is_rect_visible(rect) {
        let hover_t = feedback_t(ui, id.with("hover"), response.hovered());
        let hover_bg = ui.visuals().widgets.hovered.bg_fill;
        let bg = if pressed {
            darken(hover_bg, 0.86)
        } else {
            fade_in_color(hover_bg, hover_t)
        };
        if bg.a() > 0 {
            ui.painter().rect_filled(rect, 4.0, bg);
        }
        let paint_rect = if pressed {
            scaled_rect(rect, 0.94)
        } else {
            rect
        };
        let glyph_color = if pressed { darken(color, 0.82) } else { color };
        let glyph_size = (size * 0.72).clamp(10.0, 16.0) * if pressed { 0.94 } else { 1.0 };
        ui.painter().text(
            paint_rect.center(),
            Align2::CENTER_CENTER,
            glyph.to_string(),
            theme::icon_font(glyph_size),
            glyph_color,
        );
    }
    response
        .on_hover_text(tooltip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 按住才生效的图标按钮：按下期间 `held` 为真，松开即恢复。
///
/// 用于「显示密码」这类临时可见性：长按查看明文，松手自动回到掩码态，
/// 不额外占用一个切换状态，也避免忘记关闭导致密码常驻可见。
pub fn hold_icon_button(
    ui: &mut Ui,
    glyph: char,
    tooltip: &str,
    color: Color32,
    size: f32,
) -> bool {
    let (id, rect) = ui.allocate_space(vec2(size, size));
    let response = ui.interact(expand_hit_rect(rect, MIN_HIT_TARGET), id, Sense::click());
    let held = response.is_pointer_button_down_on();
    if ui.is_rect_visible(rect) {
        let hover_t = feedback_t(ui, id.with("hover"), response.hovered());
        let hover_bg = ui.visuals().widgets.hovered.bg_fill;
        let bg = if held {
            darken(hover_bg, 0.86)
        } else {
            fade_in_color(hover_bg, hover_t)
        };
        if bg.a() > 0 {
            ui.painter().rect_filled(rect, 4.0, bg);
        }
        let paint_rect = if held { scaled_rect(rect, 0.94) } else { rect };
        let glyph_color = if held { darken(color, 0.82) } else { color };
        let glyph_size = (size * 0.72).clamp(10.0, 16.0) * if held { 0.94 } else { 1.0 };
        ui.painter().text(
            paint_rect.center(),
            Align2::CENTER_CENTER,
            glyph.to_string(),
            theme::icon_font(glyph_size),
            glyph_color,
        );
    }
    response
        .on_hover_text(tooltip)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    held
}

/// 拖拽排序手柄：竖直把手，按住拖动调整所在行顺序；命中区补足到 24×24。
pub fn drag_handle(ui: &mut Ui, tooltip: &str) -> Response {
    let palette = palette(ui);
    let (id, rect) = ui.allocate_space(vec2(18.0, 18.0));
    let response = ui.interact(expand_hit_rect(rect, MIN_HIT_TARGET), id, Sense::drag());
    let pressed = response.is_pointer_button_down_on() || response.dragged();
    if ui.is_rect_visible(rect) {
        let hover_t = feedback_t(ui, id.with("hover"), response.hovered() && !pressed);
        let hover_bg = ui.visuals().widgets.hovered.bg_fill;
        let bg = if pressed {
            darken(hover_bg, 0.86)
        } else {
            fade_in_color(hover_bg, hover_t)
        };
        if bg.a() > 0 {
            ui.painter().rect_filled(rect, 4.0, bg);
        }
        let paint_rect = if pressed {
            scaled_rect(rect, 0.96)
        } else {
            rect
        };
        ui.painter().text(
            paint_rect.center(),
            Align2::CENTER_CENTER,
            crate::ui::icons::DRAG_HANDLE_GLYPH.to_string(),
            theme::icon_font(if pressed { 11.5 } else { 12.0 }),
            palette.hint,
        );
    }
    response
        .on_hover_text(tooltip)
        .on_hover_cursor(egui::CursorIcon::Grab)
}

fn lerp_color(from: Color32, to: Color32, t: f32) -> Color32 {
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        mix(from.r(), to.r()),
        mix(from.g(), to.g()),
        mix(from.b(), to.b()),
        mix(from.a(), to.a()),
    )
}

/// 分段控件：少量多选一；选中指示块用标准弹簧在选项间滑动（可打断），返回是否发生变化。
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &'static str)],
    item_w: f32,
) -> bool {
    let palette = palette(ui);
    let mut changed = false;
    if options.is_empty() {
        return false;
    }
    const GAP: f32 = 2.0;
    let step = item_w + GAP;
    let selected = options
        .iter()
        .position(|(option, _)| *option == *value)
        .unwrap_or(0);
    // 弹簧键取调用方 Ui 的 id：跨帧稳定，测试可直接读取。
    let spring_id = segmented_spring_key(ui);
    Frame::NONE
        .fill(palette.input_bg)
        .corner_radius(8.0)
        .inner_margin(Margin::symmetric(3, 3))
        .show(ui, |ui| {
            let origin = ui.cursor().min;
            let mut spring = ui
                .data(|data| data.get_temp::<Spring>(spring_id))
                .unwrap_or_else(|| Spring::preset(selected as f32, MotionPreset::Standard));
            spring.target = selected as f32;
            let reduced = motion::reduced(ui.ctx());
            if reduced {
                spring.pos = spring.target;
                spring.vel = 0.0;
            } else {
                spring.step(ui.input(|input| input.stable_dt).min(0.1));
                if !spring.settled(1.0) {
                    ui.ctx().request_repaint();
                }
            }
            ui.data_mut(|data| data.insert_temp(spring_id, spring));
            let pos = if reduced { selected as f32 } else { spring.pos };
            // 指示块先画在选项文字下方；首尾之外钳制，避免越出轨道。
            let hi = (options.len() - 1) as f32;
            let ind_rect = egui::Rect::from_min_size(
                origin + vec2(pos.clamp(0.0, hi) * step, 0.0),
                vec2(item_w, 26.0),
            );
            ui.painter()
                .rect_filled(ind_rect, CornerRadius::same(6), palette.nav_selected);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for (option, label) in options {
                    let is_selected = *value == *option;
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(item_w, 26.0), Sense::click());
                    if !is_selected {
                        let pressed = press_down(&response);
                        let hover_t =
                            feedback_t(ui, response.id.with("seg-hover"), response.hovered());
                        let hover_bg = if pressed {
                            darken(palette.nav_hover, 0.88)
                        } else {
                            palette.nav_hover
                        };
                        let fill = fade_in_color(hover_bg, if pressed { 1.0 } else { hover_t });
                        if fill.a() > 0 {
                            ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
                        }
                    }
                    let color = if is_selected {
                        palette.text
                    } else {
                        palette.text_secondary
                    };
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        label,
                        TextRole::Secondary.font(),
                        color,
                    );
                    if response.clicked() && !is_selected {
                        *value = *option;
                        changed = true;
                    }
                    response.on_hover_cursor(egui::CursorIcon::PointingHand);
                }
            });
        });
    changed
}

/// 分段控件指示块弹簧的临时数据键（由调用方 Ui 的 id 派生）。
pub fn segmented_spring_key(ui: &Ui) -> egui::Id {
    ui.id().with("segmented-indicator-spring")
}

/// 强调按钮（主操作）。
pub fn primary_button(ui: &mut Ui, text: &str) -> Response {
    primary_button_enabled(ui, text, true)
}

/// 强调按钮的可禁用版本：验证进行中禁用点击并弱化配色；按下缩放 0.97 并加深。
pub fn primary_button_enabled(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let palette = palette(ui);
    let (fill, text_color) = if enabled {
        (palette.accent, palette.on_accent)
    } else {
        (
            palette.accent.gamma_multiply(0.4),
            palette.on_accent.gamma_multiply(0.7),
        )
    };
    let (hover, pressed_fill) = if enabled {
        (darken(fill, 0.92), darken(fill, 0.84))
    } else {
        (fill, fill)
    };
    text_button(ui, text, fill, hover, pressed_fill, text_color, enabled)
}

/// 危险操作按钮（红字、常规底色）；按下缩放 0.97 并加深底色。
pub fn danger_button(ui: &mut Ui, text: &str) -> Response {
    let palette = palette(ui);
    text_button(
        ui,
        text,
        palette.button,
        palette.button_hover,
        darken(palette.button_hover, 0.88),
        palette.danger,
        true,
    )
}

/// 实心危险按钮（红底白字，生产确认等破坏性操作的主按钮）。
pub fn danger_filled_button(ui: &mut Ui, text: &str) -> Response {
    let palette = palette(ui);
    solid_button(
        ui,
        text,
        palette.danger,
        darken(palette.danger, 0.92),
        darken(palette.danger, 0.84),
        Color32::WHITE,
        false,
    )
}

/// 幽灵按钮（透明底 + 细描边 + 正文色，取消类操作）。
pub fn ghost_button(ui: &mut Ui, text: &str) -> Response {
    let palette = palette(ui);
    solid_button(
        ui,
        text,
        Color32::TRANSPARENT,
        palette.nav_hover,
        darken(palette.nav_hover, 0.88),
        palette.text,
        true,
    )
}

/// 自绘实心 / 描边按钮：高 32、圆角 8，按下缩放 0.97 并加深底色。
fn solid_button(
    ui: &mut Ui,
    text: &str,
    fill: Color32,
    hover_fill: Color32,
    pressed_fill: Color32,
    text_color: Color32,
    outlined: bool,
) -> Response {
    let palette = palette(ui);
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), TextRole::Secondary.font(), text_color);
    let width = (galley.size().x + 28.0).max(76.0);
    let (id, rect) = ui.allocate_space(vec2(width, 32.0));
    let response = ui.interact(rect, id, Sense::click());
    let pressed = press_down(&response);
    if ui.is_rect_visible(rect) {
        let hover_t = feedback_t(ui, id.with("hover"), response.hovered());
        let bg = if pressed {
            pressed_fill
        } else {
            lerp_color(fill, hover_fill, hover_t)
        };
        let paint_rect = if pressed {
            scaled_rect(rect, 0.97)
        } else {
            rect
        };
        let stroke = if outlined {
            Stroke::new(1.0_f32, palette.border)
        } else {
            Stroke::NONE
        };
        ui.painter().rect(
            paint_rect,
            CornerRadius::same(theme::radius::CONTROL as u8),
            bg,
            stroke,
            StrokeKind::Inside,
        );
        ui.painter().text(
            paint_rect.center(),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(if pressed { 12.0 * 0.97 } else { 12.0 }),
            text_color,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 自绘文字按钮：固定 12pt 字号与 7 圆角，pointer-down 当帧缩放并加深底色。
fn text_button(
    ui: &mut Ui,
    text: &str,
    fill: Color32,
    hover_fill: Color32,
    pressed_fill: Color32,
    text_color: Color32,
    enabled: bool,
) -> Response {
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), TextRole::Secondary.font(), text_color);
    let padding = ui.spacing().button_padding;
    let size = vec2(
        galley.size().x + padding.x * 2.0,
        (galley.size().y + padding.y * 2.0).max(28.0),
    );
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (id, rect) = ui.allocate_space(size);
    let response = ui.interact(rect, id, sense);
    let pressed = enabled && press_down(&response);
    if ui.is_rect_visible(rect) {
        let hover_t = if enabled {
            feedback_t(ui, id.with("hover"), response.hovered())
        } else {
            0.0
        };
        let bg = if pressed {
            pressed_fill
        } else {
            lerp_color(fill, hover_fill, hover_t)
        };
        let paint_rect = if pressed {
            scaled_rect(rect, 0.97)
        } else {
            rect
        };
        ui.painter()
            .rect_filled(paint_rect, CornerRadius::same(7), bg);
        ui.painter().text(
            paint_rect.center(),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(if pressed { 12.0 * 0.97 } else { 12.0 }),
            text_color,
        );
    }
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

/// 状态芯片。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipTone {
    On,
    Off,
    Warn,
}

pub fn chip(ui: &mut Ui, text: &str, tone: ChipTone) -> Response {
    let palette = palette(ui);
    let (fg, alpha) = match tone {
        ChipTone::On => (palette.success, 36),
        ChipTone::Off => (palette.hint, 28),
        ChipTone::Warn => (palette.warning, 40),
    };
    let bg = tint(fg, alpha);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), TextRole::Caption.font(), fg);
    let size = vec2(galley.size().x + 16.0, 20.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(10), bg);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        TextRole::Caption.font(),
        fg,
    );
    response
}

/// 把前景色按固定透明度铺成背景。
pub fn tint(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// 数值滑杆：拖动时用临时草稿保持移动，松手（或键盘/点击改值）后才返回新值。
///
/// 鼠标悬停时滚轮按 `step` 增减并立即提交；滚轮增量会被消费，避免页面同时滚动。
/// 返回 `Some` 表示调用方应落盘并应用；拖动过程中的每一帧不写文件，避免
/// 高频原子写拖慢界面。
pub fn slider_u8(
    ui: &mut Ui,
    id_salt: &str,
    value: u8,
    range: std::ops::RangeInclusive<u8>,
    step: u8,
    suffix: &str,
) -> Option<u8> {
    let id = ui.id().with(id_salt);
    let step = step.max(1);
    let mut draft = ui.data_mut(|data| data.get_temp::<u8>(id)).unwrap_or(value);
    let response = ui.add(
        egui::Slider::new(&mut draft, range.clone())
            .step_by(step as f64)
            .suffix(suffix),
    );
    let wheel = take_wheel_delta_y(ui, &response);
    if wheel != 0.0 {
        let delta = if wheel > 0.0 {
            i64::from(step)
        } else {
            -i64::from(step)
        };
        let next = (i64::from(draft) + delta)
            .clamp(i64::from(*range.start()), i64::from(*range.end())) as u8;
        if next != draft {
            draft = next;
            ui.data_mut(|data| data.remove_temp::<u8>(id));
            return Some(draft);
        }
    }
    if response.drag_stopped() || (response.changed() && !response.dragged()) {
        ui.data_mut(|data| data.remove_temp::<u8>(id));
        Some(draft)
    } else {
        if response.changed() {
            ui.data_mut(|data| data.insert_temp(id, draft));
        }
        None
    }
}

/// 行式滑杆：左侧标题 + 说明，右侧滑杆（左右布局，替代原「标题在上、滑杆在下」）。
#[allow(clippy::too_many_arguments)]
pub fn slider_row(
    ui: &mut Ui,
    title: &str,
    description: &str,
    id_salt: &str,
    value: u8,
    range: std::ops::RangeInclusive<u8>,
    step: u8,
    suffix: &str,
    control_width: f32,
) -> Option<u8> {
    let mut updated = None;
    row_control(ui, title, description, control_width, |ui| {
        updated = slider_u8(ui, id_salt, value, range, step, suffix);
    });
    updated
}

/// 悬停时读取并消费垂直滚轮增量（向上为正）。
///
/// 仅在 `response.hovered()` 时生效；读取后清零输入，使外层 `ScrollArea`
/// 不再把同一次滚轮换成页面滚动。
pub fn take_wheel_delta_y(ui: &Ui, response: &Response) -> f32 {
    if !response.hovered() {
        return 0.0;
    }
    let delta = ui.input(|input| input.smooth_scroll_delta.y);
    if delta == 0.0 {
        return 0.0;
    }
    ui.input_mut(|input| {
        input.smooth_scroll_delta.y = 0.0;
        input.raw_scroll_delta.y = 0.0;
    });
    delta
}

/// 悬停滚轮按 `step` 调整浮点值；返回新值（未变化为 `None`）。
pub fn wheel_adjust_f64(
    ui: &Ui,
    response: &Response,
    value: f64,
    step: f64,
    min: f64,
    max: f64,
) -> Option<f64> {
    let wheel = take_wheel_delta_y(ui, response);
    if wheel == 0.0 {
        return None;
    }
    let next = (value + if wheel > 0.0 { step } else { -step }).clamp(min, max);
    (next != value).then_some(next)
}

/// 文本编辑器：输入时只保留草稿，失焦/回车后才返回新值。
pub fn text_editor(
    ui: &mut Ui,
    id_salt: &str,
    value: &str,
    hint: &str,
    width: f32,
) -> Option<String> {
    let id = ui.id().with(id_salt);
    let mut draft = ui
        .data_mut(|data| data.get_temp::<String>(id))
        .unwrap_or_else(|| value.to_owned());
    let response = ui.add(
        egui::TextEdit::singleline(&mut draft)
            .hint_text(hint)
            .desired_width(width),
    );

    if response.lost_focus() {
        ui.data_mut(|data| data.remove_temp::<String>(id));
        (draft != value).then_some(draft)
    } else {
        if response.changed() {
            ui.data_mut(|data| data.insert_temp(id, draft));
        }
        None
    }
}

/// 表格头单元格（弱化小字加粗）。
pub fn header_cell(ui: &mut Ui, text: &str) {
    let palette = palette(ui);
    ui.label(theme::rich(TextRole::Secondary, text).color(palette.hint));
}

/// 顶部中间悬浮状态提示条（成功/失败）：叠在内容区上缘，由应用层计时自动消失。
///
/// 放在顶部而非底部：底部提示常被弹窗下缘、任务栏或长列表遮挡，顶部更易被看到。
pub fn paint_status_banner(ui: &Ui, text: &str, is_error: bool) {
    let palette = palette(ui);
    let (fg, alpha) = if is_error {
        (palette.danger, 40)
    } else {
        (palette.success, 36)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), TextRole::Secondary.font(), fg);
    let galley_size = galley.size();
    let content = ui.max_rect();
    // 1. 居中于当前 Ui 的中线（设置页传入的是中央内容面板，不是整个窗口）。
    let center_x = content.min.x + content.width() / 2.0;
    // 2. 宽度超出当前 Ui 可用宽度时收缩，保证不越过右缘。
    let max_width = (content.width() - 2.0 * ui.spacing().item_spacing.x).max(1.0);
    let width = (galley_size.x + 24.0).min(max_width);
    let size = vec2(width, galley_size.y + 14.0);
    // 3. 顶部下移一点，避免与页标题贴死。
    let rect = egui::Rect::from_min_size(
        egui::pos2(center_x - size.x / 2.0, content.top() + 10.0),
        size,
    );
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(8),
        tint(fg, alpha),
        Stroke::new(1.0_f32, tint(fg, 90)),
        StrokeKind::Inside,
    );
    painter.galley(rect.center() - galley.size() / 2.0, galley, fg);
}

/// 圆角矩形描边工具：给自绘容器补边框。
pub fn stroke_rect(ui: &Ui, rect: egui::Rect, radius: u8, stroke: Stroke) {
    ui.painter()
        .rect_stroke(rect, CornerRadius::same(radius), stroke, StrokeKind::Inside);
}

// ---------------------------------------------------------------------------
// 模态弹窗：遮罩 + 缩放淡入淡出（ADR-0041、ADR-0042）
// ---------------------------------------------------------------------------

/// 弹窗打开动画时长（秒）：遮罩淡入 + 0.97→1.0 缩放淡入。
pub const MODAL_OPEN_SECONDS: f32 = 0.16;
/// 弹窗关闭退场动画时长（秒）：同路径反向，120–150ms。
pub const MODAL_CLOSE_SECONDS: f32 = 0.13;
/// 减少动效下的弹窗淡入淡出时长（秒，≤120ms）。
pub const MODAL_REDUCED_SECONDS: f32 = 0.12;
/// 弹窗打开动画的起始缩放。
pub const MODAL_OPEN_SCALE: f32 = 0.97;

/// 弹窗退场结束后调用方要执行的意图。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModalCloseKind {
    #[default]
    Cancel,
    Confirm,
}

/// 模态弹窗进退场状态：`progress` 0（完全退场）..1（完全进场）。
#[derive(Clone, Copy, Debug, Default)]
struct ModalState {
    progress: f32,
    closing: bool,
    close_kind: ModalCloseKind,
    /// 触发控件中心（缩放锚点方位）；缺省按屏幕中心。
    anchor: Option<egui::Pos2>,
}

/// 当帧弹窗动画快照。
#[derive(Clone, Copy, Debug)]
pub struct ModalAnimation {
    /// 正在播放退场动画（内容不应再响应操作）。
    pub closing: bool,
    /// 退场动画已播完：调用方应移除弹窗状态并执行 `close_kind` 对应动作。
    pub finished: bool,
    pub close_kind: ModalCloseKind,
    /// 遮罩与内容的共同不透明度（0..1）。
    pub opacity: f32,
    /// 内容缩放（减少动效恒为 1.0）。
    pub scale: f32,
    /// 触发控件中心（缩放锚点方位）。
    pub anchor: Option<egui::Pos2>,
}

fn modal_state_key(modal_id: egui::Id) -> egui::Id {
    modal_id.with("modal-transition")
}

fn modal_ease(progress: f32) -> f32 {
    let t = progress.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t)
}

/// 预置打开动画：在触发弹窗的交互点调用，让弹窗首次露面从 0 起步。
///
/// 已有状态（已在打开或退场）时不重置，避免重复触发造成闪动。
pub fn prepare_modal_open(ctx: &egui::Context, modal_id: egui::Id, anchor: Option<egui::Pos2>) {
    let key = modal_state_key(modal_id);
    let exists = ctx.data(|data| data.get_temp::<ModalState>(key)).is_some();
    if !exists {
        ctx.data_mut(|data| {
            data.insert_temp(
                key,
                ModalState {
                    progress: 0.0,
                    closing: false,
                    close_kind: ModalCloseKind::Cancel,
                    anchor,
                },
            );
        });
    }
}

/// 请求关闭弹窗：开始退场动画；退场结束由 [`modal_animation`] 报告 `finished`。
///
/// 退场途中再次请求不改变首次的关闭意图。
pub fn request_modal_close(ctx: &egui::Context, modal_id: egui::Id, kind: ModalCloseKind) {
    let key = modal_state_key(modal_id);
    let mut state = ctx
        .data(|data| data.get_temp::<ModalState>(key))
        .unwrap_or(ModalState {
            progress: 1.0,
            closing: false,
            close_kind: kind,
            anchor: None,
        });
    if !state.closing {
        state.closing = true;
        state.close_kind = kind;
        ctx.data_mut(|data| data.insert_temp(key, state));
    }
}

/// 推进弹窗进退场动画并返回当帧快照。
///
/// 从未记录过状态（直接以打开态渲染、无头首帧）时按终态呈现，保证首帧几何确定；
/// 正常打开的弹窗由触发点先调 [`prepare_modal_open`] 从 0 起步。
/// 减少动效仅做 ≤120ms 交叉淡化：无缩放、无位移。
pub fn modal_animation(ctx: &egui::Context, modal_id: egui::Id, reduced: bool) -> ModalAnimation {
    let key = modal_state_key(modal_id);
    let dt = ctx.input(|input| input.stable_dt).clamp(0.0, 0.1);
    let stored = ctx.data(|data| data.get_temp::<ModalState>(key));
    let was_absent = stored.is_none();
    let mut state = stored.unwrap_or(ModalState {
        progress: 1.0,
        closing: false,
        close_kind: ModalCloseKind::Cancel,
        anchor: None,
    });
    if state.closing {
        let seconds = if reduced {
            MODAL_REDUCED_SECONDS
        } else {
            MODAL_CLOSE_SECONDS
        };
        state.progress = (state.progress - dt / seconds).max(0.0);
        if state.progress <= 0.0 {
            ctx.data_mut(|data| data.remove_temp::<ModalState>(key));
            return ModalAnimation {
                closing: true,
                finished: true,
                close_kind: state.close_kind,
                opacity: 0.0,
                scale: 1.0,
                anchor: state.anchor,
            };
        }
        ctx.request_repaint();
    } else if state.progress < 1.0 {
        let seconds = if reduced {
            MODAL_REDUCED_SECONDS
        } else {
            MODAL_OPEN_SECONDS
        };
        state.progress = (state.progress + dt / seconds).min(1.0);
        ctx.request_repaint();
    }
    // 无状态时的终态默认值不落盘：让触发点的 `prepare_modal_open` 随时能把首次打开从 0 起步。
    if !(was_absent && !state.closing && state.progress >= 1.0) {
        ctx.data_mut(|data| data.insert_temp(key, state));
    }
    let eased = modal_ease(state.progress);
    ModalAnimation {
        closing: state.closing,
        finished: false,
        close_kind: state.close_kind,
        opacity: eased,
        scale: if reduced {
            1.0
        } else {
            MODAL_OPEN_SCALE + (1.0 - MODAL_OPEN_SCALE) * eased
        },
        anchor: state.anchor,
    }
}

fn scaled_alpha(color: Color32, factor: f32) -> Color32 {
    let [r, g, b, a] = color.to_array();
    Color32::from_rgba_unmultiplied(r, g, b, (a as f32 * factor.clamp(0.0, 1.0)).round() as u8)
}

/// 以模态弹窗展示内容：遮罩用 `palette.scrim` 随 `anim.opacity` 淡入淡出，
/// 弹窗卡使用最高表面层级 `palette.surface_raised` + 顶缘高光，并以触发控件方位为锚点
/// 做 `anim.scale` 缩放淡入（视觉变换，不影响输入命中）。
///
/// 点击遮罩不关闭；仅当本弹窗是最顶层模态且没有弹出层打开时，按 Esc 自动发起取消退场。
pub fn modal_show<R>(
    ctx: &egui::Context,
    modal_id: egui::Id,
    anim: &ModalAnimation,
    palette: &SettingsPalette,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let backdrop = scaled_alpha(palette.scrim, anim.opacity);
    let mut escape = false;
    // 关闭 Area 自带淡入：进退场完全由 `modal_animation` 统一驱动（含减少动效降级）。
    let area = egui::Modal::default_area(modal_id).fade_in(false);
    let response = egui::Modal::new(modal_id)
        .area(area)
        .backdrop_color(backdrop)
        .frame(Frame::NONE)
        .show(ctx, |ui| {
            let pivot = anim.anchor.unwrap_or_else(|| ctx.screen_rect().center());
            let transform =
                egui::emath::TSTransform::new(pivot.to_vec2() * (1.0 - anim.scale), anim.scale);
            ui.with_visual_transform(transform, |ui| {
                ui.set_opacity(anim.opacity);
                apply_style(ui, palette);
                let card = Frame::NONE
                    .fill(palette.surface_raised)
                    .stroke(Stroke::new(1.0_f32, palette.edge_highlight))
                    .corner_radius(12.0)
                    .shadow(theme::shadow::modal())
                    .inner_margin(Margin::same(16))
                    .show(ui, add_contents);
                paint_edge_highlight(ui, card.response.rect, 12.0, palette.edge_highlight);
                card.inner
            })
            .inner
        });
    if response.is_top_modal && !response.any_popup_open && !anim.closing {
        escape = ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    }
    if escape {
        request_modal_close(ctx, modal_id, ModalCloseKind::Cancel);
    }
    response.inner
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 复刻真实设置窗口结构：长标题/说明不得把右侧控件顶出内容区右缘。
    #[test]
    fn long_text_never_pushes_controls_past_content_edge() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let long_title = "嵌入任务栏（Win11 实验性功能，需要系统支持）";
        let long_description = "把迷你条放进 Win11 任务栏「小组件与开始按钮之间」的空白区，自动跟随任务栏显隐、位置与 DPI；失败时回退悬浮。";
        for width in [720.0, 880.0, 1200.0, 1600.0] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    vec2(width, 620.0),
                )),
                ..Default::default()
            };
            let mut switch_right = 0.0;
            let mut central_right = 0.0;
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let pal = palette(ui);
                    apply_style(ui, &pal);
                    egui::SidePanel::left("settings-nav")
                        .resizable(false)
                        .exact_width(180.0)
                        .frame(Frame::NONE.fill(pal.sidebar))
                        .show_inside(ui, |_ui| {});
                    egui::CentralPanel::default()
                        .frame(Frame::NONE.fill(pal.body).inner_margin(Margin {
                            left: 22,
                            right: 16,
                            top: 16,
                            bottom: 16,
                        }))
                        .show_inside(ui, |ui| {
                            central_right = ui.max_rect().right();
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    card(ui, |ui| {
                                        row(ui, long_title, long_description, |ui| {
                                            switch_right = switch(ui, &mut false).rect.right();
                                        });
                                    });
                                });
                        });
                });
            });
            assert!(
                switch_right <= central_right + 0.5,
                "width={width} 开关右缘 {switch_right} 超出内容区右缘 {central_right}"
            );
        }
    }

    #[test]
    fn color_lerp_hits_both_ends() {
        let a = Color32::from_rgb(0, 0, 0);
        let b = Color32::from_rgb(255, 100, 10);
        assert_eq!(lerp_color(a, b, 0.0), a);
        assert_eq!(lerp_color(a, b, 1.0), b);
    }

    /// 有说明与无说明的预设行必须使用同一网格高度与控件纵向位置。
    fn measure_grid_row(description: &str) -> (f32, f32) {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                vec2(600.0, 400.0),
            )),
            ..Default::default()
        };
        let mut row_height = 0.0;
        let mut control_top = 0.0;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                apply_style(ui, &palette(ui));
                let top = ui.cursor().top();
                let mut control = None;
                row_control_grid(ui, "复制成功", description, 270.0, |ui| {
                    control = Some(switch(ui, &mut false).rect);
                });
                row_height = ui.min_rect().bottom() - top;
                control_top = control.expect("控件矩形").top() - top;
            });
        });
        (row_height, control_top)
    }

    #[test]
    fn preset_rows_align_with_and_without_description() {
        let with_description = measure_grid_row("切换后的状态提示");
        let without_description = measure_grid_row("");
        assert_eq!(
            with_description.0, without_description.0,
            "有说明与无说明的预设行高应一致"
        );
        assert_eq!(
            with_description.1, without_description.1,
            "有说明与无说明的预设控件纵向位置应一致"
        );
    }

    /// 通用设置行的开关必须贴齐可用区最右，不同说明长度都不应改变右边缘。
    fn measure_switch_row(description: &str) -> (f32, f32) {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                vec2(600.0, 400.0),
            )),
            ..Default::default()
        };
        let mut row_right = 0.0;
        let mut switch_right = 0.0;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                apply_style(ui, &palette(ui));
                row_right = ui.cursor().left() + ui.available_width();
                row(ui, "复制成功", description, |ui| {
                    switch_right = switch(ui, &mut false).rect.right();
                });
            });
        });
        (row_right, switch_right)
    }

    #[test]
    fn switch_rows_hug_right_edge_regardless_of_description() {
        for description in ["切换后的状态提示", ""] {
            let (row_right, switch_right) = measure_switch_row(description);
            assert!(
                switch_right >= row_right - 0.5,
                "说明为 {description:?} 时开关右边缘 {switch_right} 未贴齐行尾 {row_right}"
            );
        }
    }

    /// 带输入框的预设行：开关在输入框右侧仍须贴齐行尾。
    #[test]
    fn grid_row_switch_follows_text_input_to_right_edge() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                vec2(600.0, 400.0),
            )),
            ..Default::default()
        };
        let mut row_right = 0.0;
        let mut switch_right = 0.0;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                apply_style(ui, &palette(ui));
                row_right = ui.cursor().left() + ui.available_width();
                row_control_grid(ui, "复制成功", "", 262.0, |ui| {
                    text_editor(ui, "preset-text", "已复制", "", 220.0);
                    switch_right = switch(ui, &mut false).rect.right();
                });
            });
        });
        assert!(
            switch_right >= row_right - 0.5,
            "预设行开关右边缘 {switch_right} 未贴齐行尾 {row_right}"
        );
    }

    /// 贴右行：控件组整体靠右；`right_to_left` 下添加顺序即从右到左，
    /// 调用方按反序添加即可得到从左到右的正确视觉顺序。
    #[test]
    fn right_aligned_control_group_hugs_right_edge() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                vec2(600.0, 400.0),
            )),
            ..Default::default()
        };
        let mut row_right = 0.0;
        let mut lefts = Vec::new();
        let mut right_edge: f32 = 0.0;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                apply_style(ui, &palette(ui));
                row_right = ui.cursor().left() + ui.available_width();
                row_control_right(ui, "到期时间", "", 430.0, |ui| {
                    // 反序添加：最右是「分」，最左是「年」。
                    for unit in ["分", "时", "日", "月", "年"] {
                        let rect = ui
                            .add(egui::DragValue::new(&mut 2026u16).suffix(format!(" {unit}")))
                            .rect;
                        lefts.push(rect.left());
                        right_edge = right_edge.max(rect.right());
                    }
                });
            });
        });
        assert!(
            right_edge >= row_right - 0.5,
            "控件组右缘 {right_edge} 未贴齐行尾 {row_right}"
        );
        for pair in lefts.windows(2) {
            assert!(
                pair[0] > pair[1],
                "right_to_left 添加应使左缘递减：{lefts:?}"
            );
        }
    }

    /// 滚动条预留区必须覆盖浮条宽度，否则行尾开关会被浮条盖住。
    #[test]
    fn floating_scroll_bar_reserves_gutter_for_row_controls() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let mut reserved = 0.0;
        let mut bar = 0.0;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                apply_style(ui, &palette(ui));
                let scroll = ui.style().spacing.scroll;
                reserved = scroll.floating_allocated_width;
                bar = scroll.bar_width;
            });
        });
        assert!(
            reserved >= bar,
            "浮条预留宽度 {reserved} 应不小于条宽 {bar}"
        );
    }

    #[test]
    fn tints_keep_rgb_and_apply_alpha() {
        let color = Color32::from_rgb(10, 132, 255);
        let tinted = tint(color, 36);
        let [r, g, b, a] = tinted.to_srgba_unmultiplied();
        // Color32 内部是预乘 alpha，低 alpha 下往返转换有量化误差。
        for (actual, expected) in [(r, 10i32), (g, 132), (b, 255)] {
            assert!(
                (actual as i32 - expected).abs() <= 4,
                "通道 {actual} 偏离 {expected}"
            );
        }
        assert_eq!(a, 36);
    }

    #[test]
    fn slider_wheel_changes_value_and_commits() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let mut value = 50u8;
        let mut committed = None;
        for pass in 0..2 {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    vec2(400.0, 200.0),
                )),
                ..Default::default()
            };
            if pass == 1 {
                let pos = egui::pos2(100.0, 14.0);
                input.events.push(egui::Event::PointerMoved(pos));
                input.events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -1.0),
                    modifiers: egui::Modifiers::default(),
                });
            }
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    apply_style(ui, &palette(ui));
                    if let Some(updated) = slider_u8(ui, "wheel-test", value, 0..=100, 10, "%") {
                        committed = Some(updated);
                        value = updated;
                    }
                });
            });
        }
        assert_eq!(committed, Some(40), "悬停滚轮应按步长调整并提交");
    }

    /// 图标按钮测试台：传一帧事件，返回响应信息与字形（尺寸、颜色）。
    fn icon_button_frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        size: f32,
        glyph: char,
        color: Color32,
    ) -> (egui::Rect, bool, bool, Option<(egui::Vec2, Color32)>) {
        let mut hit = egui::Rect::NOTHING;
        let mut down = false;
        let mut clicked = false;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(240.0, 120.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let pal = palette(ui);
                    apply_style(ui, &pal);
                    let response = icon_button(ui, glyph, "提示", color, size);
                    hit = response.rect;
                    down = response.is_pointer_button_down_on();
                    clicked = response.clicked();
                });
            },
        );
        let mut visual = None;
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(shape) = &clipped.shape {
                if shape.galley.text() == glyph.to_string() {
                    let color = shape
                        .galley
                        .job
                        .sections
                        .first()
                        .map(|section| section.format.color)
                        .unwrap_or(Color32::TRANSPARENT);
                    visual = Some((shape.galley.size(), color));
                }
            }
        }
        (hit, down, clicked, visual)
    }

    #[test]
    fn icon_button_press_feedback_fires_on_pointer_down_and_clicks_on_release() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let glyph = '\u{E70F}';
        let color = Color32::from_rgb(240, 240, 244);

        let (hit, down, clicked, normal) = icon_button_frame(&ctx, vec![], 20.0, glyph, color);
        assert!(!down && !clicked);
        assert!(
            hit.width() >= 24.0 && hit.height() >= 24.0,
            "命中区应至少 24×24：{hit:?}"
        );
        let normal = normal.expect("应绘制图标字形");
        let center = hit.center();

        // 与真实点击一致：同一帧内先移动到控件再按下；按下当帧即应反馈。
        let press = egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        };
        let (_, down, clicked, pressed) = icon_button_frame(
            &ctx,
            vec![egui::Event::PointerMoved(center), press],
            20.0,
            glyph,
            color,
        );
        assert!(down, "按下当帧即应进入按压态");
        assert!(!clicked, "松开前不应触发点击");
        let pressed = pressed.expect("按压帧应绘制字形");
        assert_ne!(pressed.1, normal.1, "按压态应加深字形颜色");

        let release = egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        };
        let (_, down, clicked, released) = icon_button_frame(
            &ctx,
            vec![egui::Event::PointerMoved(center), release],
            20.0,
            glyph,
            color,
        );
        assert!(!down, "松开后退出按压态");
        assert!(clicked, "松开应触发点击");
        assert_eq!(
            released.map(|visual| visual.1),
            Some(normal.1),
            "松开后颜色恢复"
        );
    }

    #[test]
    fn icon_button_hit_target_is_at_least_24_without_growing_layout() {
        for size in [18.0_f32, 20.0, 22.0] {
            let ctx = egui::Context::default();
            crate::ui::theme::install_fonts(&ctx);
            let mut hit = egui::Rect::NOTHING;
            let mut layout_delta = 0.0;
            let mut spacing = 0.0;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(240.0, 120.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let pal = palette(ui);
                        apply_style(ui, &pal);
                        spacing = ui.spacing().item_spacing.y;
                        let start = ui.cursor().min.y;
                        let response = icon_button(ui, '\u{E70F}', "提示", Color32::WHITE, size);
                        hit = response.rect;
                        layout_delta = ui.cursor().min.y - start;
                    });
                },
            );
            assert!(
                hit.width() >= 24.0 && hit.height() >= 24.0,
                "size {size} 命中区 {hit:?} 应至少 24×24"
            );
            assert!(
                (layout_delta - (size + spacing)).abs() < 0.05,
                "size {size} 布局占用应保持 {size}，实际 {layout_delta}"
            );
        }
    }

    #[test]
    fn drag_handle_hit_target_is_at_least_24() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let mut hit = egui::Rect::NOTHING;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let pal = palette(ui);
                apply_style(ui, &pal);
                hit = drag_handle(ui, "拖动").rect;
            });
        });
        assert!(
            hit.width() >= 24.0 && hit.height() >= 24.0,
            "拖拽把手命中区应至少 24×24：{hit:?}"
        );
    }

    /// 文字按钮测试台：返回主按钮响应信息与所有按钮底色的矩形（按绘制顺序）。
    fn text_button_frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        label: &str,
        danger_label: &str,
    ) -> (egui::Rect, bool, bool, Vec<egui::Rect>) {
        let mut rect = egui::Rect::NOTHING;
        let mut down = false;
        let mut clicked = false;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(320.0, 120.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let pal = palette(ui);
                    apply_style(ui, &pal);
                    ui.horizontal(|ui| {
                        let response = primary_button(ui, label);
                        rect = response.rect;
                        down = response.is_pointer_button_down_on();
                        clicked = response.clicked();
                        let _ = danger_button(ui, danger_label);
                    });
                });
            },
        );
        let backgrounds = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Rect(shape)
                    if shape.rect.height() > 26.0
                        && shape.rect.height() < 29.0
                        && shape.rect.width() < 200.0 =>
                {
                    Some(shape.rect)
                }
                _ => None,
            })
            .collect();
        (rect, down, clicked, backgrounds)
    }

    #[test]
    fn primary_button_scales_and_darkens_on_pointer_down() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (rect, down, _, backgrounds) = text_button_frame(&ctx, vec![], "立即下载", "清空历史");
        assert!(!down);
        let normal = *backgrounds.first().expect("应绘制主按钮底色");
        let center = rect.center();
        let _ = text_button_frame(
            &ctx,
            vec![egui::Event::PointerMoved(center)],
            "立即下载",
            "清空历史",
        );
        let press = egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        };
        let (_, down, clicked, pressed_bg) = text_button_frame(
            &ctx,
            vec![egui::Event::PointerMoved(center), press],
            "立即下载",
            "清空历史",
        );
        assert!(down, "按下当帧即应进入按压态");
        assert!(!clicked);
        let pressed_rect = *pressed_bg.first().expect("按压帧应绘制主按钮底色");
        assert!(
            pressed_rect.width() < normal.width() && pressed_rect.height() < normal.height(),
            "按压态应缩小按钮：{:?} vs {:?}",
            pressed_rect.size(),
            normal.size()
        );

        let release = egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        };
        let (_, down, clicked, released_bg) = text_button_frame(
            &ctx,
            vec![egui::Event::PointerMoved(center), release],
            "立即下载",
            "清空历史",
        );
        assert!(!down);
        assert!(clicked, "松开应触发点击");
        let released_rect = *released_bg.first().expect("松开帧应绘制主按钮底色");
        assert!(
            (released_rect.width() - normal.width()).abs() < 0.01,
            "松开后尺寸恢复"
        );
    }

    fn click_events(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            },
        ]
    }

    fn switch_frame(
        ctx: &egui::Context,
        value: &mut bool,
        events: Vec<egui::Event>,
    ) -> (egui::Rect, egui::Id) {
        let mut rect = egui::Rect::NOTHING;
        let mut id = egui::Id::NULL;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(240.0, 120.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let pal = palette(ui);
                    apply_style(ui, &pal);
                    let response = switch(ui, value);
                    rect = response.rect;
                    id = response.id;
                });
            },
        );
        (rect, id)
    }

    fn switch_spring(ctx: &egui::Context, id: egui::Id) -> Spring {
        ctx.data(|data| data.get_temp::<Spring>(id.with("switch-spring")))
            .expect("开关应写入弹簧状态")
    }

    #[test]
    fn switch_spring_settles_without_overshoot_and_reverses_mid_flight() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let mut value = false;
        let (rect, id) = switch_frame(&ctx, &mut value, vec![]);
        assert_eq!(switch_spring(&ctx, id).pos, 0.0, "初始应停在关闭位");

        let center = rect.center();
        switch_frame(&ctx, &mut value, click_events(center));
        assert!(value, "点击应切换开关值");
        let first = switch_spring(&ctx, id);
        assert!(
            first.pos > 0.0 && first.pos < 0.5,
            "首帧应从当前位置起步而不是跳变：{}",
            first.pos
        );
        let mut prev = first;
        for _ in 0..120 {
            switch_frame(&ctx, &mut value, vec![]);
            let now = switch_spring(&ctx, id);
            assert!(now.pos >= prev.pos - 1e-6, "应向目标单调收敛");
            assert!(now.pos <= 1.0 + 1e-4, "标准弹簧不得过冲：{}", now.pos);
            prev = now;
        }
        assert!(prev.settled(1.0), "开关应收敛到打开位：{prev:?}");

        // 中途反向：关闭途中再点开，位置与速度都不应跳变。
        switch_frame(&ctx, &mut value, click_events(center));
        for _ in 0..5 {
            switch_frame(&ctx, &mut value, vec![]);
        }
        let mid = switch_spring(&ctx, id);
        assert!(
            mid.pos > 0.2 && mid.pos < 0.95,
            "应处于关闭途中：{}",
            mid.pos
        );
        switch_frame(&ctx, &mut value, click_events(center));
        assert!(value, "再次点击应重新打开");
        let after = switch_spring(&ctx, id);
        assert!(
            (after.pos - mid.pos).abs() < 0.05,
            "中途反向不应跳变：{} -> {}",
            mid.pos,
            after.pos
        );
        assert!(after.vel > mid.vel - 0.5, "反向不应清零速度");
        for _ in 0..120 {
            switch_frame(&ctx, &mut value, vec![]);
        }
        assert!(switch_spring(&ctx, id).settled(1.0), "反向后再收敛到打开位");
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Seg {
        A,
        B,
        C,
    }

    /// 跑一帧分段控件：返回弹簧键与可见文字中心（用于定位点击）。
    fn segmented_frame(
        ctx: &egui::Context,
        value: &mut Seg,
        events: Vec<egui::Event>,
    ) -> (egui::Id, Vec<(String, egui::Pos2)>) {
        let mut key = egui::Id::NULL;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(320.0, 120.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let pal = palette(ui);
                    apply_style(ui, &pal);
                    key = segmented_spring_key(ui);
                    let options = [(Seg::A, "甲"), (Seg::B, "乙"), (Seg::C, "丙")];
                    let _ = segmented(ui, value, &options, 64.0);
                });
            },
        );
        let mut labels = Vec::new();
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(shape) = &clipped.shape {
                labels.push((
                    shape.galley.text().to_owned(),
                    shape.pos + shape.galley.size() / 2.0,
                ));
            }
        }
        (key, labels)
    }

    fn seg_pos(ctx: &egui::Context, key: egui::Id) -> f32 {
        ctx.data(|data| data.get_temp::<Spring>(key))
            .expect("分段控件应写入指示块弹簧")
            .pos
    }

    #[test]
    fn segmented_indicator_slides_on_spring_and_handles_interruption() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let mut value = Seg::A;
        let (key, labels) = segmented_frame(&ctx, &mut value, vec![]);
        assert_eq!(seg_pos(&ctx, key), 0.0, "初始停在首项");
        let b_pos = labels
            .iter()
            .find(|(text, _)| text == "乙")
            .expect("应绘制选项乙")
            .1;
        let c_pos = labels
            .iter()
            .find(|(text, _)| text == "丙")
            .expect("应绘制选项丙")
            .1;
        let a_pos = labels
            .iter()
            .find(|(text, _)| text == "甲")
            .expect("应绘制选项甲")
            .1;

        // 点击乙：值立即改变，下一帧指示块从 0 出发用弹簧滑向 1。
        segmented_frame(&ctx, &mut value, click_events(b_pos));
        assert!(value == Seg::B, "点击应切换选项");
        segmented_frame(&ctx, &mut value, vec![]);
        let first = seg_pos(&ctx, key);
        assert!(
            first > 0.0 && first < 0.5,
            "指示块应起步而不是跳变：{first}"
        );
        let mut prev = first;
        for _ in 0..150 {
            segmented_frame(&ctx, &mut value, vec![]);
            let now = seg_pos(&ctx, key);
            assert!(now >= prev - 1e-6, "指示块应向新选项单调收敛");
            assert!(now <= 1.0 + 1e-4, "标准弹簧不得过冲：{now}");
            prev = now;
        }
        assert!((prev - 1.0).abs() < 0.01, "指示块应收敛到第二项：{prev}");

        // 快速连点：乙 → 丙，飞到一半改点甲，不跳变且最终回到 0。
        segmented_frame(&ctx, &mut value, click_events(c_pos));
        for _ in 0..5 {
            segmented_frame(&ctx, &mut value, vec![]);
        }
        let mid = seg_pos(&ctx, key);
        assert!(mid > 1.0 && mid < 2.0, "应处于飞向丙的中途：{mid}");
        segmented_frame(&ctx, &mut value, click_events(a_pos));
        assert!(value == Seg::A, "中途点击应切换到甲");
        let after = seg_pos(&ctx, key);
        assert!(
            (after - mid).abs() < 0.5,
            "中途改目标不应跳变：{mid} -> {after}"
        );
        for _ in 0..180 {
            segmented_frame(&ctx, &mut value, vec![]);
        }
        assert!(seg_pos(&ctx, key).abs() < 0.01, "指示块应回到首项");
    }

    #[test]
    fn switch_and_segmented_jump_immediately_under_reduced_motion() {
        use crate::core::config::EffectiveMotion;
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        motion::set_effective(&ctx, EffectiveMotion::Reduced);

        let mut value = false;
        let (rect, id) = switch_frame(&ctx, &mut value, vec![]);
        switch_frame(&ctx, &mut value, click_events(rect.center()));
        assert!(value);
        assert_eq!(switch_spring(&ctx, id).pos, 1.0, "减少动效下开关应直接到位");

        let mut seg = Seg::A;
        let (key, labels) = segmented_frame(&ctx, &mut seg, vec![]);
        let b_pos = labels
            .iter()
            .find(|(text, _)| text == "乙")
            .expect("应绘制选项乙")
            .1;
        segmented_frame(&ctx, &mut seg, click_events(b_pos));
        assert!(seg == Seg::B);
        segmented_frame(&ctx, &mut seg, vec![]);
        assert_eq!(seg_pos(&ctx, key), 1.0, "减少动效下指示块应直接到位");
    }

    /// 渲染一帧并返回该帧弹出的动画快照。
    fn step_modal_animation(ctx: &egui::Context, id: egui::Id, reduced: bool) -> ModalAnimation {
        let mut anim = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            anim = Some(modal_animation(ctx, id, reduced));
        });
        anim.expect("每次渲染都会推进弹窗动画")
    }

    /// 弹窗动画：预置打开后从 0.97 缩放 + 淡入单调收敛到 1.0；关闭先沿同路径退场，
    /// 播完才报告 finished 并清理状态；无状态首帧即终态。
    #[test]
    fn modal_animation_scales_fades_and_exits_before_finishing() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("modal-anim-test");
        let settled = step_modal_animation(&ctx, id, false);
        assert!(!settled.closing && !settled.finished);
        assert_eq!(settled.opacity, 1.0);
        assert_eq!(settled.scale, 1.0);

        let anchor = egui::pos2(120.0, 80.0);
        prepare_modal_open(&ctx, id, Some(anchor));
        let mut prev_scale = MODAL_OPEN_SCALE;
        let mut prev_opacity = 0.0_f32;
        let mut opened = false;
        for _ in 0..40 {
            let anim = step_modal_animation(&ctx, id, false);
            assert_eq!(anim.anchor, Some(anchor));
            assert!(!anim.closing && !anim.finished);
            assert!(anim.scale >= prev_scale - 1e-6, "缩放应单调收敛：{anim:?}");
            assert!(anim.scale <= 1.0 + 1e-6, "缩放不得过冲超过 1.0：{anim:?}");
            assert!(anim.opacity >= prev_opacity - 1e-6, "不透明度应单调渐显");
            prev_scale = anim.scale;
            prev_opacity = anim.opacity;
            if anim.scale == 1.0 && anim.opacity == 1.0 {
                opened = true;
                break;
            }
        }
        assert!(opened, "打开动画应收敛到 scale=1.0 / opacity=1.0");

        request_modal_close(&ctx, id, ModalCloseKind::Confirm);
        let mut played_exit = false;
        let mut finished = None;
        for _ in 0..30 {
            let anim = step_modal_animation(&ctx, id, false);
            if anim.finished {
                finished = Some(anim);
                break;
            }
            assert!(anim.closing, "请求关闭后应处于退场动画");
            assert!(
                anim.opacity > 0.0 && anim.opacity <= 1.0,
                "退场中遮罩/内容仍应可见：{anim:?}"
            );
            assert!(anim.scale >= MODAL_OPEN_SCALE - 1e-6, "退场缩放不低于 0.97");
            played_exit = true;
        }
        let finished = finished.expect("退场动画应结束");
        assert!(played_exit, "移除内容前应先播退场帧");
        assert_eq!(finished.close_kind, ModalCloseKind::Confirm);
        let after = step_modal_animation(&ctx, id, false);
        assert!(!after.closing && !after.finished, "退场结束后应清理状态");
    }

    /// 减少动效：弹窗只做 ≤120ms 交叉淡化，缩放恒为 1.0，退场同样在 ≤120ms 内结束。
    #[test]
    fn reduced_motion_modal_only_cross_fades() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("modal-reduced-test");
        prepare_modal_open(&ctx, id, None);
        let mut open_frames = 0;
        let mut last_opacity = 0.0;
        for _ in 0..12 {
            let anim = step_modal_animation(&ctx, id, true);
            assert_eq!(anim.scale, 1.0, "减少动效不得缩放");
            last_opacity = anim.opacity;
            open_frames += 1;
            if anim.opacity == 1.0 {
                break;
            }
        }
        assert_eq!(last_opacity, 1.0, "减少动效淡入应收敛");
        assert!(open_frames <= 8, "减少动效淡入应在 120ms（8 帧）内完成");

        request_modal_close(&ctx, id, ModalCloseKind::Cancel);
        let mut close_frames = 0;
        let mut finished = false;
        for _ in 0..12 {
            let anim = step_modal_animation(&ctx, id, true);
            close_frames += 1;
            if anim.finished {
                finished = true;
                break;
            }
            assert!(anim.closing);
            assert_eq!(anim.scale, 1.0, "减少动效退场也不得缩放");
        }
        assert!(finished, "减少动效退场应结束");
        assert!(close_frames <= 8, "减少动效淡出应在 120ms（8 帧）内完成");
    }

    /// 模态弹窗以触发控件方位为锚点 0.97→1.0 缩放淡入；关闭先退场再移除内容。
    #[test]
    fn modal_show_scales_around_anchor_and_removes_after_exit() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let palette = theme::settings_palette(true);
        let id = egui::Id::new("modal-show-test");
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let render = || -> (Option<egui::Rect>, Option<u8>) {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    let anim = modal_animation(ctx, id, false);
                    if anim.finished {
                        return;
                    }
                    modal_show(ctx, id, &anim, &palette, |ui| {
                        ui.set_width(240.0);
                        ui.label("锚点缩放测试");
                    });
                },
            );
            let mut text_rect = None;
            let mut scrim_alpha = None;
            for clipped in &output.shapes {
                match &clipped.shape {
                    egui::epaint::Shape::Text(shape) if shape.galley.text() == "锚点缩放测试" =>
                    {
                        text_rect = Some(shape.galley.rect.translate(shape.pos.to_vec2()));
                    }
                    egui::epaint::Shape::Rect(rect)
                        if rect.rect.width() >= screen.width() - 1.0
                            && rect.rect.height() >= screen.height() - 1.0 =>
                    {
                        scrim_alpha = Some(rect.fill.a());
                    }
                    _ => {}
                }
            }
            (text_rect, scrim_alpha)
        };

        prepare_modal_open(&ctx, id, Some(egui::pos2(700.0, 60.0)));
        let mut early = None;
        let mut settled = None;
        for index in 0..40 {
            let (text, scrim) = render();
            if let (Some(rect), Some(alpha)) = (text, scrim) {
                if index < 6 && early.is_none() {
                    early = Some((rect, alpha));
                }
                settled = Some((rect, alpha));
            }
        }
        let (early_rect, early_alpha) = early.expect("淡入早期应能看到弹窗内容");
        let (settled_rect, settled_alpha) = settled.expect("弹窗应稳定显示");
        assert_eq!(
            settled_alpha,
            palette.scrim.a(),
            "终态遮罩应为 palette.scrim"
        );
        assert!(
            early_alpha < settled_alpha,
            "打开时遮罩应由浅淡入：{early_alpha} vs {settled_alpha}"
        );
        assert!(
            (early_rect.center() - settled_rect.center()).length() > 0.3,
            "打开时弹窗应从 0.97 缩放进入：{early_rect:?} vs {settled_rect:?}"
        );

        request_modal_close(&ctx, id, ModalCloseKind::Cancel);
        let mut exit_frames = 0;
        let mut removed = false;
        for _ in 0..20 {
            let (text, scrim) = render();
            if text.is_none() && scrim.is_none() {
                removed = true;
                break;
            }
            if let Some(alpha) = scrim {
                assert!(alpha <= palette.scrim.a());
            }
            exit_frames += 1;
        }
        assert!(removed, "退场结束后应移除弹窗内容");
        assert!(exit_frames >= 1, "移除内容前应先播退场帧");
    }
}
