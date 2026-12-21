//! 单条气泡的生命周期状态机：自动消失计时、悬停暂停、关闭请求。
//!
//! 纯逻辑、时钟由调用方按 `tick(dt)` 注入，便于单元测试。
//! 限时气泡（提醒/警告）计时并可被悬停暂停；紧急气泡常驻，只有关闭请求能让它退场。

use std::time::Duration;

/// 提醒级气泡的默认可见时长（plan.md §2.2）。
pub const REMINDER_VISIBLE: Duration = Duration::from_secs(6);

/// 警告级气泡的默认可见时长（plan.md §2.2）；设置里可调 5–30 秒。
pub const WARNING_VISIBLE: Duration = Duration::from_secs(10);

/// 生命周期阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// 入场动画进行中（计时已经开始）。
    Entering,
    /// 入场完成、静止展示。
    Shown,
    /// 正在退场（动画进行中，不再接受暂停）。
    Exiting,
    /// 退场完成，可以从气泡组移除。
    Done,
}

/// 单条气泡的计时与悬停状态。
#[derive(Clone, Debug)]
pub struct BubbleLife {
    /// `None` 表示紧急气泡：不自动消失，悬停也没有暂停语义。
    auto_dismiss: Option<Duration>,
    remaining: Duration,
    hovered: bool,
    phase: Phase,
}

impl BubbleLife {
    /// 限时气泡：`auto_dismiss` 后自动进入退场。
    pub fn new(auto_dismiss: Duration) -> Self {
        Self::with_timeout(Some(auto_dismiss))
    }

    /// 紧急气泡：常驻，直到关闭按钮或外部请求退场。
    pub fn persistent() -> Self {
        Self::with_timeout(None)
    }

    fn with_timeout(auto_dismiss: Option<Duration>) -> Self {
        Self {
            auto_dismiss,
            remaining: auto_dismiss.unwrap_or_default(),
            hovered: false,
            phase: Phase::Entering,
        }
    }

    /// 是否常驻（紧急级）。
    pub fn is_persistent(&self) -> bool {
        self.auto_dismiss.is_none()
    }

    /// 剩余时间占自动消失总时长的比例（0–1）；常驻气泡没有倒计时，返回 `None`。
    pub fn remaining_fraction(&self) -> Option<f32> {
        let total = self.auto_dismiss?;
        if total.is_zero() {
            return Some(0.0);
        }
        Some((self.remaining.as_secs_f32() / total.as_secs_f32()).clamp(0.0, 1.0))
    }

    /// 是否正在走倒计时：限时、处于入场或展示阶段，且未被悬停暂停。
    pub fn is_counting(&self) -> bool {
        !self.is_persistent()
            && matches!(self.phase, Phase::Entering | Phase::Shown)
            && !self.hovered
    }

    /// 注入时间推进；悬停或已进入退场阶段时不再扣减，常驻气泡永不自动退场。
    pub fn tick(&mut self, dt: Duration) {
        if self.is_persistent()
            || !matches!(self.phase, Phase::Entering | Phase::Shown)
            || self.hovered
        {
            return;
        }
        self.remaining = self.remaining.saturating_sub(dt);
        if self.remaining.is_zero() {
            self.phase = Phase::Exiting;
        }
    }

    /// 悬停只在限时气泡上有暂停语义；常驻气泡忽略悬停状态。
    pub fn set_hovered(&mut self, hovered: bool) {
        if self.is_persistent() {
            return;
        }
        if matches!(self.phase, Phase::Entering | Phase::Shown) {
            self.hovered = hovered;
        }
    }

    /// 入场动画结束（或在动画被退场打断前）标记为静止展示。
    pub fn mark_shown(&mut self) {
        if self.phase == Phase::Entering {
            self.phase = Phase::Shown;
        }
    }

    /// 关闭按钮或外部要求立即退场；幂等。
    pub fn request_close(&mut self) {
        if !matches!(self.phase, Phase::Exiting | Phase::Done) {
            self.phase = Phase::Exiting;
            self.hovered = false;
        }
    }

