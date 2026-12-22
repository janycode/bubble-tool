//! 气泡组：最多 3 条气泡的 viewport 创建/回收、堆叠槽位、弹簧收缩与生命周期调度。
//!
//! `bubbles` 按「最新在前」保存：下标即堆叠槽位，槽位 0 贴住锚点所在的边。
//! 底部锚点时槽位 0 在最下面、组向上生长；顶部与中部锚点时槽位 0 在最上面、
//! 组向下生长。新通知进入槽位 0，第 4 条丢弃（排队/合并属于 #5）。
//! 气泡退出后其余气泡的下标前移，窗口纵向位置由每条自己的弹簧平滑跟随。

pub(crate) mod burst;
pub mod layout;
pub(crate) mod life;
pub(crate) mod skin;
pub(crate) mod view;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use tracing::{debug, warn};

use crate::core::notify::policy::BubbleHost;
use crate::core::notify::{Action, Notification, Severity};
use crate::platform::win::bubble_window::BubbleWindow;
use crate::platform::win::screen;
use crate::ui::anim::{MotionPreset, Spring};
use crate::ui::bubble::skin::BubbleSkin;

use layout::{Anchor, BubbleMetrics, Placement};

pub use life::{REMINDER_VISIBLE, WARNING_VISIBLE};

/// 入场时卡片从右侧滑入的距离（逻辑点）。
pub const SLIDE_DISTANCE: f32 = 48.0;

/// 气泡窗口创建后多久仍未 attach，就判定渲染失败并回退系统通知（plan.md §2.3）。
pub const ATTACH_FALLBACK_DELAY: Duration = Duration::from_millis(1500);

/// 气泡创建后多久仍未结束就强制回收，避免僵尸气泡占满容量。
pub const ZOMBIE_HARD_LIMIT: Duration = Duration::from_secs(120);

/// 窗口 attach 超时判定（纯逻辑，便于测试）。
pub fn attach_timed_out(created_at: Instant, now: Instant) -> bool {
    now.duration_since(created_at) >= ATTACH_FALLBACK_DELAY
}

/// 判断活动气泡是否应回收：超过硬上限，或首帧未绘制且已 attach 超时。
pub fn should_reclaim(revealed: bool, attached: bool, created_at: Instant, now: Instant) -> bool {
    if now.duration_since(created_at) >= ZOMBIE_HARD_LIMIT {
        return true;
    }
    if revealed && attached {
        return false;
    }
    attach_timed_out(created_at, now)
}

/// 同源合并时的轻微向右回弹距离（逻辑点）。
pub const BUMP_NUDGE: f32 = 6.0;

/// 默认同屏气泡数；实际上限由外观设置的 `bubble_capacity` 决定。
pub const MAX_BUBBLES: usize = 3;

/// 卡片背景默认不透明度（plan.md §2.2：96%）。
pub const DEFAULT_CARD_OPACITY: f32 = 0.96;

/// 气泡组的外观与时长设置；由 `BubbleApp` 每帧从设置仓库同步。
#[derive(Clone, Copy, Debug)]
pub struct BubbleSettings {
    pub anchor: Anchor,
    pub follow_cursor_monitor: bool,
    /// 卡片背景不透明度（0–1），不影响文字与图标。
    pub opacity: f32,
    /// 用户设置的气泡大小比例（0.8–1.5），由外观页调整。
    pub scale: f32,
    /// 同屏可叠加气泡数量（1–10），由外观页调整。
    pub capacity: usize,
    /// 当前气泡样式；由外观页选择，未知 id 在解析时回退 native。
    pub skin: &'static BubbleSkin,
    /// 提醒级气泡的自动消失时长。
    pub reminder_visible: Duration,
    /// 警告级气泡的自动消失时长。
    pub warning_visible: Duration,
    /// 气泡基准字号（pt）：标题 = 基准 + 1.5，正文 = 基准 - 1。
    pub font_size: f32,
}

impl Default for BubbleSettings {
    fn default() -> Self {
        Self {
            anchor: Anchor::default(),
            follow_cursor_monitor: false,
            opacity: DEFAULT_CARD_OPACITY,
            scale: 1.0,
            capacity: MAX_BUBBLES,
            skin: BubbleSkin::by_id("native"),
            reminder_visible: REMINDER_VISIBLE,
            warning_visible: WARNING_VISIBLE,
            font_size: crate::core::config::BUBBLE_FONT_SIZE_DEFAULT,
        }
    }
}

/// 爆发与静音的过滤条件；由 `BubbleApp` 每帧从实验性设置同步。
///
/// 独立于 [`BubbleSettings`]（保持后者 `Copy`），按需 `Clone` 下发。
#[derive(Clone, Debug, Default)]
pub struct ReminderFilter {
    /// 鬼畜模式总开关；关闭时按提醒项的勾选不生效。
    pub burst_enabled: bool,
    /// 参与鬼畜的提醒项 id。
    pub burst_kinds: std::collections::BTreeSet<String>,
    /// 已静音的提醒项 id。
    pub muted_kinds: std::collections::BTreeSet<String>,
}

impl ReminderFilter {
    /// 该通知是否应展开为爆发气泡。
    pub fn wants_burst(&self, notification: &Notification) -> bool {
        // 逐条强制爆发（待办「强烈」）不受全局开关限制。
        if notification.burst {
            return true;
        }
        if !self.burst_enabled {
            return false;
        }
        let key = notification.reminder_key();
        // 鬼畜测试通知不收录进目录，总开关开启即爆发。
        key == "test" || self.burst_kinds.contains(key)
    }

