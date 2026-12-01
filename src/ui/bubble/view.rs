//! 单条气泡的 egui 绘制与交互（在 deferred viewport 的回调里运行）。

use std::sync::Mutex;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, Stroke, StrokeKind,
    ViewportClass,
};

use crate::platform::win::screen;
use crate::ui::bubble::layout::{self, Anchor, BubbleMetrics, RectPx};
use crate::ui::bubble::life::Phase;
use crate::ui::bubble::BubbleState;
use crate::ui::theme;

const RADIUS: f32 = 16.0;
const ICON_SIZE: f32 = 34.0;
const CLOSE_SIZE: f32 = 22.0;
/// 卡片背景基础不透明度（plan.md §2.2：默认 96%，M1-02 先固定）。
const CARD_OPACITY: f32 = 0.96;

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

    // 2. 原生窗口：找到、补样式、按物理像素定位。
    let ppp = ctx.pixels_per_point().max(0.1);
    let metrics = BubbleMetrics::default();
    let target = screen::target_display(false);
    let placement = layout::place(target.work, Anchor::BottomRight, target.scale, &metrics);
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
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            let painter = ui.painter();
            paint_shadow(painter, card_rect, frame.opacity);
            painter.rect(
                card_rect,
                CornerRadius::same(RADIUS as u8),
                fade(palette.card, CARD_OPACITY * frame.opacity),
                Stroke::new(1.0_f32, fade(palette.border, frame.opacity)),
                StrokeKind::Inside,
            );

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
            );
            let title_height = title.size().y;
            let body_height = body.size().y;
            let content_height = title_height + 4.0 + body_height;
            let top = card_rect.center().y - content_height / 2.0;
            painter.galley(
                pos2(text_left, top),
                title,
                fade(palette.title, frame.opacity),
            );
            painter.galley(
                pos2(text_left, top + title_height + 4.0),
                body,
                fade(palette.body, frame.opacity),
            );
        });

    // 4. 悬停暂停与命中区域（窗口内物理像素）。
    state.life.set_hovered(hovered_card);
    if close_requested {
        state.life.request_close();
        state.anim.begin_exit();
    }
    state.window.set_hit_rect(hit);

    // 5. 重绘调度：入场/退场按 60fps；展示期固定 250ms 轮询系统光标，
    //    悬停进入与离开都靠它，不依赖无激活窗口可能缺失的鼠标事件。
    if state.anim.is_moving() || state.life.phase() == Phase::Entering {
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

/// 按宽度换行并最多显示两行，超出用省略号截断。
fn layout_wrapped(
    ctx: &egui::Context,
    text: &str,
    font: FontId,
    color: Color32,
    wrap_width: f32,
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
        max_rows: 2,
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
