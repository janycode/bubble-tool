//! 气泡组：viewport 的创建/回收、动画与生命周期调度。
//!
//! M1-02 只有一条气泡；「新事件打断」通过复用同一条气泡实现：
//! 新通知替换内容、重置计时，动画目标切回入场态，弹簧保留速度因此不会跳变。
//! 多条堆叠与队列在 #4/#5 扩展。

pub mod layout;
pub(crate) mod life;
mod view;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui;
use tracing::debug;

use crate::core::notify::Notification;
use crate::platform::win::bubble_window::BubbleWindow;
use crate::platform::win::screen;
use crate::ui::anim::Spring;

use layout::{Anchor, BubbleMetrics, Placement};

pub use life::REMINDER_VISIBLE;

/// 入场时卡片从右侧滑入的距离（逻辑点）。
pub const SLIDE_DISTANCE: f32 = 48.0;

/// 单条气泡的弹簧动画：水平位移 + 整体不透明度。
#[derive(Debug)]
pub struct BubbleAnim {
    slide: Spring,
    fade: Spring,
    exiting: bool,
}

/// 当前帧的动画输出。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimFrame {
    /// 相对静止位置的横向偏移（逻辑点，向右为正）。
    pub offset: f32,
    /// 整体不透明度（0–1）。
    pub opacity: f32,
}

impl BubbleAnim {
    /// 从屏幕外、全透明开始入场。
    pub fn entering() -> Self {
        let mut anim = Self {
            slide: Spring::new(SLIDE_DISTANCE, 330.0, 0.7),
            fade: Spring::new(0.0, 260.0, 0.9),
            exiting: false,
        };
        anim.begin_entry();
        anim
    }

    /// 切回入场目标；保留当前速度，用于「新事件打断」。
    pub fn begin_entry(&mut self) {
        self.exiting = false;
        self.slide.target = 0.0;
        self.fade.target = 1.0;
    }

    /// 开始退场；重复调用无副作用。
    pub fn begin_exit(&mut self) {
        if self.exiting {
            return;
        }
        self.exiting = true;
        self.slide.target = SLIDE_DISTANCE;
        self.fade.target = 0.0;
    }

    pub fn step(&mut self, dt: f32) -> AnimFrame {
        self.slide.step(dt);
        self.fade.step(dt);
        AnimFrame {
            offset: self.slide.pos,
            opacity: self.fade.pos.clamp(0.0, 1.0),
        }
    }

    /// 入场动画已到位。
    pub fn entry_settled(&self) -> bool {
        !self.exiting && self.slide.settled(SLIDE_DISTANCE) && self.fade.settled(1.0)
    }

    /// 退场动画已到位，可以隐藏窗口。
    pub fn exit_finished(&self) -> bool {
        self.exiting && self.slide.settled(SLIDE_DISTANCE) && self.fade.settled(1.0)
    }

    pub fn is_exiting(&self) -> bool {
        self.exiting
    }

    pub fn is_moving(&self) -> bool {
        !self.slide.settled(SLIDE_DISTANCE) || !self.fade.settled(1.0)
    }
}

/// 一条活动气泡的共享状态；deferred viewport 回调与主线程共用。
pub(crate) struct BubbleState {
    pub(crate) notification: Notification,
    pub(crate) anim: BubbleAnim,
    pub(crate) life: life::BubbleLife,
    pub(crate) window: BubbleWindow,
    pub(crate) last_tick: Instant,
    /// 创建时选定的显示器；气泡生命周期内固定在它上面。
    pub(crate) target: screen::TargetDisplay,
    /// 当前落点（物理像素），管理器按最新锚点刷新。
    pub(crate) placement: Placement,
    pub(crate) finished: bool,
}

impl BubbleState {
    fn new(
        notification: Notification,
        serial: u64,
        target: screen::TargetDisplay,
        placement: Placement,
    ) -> Self {
        Self {
            notification,
            anim: BubbleAnim::entering(),
            life: life::BubbleLife::new(REMINDER_VISIBLE),
            window: BubbleWindow::new(serial),
            last_tick: Instant::now(),
            target,
            placement,
            finished: false,
        }
    }
}

struct ActiveBubble {
    viewport: egui::ViewportId,
    shared: Arc<Mutex<BubbleState>>,
}

/// 气泡组管理器：由根 viewport 每帧驱动。
pub struct BubbleManager {
    next_serial: u64,
    bubbles: Vec<ActiveBubble>,
    metrics: BubbleMetrics,
    anchor: Anchor,
    follow_cursor_monitor: bool,
}

impl BubbleManager {
    pub fn new() -> Self {
        Self {
            next_serial: 0,
            bubbles: Vec::new(),
            metrics: BubbleMetrics::default(),
            anchor: Anchor::default(),
            follow_cursor_monitor: false,
        }
    }

    /// 应用外观设置：锚点与显示器策略。锚点改动立即重排当前气泡；
    /// 显示器策略在气泡创建时生效（已在屏上的气泡不会随鼠标漂移）。
    pub fn configure(&mut self, anchor: Anchor, follow_cursor_monitor: bool) {
        self.anchor = anchor;
        self.follow_cursor_monitor = follow_cursor_monitor;
    }