    /// 该通知是否被单独静音。
    pub fn is_muted(&self, notification: &Notification) -> bool {
        self.muted_kinds.contains(notification.reminder_key())
    }
}

/// 减少动效下气泡纯淡入淡出的固定时长（≤120ms）。
pub const REDUCED_FADE_SECONDS: f32 = 0.12;

/// 单条气泡窗口的纵向弹簧：槽位变化时平滑移动，不跳变。
#[derive(Debug)]
pub struct StackMotion {
    spring: Spring,
    /// 减少动效：槽位变化直接到位（无位移弹簧、无过冲）。
    reduced: bool,
}

impl StackMotion {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(window_y: i32) -> Self {
        Self::with_motion(window_y, false)
    }

    /// 按动效档位构造：完整动效用浮层预设，减少动效直接落位。
    pub fn with_motion(window_y: i32, reduced: bool) -> Self {
        Self {
            spring: Spring::preset(window_y as f32, MotionPreset::Sheet),
            reduced,
        }
    }

    /// 更新目标窗口纵坐标（物理像素），保留当前速度。
    pub fn retarget(&mut self, window_y: i32) {
        self.spring.target = window_y as f32;
    }

    /// 推进一帧并返回取整后的窗口纵坐标。
    pub fn step(&mut self, dt: f32) -> i32 {
        if self.reduced {
            self.spring.pos = self.spring.target;
            self.spring.vel = 0.0;
            return self.spring.pos.round() as i32;
        }
        self.spring.step(dt);
        self.spring.pos.round() as i32
    }

    /// 已到达目标附近（亚像素判定），可以停止 60fps 重绘。
    pub fn settled(&self) -> bool {
        if self.reduced {
            return true;
        }
        (self.spring.pos - self.spring.target).abs() < 0.5 && self.spring.vel.abs() < 2.0
    }
}

/// 单条气泡的弹簧动画：水平位移 + 整体不透明度。
#[derive(Debug)]
pub struct BubbleAnim {
    slide: Spring,
    fade: Spring,
    exiting: bool,
    /// 减少动效：只做纯淡入淡出（无位移、无缩放、无过冲）。
    reduced: bool,
    /// 减少动效下的不透明度进度（0–1），按 [`REDUCED_FADE_SECONDS`] 线性推进。
    fade_progress: f32,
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
    /// 从屏幕外、全透明开始入场（完整动效）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn entering() -> Self {
        Self::entering_with(false)
    }

    /// 按动效档位入场：减少动效时只从全透明淡入、无位移。
    pub fn entering_with(reduced: bool) -> Self {
        let mut anim = Self {
            slide: Spring::preset(
                if reduced { 0.0 } else { SLIDE_DISTANCE },
                MotionPreset::Momentum,
            ),
            fade: Spring::preset(0.0, MotionPreset::Standard),
            exiting: false,
            reduced,
            fade_progress: 0.0,
        };
        anim.begin_entry();
        anim
    }

    /// 切回入场目标；保留当前速度，用于「新事件打断」。
    pub fn begin_entry(&mut self) {
        self.exiting = false;
        self.slide.target = 0.0;
        self.fade.target = 1.0;
        if self.reduced {
            self.slide.pos = 0.0;
            self.slide.vel = 0.0;
        }
    }

    /// 开始退场；重复调用无副作用。
    pub fn begin_exit(&mut self) {
        if self.exiting {
            return;
        }
        self.exiting = true;
        self.slide.target = SLIDE_DISTANCE;
        self.fade.target = 0.0;
        if self.reduced {
            // 减少动效：保持原位只淡出，不向右滑出。
            self.slide.pos = 0.0;
            self.slide.vel = 0.0;
        }
    }

    /// 同源合并的轻微动画反馈：若在退场则先复活，再向右轻推后弹回。
    ///
    /// 用 `max` 而不是累加，连续合并时不会把卡片推得越来越远。
    /// 减少动效下只复活、不轻推。
    pub fn bump(&mut self) {
        self.begin_entry();
        if !self.reduced {
            self.slide.pos = self.slide.pos.max(BUMP_NUDGE);
        }
    }

    pub fn step(&mut self, dt: f32) -> AnimFrame {
        if self.reduced {
            let delta = dt.clamp(0.0, 0.1) / REDUCED_FADE_SECONDS;
            if self.exiting {
                self.fade_progress = (self.fade_progress - delta).max(0.0);
            } else {
                self.fade_progress = (self.fade_progress + delta).min(1.0);
            }
            return AnimFrame {
                offset: 0.0,
                opacity: self.fade_progress,
            };
        }
        self.slide.step(dt);
        self.fade.step(dt);
        AnimFrame {
            offset: self.slide.pos,
            opacity: self.fade.pos.clamp(0.0, 1.0),
        }
    }

    /// 入场动画已到位。
    pub fn entry_settled(&self) -> bool {
        if self.reduced {
            return !self.exiting && self.fade_progress >= 1.0;
        }
        !self.exiting && self.slide.settled(SLIDE_DISTANCE) && self.fade.settled(1.0)
    }

    /// 退场动画已到位，可以隐藏窗口。
    pub fn exit_finished(&self) -> bool {
        if self.reduced {
            return self.exiting && self.fade_progress <= 0.0;
        }
        self.exiting && self.slide.settled(SLIDE_DISTANCE) && self.fade.settled(1.0)
    }

    pub fn is_exiting(&self) -> bool {
        self.exiting
    }

    pub fn is_moving(&self) -> bool {
        if self.reduced {
            return if self.exiting {
                self.fade_progress > 0.0
            } else {
                self.fade_progress < 1.0
            };
        }
        !self.slide.settled(SLIDE_DISTANCE) || !self.fade.settled(1.0)
    }
}

