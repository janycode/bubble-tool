//! 气泡组：最多 3 条气泡的 viewport 创建/回收、堆叠槽位、弹簧收缩与生命周期调度。
//!
//! `bubbles` 按「最新在前」保存：下标即堆叠槽位，槽位 0 贴住锚点所在的边。
//! 底部锚点时槽位 0 在最下面、组向上生长；顶部与中部锚点时槽位 0 在最上面、
//! 组向下生长。新通知进入槽位 0，第 4 条丢弃（排队/合并属于 #5）。
//! 气泡退出后其余气泡的下标前移，窗口纵向位置由每条自己的弹簧平滑跟随。

pub mod layout;
pub(crate) mod life;
pub(crate) mod view;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use tracing::{debug, warn};

use crate::core::notify::policy::BubbleHost;
use crate::core::notify::{Notification, Severity};
use crate::platform::win::bubble_window::BubbleWindow;
use crate::platform::win::screen;
use crate::ui::anim::Spring;

use layout::{Anchor, BubbleMetrics, Placement};

pub use life::{REMINDER_VISIBLE, WARNING_VISIBLE};

/// 入场时卡片从右侧滑入的距离（逻辑点）。
pub const SLIDE_DISTANCE: f32 = 48.0;

/// 气泡窗口创建后多久仍未 attach，就判定渲染失败并回退系统通知（plan.md §2.3）。
pub const ATTACH_FALLBACK_DELAY: Duration = Duration::from_millis(1500);

/// 窗口 attach 超时判定（纯逻辑，便于测试）。
pub fn attach_timed_out(created_at: Instant, now: Instant) -> bool {
    now.duration_since(created_at) >= ATTACH_FALLBACK_DELAY
}

/// 同源合并时的轻微向右回弹距离（逻辑点）。
pub const BUMP_NUDGE: f32 = 6.0;

/// 同屏最多同时显示的气泡数（plan.md §2.2）。
pub const MAX_BUBBLES: usize = 3;

/// 卡片背景默认不透明度（plan.md §2.2：96%）。
pub const DEFAULT_CARD_OPACITY: f32 = 0.96;

/// 气泡组的外观与时长设置；由 `BubbleApp` 每帧从设置仓库同步。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BubbleSettings {
    pub anchor: Anchor,
    pub follow_cursor_monitor: bool,
    /// 卡片背景不透明度（0–1），不影响文字与图标。
    pub opacity: f32,
    /// 用户设置的气泡大小比例（0.8–1.5），由外观页调整。
    pub scale: f32,
    /// 警告级气泡的自动消失时长。
    pub warning_visible: Duration,
}

impl Default for BubbleSettings {
    fn default() -> Self {
        Self {
            anchor: Anchor::default(),
            follow_cursor_monitor: false,
            opacity: DEFAULT_CARD_OPACITY,
            scale: 1.0,
            warning_visible: WARNING_VISIBLE,
        }
    }
}

/// 单条气泡窗口的纵向弹簧：槽位变化时平滑移动，不跳变。
#[derive(Debug)]
pub struct StackMotion {
    spring: Spring,
}

impl StackMotion {
    pub fn new(window_y: i32) -> Self {
        Self {
            spring: Spring::new(window_y as f32, 380.0, 0.85),
        }
    }

    /// 更新目标窗口纵坐标（物理像素），保留当前速度。
    pub fn retarget(&mut self, window_y: i32) {
        self.spring.target = window_y as f32;
    }

    /// 推进一帧并返回取整后的窗口纵坐标。
    pub fn step(&mut self, dt: f32) -> i32 {
        self.spring.step(dt);
        self.spring.pos.round() as i32
    }

