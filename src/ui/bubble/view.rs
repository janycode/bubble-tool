//! 单条气泡的 egui 绘制与交互（在 deferred viewport 的回调里运行）。

use std::sync::Mutex;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, Stroke, StrokeKind,
    ViewportClass,
};

use crate::core::notify::{Action, ActionKind, Notification, Severity, TitleTint};
use crate::ui::bubble::layout::RectPx;
use crate::ui::bubble::life::Phase;
use crate::ui::bubble::skin::{ShadowStyle, SkinShape};
use crate::ui::bubble::BubbleState;
use crate::ui::icons::{self, SeverityIcon};
use crate::ui::theme;

/// 标准尺寸（逻辑点）；实际绘制按用户设置的比例 `s` 缩放。
const ICON_SIZE: f32 = 34.0;
const CLOSE_SIZE: f32 = 22.0;
/// 动作按钮高度、最大文案宽度与按钮间距（逻辑点）。
const ACTION_HEIGHT: f32 = 22.0;
const ACTION_MAX_TEXT: f32 = 110.0;
const ACTION_GAP: f32 = 8.0;
/// 倒计时线条高度（逻辑点，随气泡比例缩放）与固定绿色。
const COUNTDOWN_HEIGHT: f32 = 3.0;
const COUNTDOWN_COLOR: Color32 = Color32::from_rgb(34, 197, 94);
/// 气泡动画与倒计时推进的重绘请求间隔。
///
/// egui 会从请求时长里减去 `predicted_dt`（默认 1/60 秒）；直接请求 1/60 秒会被
/// 截成 0 延迟，多气泡持续立即重绘时，Windows 上除最上层外的气泡会收不到重绘，
/// 进度条冻结。留出余量扣除默认帧时长后，实际间隔约一帧。
const FRAME_REPAINT_AFTER: Duration = Duration::from_millis(27);

/// 按用户比例缩放后的字号。
fn scaled(base: f32, scale: f32) -> f32 {
    base * scale
}

/// 绘制并推进一条气泡；由 `BubbleManager` 注册为 deferred viewport 回调。
pub(crate) fn show(ctx: &egui::Context, class: ViewportClass, shared: &Mutex<BubbleState>) {
    if !matches!(class, ViewportClass::Deferred) {
        // 后端不支持多 viewport 时无法创建独立窗口；本切片记录后放弃这一帧。
        tracing::warn!("当前后端不支持 deferred viewport，气泡无法独立显示");
        return;
    }
    let Ok(mut state) = shared.lock() else {
        return;
    };

    // 1. 气泡 viewport 是独立字体上下文；字族变化时安装一次，避免每帧重建字体集。
    theme::ensure_bubble_fonts(ctx, &state.font_family);

    // 窗口隐藏创建；本帧绘制完成（eframe 在 swap 后才处理该命令）再显示，
    // 避免未绘制时被系统白刷擦成白屏。
    if !state.revealed {
        state.revealed = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    }

    // 2. 时间推进（注入 dt，便于动画帧率无关）。
    let now = Instant::now();
    let elapsed = (now - state.last_tick).as_secs_f32();
    state.last_tick = now;
    if let Some(pos) = ctx.input(|input| {
        input
            .pointer
            .any_click()
            .then(|| input.pointer.interact_pos())
            .flatten()
    }) {
        tracing::debug!(viewport = ?ctx.viewport_id(), ?pos, "气泡窗口收到点击");
    }
    // 爆发克隆气泡不画倒计时线条，避免九条线同时闪动。
    let show_countdown = state.burst_base.is_none();
    // 计时用真实经过时间（休眠唤醒后可能一次跳很多），动画限幅避免一帧跨太远。
    state.life.tick(Duration::from_secs_f32(elapsed));
    let dt = elapsed.clamp(0.0, 0.1);

    if state.life.phase() == Phase::Exiting && !state.anim.is_exiting() {
        tracing::debug!(viewport = ?ctx.viewport_id(), "气泡进入退场动画");
        state.anim.begin_exit();
    }
    let frame = state.anim.step(dt);

    if state.life.phase() == Phase::Exiting && state.anim.exit_finished() {
        tracing::debug!(viewport = ?ctx.viewport_id(), "气泡退场完成，隐藏窗口");
        state.life.mark_done();
        state.finished = true;
        state.window.hide();
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        // 让根 viewport 下一帧回收这条 viewport（根窗口隐藏时也能收到最好）。
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        return;
    }

    if state.life.phase() == Phase::Entering && state.anim.entry_settled() {
        state.life.mark_shown();
    }

    // 3. 原生窗口：找到、补样式、按物理像素定位。落点由管理器按锚点、槽位与
    //    目标显示器每帧刷新；纵向位置经过弹簧，槽位变化时平滑收缩而不是跳变。
    let target = state.placement;
    state.stack.retarget(target.window.y);
    let window_y = state.stack.step(dt);
    let mut placement = target;
    placement.window.y = window_y;
    placement.card.y = target.card.y + (window_y - target.window.y);

    let ppp = ctx.pixels_per_point().max(0.1);
    if !state.window.attach(&placement) {
        // 窗口可能还在创建中；下一帧再找。
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    // 4. 绘制。卡片在窗口内的偏移与尺寸都由物理像素布局反推，窗口 DPI 与
    //    布局 scale 短暂不一致时卡片也不会溢出窗口。
    let dark = ctx.style().visuals.dark_mode;
    let palette = state.skin.palette(dark);
    let shape = state.skin.shape();
    let card_rect = Rect::from_min_size(
        pos2(
            (placement.card.x - placement.window.x) as f32 / ppp + frame.offset,
            (placement.card.y - placement.window.y) as f32 / ppp,
        ),
        vec2(
            placement.card.width as f32 / ppp,
            placement.card.height as f32 / ppp,
        ),
    );
    let hit = RectPx {
        x: (card_rect.left() * ppp).round() as i32,
        y: (card_rect.top() * ppp).round() as i32,
        width: (card_rect.width() * ppp).round() as i32,
        height: (card_rect.height() * ppp).round() as i32,
    };
    // 无激活窗口收不到 PointerGone，egui 指针可能长期停在最后位置；窗口就绪后
    // 只用系统光标判定，未就绪时再退回 egui 指针。
    let hovered_card = if state.window.attached() {
        state.window.cursor_in_rect(hit)
    } else {
        ctx.input(|input| {
            input
                .pointer
                .hover_pos()
                .is_some_and(|pos| card_rect.contains(pos))
        })
    };

    let title = state.display_title();
    let content = BubbleCardContent {
        title: &title,
        body: &state.notification.body,
        severity: state.notification.severity,
        actions: &state.notification.actions,
        title_tint: state.notification.title_tint,
        countdown: show_countdown
            .then(|| state.life.remaining_fraction())
            .flatten(),
    };
    let style = BubbleCardStyle {
        palette,
        shape,
        card_opacity: state.card_opacity,
        frame_opacity: frame.opacity,
        // 鬼畜模式的同步放大叠加在用户设置的气泡大小之上。
        scale: state.user_scale * state.burst_scale,
        font_size: state.font_size,
    };
    let mut click = None;
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            click = draw_bubble_card(ui, card_rect, &content, style);
        });

    let mut close_requested = false;
    let mut invocation = None;
    match click {
        Some(ClickTarget::Close) => {
            close_requested = true;
            tracing::debug!(viewport = ?ctx.viewport_id(), "关闭按钮点击");
        }
        Some(target) => invocation = resolve_action(&state.notification, target),
        None => {}
    }

    if let Some(ActionInvocation::OpenUrl(url)) = invocation.as_ref() {
        tracing::debug!(viewport = ?ctx.viewport_id(), %url, "动作按钮点击");
        if let Err(error) = crate::platform::win::win_util::open_url(url) {
            tracing::warn!(%error, %url, "打开通知动作链接失败");
        }
    }
    if let Some(ActionInvocation::Callback(action)) = invocation {
        tracing::debug!(
            viewport = ?ctx.viewport_id(),
            label = %action.label,
            "回调动作按钮点击，回传宿主执行"
        );
        state.report_action(&action);
        // 快捷按钮点击后关闭气泡（Q15）。
        close_requested = true;
    }

    // 5. 悬停暂停与命中区域（窗口内物理像素）。爆发气泡不停留，始终清除悬停。
    if state.pause_on_hover {
        state.life.set_hovered(hovered_card);
    } else {
        state.life.set_hovered(false);
    }
    if close_requested {
        state.life.request_close();
        state.anim.begin_exit();
    }
    state.window.set_hit_rect(hit);

    // 6. 重绘调度：入场/退场/槽位收缩/倒计时线条推进按约 60fps；其余展示期固定 250ms
    //    轮询系统光标，悬停进入与离开都靠它，不依赖无激活窗口可能缺失的鼠标事件。
    let countdown_running = show_countdown && state.life.is_counting();
    if state.anim.is_moving()
        || state.life.phase() == Phase::Entering
        || !state.stack.settled()
        || countdown_running
    {
        ctx.request_repaint_after(FRAME_REPAINT_AFTER);
    } else if state.life.phase() == Phase::Shown {
        ctx.request_repaint_after(Duration::from_millis(250));
    }
}

