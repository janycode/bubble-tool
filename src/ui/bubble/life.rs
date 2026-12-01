//! 单条气泡的生命周期状态机：自动消失计时、悬停暂停、关闭请求。
//!
//! 纯逻辑、时钟由调用方按 `tick(dt)` 注入，便于单元测试。

use std::time::Duration;

/// 提醒级气泡的默认可见时长（plan.md §2.2）。
pub const REMINDER_VISIBLE: Duration = Duration::from_secs(6);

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
    auto_dismiss: Duration,
    remaining: Duration,
    hovered: bool,
    phase: Phase,
}

impl BubbleLife {
    pub fn new(auto_dismiss: Duration) -> Self {
        Self {
            auto_dismiss,
            remaining: auto_dismiss,
            hovered: false,
            phase: Phase::Entering,
        }
    }

    /// 注入时间推进；悬停或已进入退场阶段时不再扣减。
    pub fn tick(&mut self, dt: Duration) {
        if !matches!(self.phase, Phase::Entering | Phase::Shown) || self.hovered {
            return;
        }
        self.remaining = self.remaining.saturating_sub(dt);
        if self.remaining.is_zero() {
            self.phase = Phase::Exiting;
        }
    }

    pub fn set_hovered(&mut self, hovered: bool) {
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

    /// 新事件到达：重置倒计时并回到展示态（退场途中则复活）。
    pub fn retrigger(&mut self) {
        if self.phase == Phase::Done {
            return;
        }
        self.remaining = self.auto_dismiss;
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
    fn zero_auto_dismiss_expires_on_first_tick() {
        let mut life = BubbleLife::new(Duration::ZERO);
        life.tick(ms(1));
        assert_eq!(life.phase(), Phase::Exiting);
    }

    #[test]
    fn retrigger_restarts_countdown_and_revives_exiting_bubble() {
        let mut life = BubbleLife::new(REMINDER_VISIBLE);
        life.mark_shown();
        life.tick(ms(4000));
        life.set_hovered(true);
        life.request_close();
        assert_eq!(life.phase(), Phase::Exiting);

        life.retrigger();
        assert_eq!(life.phase(), Phase::Shown);
        assert_eq!(life.remaining, ms(6000));
        assert!(!life.hovered);

        life.tick(ms(6000));
        assert_eq!(life.phase(), Phase::Exiting);
    }

    #[test]
    fn retrigger_after_done_keeps_done() {
        let mut life = BubbleLife::new(REMINDER_VISIBLE);
        life.request_close();
        life.mark_done();
        life.retrigger();
        assert_eq!(life.phase(), Phase::Done);
    }
}