    /// 显示一条通知。已有气泡时复用并打断当前动画，否则创建新 viewport。
    pub fn show(&mut self, notification: Notification) {
        for bubble in &self.bubbles {
            if let Ok(mut state) = bubble.shared.lock() {
                if !state.finished {
                    debug!(id = ?bubble.viewport, "已有气泡，复用并重置计时");
                    state.notification = notification;
                    state.life.retrigger();
                    state.anim.begin_entry();
                    return;
                }
            }
        }

        // 目标显示器只在创建时选定：鼠标随后移开不会让已上屏的气泡跟着跳。
        let target = screen::target_display(self.follow_cursor_monitor);
        let placement = layout::place(target.work, self.anchor, target.scale, &self.metrics);
        self.next_serial += 1;
        let serial = self.next_serial;
        let shared = Arc::new(Mutex::new(BubbleState::new(
            notification,
            serial,
            target,
            placement,
        )));
        self.bubbles.push(ActiveBubble {
            viewport: egui::ViewportId::from_hash_of(("bubble-tool", serial)),
            shared,
        });
    }

    /// 根 viewport 每帧调用：回收已退场气泡，并重新登记所有活动 viewport。
    pub fn update(&mut self, ctx: &egui::Context) {
        self.bubbles.retain(|bubble| {
            let finished = bubble
                .shared
                .lock()
                .map(|state| state.finished)
                .unwrap_or(true);
            if finished {
                debug!(id = ?bubble.viewport, "气泡已退场，回收 viewport");
            }
            !finished
        });

        for bubble in &self.bubbles {
            let Ok(mut state) = bubble.shared.lock() else {
                continue;
            };
            // 锚点改动即时反映到已显示的气泡：下一帧就换位置。
            state.placement = layout::place(
                state.target.work,
                self.anchor,
                state.target.scale,
                &self.metrics,
            );
            let placement = state.placement;
            let scale = state.target.scale;
            let title = state.window.title().to_owned();
            drop(state);

            // 初始尺寸与位置按物理像素除以该屏缩放给出；egui 会再乘主屏缩放后
            // 交给 winit。首帧即被 SetWindowPos 精确覆盖，这里只求大方向正确。
            let builder = egui::ViewportBuilder::default()
                .with_title(title)
                .with_inner_size(egui::vec2(
                    placement.window.width as f32 / scale,
                    placement.window.height as f32 / scale,
                ))
                .with_position(egui::pos2(
                    placement.window.x as f32 / scale,
                    placement.window.y as f32 / scale,
                ))
                .with_decorations(false)
                .with_resizable(false)
                .with_transparent(true)
                .with_always_on_top()
                .with_taskbar(false)
                .with_active(false);
            let shared = bubble.shared.clone();
            ctx.show_viewport_deferred(bubble.viewport, builder, move |ctx, class| {
                view::show(ctx, class, &shared);
            });
        }
    }
}

impl Default for BubbleManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_starts_slid_out_and_transparent() {
        let anim = BubbleAnim::entering();
        let frame = AnimFrame {
            offset: anim.slide.pos,
            opacity: anim.fade.pos,
        };
        assert_eq!(frame.offset, SLIDE_DISTANCE);
        assert_eq!(frame.opacity, 0.0);
    }

    #[test]
    fn entry_settles_at_rest_after_about_half_a_second() {
        let mut anim = BubbleAnim::entering();
        for _ in 0..40 {
            anim.step(1.0 / 60.0);
        }
        assert!(anim.entry_settled(), "40 帧后应已入场到位");
        let frame = anim.step(1.0 / 60.0);
        assert!(frame.offset.abs() < 0.5, "offset {}", frame.offset);
        assert!((frame.opacity - 1.0).abs() < 0.01);
    }

    #[test]
    fn exit_interrupts_entry_without_jump() {
        let mut anim = BubbleAnim::entering();
        for _ in 0..10 {
            anim.step(1.0 / 60.0);
        }
        let before = AnimFrame {
            offset: anim.slide.pos,
            opacity: anim.fade.pos,
        };
        anim.begin_exit();
        let after = AnimFrame {
            offset: anim.slide.pos,
            opacity: anim.fade.pos,
        };
        assert_eq!(before, after, "切换目标不应改变当前帧输出");
        assert!(anim.is_exiting());

        for _ in 0..60 {
            anim.step(1.0 / 60.0);
        }
        assert!(anim.exit_finished());
        let frame = anim.step(1.0 / 60.0);
        assert!(
            frame.offset > SLIDE_DISTANCE - 1.0,
            "offset {}",
            frame.offset
        );
        assert!(frame.opacity < 0.01);
    }

    #[test]
    fn new_event_revives_exiting_bubble() {
        let mut anim = BubbleAnim::entering();
        for _ in 0..30 {
            anim.step(1.0 / 60.0);
        }
        anim.begin_exit();
        for _ in 0..20 {
            anim.step(1.0 / 60.0);
        }
        assert!(!anim.exit_finished());
        anim.begin_entry();
        assert!(!anim.is_exiting());
        for _ in 0..60 {
            anim.step(1.0 / 60.0);
        }
        assert!(anim.entry_settled(), "打断后应重新回到入场位置");
    }

    #[test]
    fn tapping_close_during_entry_reverses_without_jump() {
        let mut anim = BubbleAnim::entering();
        for _ in 0..5 {
            anim.step(1.0 / 60.0);
        }
        let opacity_before = anim.fade.pos;
        anim.begin_exit();
        let opacity_after = anim.step(0.0).opacity;
        assert_eq!(opacity_before, opacity_after);
    }
}