/// 气泡卡片的内容：标题已包含合并计数，动作按展示顺序排列。
pub(crate) struct BubbleCardContent<'a> {
    pub title: &'a str,
    pub body: &'a str,
    /// 严重级别：决定左侧图标与边框配色。
    pub severity: Severity,
    pub actions: &'a [Action],
    /// 标题局部着色（字节区间指向 `title`）；`None` 时整条默认色。
    pub title_tint: Option<TitleTint>,
    /// 倒计时剩余比例（0–1）；`Some` 时在卡片底部内侧绘制绿色倒计时线条。
    pub countdown: Option<f32>,
}

/// 绘制一帧气泡卡片的外观参数，与窗口和生命周期无关。
#[derive(Clone, Copy, Debug)]
pub(crate) struct BubbleCardStyle {
    pub palette: theme::BubblePalette,
    /// 形状参数从皮肤解出，避免绘制层关心明暗判定。
    pub shape: SkinShape,
    /// 卡片背景不透明度（0–1），不影响文字与图标。
    pub card_opacity: f32,
    /// 整体淡入淡出（0–1），用于入场/退场。
    pub frame_opacity: f32,
    pub scale: f32,
    /// 气泡基准字号（pt，未缩放）。
    pub font_size: f32,
}

/// 一次点击解析出的动作执行方式。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ActionInvocation {
    /// 用系统默认浏览器打开链接。
    OpenUrl(String),
    /// 回传宿主的回调动作（稍后/已完成）。
    Callback(Action),
}

/// 把点击落点解析成动作执行方式；关闭按钮与未命中动作时返回 `None`。
///
/// 链接动作由气泡自己执行；稍后/已完成是回调动作，需要回传宿主处理。
pub(crate) fn resolve_action(
    notification: &Notification,
    target: ClickTarget,
) -> Option<ActionInvocation> {
    let action = match target {
        ClickTarget::Close => return None,
        ClickTarget::Action(index) => notification.actions.get(index)?,
        ClickTarget::Card => notification.primary_action()?,
    };
    Some(match action.kind {
        ActionKind::OpenUrl => ActionInvocation::OpenUrl(action.url.clone()),
        ActionKind::Later
        | ActionKind::Done
        | ActionKind::RestartApp
        | ActionKind::OpenJenkinsConsole => ActionInvocation::Callback(action.clone()),
    })
}