    /// 已到达目标附近（亚像素判定），可以停止 60fps 重绘。
    pub fn settled(&self) -> bool {
        (self.spring.pos - self.spring.target).abs() < 0.5 && self.spring.vel.abs() < 2.0
    }
}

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

    /// 同源合并的轻微动画反馈：若在退场则先复活，再向右轻推后弹回。
    ///
    /// 用 `max` 而不是累加，连续合并时不会把卡片推得越来越远。
    pub fn bump(&mut self) {
        self.begin_entry();
        self.slide.pos = self.slide.pos.max(BUMP_NUDGE);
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
    /// 当前槽位的目标落点（物理像素），管理器按锚点与槽位刷新。
    pub(crate) placement: Placement,
    /// 窗口纵向位置的弹簧；退出/新增导致槽位变化时平滑移动。
    pub(crate) stack: StackMotion,
    /// 卡片背景不透明度（0–1），由管理器随设置刷新。
    pub(crate) card_opacity: f32,
    /// 用户设置的气泡大小比例，由管理器随设置刷新（影响字体与内边距）。
    pub(crate) user_scale: f32,
    /// 同源合并计数；1 表示未合并，>1 时标题显示「×N」。
    pub(crate) merge_count: u32,
    /// 创建时间，用于判断窗口是否长期未能 attach（渲染失败回退）。
    pub(crate) created_at: Instant,
    /// 是否已请求显示窗口；窗口隐藏创建，首帧绘制后才可见，避免白屏闪烁。
    pub(crate) revealed: bool,
    pub(crate) finished: bool,
}

impl BubbleState {
    fn new(
        notification: Notification,
        serial: u64,
        target: screen::TargetDisplay,
        placement: Placement,
        auto_dismiss: Option<Duration>,
        card_opacity: f32,
        user_scale: f32,
    ) -> Self {
        let life = match auto_dismiss {
            Some(timeout) => life::BubbleLife::new(timeout),
            None => life::BubbleLife::persistent(),
        };
        Self {
            notification,
            anim: BubbleAnim::entering(),
            life,
            window: BubbleWindow::new(serial),
            last_tick: Instant::now(),
            target,
            placement,
            stack: StackMotion::new(placement.window.y),
            card_opacity,
            user_scale,
            merge_count: 1,
            created_at: Instant::now(),
            revealed: false,
            finished: false,
        }
    }

    /// 标题展示文案：合并计数 >1 时追加「×N」（plan.md §2.2）。
    pub(crate) fn display_title(&self) -> String {
        if self.merge_count > 1 {
            format!("{} ×{}", self.notification.title, self.merge_count)
        } else {
            self.notification.title.clone()
        }
    }
}

/// 严重级别 → 自动消失时长；紧急级常驻（`None`）。
fn auto_dismiss_for(severity: Severity, warning_visible: Duration) -> Option<Duration> {
    match severity {
        Severity::Reminder => Some(REMINDER_VISIBLE),
        Severity::Warning => Some(warning_visible),
        Severity::Urgent => None,
    }
}

struct ActiveBubble {
    viewport: egui::ViewportId,
    shared: Arc<Mutex<BubbleState>>,
    /// 合并反馈等主线程触发的改动，需要在下一帧唤醒该 viewport。
    repaint: bool,
}

fn is_live(bubble: &ActiveBubble) -> bool {
    bubble
        .shared
        .lock()
        .map(|state| !state.finished)
        .unwrap_or(false)
}

/// 气泡组管理器：由根 viewport 每帧驱动。
pub struct BubbleManager {
    next_serial: u64,
    /// 最新在最前；下标即堆叠槽位。
    bubbles: Vec<ActiveBubble>,
    metrics: BubbleMetrics,
    settings: BubbleSettings,
}

impl BubbleManager {
    pub fn new() -> Self {
        Self {
            next_serial: 0,
            bubbles: Vec::new(),
            metrics: BubbleMetrics::default(),
            settings: BubbleSettings::default(),
        }
    }

    /// 应用外观与时长设置。位置与透明度改动在下一帧立即反映到已显示的气泡；
    /// 显示器策略在气泡创建时生效（已在屏上的气泡不会随鼠标漂移）。
    pub fn configure(&mut self, settings: BubbleSettings) {
        self.settings = settings;
        self.settings.opacity = self.settings.opacity.clamp(0.0, 1.0);
        self.settings.scale = self.settings.scale.clamp(0.8, 1.5);
        self.metrics.user_scale = self.settings.scale;
    }

