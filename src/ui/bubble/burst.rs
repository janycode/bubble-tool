//! 鬼畜模式（爆发）的纯逻辑：时间线与锚点随机顺序。
//!
//! 不依赖 egui 与窗口，便于单元测试。管理器按 `plan` 在每一帧创建/推进气泡，
//! 按 `shuffle_order` 决定 9 个锚点的弹出顺序。

use std::time::Duration;

use super::layout::Anchor;

/// 一次爆发展开的气泡条数（九宫格锚点各一条）。
pub const BURST_POSITIONS: usize = 9;
/// 相邻两条气泡的弹出间隔（也是同步放大的节拍）。
pub const BURST_POP_INTERVAL: Duration = Duration::from_millis(125);
/// 全部弹出后的同步放大次数。
pub const BURST_PULSE_COUNT: u32 = 3;
/// 每次放大的倍率（累乘）：1.0 → 1.1 → 1.21 → 1.331。
pub const BURST_PULSE_FACTOR: f32 = 1.10;
/// 爆发队列上限；超出时淘汰最旧的一条。
pub const BURST_QUEUE_MAX: usize = 10;
/// 紧急级爆发气泡的统一可见时长（避免常驻铺满屏幕）。
pub const BURST_URGENT_VISIBLE: Duration = Duration::from_secs(10);

/// 某一帧爆发应处的阶段（由已经过的时间推导）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BurstPlan {
    /// 到当前时刻为止应已弹出的条数（0..=9）。
    pub pops_due: usize,
    /// 当前放大目标（0..=3）。
    pub pulse_target: u32,
    /// 是否已进入「统一开始自动消失计时」阶段。
    pub armed: bool,
}

/// 由已经过时间推导爆发阶段。
///
/// - 弹出：t=0 起每 125ms 一条，第 9 条在 1000ms。
/// - 放大：1125ms 起每次 +1，到 1375ms 达到 3 次。
/// - 计时：1375ms 起统一开始自动消失计时。
pub fn plan(elapsed: Duration) -> BurstPlan {
    let millis = elapsed.as_millis();
    let pops_due = (millis / BURST_POP_INTERVAL.as_millis()).saturating_add(1);
    let pops_due = pops_due.min(BURST_POSITIONS as u128) as usize;

    let first_pulse = BURST_POP_INTERVAL * (BURST_POSITIONS as u32); // 1125ms
    let pulse_target = if millis < first_pulse.as_millis() {
        0
    } else {
        let steps = (millis - first_pulse.as_millis()) / BURST_POP_INTERVAL.as_millis();
        (steps + 1).min(u128::from(BURST_PULSE_COUNT)) as u32
    };
    let armed = pulse_target >= BURST_PULSE_COUNT;

    BurstPlan {
        pops_due,
        pulse_target,
        armed,
    }
}

/// 打出 9 个锚点的随机弹出顺序。
///
/// 用 splitmix64 种子的 Fisher-Yates，固定种子结果稳定，便于测试；
/// 不引入 `rand` 依赖。
pub fn shuffle_order(seed: u64) -> [Anchor; BURST_POSITIONS] {
    let mut state = seed ^ 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };

    let mut order = Anchor::ALL;
    for index in (1..order.len()).rev() {
        let swap_with = (next() % (order.len() as u64)) as usize;
        order.swap(index, swap_with);
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn pops_one_anchor_every_125ms_up_to_nine() {
        assert_eq!(plan(ms(0)).pops_due, 1);
        assert_eq!(plan(ms(124)).pops_due, 1);
        assert_eq!(plan(ms(125)).pops_due, 2);
        assert_eq!(plan(ms(500)).pops_due, 5);
        assert_eq!(plan(ms(1000)).pops_due, 9);
        assert_eq!(plan(ms(10_000)).pops_due, 9, "不会超过 9 条");
    }

    #[test]
    fn pulses_three_times_after_all_pops() {
        assert_eq!(plan(ms(0)).pulse_target, 0);
        assert_eq!(plan(ms(1124)).pulse_target, 0);
        assert_eq!(plan(ms(1125)).pulse_target, 1);
        assert_eq!(plan(ms(1250)).pulse_target, 2);
        assert_eq!(plan(ms(1375)).pulse_target, 3);
        assert!(plan(ms(1375)).armed);
        assert!(!plan(ms(1374)).armed);
    }

    #[test]
    fn armed_starts_at_the_last_pulse() {
        assert!(!plan(ms(1000)).armed);
        assert!(plan(ms(5000)).armed);
    }

    #[test]
    fn shuffle_is_stable_for_a_seed_and_covers_every_anchor() {
        let first = shuffle_order(42);
        let second = shuffle_order(42);
        assert_eq!(first, second, "固定种子应得到相同顺序");

        let mut sorted = first;
        sorted.sort_by_key(|anchor| anchor.grid_position());
        assert_eq!(
            sorted.to_vec(),
            Anchor::ALL.to_vec(),
            "必须是 9 个锚点的排列"
        );
    }

    #[test]
    fn different_seeds_usually_differ() {
        assert_ne!(shuffle_order(1), shuffle_order(2));
    }
}