/// 在任意 `ui` 上绘制一张气泡卡片，返回本帧的点击落点。
///
/// 不读取窗口或 viewport 状态：气泡窗口与设置页样例预览共用同一套外观。
/// `card_rect` 是该 `ui` 坐标系下的卡片矩形。
pub(crate) fn draw_bubble_card(
    ui: &egui::Ui,
    card_rect: Rect,
    content: &BubbleCardContent<'_>,
    style: BubbleCardStyle,
) -> Option<ClickTarget> {
    let ctx = ui.ctx();
    let painter = ui.painter();
    let palette = style.palette;
    let opacity = style.frame_opacity;
    let scale = style.scale;
    let radius = style.shape.radius * scale;
    let border_width = style.shape.border_width * scale;
    let corner_radius = radius.round() as u8;
    let icon_size = ICON_SIZE * scale;
    let close_size = CLOSE_SIZE * scale;
    let action_height = ACTION_HEIGHT * scale;
    let action_max_text = ACTION_MAX_TEXT * scale;
    let action_gap = ACTION_GAP * scale;
    let title_font = theme::bubble_font(scaled(style.font_size + 1.5, scale));
    let body_font = theme::bubble_font(scaled(style.font_size - 1.0, scale));
    let action_font = theme::bubble_font(scaled(style.font_size - 2.0, scale));
    let close_font = theme::bubble_font(scaled(style.font_size + 1.0, scale));
    let action_font = &action_font;
    let severity = icons::severity_style(content.severity);

    paint_shadow(
        painter,
        card_rect,
        corner_radius,
        palette.accent,
        style.shape.shadow,
        opacity,
    );
    // 透明度只作用于卡片背景；文字、图标与整体淡入淡出不受影响。
    painter.rect(
        card_rect,
        CornerRadius::same(corner_radius),
        card_fill(palette.card, style.card_opacity, opacity),
        Stroke::new(
            border_width,
            fade(
                if style.shape.border_from_severity {
                    severity.color
                } else {
                    palette.border
                },
                opacity,
            ),
        ),
        StrokeKind::Inside,
    );
    // 左侧竖条在卡片之后绘制，贴左边缘且左上/左下角与卡片同半径，不溢出卡片。
    if let Some(edge_bar) = style.shape.edge_bar {
        let width = (edge_bar * scale).max(1.0);
        let bar = Rect::from_min_size(
            pos2(card_rect.left(), card_rect.top()),
            vec2(width, card_rect.height()),
        );
        painter.rect_filled(
            bar,
            CornerRadius {
                nw: corner_radius,
                ne: 0,
                sw: corner_radius,
                se: 0,
            },
            fade(palette.accent, opacity),
        );
    }
    // 倒计时线条贴卡片底部内侧：只在圆角之间的直段内伸缩，避免细条圆角被
    // 夹紧后溢出卡片轮廓；线宽按剩余比例从右向左收缩。
    if let Some(fraction) = content.countdown {
        let fraction = fraction.clamp(0.0, 1.0);
        if fraction > 0.0 {
            let inset = radius.min(card_rect.width() / 4.0);
            let straight = (card_rect.width() - inset * 2.0).max(0.0);
            let height = (COUNTDOWN_HEIGHT * scale).min(card_rect.height());
            let bar = Rect::from_min_size(
                pos2(card_rect.left() + inset, card_rect.bottom() - height),
                vec2(straight * fraction, height),
            );
            painter.rect_filled(bar, CornerRadius::ZERO, fade(COUNTDOWN_COLOR, opacity));
        }
    }

    let actions = content.actions;
    // 关闭按钮与动作按钮各自注册交互只为 hover 反馈；真正的点击分发按
    // 指针落点判定（`click_target`），避免同进程窗口里大卡片抢走小按钮的点击。
    let mut action_rects: Vec<Rect> = Vec::new();

    let icon_rect = Rect::from_center_size(
        pos2(
            card_rect.left() + 14.0 * scale + icon_size / 2.0,
            card_rect.center().y,
        ),
        vec2(icon_size, icon_size),
    );
    paint_severity_icon(painter, icon_rect, severity, opacity);

    let close_rect = Rect::from_min_size(
        pos2(
            card_rect.right() - 10.0 * scale - close_size,
            card_rect.top() + 8.0 * scale,
        ),
        vec2(close_size, close_size),
    );
    let close_response = ui.interact(close_rect, ui.id().with("close"), egui::Sense::click());
    if close_response.hovered() {
        painter.rect_filled(
            close_rect,
            CornerRadius::same((close_size / 2.0).round() as u8),
            fade(palette.close_hover_bg, opacity),
        );
    }
    let close_color = if close_response.hovered() {
        palette.close_hover
    } else {
        palette.close
    };
    painter.text(
        close_rect.center(),
        Align2::CENTER_CENTER,
        "×",
        close_font.clone(),
        fade(close_color, opacity),
    );
    let _ = close_response.on_hover_cursor(egui::CursorIcon::PointingHand);

    let text_left = icon_rect.right() + 12.0 * scale;
    let text_width = (close_rect.left() - 8.0 * scale - text_left).max(20.0);
    // 标题分段：默认整条一色；着色区间合法时拆成「前缀 / 状态词 / 后缀」多段，
    // 各段按自己的颜色排版后依次相接（区间越界时整条退回默认色）。
    let tint = content
        .title_tint
        .filter(|t| t.start <= t.end && t.end <= content.title.len())
        .filter(|t| {
            content.title.is_char_boundary(t.start) && content.title.is_char_boundary(t.end)
        });
    let mut segments: Vec<(&str, Color32)> = Vec::new();
    match tint {
        Some(t) => {
            let tone = theme::tone_color(t.tone);
            for (part, color) in [
                (&content.title[..t.start], palette.title),
                (&content.title[t.start..t.end], tone),
                (&content.title[t.end..], palette.title),
            ] {
                if !part.is_empty() {
                    segments.push((part, color));
                }
            }
        }
        None => segments.push((content.title, palette.title)),
    }
    let galleys: Vec<_> = segments
        .iter()
        .map(|(text, color)| {
            painter.layout_no_wrap(
                (*text).to_owned(),
                title_font.clone(),
                fade(*color, opacity),
            )
        })
        .collect();
    let title_height = galleys
        .iter()
        .map(|galley| galley.size().y)
        .fold(0.0_f32, f32::max);
    let body = layout_wrapped(
        ctx,
        content.body,
        body_font.clone(),
        fade(palette.body, opacity),
        text_width,
        if actions.is_empty() { 2 } else { 1 },
    );
    // 内容整块（标题 + 正文 + 动作行）垂直居中于卡片中心，与左侧图标中心对齐。
    let gap_title_body = if actions.is_empty() {
        4.0 * scale
    } else {
        2.0 * scale
    };
    let gap_body_actions = 8.0 * scale;
    let actions_height = if actions.is_empty() {
        0.0
    } else {
        gap_body_actions + action_height
    };
    let body_height = body.size().y;
    let block_height = title_height + gap_title_body + body_height + actions_height;
    let block_top = card_rect.center().y - block_height / 2.0;
    let title_top = block_top;
    let body_top = title_top + title_height + gap_title_body;
    let mut title_x = text_left;
    for (galley, (_, color)) in galleys.iter().zip(segments.iter()) {
        painter.galley(
            pos2(title_x, title_top),
            galley.clone(),
            fade(*color, opacity),
        );
        title_x += galley.size().x;
    }
    painter.galley(pos2(text_left, body_top), body, fade(palette.body, opacity));

    // 动作按钮：最多三个，按通知里的顺序从左到右排。
    let button_y = body_top + body_height + gap_body_actions;
    let mut button_x = text_left;
    for (index, action) in actions.iter().enumerate() {
        let label = layout_wrapped(
            ctx,
            &action.label,
            action_font.clone(),
            fade(palette.accent, opacity),
            action_max_text,
            1,
        );
        let width =
            (label.size().x + 20.0 * scale).clamp(48.0 * scale, action_max_text + 20.0 * scale);
        if button_x + width > card_rect.right() - 12.0 * scale {
            break;
        }
        let rect = Rect::from_min_size(pos2(button_x, button_y), vec2(width, action_height));
        action_rects.push(rect);
        let response = ui.interact(
            rect,
            ui.id().with(("bubble-action", index)),
            egui::Sense::click(),
        );
        let background_alpha = if response.hovered() { 64 } else { 32 };
        let background = Color32::from_rgba_unmultiplied(
            palette.accent.r(),
            palette.accent.g(),
            palette.accent.b(),
            background_alpha,
        );
        painter.rect_filled(
            rect,
            CornerRadius::same((6.0 * scale).round() as u8),
            fade(background, opacity),
        );
        painter.galley(
            pos2(
                rect.center().x - label.size().x / 2.0,
                rect.center().y - label.size().y / 2.0,
            ),
            label,
            fade(palette.accent, opacity),
        );
        let _ = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        button_x += width + action_gap;
    }

    // 点击分发：关闭/动作按钮优先，其余卡片区域执行主动作。
    let click_pos = ctx.input(|input| {
        input
            .pointer
            .primary_clicked()
            .then(|| input.pointer.interact_pos())
            .flatten()
    });
    click_target(
        click_pos,
        card_rect,
        close_rect,
        &action_rects,
        !actions.is_empty(),
    )
}