    /// 显示一条通知：占用新的槽位；已有 [`MAX_BUBBLES`] 条时丢弃并记日志。
    ///
    /// 等价于 `try_show(...).is_ok()`；运行时走策略引擎的 `try_show`，
    /// 本方法主要供测试与简单调用方使用。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn show(&mut self, notification: Notification) -> bool {
        self.try_show(notification).is_ok()
    }

    /// [`Self::show`] 的可恢复版本：满员时把通知装箱退回给策略队列。
    pub fn try_show(&mut self, notification: Notification) -> Result<(), Box<Notification>> {
        // 先回收已退场的气泡，避免它们在回收前继续占用容量与槽位。
        self.remove_finished();
        if self.bubbles.len() >= MAX_BUBBLES {
            warn!(
                title = %notification.title,
                max = MAX_BUBBLES,
                "气泡已满，通知退回策略队列"
            );
            return Err(Box::new(notification));
        }

        // 目标显示器只在创建时选定：鼠标随后移开不会让已上屏的气泡跟着跳。
        let target = screen::target_display(self.settings.follow_cursor_monitor);
        let count = self.bubbles.len() + 1;
        let placement = layout::place_stack(
            target.work,
            self.settings.anchor,
            target.scale,
            &self.metrics,
            count,
            0,
        );
        let auto_dismiss = auto_dismiss_for(notification.severity, self.settings.warning_visible);
        self.next_serial += 1;
        let serial = self.next_serial;
        let shared = Arc::new(Mutex::new(BubbleState::new(
            notification,
            serial,
            target,
            placement,
            auto_dismiss,
            self.settings.opacity,
            self.metrics.user_scale,
        )));
        self.bubbles.insert(
            0,
            ActiveBubble {
                viewport: egui::ViewportId::from_hash_of(("bubble-tool", serial)),
                shared,
                repaint: false,
            },
        );
        Ok(())
    }

    /// 当前可见气泡数（已退场但尚未回收的不计）。
    pub fn active_count(&self) -> usize {
        self.bubbles.iter().filter(|bubble| is_live(bubble)).count()
    }

    /// 是否有该来源的气泡仍在屏上（已退场但尚未回收的不计）。
    pub fn has_source(&self, source: &str) -> bool {
        self.bubbles.iter().any(|bubble| {
            bubble
                .shared
                .lock()
                .map(|state| !state.finished && state.notification.source == source)
                .unwrap_or(false)
        })
    }

    /// 同源合并：让该来源最新的可见气泡计数 +1、重置计时并做轻微动画反馈。
    ///
    /// 返回是否找到并更新了气泡。
    pub fn bump(&mut self, source: &str) -> bool {
        let Some(index) = self.bubbles.iter().position(|bubble| {
            bubble
                .shared
                .lock()
                .map(|state| !state.finished && state.notification.source == source)
                .unwrap_or(false)
        }) else {
            return false;
        };

        let Ok(mut state) = self.bubbles[index].shared.lock() else {
            return false;
        };
        if state.finished {
            return false;
        }
        state.merge_count = state.merge_count.saturating_add(1);
        state.life.restart();
        state.anim.bump();
        // 合并把计时归零：下一帧的经过时间从此刻重新累计。
        state.last_tick = Instant::now();
        drop(state);
        self.bubbles[index].repaint = true;
        true
    }

    /// 根 viewport 每帧调用：回收已退场气泡、刷新槽位，并重新登记所有活动 viewport。
    pub fn update(&mut self, ctx: &egui::Context) -> Vec<Notification> {
        self.remove_finished();
        let fallbacks = self.collect_attach_failures();
        // 合并计数与回弹动画由主线程改动，立即唤醒对应气泡推进反馈。
        for bubble in &mut self.bubbles {
            if bubble.repaint {
                bubble.repaint = false;
                ctx.request_repaint_of(bubble.viewport);
            }
        }
        if self.reflow() {
            // 槽位或透明度变化：唤醒相关 viewport 推进弹簧。
            for bubble in &self.bubbles {
                ctx.request_repaint_of(bubble.viewport);
            }
        }

        for bubble in &self.bubbles {
            let Ok(state) = bubble.shared.lock() else {
                continue;
            };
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
                .with_active(false)
                // 隐藏创建：Windows 会在首帧呈现前用默认白刷擦窗口，直接可见会白闪。
                .with_visible(false);
            let shared = bubble.shared.clone();
            ctx.show_viewport_deferred(bubble.viewport, builder, move |ctx, class| {
                view::show(ctx, class, &shared);
            });
        }

        fallbacks
    }

    /// 创建后长期没有 attach 的气泡视为渲染失败：标记回收并返回给调用方
    /// 回退系统通知通道（plan.md §2.3）。
    fn collect_attach_failures(&mut self) -> Vec<Notification> {
        let now = Instant::now();
        let mut failures = Vec::new();
        for bubble in &mut self.bubbles {
            let Ok(mut state) = bubble.shared.lock() else {
                continue;
            };
            if state.finished || state.window.attached() || !attach_timed_out(state.created_at, now)
            {
                continue;
            }
            debug!(
                source = %state.notification.source,
                title = %state.notification.title,
                "气泡窗口创建超时，改为系统通知回退"
            );
            state.finished = true;
            failures.push(state.notification.clone());
        }
        failures
    }

    /// 回收退场动画已结束的气泡。
    fn remove_finished(&mut self) {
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
    }

    /// 按当前顺序重新分配槽位（下标即槽位）并同步透明度；返回是否有变化。
    fn reflow(&mut self) -> bool {
        let count = self.bubbles.len();
        let opacity = self.settings.opacity;
        let mut changed = false;
        for (index, bubble) in self.bubbles.iter().enumerate() {
            let Ok(mut state) = bubble.shared.lock() else {
                continue;
            };
            let placement = layout::place_stack(
                state.target.work,
                self.settings.anchor,
                state.target.scale,
                &self.metrics,
                count,
                index,
            );
            let opacity_changed = state.card_opacity != opacity;
            let scale_changed = state.user_scale != self.metrics.user_scale;
            if state.placement != placement || opacity_changed || scale_changed {
                state.placement = placement;
                state.card_opacity = opacity;
                state.user_scale = self.metrics.user_scale;
                changed = true;
            }
        }
        changed
    }
}