/// 气泡动作按钮的回传事件：非链接动作（稍后/已完成）由宿主执行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BubbleActionEvent {
    /// 被点击的通知；宿主按 source/kind/dedup_key 定位业务对象。
    pub notification: Notification,
    /// 被点击的动作。
    pub action: Action,
}

/// [`BubbleManager::update`] 每帧的输出。
#[derive(Debug, Default)]
pub struct BubbleUpdate {
    /// 气泡窗口创建失败、需回退系统通知的通知。
    pub fallbacks: Vec<Notification>,
    /// 动作按钮点击产生的回调事件。
    pub actions: Vec<BubbleActionEvent>,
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
    /// 气泡基准字号（pt），由管理器随外观页设置刷新。
    pub(crate) font_size: f32,
    /// 当前气泡样式，由管理器随外观页选择刷新。
    pub(crate) skin: &'static BubbleSkin,
    /// 同源合并计数；1 表示未合并，>1 时标题显示「×N」。
    pub(crate) merge_count: u32,
    /// 创建时间，用于判断窗口是否长期未能 attach（渲染失败回退）。
    pub(crate) created_at: Instant,
    /// 是否已请求显示窗口；窗口隐藏创建，首帧绘制后才可见，避免白屏闪烁。
    pub(crate) revealed: bool,
    pub(crate) finished: bool,
    /// 鬼畜模式：未放大的原始布局；`Some` 表示这是一条爆发气泡。
    pub(crate) burst_base: Option<Placement>,
    /// 鬼畜模式：当前放大倍率（1.0 = 原始尺寸）。
    pub(crate) burst_scale: f32,
    /// 是否允许悬停暂停；爆发气泡为 `false`。
    pub(crate) pause_on_hover: bool,
    /// 气泡字体族名；首帧安装到本 viewport 的字体上下文。
    pub(crate) font_family: String,
    /// deferred viewport 内点击回调动作产生的事件，等待根 viewport 取走执行。
    pub(crate) action_events: Vec<BubbleActionEvent>,
}