/// 按严重级别绘制左侧图标：提醒为圆形信息，警告为三角警示，紧急为圆形感叹。
fn paint_severity_icon(
    painter: &egui::Painter,
    rect: Rect,
    style: icons::SeverityStyle,
    opacity: f32,
) {
    let fill = fade(style.color, opacity);
    let glyph = fade(Color32::WHITE, opacity);
    let center = rect.center();
    let size = rect.width();
    match style.icon {
        SeverityIcon::Info | SeverityIcon::CircleExclamation => {
            painter.circle_filled(center, size / 2.0, fill);
            let symbol = match style.icon {
                SeverityIcon::Info => "i",
                _ => "!",
            };
            painter.text(
                center,
                Align2::CENTER_CENTER,
                symbol,
                FontId::proportional(size * 0.5),
                glyph,
            );
        }
        SeverityIcon::TriangleWarning => {
            let half = size / 2.0;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    pos2(center.x, center.y - half),
                    pos2(center.x - half, center.y + half),
                    pos2(center.x + half, center.y + half),
                ],
                fill,
                Stroke::NONE,
            ));
            painter.text(
                pos2(center.x, center.y + size * 0.1),
                Align2::CENTER_CENTER,
                "!",
                FontId::proportional(size * 0.42),
                glyph,
            );
        }
    }
}

/// 按皮肤分派投影；都在卡片之下绘制，最大外扩不超过 12 点（沿用槽位间距余量）。
fn paint_shadow(
    painter: &egui::Painter,
    card: Rect,
    radius: u8,
    accent: Color32,
    style: ShadowStyle,
    opacity: f32,
) {
    if opacity <= 0.01 {
        return;
    }
    match style {
        ShadowStyle::None => {}
        // 多层半透明轮廓近似柔和阴影（不依赖 GPU 模糊）。
        ShadowStyle::Soft => {
            for (grow, alpha) in [(12.0f32, 0.035f32), (8.5, 0.045), (5.5, 0.06), (2.5, 0.08)] {
                let rect = card.expand(grow * 0.8).translate(vec2(0.0, grow * 0.35));
                let color = Color32::from_black_alpha((255.0 * alpha * opacity) as u8);
                painter.rect_filled(
                    rect,
                    CornerRadius::same((radius as f32 + grow) as u8),
                    color,
                );
            }
        }
        // 单层无模糊偏移投影（像素风）。
        ShadowStyle::Hard => {
            let rect = card.translate(vec2(0.0, 3.0));
            let color = Color32::from_black_alpha((255.0 * 0.22 * opacity) as u8);
            painter.rect_filled(rect, CornerRadius::same(radius), color);
        }
        // 两层强调色外扩（极光、霓虹），层级在卡片之下。
        ShadowStyle::Glow => {
            for (expand, alpha) in [(3.0f32, 0.18f32), (6.0, 0.10)] {
                let rect = card.expand(expand);
                painter.rect_filled(
                    rect,
                    CornerRadius::same((radius as f32 + expand) as u8),
                    fade(accent, alpha * opacity),
                );
            }
        }
    }
}