impl Default for BubbleManager {
    fn default() -> Self {
        Self::new()
    }
}

impl BubbleHost for BubbleManager {
    fn active_count(&self) -> usize {
        BubbleManager::active_count(self)
    }

    fn capacity(&self) -> usize {
        MAX_BUBBLES
    }

    fn has_source(&self, source: &str) -> bool {
        BubbleManager::has_source(self, source)
    }

    fn bump(&mut self, source: &str) -> bool {
        BubbleManager::bump(self, source)
    }

    fn try_show(&mut self, notification: Notification) -> Result<(), Box<Notification>> {
        BubbleManager::try_show(self, notification)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attach_timeout_waits_for_the_fallback_delay() {
        let start = Instant::now();
        assert!(!attach_timed_out(
            start,
            start + Duration::from_millis(1499)
        ));
        assert!(attach_timed_out(start, start + ATTACH_FALLBACK_DELAY));
    }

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

    fn configured_manager() -> BubbleManager {
        let mut manager = BubbleManager::new();
        manager.configure(BubbleSettings::default());
        manager
    }

    fn show_titled(manager: &mut BubbleManager, titles: &[&str]) {
        for title in titles {
            assert!(manager.show(Notification::reminder(*title, "正文")));
        }
    }

    fn titles(manager: &BubbleManager) -> Vec<String> {
        manager
            .bubbles
            .iter()
            .filter_map(|bubble| {
                bubble
                    .shared
                    .lock()
                    .ok()
                    .map(|state| state.notification.title.clone())
            })
            .collect()
    }

    fn slot_placements(manager: &BubbleManager) -> Vec<Placement> {
        manager
            .bubbles
            .iter()
            .filter_map(|bubble| bubble.shared.lock().ok().map(|state| state.placement))
            .collect()
    }

    #[test]
    fn fourth_notification_is_dropped_when_three_are_visible() {
        let mut manager = configured_manager();
        show_titled(&mut manager, &["一", "二", "三"]);
        assert_eq!(manager.bubbles.len(), MAX_BUBBLES);
        assert!(!manager.show(Notification::reminder("四", "正文")));
        assert_eq!(manager.bubbles.len(), MAX_BUBBLES);
        assert_eq!(titles(&manager), vec!["三", "二", "一"]);
    }

    #[test]
    fn newest_bubble_takes_slot_zero_and_bottom_stack_grows_up() {
        let mut manager = configured_manager();
        show_titled(&mut manager, &["一", "二", "三"]);
        manager.reflow();

        let (work, scale) = {
            let state = manager.bubbles[0].shared.lock().expect("状态可锁");
            (state.target.work, state.target.scale)
        };
        let single = layout::place(work, Anchor::BottomRight, scale, &manager.metrics);
        let placements = slot_placements(&manager);
        assert_eq!(placements[0].card, single.card, "最新一条应贴住底部锚点边");
        let ys: Vec<i32> = placements
            .iter()
            .map(|placement| placement.card.y)
            .collect();
        assert!(ys[0] > ys[1] && ys[1] > ys[2], "组应向上生长：{ys:?}");
    }

    #[test]
    fn newest_bubble_takes_slot_zero_and_top_stack_grows_down() {
        let mut manager = configured_manager();
        manager.configure(BubbleSettings {
            anchor: Anchor::TopRight,
            ..BubbleSettings::default()
        });
        show_titled(&mut manager, &["一", "二", "三"]);
        manager.reflow();

        let (work, scale) = {
            let state = manager.bubbles[0].shared.lock().expect("状态可锁");
            (state.target.work, state.target.scale)
        };
        let single = layout::place(work, Anchor::TopRight, scale, &manager.metrics);
        let placements = slot_placements(&manager);
        assert_eq!(placements[0].card, single.card, "最新一条应贴住顶部锚点边");
        let ys: Vec<i32> = placements
            .iter()
            .map(|placement| placement.card.y)
            .collect();
        assert!(ys[0] < ys[1] && ys[1] < ys[2], "组应向下生长：{ys:?}");
    }

    #[test]
    fn removing_newest_shifts_older_bubbles_toward_the_anchor() {
        let mut manager = configured_manager();
        show_titled(&mut manager, &["一", "二", "三"]);
        manager.reflow();
        let anchor_y = slot_placements(&manager)[0].card.y;

        manager.bubbles[0].shared.lock().expect("状态可锁").finished = true;
        manager.remove_finished();
        assert!(manager.reflow(), "槽位变化应触发重排");
        assert_eq!(manager.bubbles.len(), 2);
        assert_eq!(
            slot_placements(&manager)[0].card.y,
            anchor_y,
            "原第二条应前移到槽位 0"
        );
    }

    #[test]
    fn configure_updates_opacity_of_live_bubbles() {
        let mut manager = configured_manager();
        show_titled(&mut manager, &["一"]);
        manager.reflow();
        let opacity = |manager: &BubbleManager| {
            manager.bubbles[0]
                .shared
                .lock()
                .expect("状态可锁")
                .card_opacity
        };
        assert_eq!(opacity(&manager), DEFAULT_CARD_OPACITY);

        manager.configure(BubbleSettings {
            opacity: 0.55,
            ..BubbleSettings::default()
        });
        assert!(manager.reflow());
        assert_eq!(opacity(&manager), 0.55);
    }

    #[test]
    fn severity_controls_auto_dismiss_timeout() {
        assert_eq!(
            auto_dismiss_for(Severity::Reminder, Duration::from_secs(20)),
            Some(REMINDER_VISIBLE)
        );
        assert_eq!(
            auto_dismiss_for(Severity::Warning, Duration::from_secs(20)),
            Some(Duration::from_secs(20))
        );
        assert_eq!(
            auto_dismiss_for(Severity::Urgent, Duration::from_secs(20)),
            None
        );
    }

    #[test]
    fn warning_bubble_uses_configured_duration() {
        let mut manager = configured_manager();
        manager.configure(BubbleSettings {
            warning_visible: Duration::from_secs(12),
            ..BubbleSettings::default()
        });
        assert!(manager.show(Notification::warning("警告", "正文")));
        let mut state = manager.bubbles[0].shared.lock().expect("状态可锁");
        assert!(!state.life.is_persistent());
        state.life.mark_shown();
        state.life.tick(Duration::from_millis(11_900));
        assert_eq!(state.life.phase(), life::Phase::Shown);
        state.life.tick(Duration::from_millis(200));
        assert_eq!(state.life.phase(), life::Phase::Exiting);
    }

    #[test]
    fn urgent_bubble_is_persistent() {
        let mut manager = configured_manager();
        assert!(manager.show(Notification::urgent("紧急", "正文")));
        let mut state = manager.bubbles[0].shared.lock().expect("状态可锁");
        assert!(state.life.is_persistent());
        state.life.mark_shown();
        state.life.tick(Duration::from_secs(60 * 60));
        assert_eq!(state.life.phase(), life::Phase::Shown);
    }

    #[test]
    fn stack_motion_springs_toward_new_slot_without_jumping() {
        let mut motion = StackMotion::new(928);
        motion.retarget(824);
        assert_eq!(motion.step(0.0), 928, "换目标当帧不跳变");
        let after = motion.step(1.0 / 60.0);
        assert!(after < 928 && after > 824, "一帧后应在途中：{after}");
        for _ in 0..120 {
            motion.step(1.0 / 60.0);
        }
        assert!(motion.settled());
        assert_eq!(motion.step(1.0 / 60.0), 824);
    }

    #[test]
    fn bump_animation_nudges_the_card_then_settles_back() {
        let mut anim = BubbleAnim::entering();
        for _ in 0..120 {
            anim.step(1.0 / 60.0);
        }
        assert!(anim.entry_settled());

        anim.bump();
        let nudged = anim.step(0.0);
        assert!(
            nudged.offset >= BUMP_NUDGE - 0.5,
            "合并反馈应向右轻推：{}",
            nudged.offset
        );
        for _ in 0..120 {
            anim.step(1.0 / 60.0);
        }
        assert!(anim.entry_settled(), "轻推后应弹回静止位置");
        assert!(anim.step(0.0).offset.abs() < 0.5);
    }

    #[test]
    fn bump_increments_merge_count_and_restarts_the_timer() {
        let mut manager = configured_manager();
        assert!(manager.show(Notification::reminder("一", "正文").with_source("perf")));
        {
            let mut state = manager.bubbles[0].shared.lock().expect("状态可锁");
            state.life.mark_shown();
            state.life.tick(Duration::from_secs(5));
        }

        assert!(manager.bump("perf"), "同源气泡在屏上应能合并");
        {
            let state = manager.bubbles[0].shared.lock().expect("状态可锁");
            assert_eq!(state.merge_count, 2);
            assert_eq!(state.display_title(), "一 ×2");
            assert_eq!(state.life.phase(), life::Phase::Shown);
        }
        // 重置后重新从提醒级 6 秒开始计时。
        {
            let mut state = manager.bubbles[0].shared.lock().expect("状态可锁");
            state.life.tick(Duration::from_millis(5_900));
            assert_eq!(state.life.phase(), life::Phase::Shown);
            state.life.tick(Duration::from_millis(200));
            assert_eq!(state.life.phase(), life::Phase::Exiting);
        }
        assert_eq!(
            manager.bubbles[0]
                .shared
                .lock()
                .expect("状态可锁")
                .display_title(),
            "一 ×2",
            "多次合并后标题持续带计数"
        );
    }

    #[test]
    fn bump_unknown_source_returns_false() {
        let mut manager = configured_manager();
        assert!(manager.show(Notification::reminder("一", "正文").with_source("perf")));
        assert!(!manager.bump("battery"));
        assert_eq!(
            manager.bubbles[0]
                .shared
                .lock()
                .expect("状态可锁")
                .merge_count,
            1
        );
    }

    #[test]
    fn display_title_only_shows_the_merge_count_above_one() {
        let mut manager = configured_manager();
        assert!(manager.show(Notification::reminder("一", "正文").with_source("perf")));
        assert_eq!(
            manager.bubbles[0]
                .shared
                .lock()
                .expect("状态可锁")
                .display_title(),
            "一"
        );
        manager.bump("perf");
        manager.bump("perf");
        assert_eq!(
            manager.bubbles[0]
                .shared
                .lock()
                .expect("状态可锁")
                .display_title(),
            "一 ×3"
        );
    }

    #[test]
    fn active_count_and_has_source_ignore_finished_bubbles() {
        let mut manager = configured_manager();
        assert!(manager.show(Notification::reminder("一", "正文").with_source("one")));
        assert!(manager.show(Notification::reminder("二", "正文").with_source("two")));
        assert_eq!(manager.active_count(), 2);
        assert!(manager.has_source("one"));
        assert!(manager.has_source("two"));

        manager.bubbles[0].shared.lock().expect("状态可锁").finished = true;
        assert_eq!(manager.active_count(), 1);
        assert!(!manager.has_source("two"), "已退场的气泡不算在屏上");
        assert!(manager.has_source("one"));
    }

    #[test]
    fn show_reclaims_finished_bubbles_before_checking_capacity() {
        let mut manager = configured_manager();
        show_titled(&mut manager, &["一", "二", "三"]);
        manager.bubbles[0].shared.lock().expect("状态可锁").finished = true;

        assert!(
            manager.show(Notification::reminder("四", "正文")),
            "已退场的气泡不应继续占用槽位"
        );
        assert_eq!(manager.bubbles.len(), MAX_BUBBLES);
    }

    #[test]
    fn twenty_five_unique_notifications_fill_three_slots_and_queue_twenty() {
        use crate::core::notify::policy::{Outcome, Policy, PolicyConfig};

        let now = Instant::now();
        let mut manager = configured_manager();
        let mut policy = Policy::new(PolicyConfig::default());
        let mut evicted = 0;
        for index in 0..25 {
            let id = format!("queue.demo.{index}");
            let outcome = policy.submit(
                Notification::reminder("排队", "正文").with_source(id.clone()),
                now,
                &mut manager,
            );
            if let Outcome::Queued { evicted: Some(_) } = outcome {
                evicted += 1;
            }
        }
        assert_eq!(manager.active_count(), MAX_BUBBLES);
        assert_eq!(policy.queue_len(), 20);
        assert_eq!(evicted, 2, "25 条应在上屏 3 条、排队 20 条后淘汰 2 条");
    }

    #[test]
    fn policy_drives_merge_and_queue_against_the_real_manager() {
        use crate::core::notify::policy::{Policy, PolicyConfig};

        let now = Instant::now();
        let mut manager = configured_manager();
        let mut policy = Policy::new(PolicyConfig::default());

        // 同源连发 5 条：只占 1 个槽位，计数到 5。
        for _ in 0..5 {
            policy.submit(
                Notification::reminder("合并", "正文").with_source("merged"),
                now,
                &mut manager,
            );
        }
        assert_eq!(manager.active_count(), 1);
        assert_eq!(
            manager.bubbles[0]
                .shared
                .lock()
                .expect("状态可锁")
                .merge_count,
            5
        );

        // 再发 25 条唯一提醒：补满剩余 2 个槽位，20 条排队，3 条溢出丢弃。
        for index in 0..25 {
            let id = format!("queue.{index}");
            policy.submit(
                Notification::reminder("排队", "正文").with_source(id.clone()),
                now,
                &mut manager,
            );
        }
        assert_eq!(manager.active_count(), MAX_BUBBLES);
        assert_eq!(policy.queue_len(), 20);

        // 腾出一个槽位后 pump 放行一条。
        manager.bubbles[0].shared.lock().expect("状态可锁").finished = true;
        assert_eq!(
            policy
                .pump(now + Duration::from_secs(1), &mut manager)
                .drained(),
            1
        );
        assert_eq!(manager.active_count(), MAX_BUBBLES);
        assert_eq!(policy.queue_len(), 19);
    }
}
