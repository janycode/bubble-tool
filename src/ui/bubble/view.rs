//! 单条气泡的 egui 绘制与交互（在 deferred viewport 的回调里运行）。

use std::sync::Mutex;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, Stroke, StrokeKind,
    ViewportClass,
};

use crate::ui::bubble::layout::RectPx;
use crate::ui::bubble::life::Phase;
use crate::ui::bubble::BubbleState;
use crate::ui::theme;

const RADIUS: f32 = 16.0;
const ICON_SIZE: f32 = 34.0;
const CLOSE_SIZE: f32 = 22.0;
/// 动作按钮高度、最大文案宽度与按钮间距（逻辑点）。
const ACTION_HEIGHT: f32 = 22.0;
const ACTION_MAX_TEXT: f32 = 110.0;
const ACTION_GAP: f32 = 8.0;
/// 有动作按钮时，标题/正文距卡片顶部的内边距。
const TOP_PADDING: f32 = 10.0;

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

    // 1. 时间推进（注入 dt，便于动画帧率无关）。
    let now = Instant::now();
    let elapsed = (now - state.last_tick).as_secs_f32();
    state.last_tick = now;
    // 计时用真实经过时间（休眠唤醒后可能一次跳很多），动画限幅避免一帧跨太远。
    state.life.tick(Duration::from_secs_f32(elapsed));
    let dt = elapsed.clamp(0.0, 0.1);

    if state.life.phase() == Phase::Exiting && !state.anim.is_exiting() {
        state.anim.begin_exit();
    }
    let frame = state.anim.step(dt);

    if state.life.phase() == Phase::Exiting && state.anim.exit_finished() {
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

    // 2. 原生窗口：找到、补样式、按物理像素定位。落点由管理器按锚点、槽位与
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

    // 3. 绘制。卡片在窗口内的偏移与尺寸都由物理像素布局反推，窗口 DPI 与
    //    布局 scale 短暂不一致时卡片也不会溢出窗口。
    let palette = theme::bubble_palette(ctx.style().visuals.dark_mode);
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

    let mut close_requested = false;
    let mut action_url: Option<String> = None;
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            let painter = ui.painter();
            paint_shadow(painter, card_rect, frame.opacity);
            // 透明度只作用于卡片背景；文字、图标与整体淡入淡出不受影响。
            painter.rect(
                card_rect,
                CornerRadius::same(RADIUS as u8),
                fade(palette.card, state.card_opacity * frame.opacity),
                Stroke::new(1.0_f32, fade(palette.border, frame.opacity)),
                StrokeKind::Inside,
            );

            let actions = &state.notification.actions;
            // 整卡点击执行主动作；子控件在之后注册（层级更高），再用命中位置兜底，
            // 保证关闭按钮与动作按钮的点击不会误触整卡。
            let card_response = (!actions.is_empty())
                .then(|| ui.interact(card_rect, ui.id().with("card"), egui::Sense::click()));
            let mut child_rects: Vec<Rect> = Vec::new();

            let icon_rect = Rect::from_center_size(
                pos2(
                    card_rect.left() + 14.0 + ICON_SIZE / 2.0,
                    card_rect.center().y,
                ),
                vec2(ICON_SIZE, ICON_SIZE),
            );
            painter.rect_filled(
                icon_rect,
                CornerRadius::same(10),
                fade(palette.accent, frame.opacity),
            );
            painter.text(
                icon_rect.center(),
                Align2::CENTER_CENTER,
                "i",
                FontId::proportional(17.0),
                fade(Color32::WHITE, frame.opacity),
            );

            let close_rect = Rect::from_min_size(
                pos2(card_rect.right() - 10.0 - CLOSE_SIZE, card_rect.top() + 8.0),
                vec2(CLOSE_SIZE, CLOSE_SIZE),
            );
            child_rects.push(close_rect);
            let close_response =
                ui.interact(close_rect, ui.id().with("close"), egui::Sense::click());
            if close_response.hovered() {
                ui.painter().rect_filled(
                    close_rect,
                    CornerRadius::same((CLOSE_SIZE / 2.0) as u8),
                    fade(palette.close_hover_bg, frame.opacity),
                );
            }
            let close_color = if close_response.hovered() {
                palette.close_hover
            } else {
                palette.close
            };
            ui.painter().text(
                close_rect.center(),
                Align2::CENTER_CENTER,
                "×",
                theme::close_font(),
                fade(close_color, frame.opacity),
            );
            if close_response.clicked() {
                close_requested = true;
            }
            let _ = close_response.on_hover_cursor(egui::CursorIcon::PointingHand);

            let text_left = icon_rect.right() + 12.0;
            let text_width = (close_rect.left() - 8.0 - text_left).max(20.0);
            let title = painter.layout_no_wrap(
                state.notification.title.clone(),
                theme::title_font(),
                fade(palette.title, frame.opacity),
            );
            let body = layout_wrapped(
                ctx,
                &state.notification.body,
                theme::body_font(),
                fade(palette.body, frame.opacity),
                text_width,
                if actions.is_empty() { 2 } else { 1 },
            );
            let title_height = title.size().y;
            let (title_top, body_top) = if actions.is_empty() {
                // 无动作：标题 + 最多两行正文整块居中。
                let top = card_rect.center().y - (title_height + 4.0 + body.size().y) / 2.0;
                (top, top + title_height + 4.0)
            } else {
                // 有动作：文本靠上，给底部按钮留出空间。
                let top = card_rect.top() + TOP_PADDING;
                (top, top + title_height + 2.0)
            };
            painter.galley(
                pos2(text_left, title_top),
                title,
                fade(palette.title, frame.opacity),
            );
            painter.galley(
                pos2(text_left, body_top),
                body,
                fade(palette.body, frame.opacity),
            );

            // 动作按钮：最多两个，按通知里的顺序从左到右排。
            let button_y = card_rect.bottom() - TOP_PADDING - ACTION_HEIGHT;
            let mut button_x = text_left;
            for (index, action) in actions.iter().enumerate() {
                let label = layout_wrapped(
                    ctx,
                    &action.label,
                    theme::action_font(),
                    fade(palette.accent, frame.opacity),
                    ACTION_MAX_TEXT,
                    1,
                );
                let width = (label.size().x + 20.0).clamp(48.0, ACTION_MAX_TEXT + 20.0);
                if button_x + width > card_rect.right() - 12.0 {
                    break;
                }
                let rect =
                    Rect::from_min_size(pos2(button_x, button_y), vec2(width, ACTION_HEIGHT));
                child_rects.push(rect);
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
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::same(6),
                    fade(background, frame.opacity),
                );
                ui.painter().galley(
                    pos2(
                        rect.center().x - label.size().x / 2.0,
                        rect.center().y - label.size().y / 2.0,
                    ),
                    label,
                    fade(palette.accent, frame.opacity),
                );
                if response.clicked() {
                    action_url = Some(action.url.clone());
                }
                let _ = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                button_x += width + ACTION_GAP;
            }

            // 整卡点击：指针落点不在关闭/动作按钮上才执行主动作。
            if let Some(response) = card_response {
                let on_child = response
                    .interact_pointer_pos()
                    .is_some_and(|pos| child_rects.iter().any(|rect| rect.contains(pos)));
                if response.clicked() && !on_child {
                    if let Some(action) = state.notification.primary_action() {
                        action_url = Some(action.url.clone());
                    }
                }
                if response.hovered() && !on_child {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            }
        });

    if let Some(url) = action_url {
        if let Err(error) = crate::platform::win::win_util::open_url(&url) {
            tracing::warn!(%error, %url, "打开通知动作链接失败");
        }
    }

    // 4. 悬停暂停与命中区域（窗口内物理像素）。
    state.life.set_hovered(hovered_card);
    if close_requested {
        state.life.request_close();
        state.anim.begin_exit();
    }
    state.window.set_hit_rect(hit);

    // 5. 重绘调度：入场/退场/槽位收缩按 60fps；展示期固定 250ms 轮询系统光标，
    //    悬停进入与离开都靠它，不依赖无激活窗口可能缺失的鼠标事件。
    if state.anim.is_moving() || state.life.phase() == Phase::Entering || !state.stack.settled() {
        ctx.request_repaint_after(Duration::from_secs_f32(1.0 / 60.0));
    } else if state.life.phase() == Phase::Shown {
        ctx.request_repaint_after(Duration::from_millis(250));
    }
}

/// 多层半透明轮廓近似柔和阴影（不依赖 GPU 模糊）。
fn paint_shadow(painter: &egui::Painter, card: Rect, opacity: f32) {
    if opacity <= 0.01 {
        return;
    }
    for (grow, alpha) in [(12.0f32, 0.035f32), (8.5, 0.045), (5.5, 0.06), (2.5, 0.08)] {
        let rect = card.expand(grow * 0.8).translate(vec2(0.0, grow * 0.35));
        let color = Color32::from_black_alpha((255.0 * alpha * opacity) as u8);
        painter.rect_filled(rect, CornerRadius::same((RADIUS + grow) as u8), color);
    }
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