/// 卡片背景色：基础 alpha × 用户不透明度 × 整体淡入淡出。
///
/// 只给半透明皮肤（如磨砂玻璃）设 0.25 有效 alpha 下限，避免低不透明度下字迹发虚；
/// 不透明皮肤的透明度完全跟随用户设置。入场/退场的整体淡入淡出不受下限影响。
fn card_fill(card: Color32, card_opacity: f32, frame_opacity: f32) -> Color32 {
    let base = card.a() as f32 / 255.0;
    let opaque = Color32::from_rgba_unmultiplied(card.r(), card.g(), card.b(), 255);
    let user = if base >= 1.0 {
        card_opacity.clamp(0.0, 1.0)
    } else {
        (base * card_opacity.clamp(0.0, 1.0)).max(0.25)
    };
    fade(opaque, user * frame_opacity.clamp(0.0, 1.0))
}

/// 按宽度换行并限制行数，超出用省略号截断。
fn layout_wrapped(
    ctx: &egui::Context,
    text: &str,
    font: FontId,
    color: Color32,
    wrap_width: f32,
    max_rows: usize,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping {
        max_width: wrap_width.max(1.0),
        max_rows,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ctx.fonts(|fonts| fonts.layout_job(job))
}

/// 把颜色按不透明度淡出（用于整体入场/退场）。
fn fade(color: Color32, opacity: f32) -> Color32 {
    let alpha = (color.a() as f32 * opacity.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// 一次点击的落点归属。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClickTarget {
    /// 卡片空白处：执行主动作（第一个动作）。
    Card,
    Close,
    Action(usize),
}

/// 按指针落点决定点击作用于哪个控件：关闭与动作按钮优先，其次才是整卡。
///
/// 没有动作按钮（`has_actions == false`）时整卡点击没有副作用。
fn click_target(
    pointer: Option<egui::Pos2>,
    card: Rect,
    close: Rect,
    action_rects: &[Rect],
    has_actions: bool,
) -> Option<ClickTarget> {
    let pos = pointer?;
    if close.contains(pos) {
        return Some(ClickTarget::Close);
    }
    if let Some(index) = action_rects.iter().position(|rect| rect.contains(pos)) {
        return Some(ClickTarget::Action(index));
    }
    (has_actions && card.contains(pos)).then_some(ClickTarget::Card)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(w, h))
    }

    fn card() -> Rect {
        rect(24.0, 24.0, 380.0, 96.0)
    }

    /// 测试上下文：安装系统字体与气泡字族，避免默认上下文缺字体 panic。
    fn test_context() -> egui::Context {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        ctx
    }

    /// native 皮肤在标准比例下的绘制参数（默认外观基线）。
    fn native_style() -> BubbleCardStyle {
        let native = crate::ui::bubble::skin::BubbleSkin::by_id("native");
        BubbleCardStyle {
            palette: native.palette(false),
            shape: native.shape(),
            card_opacity: 0.96,
            frame_opacity: 1.0,
            scale: 1.0,
            font_size: crate::core::config::BUBBLE_FONT_SIZE_DEFAULT,
        }
    }

    fn collect_shape_colors(shape: &egui::Shape, colors: &mut Vec<Color32>) {
        match shape {
            egui::Shape::Rect(rect) => {
                colors.push(rect.fill);
                colors.push(rect.stroke.color);
            }
            egui::Shape::Circle(circle) => {
                colors.push(circle.fill);
                colors.push(circle.stroke.color);
            }
            egui::Shape::Path(path) => {
                colors.push(path.fill);
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_shape_colors(shape, colors);
                }
            }
            _ => {}
        }
    }

    /// 无头绘制一张气泡卡片，收集所有形状的颜色。
    fn bubble_colors(severity: Severity) -> Vec<Color32> {
        let ctx = test_context();
        let content = BubbleCardContent {
            title: "通知标题",
            body: "通知正文",
            severity,
            actions: &[],
            title_tint: None,
            countdown: None,
        };
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = draw_bubble_card(ui, card(), &content, native_style());
            });
        });
        let mut colors = Vec::new();
        for clipped in &output.shapes {
            collect_shape_colors(&clipped.shape, &mut colors);
        }
        colors
    }

    /// 统计无头渲染出的动作按钮背景数（未悬停时填充 alpha 为 32）。
    fn rendered_action_button_count(actions: &[Action]) -> usize {
        let ctx = test_context();
        let content = BubbleCardContent {
            title: "通知标题",
            body: "通知正文",
            severity: Severity::Reminder,
            actions,
            title_tint: None,
            countdown: None,
        };
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = draw_bubble_card(ui, card(), &content, native_style());
            });
        });
        let mut colors = Vec::new();
        for clipped in &output.shapes {
            collect_shape_colors(&clipped.shape, &mut colors);
        }
        colors.iter().filter(|color| color.a() == 32).count()
    }

    #[test]
    fn bubble_icon_and_border_use_the_severity_color() {
        let all = [Severity::Reminder, Severity::Warning, Severity::Urgent];
        for severity in all {
            let expected = crate::ui::icons::severity_style(severity).color;
            let colors = bubble_colors(severity);
            assert!(
                colors.contains(&expected),
                "{severity:?} 气泡应以级别色绘制图标与边框：{expected:?}"
            );
            for other in all {
                if other != severity {
                    let other = crate::ui::icons::severity_style(other).color;
                    assert!(
                        !colors.contains(&other),
                        "{severity:?} 气泡不应混入其他级别的配色：{other:?}"
                    );
                }
            }
        }
    }

    fn close() -> Rect {
        rect(382.0, 32.0, 22.0, 22.0)
    }

    fn actions() -> Vec<Rect> {
        vec![rect(72.0, 88.0, 68.0, 22.0), rect(148.0, 88.0, 80.0, 22.0)]
    }

    /// 无头渲染一张卡片，返回所有矩形形状（几何 + 填充色）。
    fn rendered_rects(style: BubbleCardStyle) -> Vec<(egui::Rect, Color32)> {
        let ctx = test_context();
        let content = BubbleCardContent {
            title: "通知标题",
            body: "通知正文",
            severity: Severity::Reminder,
            actions: &[],
            title_tint: None,
            countdown: None,
        };
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = draw_bubble_card(ui, card(), &content, style);
            });
        });
        let mut rects = Vec::new();
        for clipped in &output.shapes {
            if let egui::Shape::Rect(rect) = &clipped.shape {
                rects.push((rect.rect, rect.fill));
            }
        }
        rects
    }

    fn skin_style(id: &'static str, scale: f32, card_opacity: f32) -> BubbleCardStyle {
        let skin = crate::ui::bubble::skin::BubbleSkin::by_id(id);
        BubbleCardStyle {
            palette: skin.palette(false),
            shape: skin.shape(),
            card_opacity,
            frame_opacity: 1.0,
            scale,
            font_size: crate::core::config::BUBBLE_FONT_SIZE_DEFAULT,
        }
    }

    #[test]
    fn native_keeps_the_default_shape_and_severity_border() {
        let card_rect = card();
        let rects = rendered_rects(skin_style("native", 1.0, 96.0 / 100.0));
        let fills: Vec<Color32> = rects
            .iter()
            .filter(|(rect, _)| *rect == card_rect)
            .map(|(_, fill)| *fill)
            .collect();
        // 说明：卡片填充可能因裁剪产生多个同位置矩形，这里只要任一命中即可。
        // 绘制结果应等于「native 卡片色 + 用户不透明度 0.96」的预期填充。
        let expected = card_fill(native_style().palette.card, 0.96, 1.0);
        assert!(
            fills.contains(&expected),
            "默认卡片填充应为 {expected:?}，实际：{fills:?}"
        );

        // 描边取级别色：卡片描边颜色应与提醒级别一致（由 shaped rect 的 stroke 体现）。
        let ctx = test_context();
        let content = BubbleCardContent {
            title: "通知标题",
            body: "通知正文",
            severity: Severity::Warning,
            actions: &[],
            title_tint: None,
            countdown: None,
        };
        let style = skin_style("native", 1.0, 0.96);
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = draw_bubble_card(ui, card(), &content, style);
            });
        });
        let warning = icons::severity_style(Severity::Warning).color;
        assert!(
            output.shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::Shape::Rect(rect) if rect.stroke.color == warning)
            }),
            "native 描边应为级别色"
        );
    }

    /// 无头渲染卡片，返回所有绿色倒计时线条矩形。
    fn countdown_bars(severity: Severity, countdown: Option<f32>) -> Vec<egui::Rect> {
        let ctx = test_context();
        let content = BubbleCardContent {
            title: "通知标题",
            body: "通知正文",
            severity,
            actions: &[],
            title_tint: None,
            countdown,
        };
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = draw_bubble_card(ui, card(), &content, native_style());
            });
        });
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) if rect.fill == COUNTDOWN_COLOR => Some(rect.rect),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn animation_repaint_interval_stays_above_egui_predicted_dt() {
        // egui 会从请求间隔中扣除默认 predicted_dt（1/60 秒）；等于或小于它会被截成
        // 0 延迟，多气泡持续立即重绘时会互相饿死重绘，导致旧气泡进度条冻结。
        assert!(FRAME_REPAINT_AFTER > Duration::from_secs_f32(1.0 / 60.0));
    }

    #[test]
    fn countdown_line_hugs_bottom_straight_edge_and_shrinks_with_fraction() {
        let card_rect = card();
        let inset = crate::ui::bubble::skin::BubbleSkin::by_id("native").radius;
        let straight = card_rect.width() - inset * 2.0;
        let full = countdown_bars(Severity::Reminder, Some(1.0));
        assert_eq!(full.len(), 1, "限时气泡应绘制一条倒计时线条：{full:?}");
        assert!(
            (full[0].width() - straight).abs() < 0.01,
            "满格线宽应覆盖底部直段：{:?}",
            full[0]
        );
        assert!((full[0].left() - (card_rect.left() + inset)).abs() < 0.01);
        assert!((full[0].bottom() - card_rect.bottom()).abs() < 0.01);
        assert!((full[0].height() - COUNTDOWN_HEIGHT).abs() < 0.01);

        let quarter = countdown_bars(Severity::Warning, Some(0.25));
        assert_eq!(quarter.len(), 1);
        assert!(
            (quarter[0].width() - straight * 0.25).abs() < 0.01,
            "线宽应随剩余比例收缩：{:?}",
            quarter[0]
        );
        assert!(
            (quarter[0].left() - full[0].left()).abs() < 0.01,
            "左端固定不动"
        );

        assert!(
            countdown_bars(Severity::Urgent, None).is_empty(),
            "常驻气泡不画倒计时"
        );
        assert!(
            countdown_bars(Severity::Reminder, Some(0.0)).is_empty(),
            "比例为零不画残留线"
        );
    }

    #[test]
    fn obsidian_edge_bar_hugs_the_left_edge_at_both_scales() {
        let accent = crate::ui::bubble::skin::BubbleSkin::by_id("obsidian")
            .palette(false)
            .accent;
        for scale in [0.8_f32, 1.5] {
            let style = skin_style("obsidian", scale, 1.0);
            let card = card();
            let rects = rendered_rects(style);
            let (bar, _) = rects
                .iter()
                .find(|(rect, color)| *color == accent && (rect.left() - card.left()).abs() < 0.01)
                .expect("曜石应绘制左侧竖条");
            assert!(
                (bar.width() - 3.0 * scale).abs() < 0.01,
                "竖条宽度应随比例缩放：{}",
                bar.width()
            );
            assert!(
                (bar.top() - card.top()).abs() < 0.01
                    && (bar.bottom() - card.bottom()).abs() < 0.01
            );
        }
    }

    #[test]
    fn pixel_uses_a_single_offset_hard_shadow_that_stays_inside_the_slot_margin() {
        let style = skin_style("pixel", 1.0, 1.0);
        let card = card();
        let rects = rendered_rects(style);
        let shadows: Vec<_> = rects
            .iter()
            .filter(|(_, color)| *color == Color32::from_black_alpha((255.0 * 0.22) as u8))
            .collect();
        assert_eq!(shadows.len(), 1, "像素风应只有一层硬投影");
        let (shadow, _) = shadows[0];
        assert!((shadow.left() - card.left()).abs() < 0.01);
        assert!(
            (shadow.top() - card.top() - 3.0).abs() < 0.01,
            "向下偏移 3 点"
        );
        assert!(
            shadow.bottom() - card.bottom() <= 12.0,
            "外扩不超过槽位余量"
        );
    }

    #[test]
    fn aurora_glow_is_drawn_below_the_card_in_accent_layers() {
        let skin = crate::ui::bubble::skin::BubbleSkin::by_id("aurora");
        let style = BubbleCardStyle {
            palette: skin.palette(false),
            shape: skin.shape(),
            card_opacity: 1.0,
            frame_opacity: 1.0,
            scale: 1.0,
            font_size: crate::core::config::BUBBLE_FONT_SIZE_DEFAULT,
        };
        let ctx = test_context();
        let content = BubbleCardContent {
            title: "通知标题",
            body: "通知正文",
            severity: Severity::Reminder,
            actions: &[],
            title_tint: None,
            countdown: None,
        };
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = draw_bubble_card(ui, card(), &content, style);
            });
        });
        let card_index = output
            .shapes
            .iter()
            .position(
                |clipped| matches!(&clipped.shape, egui::Shape::Rect(rect) if rect.rect == card()),
            )
            .expect("卡片矩形");
        let glow_count = output.shapes[..card_index]
            .iter()
            .filter(|clipped| {
                matches!(&clipped.shape, egui::Shape::Rect(rect)
                    if rect.fill == fade(skin.palette(false).accent, 0.18)
                        || rect.fill == fade(skin.palette(false).accent, 0.10))
            })
            .count();
        assert_eq!(glow_count, 2, "两层辉光都应在卡片之下绘制");
    }

    #[test]
    fn translucent_card_keeps_readable_alpha_floor_only_for_user_opacity() {
        let frosted = crate::ui::bubble::skin::BubbleSkin::by_id("frosted").palette(false);
        let low = card_fill(frosted.card, 0.2, 1.0);
        assert!(
            low.a() as f32 / 255.0 >= 0.25,
            "低不透明度下有效 alpha 不应低于 0.25：{}",
            low.a()
        );
        let entry = card_fill(frosted.card, 0.2, 0.0);
        assert_eq!(entry.a(), 0, "入场淡入不受下限影响");
        let native = crate::ui::bubble::skin::BubbleSkin::by_id("native").palette(false);
        assert_eq!(
            card_fill(native.card, 0.4, 1.0).a(),
            (255.0_f32 * 0.4).round() as u8
        );
    }

    #[test]
    fn bubble_card_draws_in_a_plain_ui_without_a_viewport() {
        let ctx = test_context();
        let actions = vec![crate::core::notify::Action::new(
            "查看",
            "https://example.com",
        )];
        let content = BubbleCardContent {
            title: "通知标题",
            body: "通知正文",
            severity: crate::core::notify::Severity::Reminder,
            actions: &actions,
            title_tint: None,
            countdown: None,
        };
        let mut clicked = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                clicked = draw_bubble_card(ui, card(), &content, native_style());
            });
        });
        assert_eq!(clicked, None);
    }

    #[test]
    fn close_button_click_never_runs_the_card_action() {
        assert_eq!(
            click_target(Some(pos2(390.0, 40.0)), card(), close(), &actions(), true),
            Some(ClickTarget::Close)
        );
    }

    #[test]
    fn action_buttons_take_priority_over_the_card() {
        assert_eq!(
            click_target(Some(pos2(80.0, 96.0)), card(), close(), &actions(), true),
            Some(ClickTarget::Action(0))
        );
        assert_eq!(
            click_target(Some(pos2(160.0, 96.0)), card(), close(), &actions(), true),
            Some(ClickTarget::Action(1))
        );
    }

    fn three_actions() -> Vec<Action> {
        vec![
            Action::new("打开", "https://example.com"),
            Action::later("稍后"),
            Action::done("已完成"),
        ]
    }

    #[test]
    fn bubble_card_renders_three_action_buttons_when_provided() {
        assert_eq!(rendered_action_button_count(&three_actions()), 3);
    }

    #[test]
    fn two_action_buttons_still_render_without_regression() {
        let actions = vec![
            Action::new("一", "https://example.com/1"),
            Action::new("二", "https://example.com/2"),
        ];
        assert_eq!(rendered_action_button_count(&actions), 2);
    }

    #[test]
    fn later_and_done_clicks_dispatch_to_callbacks_and_urls_open_directly() {
        let notification = crate::core::notify::Notification::reminder("标题", "正文")
            .with_actions(three_actions());
        assert_eq!(
            resolve_action(&notification, ClickTarget::Action(0)),
            Some(ActionInvocation::OpenUrl("https://example.com".to_owned()))
        );
        assert_eq!(
            resolve_action(&notification, ClickTarget::Action(1)),
            Some(ActionInvocation::Callback(Action::later("稍后")))
        );
        assert_eq!(
            resolve_action(&notification, ClickTarget::Action(2)),
            Some(ActionInvocation::Callback(Action::done("已完成")))
        );
        assert_eq!(
            resolve_action(&notification, ClickTarget::Card),
            Some(ActionInvocation::OpenUrl("https://example.com".to_owned()))
        );
        assert_eq!(resolve_action(&notification, ClickTarget::Close), None);
    }

    #[test]
    fn restart_app_click_dispatches_to_callback() {
        let notification = crate::core::notify::Notification::urgent("新版本已就绪", "正文")
            .with_actions([Action::restart_app("重启软件")]);
        assert_eq!(
            resolve_action(&notification, ClickTarget::Action(0)),
            Some(ActionInvocation::Callback(Action::restart_app("重启软件")))
        );
        assert_eq!(
            resolve_action(&notification, ClickTarget::Card),
            Some(ActionInvocation::Callback(Action::restart_app("重启软件"))),
            "主动作即整卡点击行为"
        );
    }

    #[test]
    fn url_only_two_actions_keep_the_existing_click_behavior() {
        let notification = crate::core::notify::Notification::reminder("标题", "正文")
            .with_actions([
                Action::new("一", "https://example.com/1"),
                Action::new("二", "https://example.com/2"),
            ]);
        assert_eq!(
            resolve_action(&notification, ClickTarget::Action(0)),
            Some(ActionInvocation::OpenUrl(
                "https://example.com/1".to_owned()
            ))
        );
        assert_eq!(
            resolve_action(&notification, ClickTarget::Action(1)),
            Some(ActionInvocation::OpenUrl(
                "https://example.com/2".to_owned()
            ))
        );
        assert_eq!(
            resolve_action(&notification, ClickTarget::Card),
            Some(ActionInvocation::OpenUrl(
                "https://example.com/1".to_owned()
            ))
        );
    }

    #[test]
    fn click_on_card_body_runs_the_primary_action() {
        assert_eq!(
            click_target(Some(pos2(200.0, 60.0)), card(), close(), &actions(), true),
            Some(ClickTarget::Card)
        );
    }

    #[test]
    fn click_without_actions_has_no_side_effect() {
        assert_eq!(
            click_target(Some(pos2(200.0, 60.0)), card(), close(), &[], false),
            None
        );
        assert_eq!(click_target(None, card(), close(), &[], false), None);
        assert_eq!(
            click_target(Some(pos2(500.0, 500.0)), card(), close(), &actions(), true),
            None,
            "卡片外的点击不属于这条气泡"
        );
    }

    /// 无头渲染卡片，返回除关闭按钮「×」外所有文本的合并矩形。
    fn rendered_text_block(content: &BubbleCardContent<'_>, style: BubbleCardStyle) -> Rect {
        let ctx = test_context();
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = draw_bubble_card(ui, card(), content, style);
            });
        });
        let mut bounds: Option<Rect> = None;
        for clipped in &output.shapes {
            let egui::Shape::Text(text) = &clipped.shape else {
                continue;
            };
            if text.galley.text() == "×" {
                continue;
            }
            let mut rect = text.galley.rect.translate(text.pos.to_vec2());
            // 按钮标签只有一行小字，按按钮行高还原其占位，避免拉偏整块中心。
            if rect.height() < 16.0 {
                rect = Rect::from_center_size(rect.center(), vec2(rect.width(), ACTION_HEIGHT));
            }
            bounds = Some(match bounds {
                Some(current) => current.union(rect),
                None => rect,
            });
        }
        bounds.expect("卡片应绘制文本")
    }

    fn card_content<'a>(
        title: &'a str,
        body: &'a str,
        actions: &'a [Action],
    ) -> BubbleCardContent<'a> {
        BubbleCardContent {
            title,
            body,
            severity: Severity::Reminder,
            actions,
            title_tint: None,
            countdown: None,
        }
    }

    #[test]
    fn text_block_is_vertically_centered_on_the_icon_for_all_content_shapes() {
        let style = skin_style("native", 1.0, 1.0);
        let two_actions = vec![
            Action::new("稍后", "https://example.com/later"),
            Action::new("完成", "https://example.com/done"),
        ];
        let cases = [
            card_content("通知标题", "一行正文", &[]),
            card_content(
                "通知标题",
                "这是一段足够长的正文，会在卡片宽度内折成两行，用于验证两行内容仍然整体居中。",
                &[],
            ),
            card_content("通知标题", "一行正文", &two_actions),
        ];
        let icon_center = card().center().y;
        for content in &cases {
            let block = rendered_text_block(content, style);
            let center = (block.top() + block.bottom()) / 2.0;
            assert!(
                (center - icon_center).abs() <= 3.0,
                "文本块中心 {center} 应贴近图标中心 {icon_center}，block={block:?}"
            );
        }
    }

    #[test]
    fn card_height_stays_fixed_for_every_content_shape() {
        // 三种内容组合的卡片矩形完全一致：高度不随内容增长。
        let style = skin_style("native", 1.0, 1.0);
        let two_actions = vec![Action::new("稍后", "https://example.com/later")];
        for content in [
            card_content("通知标题", "一行正文", &[]),
            card_content(
                "通知标题",
                "这是一段足够长的正文，会在卡片宽度内折成两行，用于验证高度不随内容变化。",
                &[],
            ),
            card_content("通知标题", "一行正文", &two_actions),
        ] {
            let ctx = test_context();
            let output = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = draw_bubble_card(ui, card(), &content, style);
                });
            });
            let card_rect = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect) if rect.rect == card() => Some(rect.rect),
                    _ => None,
                })
                .next()
                .expect("应绘制卡片背景");
            assert_eq!(card_rect.height(), 96.0, "卡片高度必须固定");
        }
    }
}