impl BubbleState {
    #[allow(clippy::too_many_arguments)]
    fn new(
        notification: Notification,
        serial: u64,
        target: screen::TargetDisplay,
        placement: Placement,
        auto_dismiss: Option<Duration>,
        appearance: BubbleSettings,
        font_family: String,
        reduced_motion: bool,
    ) -> Self {
        let life = match auto_dismiss {
            Some(timeout) => life::BubbleLife::new(timeout),
            None => life::BubbleLife::persistent(),
        };
        Self {
            notification,
            anim: BubbleAnim::entering_with(reduced_motion),
            life,
            window: BubbleWindow::new(serial),
            last_tick: Instant::now(),
            target,
            placement,
            stack: StackMotion::with_motion(placement.window.y, reduced_motion),
            card_opacity: appearance.opacity,
            user_scale: appearance.scale,
            font_size: appearance.font_size,
            skin: appearance.skin,
            merge_count: 1,
            created_at: Instant::now(),
            revealed: false,
            finished: false,
            burst_base: None,
            burst_scale: 1.0,
            pause_on_hover: true,
            font_family,
            action_events: Vec::new(),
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

    /// 记录一次回调动作点击，等待根 viewport 取走执行。
    pub(crate) fn report_action(&mut self, action: &Action) {
        self.action_events.push(BubbleActionEvent {
            notification: self.notification.clone(),
            action: action.clone(),
        });
    }
}

/// 严重级别 → 自动消失时长；紧急级常驻（`None`）。
fn auto_dismiss_for(
    severity: Severity,
    reminder_visible: Duration,
    warning_visible: Duration,
) -> Option<Duration> {
    match severity {
        Severity::Reminder => Some(reminder_visible),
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

fn is_finished(bubble: &ActiveBubble) -> bool {
    bubble
        .shared
        .lock()
        .map(|state| state.finished)
        .unwrap_or(true)
}

/// 一次进行中的爆发：9 条克隆气泡共用一条通知与同一条时间线。
struct ActiveBurst {
    notification: Notification,
    started: Instant,
    last_drive: Instant,
    /// 9 个锚点的随机弹出顺序。
    order: [Anchor; burst::BURST_POSITIONS],
    target: screen::TargetDisplay,
    bubbles: Vec<ActiveBubble>,
    /// 已弹出的条数。
    next_pop: usize,
    pulse_target: u32,
    /// 放大倍率的弹簧；目标为 `BURST_PULSE_FACTOR^pulse_target`。
    scale: Spring,
    /// 是否已统一开始自动消失计时。
    armed: bool,
}

/// 气泡组管理器：由根 viewport 每帧驱动。
pub struct BubbleManager {
    next_serial: u64,
    /// 最新在最前；下标即堆叠槽位。
    bubbles: Vec<ActiveBubble>,
    metrics: BubbleMetrics,
    settings: BubbleSettings,
    /// 气泡字体族名；由根窗口随外观设置同步，创建气泡时下发。
    font_family: String,
    /// 爆发与静音过滤条件。
    filter: ReminderFilter,
    /// 正在进行的爆发；同一时刻最多一个。
    burst: Option<ActiveBurst>,
    /// 等待中的爆发通知，FIFO。
    burst_queue: VecDeque<Notification>,
    burst_serial: u64,
    /// 减少动效：气泡纯淡入淡出、爆发降级为单条紧急气泡。
    reduced_motion: bool,
}

impl BubbleManager {
    pub fn new() -> Self {
        Self {
            next_serial: 0,
            bubbles: Vec::new(),
            metrics: BubbleMetrics::default(),
            settings: BubbleSettings::default(),
            font_family: crate::core::config::BUBBLE_FONT_FAMILY_DEFAULT.to_owned(),
            filter: ReminderFilter::default(),
            burst: None,
            burst_queue: VecDeque::new(),
            burst_serial: 0,
            reduced_motion: false,
        }
    }

    /// 同步生效动效档位；由根窗口每帧下发。
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
    }

    /// 当前是否处于减少动效档位。
    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    /// 该通知按当前鬼畜过滤条件是否命中爆发（忽略减少动效降级，供宿主预判）。
    pub fn filter_wants_burst(&self, notification: &Notification) -> bool {
        self.filter.wants_burst(notification)
    }

    /// 同步爆发与静音过滤条件（来自实验性设置）。
    pub fn configure_filter(&mut self, filter: ReminderFilter) {
        self.filter = filter;
    }

    /// 应用外观与时长设置。位置与透明度改动在下一帧立即反映到已显示的气泡；
    /// 显示器策略在气泡创建时生效（已在屏上的气泡不会随鼠标漂移）。
    pub fn configure(&mut self, settings: BubbleSettings) {
        self.settings = settings;
        self.settings.opacity = self.settings.opacity.clamp(0.0, 1.0);
        self.settings.scale = self.settings.scale.clamp(0.8, 1.5);
        self.settings.capacity = self.settings.capacity.clamp(1, 10);
        self.metrics.user_scale = self.settings.scale;
    }

    /// 同步气泡字体族；新创建的气泡在首帧使用该字族安装字体。
    pub fn set_font_family(&mut self, family: String) {
        self.font_family = family;
    }

    /// 有效同屏上限：配置值与当前工作区可容纳条数的较小者（至少 1）。
    fn effective_capacity(&self, work: layout::WorkAreaPx, scale: f32) -> usize {
        let fit = layout::max_stack_fit(work, scale, &self.metrics);
        self.settings.capacity.min(fit).max(1)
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

        // 目标显示器只在创建时选定：鼠标随后移开不会让已上屏的气泡跟着跳。
        let target = screen::target_display(self.settings.follow_cursor_monitor);
        let capacity = self.effective_capacity(target.work, target.scale);
        if self.bubbles.len() >= capacity {
            warn!(
                title = %notification.title,
                capacity,
                "气泡已满，通知退回策略队列"
            );
            return Err(Box::new(notification));
        }

        let count = self.bubbles.len() + 1;
        let placement = layout::place_stack(
            target.work,
            self.settings.anchor,
            target.scale,
            &self.metrics,
            count,
            0,
        );
        let auto_dismiss = auto_dismiss_for(
            notification.severity,
            self.settings.reminder_visible,
            self.settings.warning_visible,
        );
        self.next_serial += 1;
        let serial = self.next_serial;
        let shared = Arc::new(Mutex::new(BubbleState::new(
            notification,
            serial,
            target,
            placement,
            auto_dismiss,
            self.settings,
            self.font_family.clone(),
            self.reduced_motion,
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

    /// 把一条通知送入爆发队列；队列满时淘汰最旧的一条。
    pub fn try_burst(&mut self, notification: Notification) {
        if self.burst_queue.len() >= burst::BURST_QUEUE_MAX {
            self.burst_queue.pop_front();
        }
        self.burst_queue.push_back(notification);
    }

    /// 启动一次爆发：确定目标显示器与随机锚点顺序。
    fn start_burst(&mut self, notification: Notification, now: Instant) {
        self.burst_serial += 1;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        let seed = self.burst_serial.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ nanos;
        let target = screen::target_display(self.settings.follow_cursor_monitor);
        self.burst = Some(ActiveBurst {
            notification,
            started: now,
            last_drive: now,
            order: burst::shuffle_order(seed),
            target,
            bubbles: Vec::new(),
            next_pop: 0,
            pulse_target: 0,
            scale: Spring::preset(1.0, MotionPreset::Sheet),
            armed: false,
        });
    }

    /// 创建一条爆发气泡：锚点决定落点，初始为常驻（放大结束后再统一计时）。
    fn spawn_burst_bubble(&mut self, burst: &mut ActiveBurst, anchor: Anchor) {
        let placement = layout::place_stack(
            burst.target.work,
            anchor,
            burst.target.scale,
            &self.metrics,
            1,
            0,
        );
        self.next_serial += 1;
        let serial = self.next_serial;
        let shared = Arc::new(Mutex::new(BubbleState::new(
            burst.notification.clone(),
            serial,
            burst.target,
            placement,
            None,
            self.settings,
            self.font_family.clone(),
            self.reduced_motion,
        )));
        if let Ok(mut state) = shared.lock() {
            state.burst_base = Some(placement);
            state.pause_on_hover = false;
        }
        burst.bubbles.push(ActiveBubble {
            viewport: egui::ViewportId::from_hash_of(("bubble-tool", serial)),
            shared,
            repaint: false,
        });
    }

    /// 推进爆发时间线：依次弹出、同步放大、统一计时，并在回收后取下一波。
    pub fn drive_burst(&mut self, now: Instant) {
        if self.burst.is_none() {
            let Some(notification) = self.burst_queue.pop_front() else {
                return;
            };
            self.start_burst(notification, now);
        }

        let mut burst = self.burst.take().expect("刚刚启动或已存在");
        let dt = now.saturating_duration_since(burst.last_drive);
        burst.last_drive = now;
        let elapsed = now.saturating_duration_since(burst.started);
        let plan = burst::plan(elapsed);

        while burst.next_pop < plan.pops_due {
            let anchor = burst.order[burst.next_pop];
            self.spawn_burst_bubble(&mut burst, anchor);
            burst.next_pop += 1;
        }

        if plan.pulse_target != burst.pulse_target {
            burst.pulse_target = plan.pulse_target;
            burst.scale.target = burst::BURST_PULSE_FACTOR.powi(burst.pulse_target as i32);
        }
        burst.scale.step(dt.as_secs_f32().clamp(0.0, 0.1));
        let scale = burst.scale.pos;
        for bubble in &burst.bubbles {
            let Ok(mut state) = bubble.shared.lock() else {
                continue;
            };
            if let Some(base) = state.burst_base {
                state.placement = layout::scale_placement_centered(base, state.target.work, scale);
            }
            state.burst_scale = scale;
        }

        if plan.armed && !burst.armed {
            burst.armed = true;
            let timeout = match burst.notification.severity {
                Severity::Urgent => burst::BURST_URGENT_VISIBLE,
                other => auto_dismiss_for(
                    other,
                    self.settings.reminder_visible,
                    self.settings.warning_visible,
                )
                .unwrap_or(burst::BURST_URGENT_VISIBLE),
            };
            for bubble in &burst.bubbles {
                let Ok(mut state) = bubble.shared.lock() else {
                    continue;
                };
                state.life.arm(timeout);
            }
        }

        if !burst.bubbles.is_empty() {
            self.burst = Some(burst);
        }
    }

    /// 回收已退场的爆发气泡；全部回收后结束本次爆发。
    fn remove_finished_burst(&mut self) {
        let empty = match self.burst.as_mut() {
            Some(burst) => {
                burst.bubbles.retain(|bubble| !is_finished(bubble));
                burst.bubbles.is_empty()
            }
            None => return,
        };
        if empty {
            self.burst = None;
        }
    }

    /// 爆发气泡 attach 超时直接回收，不回退系统通知（避免一次炸出 9 条 Toast）。
    fn collect_burst_attach_failures(&mut self) {
        let now = Instant::now();
        let Some(burst) = self.burst.as_mut() else {
            return;
        };
        for bubble in &mut burst.bubbles {
            let Ok(mut state) = bubble.shared.lock() else {
                continue;
            };
            if state.finished || state.window.attached() || !attach_timed_out(state.created_at, now)
            {
                continue;
            }
            debug!(title = %state.notification.title, "爆发气泡窗口创建超时，直接回收");
            state.finished = true;
        }
    }

    /// 当前可见气泡数（含爆发气泡；已退场但尚未回收的不计）。
    pub fn active_count(&self) -> usize {
        let normal = self.bubbles.iter().filter(|bubble| is_live(bubble)).count();
        let burst_count = self
            .burst
            .as_ref()
            .map(|burst| {
                burst
                    .bubbles
                    .iter()
                    .filter(|bubble| is_live(bubble))
                    .count()
            })
            .unwrap_or(0);
        normal + burst_count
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

    /// 根 viewport 每帧调用：回收已退场气泡、推进爆发、刷新槽位，并登记所有活动 viewport。
    pub fn update(&mut self, ctx: &egui::Context) -> BubbleUpdate {
        self.reduced_motion = crate::ui::motion::reduced(ctx);
        // 先取走回调事件，避免回收已退场气泡时丢掉它们。
        let actions = self.drain_action_events();
        self.remove_finished();
        let fallbacks = self.collect_attach_failures();
        self.collect_burst_attach_failures();
        self.remove_finished_burst();
        self.drive_burst(Instant::now());

        // 隐藏窗口帧循环可能停摆：每帧主动唤醒所有活动气泡，避免 viewport 僵死。
        for bubble in &mut self.bubbles {
            if bubble.repaint {
                bubble.repaint = false;
            }
            ctx.request_repaint_of(bubble.viewport);
        }
        if self.reflow() {
            // 槽位或透明度变化：唤醒相关 viewport 推进弹簧。
            for bubble in &self.bubbles {
                ctx.request_repaint_of(bubble.viewport);
            }
        }
        for bubble in &self.bubbles {
            Self::register_viewport(ctx, bubble);
        }

        if let Some(burst) = self.burst.as_mut() {
            for bubble in &mut burst.bubbles {
                if bubble.repaint {
                    bubble.repaint = false;
                }
                ctx.request_repaint_of(bubble.viewport);
                Self::register_viewport(ctx, bubble);
            }
        }

        BubbleUpdate { fallbacks, actions }
    }

    /// 取走所有活动气泡（含爆发）累积的回调动作事件。
    fn drain_action_events(&mut self) -> Vec<BubbleActionEvent> {
        let mut events = Vec::new();
        for bubble in &mut self.bubbles {
            if let Ok(mut state) = bubble.shared.lock() {
                events.append(&mut state.action_events);
            }
        }
        if let Some(burst) = self.burst.as_mut() {
            for bubble in &mut burst.bubbles {
                if let Ok(mut state) = bubble.shared.lock() {
                    events.append(&mut state.action_events);
                }
            }
        }
        events
    }

    /// 登记一条气泡的 deferred viewport（普通与爆发共用同一套窗口参数）。
    fn register_viewport(ctx: &egui::Context, bubble: &ActiveBubble) {
        let Ok(state) = bubble.shared.lock() else {
            return;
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

    /// 创建后长期没有 attach 的气泡视为渲染失败：标记回收并返回给调用方
    /// 回退系统通知通道（plan.md §2.3）。
    fn collect_attach_failures(&mut self) -> Vec<Notification> {
        let now = Instant::now();
        let mut failures = Vec::new();
        for bubble in &mut self.bubbles {
            let Ok(mut state) = bubble.shared.lock() else {
                continue;
            };
            if state.finished {
                continue;
            }
            let hard_timed_out = now.duration_since(state.created_at) >= ZOMBIE_HARD_LIMIT;
            if !should_reclaim(
                state.revealed,
                state.window.attached(),
                state.created_at,
                now,
            ) {
                continue;
            }
            if hard_timed_out {
                warn!(
                    target: "bubble",
                    source = %state.notification.source,
                    title = %state.notification.title,
                    elapsed = ?now.duration_since(state.created_at),
                    "气泡超过硬上限仍未结束，强制回收并回退系统通知"
                );
            } else {
                debug!(
                    target: "bubble",
                    source = %state.notification.source,
                    title = %state.notification.title,
                    "气泡首帧未绘制且 attach 超时，改为系统通知回退"
                );
            }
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
                debug!(target: "bubble", id = ?bubble.viewport, "气泡已退场，回收 viewport");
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
            let font_size_changed = state.font_size != self.settings.font_size;
            let skin_changed = state.skin.id != self.settings.skin.id;
            if state.placement != placement
                || opacity_changed
                || scale_changed
                || font_size_changed
                || skin_changed
            {
                state.placement = placement;
                state.card_opacity = opacity;
                state.user_scale = self.metrics.user_scale;
                state.font_size = self.settings.font_size;
                state.skin = self.settings.skin;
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
        // 爆发期间不再接收普通气泡，让新通知进入等待队列串行处理。
        if self.burst.is_some() {
            0
        } else {
            self.settings.capacity
        }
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

    fn wants_burst(&self, notification: &Notification) -> bool {
        // 减少动效：爆发降级为单条紧急气泡，不走九锚点克隆路径。
        !self.reduced_motion && self.filter.wants_burst(notification)
    }

    fn is_muted(&self, notification: &Notification) -> bool {
        self.filter.is_muted(notification)
    }

    fn burst(&mut self, notification: Notification) {
        BubbleManager::try_burst(self, notification);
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
    fn callback_action_events_reach_the_root_update() {
        let mut manager = configured_manager();
        assert!(manager.show(
            Notification::reminder("待办", "正文")
                .with_source("todo")
                .with_dedup_key("todo.1")
                .with_kind("todo")
                .with_actions([
                    Action::new("打开", "https://example.com"),
                    Action::later("稍后"),
                    Action::done("已完成"),
                ])
        ));
        {
            let mut state = manager.bubbles[0].shared.lock().expect("状态可锁");
            let action = state.notification.actions[1].clone();
            state.report_action(&action);
        }
        let update = manager.update(&egui::Context::default());
        assert_eq!(update.actions.len(), 1, "根窗口应收到回调动作事件");
        assert_eq!(
            update.actions[0].action.kind,
            crate::core::notify::ActionKind::Later
        );
        assert_eq!(
            update.actions[0].notification.dedup_key.as_deref(),
            Some("todo.1")
        );
        assert!(update.fallbacks.is_empty());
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

    #[test]
    fn should_reclaim_covers_hard_limit_and_unrevealed_timeout() {
        let now = Instant::now();
        assert!(
            !should_reclaim(false, false, now, now),
            "刚创建未超时不回收"
        );
        assert!(
            !should_reclaim(true, true, now - ATTACH_FALLBACK_DELAY, now),
            "已揭示且已 attach 的气泡不因 attach 超时回收"
        );
        assert!(
            should_reclaim(false, true, now - ATTACH_FALLBACK_DELAY, now),
            "已 attach 但首帧未绘制且超时回收"
        );
        assert!(
            should_reclaim(true, true, now - ZOMBIE_HARD_LIMIT, now),
            "超过硬上限即使已揭示也回收"
        );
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
            auto_dismiss_for(
                Severity::Reminder,
                Duration::from_secs(4),
                Duration::from_secs(20)
            ),
            Some(Duration::from_secs(4))
        );
        assert_eq!(
            auto_dismiss_for(
                Severity::Warning,
                Duration::from_secs(4),
                Duration::from_secs(20)
            ),
            Some(Duration::from_secs(20))
        );
        assert_eq!(
            auto_dismiss_for(
                Severity::Urgent,
                Duration::from_secs(4),
                Duration::from_secs(20)
            ),
            None
        );
    }

    #[test]
    fn reminder_bubble_uses_configured_duration() {
        let mut manager = configured_manager();
        manager.configure(BubbleSettings {
            reminder_visible: Duration::from_secs(3),
            ..BubbleSettings::default()
        });
        assert!(manager.show(Notification::reminder("提醒", "正文")));
        let mut state = manager.bubbles[0].shared.lock().expect("状态可锁");
        assert!(!state.life.is_persistent());
        state.life.mark_shown();
        state.life.tick(Duration::from_millis(2_900));
        assert_eq!(state.life.phase(), life::Phase::Shown);
        state.life.tick(Duration::from_millis(200));
        assert_eq!(state.life.phase(), life::Phase::Exiting);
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
    fn capacity_follows_settings_and_clamps_to_one_ten() {
        let mut manager = BubbleManager::new();
        manager.configure(BubbleSettings {
            capacity: 5,
            ..BubbleSettings::default()
        });
        for _ in 0..5 {
            assert!(manager.show(Notification::reminder("标题", "正文")));
        }
        assert!(
            !manager.show(Notification::reminder("标题", "正文")),
            "超过配置容量应退回策略队列"
        );

        manager.configure(BubbleSettings {
            capacity: 0,
            ..BubbleSettings::default()
        });
        assert_eq!(manager.settings.capacity, 1);
        manager.configure(BubbleSettings {
            capacity: 99,
            ..BubbleSettings::default()
        });
        assert_eq!(manager.settings.capacity, 10);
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

    fn burst_filter() -> ReminderFilter {
        ReminderFilter {
            burst_enabled: true,
            burst_kinds: ["test".to_owned()].into(),
            muted_kinds: Default::default(),
        }
    }

    #[test]
    fn burst_pops_nine_anchors_then_arms_and_keeps_the_burst() {
        let mut manager = configured_manager();
        manager.configure_filter(burst_filter());
        let start = Instant::now();
        manager.try_burst(Notification::reminder("爆发", "正文").with_kind("test"));

        manager.drive_burst(start);
        assert_eq!(manager.active_count(), 1, "t=0 弹出第 1 条");
        manager.drive_burst(start + Duration::from_millis(500));
        assert_eq!(manager.active_count(), 5, "t=500 共 5 条");
        manager.drive_burst(start + Duration::from_millis(1000));
        assert_eq!(manager.active_count(), 9, "t=1000 共 9 条");

        manager.drive_burst(start + Duration::from_millis(1375));
        let burst = manager.burst.as_ref().expect("爆发仍在进行");
        assert_eq!(burst.next_pop, 9);
        assert_eq!(burst.pulse_target, 3);
        assert!(burst.armed);
        assert!((burst.scale.target - 1.331).abs() < 1e-6, "放大目标 1.1^3");
        assert!(manager.bubbles.is_empty(), "爆发气泡不占用普通槽位");
        assert_eq!(
            BubbleHost::capacity(&manager),
            0,
            "爆发期间普通气泡容量为 0"
        );

        // 爆发气泡禁用悬停暂停，并保留原始布局用于持续放大。
        let state = manager.burst.as_ref().expect("爆发中").bubbles[0]
            .shared
            .lock()
            .expect("状态可锁");
        assert!(!state.pause_on_hover);
        assert!(state.burst_base.is_some());
    }

    #[test]
    fn burst_serializes_queued_notifications() {
        let mut manager = configured_manager();
        manager.configure_filter(burst_filter());
        let start = Instant::now();
        manager.try_burst(Notification::reminder("一", "正文").with_kind("test"));
        manager.try_burst(Notification::reminder("二", "正文").with_kind("test"));
        manager.drive_burst(start);
        manager.drive_burst(start + Duration::from_millis(2000));
        assert_eq!(manager.active_count(), 9);

        for bubble in &manager.burst.as_ref().expect("爆发中").bubbles {
            bubble.shared.lock().expect("状态可锁").finished = true;
        }
        manager.remove_finished_burst();
        assert!(manager.burst.is_none(), "全部回收后结束本波爆发");

        manager.drive_burst(start + Duration::from_millis(2100));
        assert_eq!(manager.active_count(), 1, "第二波从第 1 条重新开始");
    }

    #[test]
    fn burst_queue_evicts_the_oldest_beyond_capacity() {
        let mut manager = configured_manager();
        manager.configure_filter(burst_filter());
        for index in 0..(burst::BURST_QUEUE_MAX + 2) {
            manager.try_burst(
                Notification::reminder(format!("通知 {index}"), "正文")
                    .with_source("burst-test")
                    .with_kind("test"),
            );
        }
        assert_eq!(manager.burst_queue.len(), burst::BURST_QUEUE_MAX);
    }

    #[test]
    fn wants_burst_requires_enabled_selected_kind_and_always_allows_test() {
        let selected = ReminderFilter {
            burst_enabled: false,
            burst_kinds: ["perf".to_owned()].into(),
            muted_kinds: Default::default(),
        };
        let notification = Notification::reminder("标题", "正文")
            .with_source("perf")
            .with_kind("perf");
        assert!(!selected.wants_burst(&notification), "总开关关闭时不爆发");

        let selected = ReminderFilter {
            burst_enabled: true,
            burst_kinds: ["perf".to_owned()].into(),
            muted_kinds: Default::default(),
        };
        assert!(selected.wants_burst(&notification));
        let other = Notification::reminder("标题", "正文")
            .with_source("battery")
            .with_kind("battery");
        assert!(!selected.wants_burst(&other), "未勾选的提醒项不爆发");

        let test = Notification::reminder("测试", "正文")
            .with_source("burst-test")
            .with_kind("test");
        assert!(selected.wants_burst(&test), "鬼畜测试固定爆发");
    }

    fn assert_spring_preset(spring: &Spring, preset: MotionPreset) {
        assert!(
            (spring.stiffness() - preset.stiffness()).abs() < 1e-3,
            "刚度 {} 应等于 {:?} 的 {}",
            spring.stiffness(),
            preset,
            preset.stiffness()
        );
        assert!(
            (spring.damping_ratio() - preset.damping_ratio()).abs() < 1e-3,
            "阻尼比 {} 应等于 {:?} 的 {}",
            spring.damping_ratio(),
            preset,
            preset.damping_ratio()
        );
    }

    #[test]
    fn bubble_springs_use_shared_motion_presets() {
        assert_spring_preset(&StackMotion::new(100).spring, MotionPreset::Sheet);

        let anim = BubbleAnim::entering();
        assert_spring_preset(&anim.slide, MotionPreset::Momentum);
        assert_spring_preset(&anim.fade, MotionPreset::Standard);

        let mut manager = configured_manager();
        manager.start_burst(
            Notification::reminder("爆发", "正文").with_kind("test"),
            Instant::now(),
        );
        let burst = manager.burst.as_ref().expect("应已开始爆发");
        assert_spring_preset(&burst.scale, MotionPreset::Sheet);
    }

    #[test]
    fn reduced_motion_bubble_enters_and_exits_as_pure_fade() {
        const {
            assert!(REDUCED_FADE_SECONDS <= 0.12, "减少动效淡化应不超过 120ms");
        }

        let mut anim = BubbleAnim::entering_with(true);
        let mut last = 0.0_f32;
        for _ in 0..8 {
            let frame = anim.step(1.0 / 60.0);
            assert_eq!(frame.offset, 0.0, "减少动效入场不应有滑入位移");
            assert!(
                frame.opacity >= last && frame.opacity <= 1.0,
                "淡入应单调且无过冲：{} → {}",
                last,
                frame.opacity
            );
            last = frame.opacity;
        }
        assert!(anim.entry_settled(), "淡化应在约 120ms 内完成");
        assert!((last - 1.0).abs() < 1e-4);

        // 合并反馈不轻推位移。
        anim.bump();
        assert_eq!(anim.step(0.0).offset, 0.0);

        // 退场纯淡出、无滑出位移、无过冲；开始退场当帧不跳变。
        anim.begin_exit();
        let before = anim.step(0.0);
        assert_eq!(before.offset, 0.0);
        assert!((before.opacity - 1.0).abs() < 1e-4);
        let mut prev = before.opacity;
        for _ in 0..8 {
            let frame = anim.step(1.0 / 60.0);
            assert_eq!(frame.offset, 0.0, "减少动效退场不应向右滑出");
            assert!(
                frame.opacity <= prev && frame.opacity >= 0.0,
                "淡出应单调且无过冲：{} → {}",
                prev,
                frame.opacity
            );
            prev = frame.opacity;
        }
        assert!(anim.exit_finished(), "退场淡化应在约 120ms 内完成");
        assert!(prev <= 1e-4);

        // 槽位变化同样直接到位，不产生位移弹簧过冲。
        let mut stack = StackMotion::with_motion(928, true);
        stack.retarget(824);
        assert_eq!(stack.step(1.0 / 60.0), 824);
        assert!(stack.settled());
    }

    #[test]
    fn reduced_motion_burst_downgrades_to_single_persistent_urgent_bubble() {
        use crate::core::notify::policy::{Outcome, Policy, PolicyConfig};

        let mut manager = configured_manager();
        manager.configure_filter(burst_filter());
        manager.set_reduced_motion(true);
        let mut policy = Policy::new(PolicyConfig::default());
        let now = Instant::now();
        let strong = Notification::urgent("强烈待办", "正文")
            .with_source("todo")
            .with_dedup_key("todo.1")
            .with_kind("todo")
            .with_burst(true);
        assert_eq!(policy.submit(strong, now, &mut manager), Outcome::Shown);

        assert!(manager.burst.is_none(), "减少动效不应进入九锚点爆发");
        assert_eq!(manager.bubbles.len(), 1, "只送达单条气泡");
        manager.drive_burst(now);
        manager.drive_burst(now + Duration::from_millis(2000));
        assert_eq!(manager.active_count(), 1, "后续时间线不应克隆出更多气泡");

        let mut state = manager.bubbles[0].shared.lock().expect("状态可锁");
        assert!(state.life.is_persistent(), "紧急气泡常驻、需手动关闭");
        assert_eq!(state.notification.severity, Severity::Urgent);
        assert!(state.burst_base.is_none(), "不是爆发克隆气泡");
        assert_eq!(state.burst_scale, 1.0, "不做同步放大");
        state.life.mark_shown();
        state.life.tick(Duration::from_secs(60 * 60));
        assert_eq!(state.life.phase(), life::Phase::Shown);
    }

    #[test]
    fn reduced_motion_wants_burst_disabled_but_filter_query_keeps_original_semantics() {
        let mut manager = configured_manager();
        manager.configure_filter(burst_filter());
        let test = Notification::reminder("测试", "正文")
            .with_source("burst-test")
            .with_kind("test");
        assert!(manager.filter_wants_burst(&test));
        assert!(BubbleHost::wants_burst(&manager, &test));

        manager.set_reduced_motion(true);
        assert!(
            manager.filter_wants_burst(&test),
            "过滤条件本身不变，供宿主降级判定"
        );
        assert!(
            !BubbleHost::wants_burst(&manager, &test),
            "减少动效下宿主不再进入爆发"
        );
    }
}