    /// 常驻气泡转为限时：鬼畜模式的同步放大结束后统一开始自动消失计时。
    ///
    /// 已退场（Exiting/Done）的气泡不被复活；重复调用以最后一次时长为准。
    pub fn arm(&mut self, auto_dismiss: Duration) {
        if matches!(self.phase, Phase::Exiting | Phase::Done) {
            return;
        }
        self.auto_dismiss = Some(auto_dismiss);
        self.remaining = auto_dismiss;
        self.hovered = false;
        self.phase = Phase::Shown;
    }

    /// 同源合并时重置自动消失计时：回到静止展示、清除悬停、重新从完整时长开始。
    ///
    /// 常驻气泡保持常驻；已退场（Done）的气泡不复活。
    pub fn restart(&mut self) {
        if self.phase == Phase::Done {
            return;
        }
        self.remaining = self.auto_dismiss.unwrap_or_default();
        self.hovered = false;
        self.phase = Phase::Shown;
    }

    /// 退场动画结束。
    pub fn mark_done(&mut self) {
        if self.phase == Phase::Exiting {
            self.phase = Phase::Done;
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn reminder_counts_down_from_six_seconds() {
        let mut life = BubbleLife::new(REMINDER_VISIBLE);
        assert_eq!(life.phase(), Phase::Entering);
        assert_eq!(life.remaining, ms(6000));
        life.tick(ms(5900));
        assert_eq!(life.phase(), Phase::Entering);
        assert_eq!(life.remaining, ms(100));
        life.tick(ms(200));
        assert_eq!(life.phase(), Phase::Exiting);
        assert_eq!(life.remaining, Duration::ZERO);
    }

    #[test]
    fn remaining_fraction_follows_countdown_and_pauses_on_hover() {
        let mut life = BubbleLife::new(Duration::from_secs(10));
        assert_eq!(life.remaining_fraction(), Some(1.0));
        assert!(life.is_counting());

        life.mark_shown();
        life.tick(ms(2500));
        assert_eq!(life.remaining_fraction(), Some(0.75));

        life.set_hovered(true);
        assert!(!life.is_counting(), "悬停暂停时不算计时中");
        life.tick(ms(3000));
        assert_eq!(life.remaining_fraction(), Some(0.75), "暂停期间比例冻结");

        life.set_hovered(false);
        assert!(life.is_counting());
        life.tick(ms(7500));
        assert_eq!(life.phase(), Phase::Exiting);
        assert_eq!(life.remaining_fraction(), Some(0.0));
        assert!(!life.is_counting(), "退场后不再计时");
    }

    #[test]
    fn persistent_bubble_has_no_remaining_fraction() {
        let life = BubbleLife::persistent();
        assert_eq!(life.remaining_fraction(), None);
        assert!(!life.is_counting());
    }

    #[test]
    fn zero_duration_remaining_fraction_is_zero() {
        let life = BubbleLife::new(Duration::ZERO);
        assert_eq!(life.remaining_fraction(), Some(0.0));
    }

    #[test]
    fn hover_pauses_and_resume_continues_countdown() {
        let mut life = BubbleLife::new(REMINDER_VISIBLE);
        life.mark_shown();
        life.tick(ms(3000));
        assert_eq!(life.remaining, ms(3000));

        life.set_hovered(true);
        assert!(life.hovered);
        life.tick(ms(10_000));
        assert_eq!(life.remaining, ms(3000), "悬停时不应扣减");
        assert_eq!(life.phase(), Phase::Shown);

        life.set_hovered(false);
        life.tick(ms(3000));
        assert_eq!(life.phase(), Phase::Exiting);
    }

    #[test]
    fn close_requests_exit_immediately_even_when_hovered() {
        let mut life = BubbleLife::new(REMINDER_VISIBLE);
        life.mark_shown();
        life.tick(ms(1000));
        life.set_hovered(true);
        assert_eq!(life.remaining, ms(5000));
        life.request_close();
        assert_eq!(life.phase(), Phase::Exiting);
        assert!(!life.hovered, "退场后不应再保持悬停暂停");
        assert_eq!(life.remaining, ms(5000), "关闭不清零展示进度");

        life.request_close();
        assert_eq!(life.phase(), Phase::Exiting, "重复关闭请求应幂等");
    }

    #[test]
    fn exiting_ignores_further_ticks_and_hover() {
        let mut life = BubbleLife::new(REMINDER_VISIBLE);
        life.request_close();
        life.tick(ms(1000));
        life.set_hovered(true);
        assert_eq!(life.phase(), Phase::Exiting);
        assert!(!life.hovered);
        life.mark_done();
        assert_eq!(life.phase(), Phase::Done);
        life.request_close();
        assert_eq!(life.phase(), Phase::Done);
        life.tick(ms(1000));
        assert_eq!(life.phase(), Phase::Done);
    }

    #[test]
    fn entering_finishes_to_shown_only_once() {
        let mut life = BubbleLife::new(REMINDER_VISIBLE);
        life.mark_shown();
        assert_eq!(life.phase(), Phase::Shown);
        life.mark_shown();
        assert_eq!(life.phase(), Phase::Shown);
    }

    #[test]
    fn restart_resets_the_countdown_and_clears_hover() {
        let mut life = BubbleLife::new(REMINDER_VISIBLE);
        life.mark_shown();
        life.tick(ms(5_000));
        life.set_hovered(true);
        assert_eq!(life.remaining, ms(1_000));

        life.restart();
        assert_eq!(life.phase(), Phase::Shown);
        assert!(!life.hovered, "合并后不应沿用悬停暂停");
        life.tick(ms(5_900));
        assert_eq!(life.phase(), Phase::Shown);
        life.tick(ms(200));
        assert_eq!(life.phase(), Phase::Exiting);
    }

    #[test]
    fn restart_keeps_persistent_bubbles_persistent() {
        let mut life = BubbleLife::persistent();
        life.mark_shown();
        life.tick(ms(1_000));
        life.restart();
        assert!(life.is_persistent());
        life.tick(ms(24 * 60 * 60 * 1000));
        assert_eq!(life.phase(), Phase::Shown);
    }

    #[test]
    fn zero_auto_dismiss_expires_on_first_tick() {
        let mut life = BubbleLife::new(Duration::ZERO);
        life.tick(ms(1));
        assert_eq!(life.phase(), Phase::Exiting);
    }

    #[test]
    fn warning_uses_configured_duration() {
        let mut life = BubbleLife::new(Duration::from_secs(12));
        assert!(!life.is_persistent());
        assert_eq!(life.remaining, ms(12_000));
        life.mark_shown();
        life.tick(ms(11_900));
        assert_eq!(life.phase(), Phase::Shown);
        life.tick(ms(200));
        assert_eq!(life.phase(), Phase::Exiting);
    }

    #[test]
    fn arm_turns_a_persistent_bubble_into_a_timed_one() {
        let mut life = BubbleLife::persistent();
        assert!(life.is_persistent());
        life.mark_shown();
        life.tick(ms(60_000));
        assert_eq!(life.phase(), Phase::Shown, "常驻气泡原本不自动退场");

        life.arm(Duration::from_secs(10));
        assert!(!life.is_persistent());
        assert_eq!(life.remaining, ms(10_000));
        assert_eq!(life.phase(), Phase::Shown);
        life.tick(ms(9_900));
        assert_eq!(life.phase(), Phase::Shown);
        life.tick(ms(200));
        assert_eq!(life.phase(), Phase::Exiting);
    }

    #[test]
    fn arm_does_not_revive_an_exiting_bubble() {
        let mut life = BubbleLife::persistent();
        life.mark_shown();
        life.request_close();
        assert_eq!(life.phase(), Phase::Exiting);
        life.arm(Duration::from_secs(10));
        assert_eq!(life.phase(), Phase::Exiting, "退场中的气泡不应被复活");
    }

    #[test]
    fn urgent_is_persistent_and_ignores_ticks_and_hover() {
        let mut life = BubbleLife::persistent();
        assert!(life.is_persistent());
        life.mark_shown();
        life.set_hovered(true);
        assert!(!life.hovered, "常驻气泡悬停不应进入暂停态");
        life.tick(ms(24 * 60 * 60 * 1000));
        assert_eq!(life.phase(), Phase::Shown, "紧急气泡应一直常驻");

        life.request_close();
        assert_eq!(life.phase(), Phase::Exiting);
        life.mark_done();
        assert_eq!(life.phase(), Phase::Done);
    }
}
