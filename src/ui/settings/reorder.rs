//! 跟手拖拽排序共享模型（预览卡片、迷你条显示项共用，ADR-0041）。
//!
//! 被拖行以指针 1:1 跟随（尊重按下时的 grab offset），其余行按槽位用标准弹簧让位；
//! 松手按 Apple 指数衰减投影公式求投影落点并落到最近槽位，释放速度交给落位弹簧；
//! 拖动中按 Esc 取消，顺序保持原样且不写盘；减少动效保留跟手与投影、取消弹簧。

use std::collections::VecDeque;

use eframe::egui::{self, Color32, Rect, Stroke};

use crate::ui::anim::{MotionPreset, Spring};
use crate::ui::settings::widgets;
use crate::ui::theme::SettingsPalette;

/// Apple 指数衰减投影公式的减速率。
pub const PROJECTION_DECELERATION: f32 = 0.998;
/// 释放速度估计窗口（秒）：只看松手前这段时间的指针采样。
const VELOCITY_WINDOW_SECS: f64 = 0.1;
/// 速度估计上限（逻辑点 / 秒）：避免异常采样把投影甩飞。
const MAX_RELEASE_SPEED: f32 = 4000.0;
/// 指针历史最大样本数。
const MAX_SAMPLES: usize = 8;

/// 松手投影：按 Apple 指数衰减公式 `v/1000 · d/(1−d)` 估计惯性滑行距离（逻辑点）。
pub fn project_distance(velocity_px_per_s: f32, deceleration_rate: f32) -> f32 {
    let d = deceleration_rate.clamp(0.9, 0.9999);
    (velocity_px_per_s / 1000.0) * d / (1.0 - d)
}

/// 最近槽位：离 `y` 最近的槽位顶边下标。
pub fn nearest_slot(slot_tops: &[f32], y: f32) -> usize {
    let mut best = 0usize;
    let mut best_dist = f32::INFINITY;
    for (index, top) in slot_tops.iter().enumerate() {
        let dist = (top - y).abs();
        if dist < best_dist {
            best_dist = dist;
            best = index;
        }
    }
    best
}

/// 按槽位移动元素：把 `from` 处元素移动到最终槽位 `to`（移除后插入）。
pub fn reordered<T: Clone>(items: &[T], from: usize, to: usize) -> Vec<T> {
    let mut next = items.to_vec();
    if from < next.len() {
        let item = next.remove(from);
        let to = to.min(next.len());
        next.insert(to, item);
    }
    next
}

/// 由松手前的指针采样估计释放速度（逻辑点 / 秒）。
pub fn release_velocity(samples: &VecDeque<(f64, f32)>) -> f32 {
    let Some((last_t, last_y)) = samples.back().copied() else {
        return 0.0;
    };
    let Some((first_t, first_y)) = samples
        .iter()
        .copied()
        .find(|(t, _)| last_t - *t <= VELOCITY_WINDOW_SECS)
    else {
        return 0.0;
    };
    let dt = last_t - first_t;
    if dt <= 1e-4 {
        return 0.0;
    }
    ((last_y - first_y) / dt as f32).clamp(-MAX_RELEASE_SPEED, MAX_RELEASE_SPEED)
}

/// 一帧拖拽推进结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragUpdate {
    /// 无拖拽 / 动画尚未结束。
    None,
    /// 拖动或落位动画进行中（调用方继续渲染拖拽视觉并请求重绘）。
    Active,
    /// 落位完成：把原 `from` 项移动到槽位 `to`。
    Dropped { from: usize, to: usize },
    /// Esc 取消：恢复原顺序且不写盘。
    Cancelled,
}

/// 跟手拖拽排序状态（跨帧存 egui 临时数据）。
#[derive(Clone, Debug, Default)]
pub struct DragReorder {
    from: usize,
    /// 按下时指针相对被拖行顶边的偏移（grab offset）。
    grab_offset: f32,
    slot_tops: Vec<f32>,
    /// 相邻槽位间距（行高 + 行距）。
    pitch: f32,
    pointer_y: f32,
    samples: VecDeque<(f64, f32)>,
    target: usize,
    /// 被拖行当前绘制顶边（拖动时 1:1 跟随指针；落位时由弹簧驱动）。
    visual_top: f32,
    /// 落位弹簧：`Some` 表示已松手正在落位；`pos` 即视觉顶边、初速即释放速度。
    settle: Option<Spring>,
    /// 其余各行让位弹簧（下标对应行；原位为 0）。
    shifts: Vec<Spring>,
    /// 松手后锁定的目标槽位（落位期间让位方向不变）。
    dropped_to: Option<usize>,
    reduced: bool,
}

impl DragReorder {
    /// 开始拖拽：`row_top` 为被拖行原始顶边，`pointer_y` 为按下的指针 y，`row_height` 为行高。
    pub fn begin(
        from: usize,
        slot_tops: &[f32],
        row_top: f32,
        row_height: f32,
        pointer_y: f32,
        now: f64,
        reduced: bool,
    ) -> Self {
        let pitch = match (slot_tops.get(1), slot_tops.first()) {
            (Some(second), Some(first)) if second - first > 1.0 => second - first,
            _ => row_height.max(1.0),
        };
        let mut samples = VecDeque::new();
        samples.push_back((now, pointer_y));
        let count = slot_tops.len().max(from + 1);
        Self {
            from,
            grab_offset: pointer_y - row_top,
            slot_tops: slot_tops.to_vec(),
            pitch,
            pointer_y,
            samples,
            target: from,
            visual_top: row_top,
            settle: None,
            shifts: (0..count)
                .map(|_| Spring::preset(0.0, MotionPreset::Standard))
                .collect(),
            dropped_to: None,
            reduced,
        }
    }

    pub fn from(&self) -> usize {
        self.from
    }

    pub fn is_dragging(&self) -> bool {
        self.settle.is_none()
    }

    /// 最近一次记录的指针 y（指针离开窗口时用于收尾投影）。
    pub fn pointer_y(&self) -> f32 {
        self.pointer_y
    }

    /// 被拖行相对原槽位的绘制偏移。
    pub fn dragged_offset(&self) -> f32 {
        self.visual_top
            - self
                .slot_tops
                .get(self.from)
                .copied()
                .unwrap_or(self.visual_top)
    }

    /// 其余各行（下标 index）的让位偏移（标准弹簧推进）。
    pub fn row_shift(&self, index: usize) -> f32 {
        self.shifts.get(index).map_or(0.0, |spring| spring.pos)
    }

    /// 指针拖动中：1:1 跟手、记录采样、更新目标槽位并推进让位弹簧。
    pub fn update_drag(&mut self, pointer_y: f32, now: f64, dt: f32) {
        if self.settle.is_some() {
            return;
        }
        self.pointer_y = pointer_y;
        self.visual_top = pointer_y - self.grab_offset;
        self.samples.push_back((now, pointer_y));
        while self.samples.len() > MAX_SAMPLES {
            self.samples.pop_front();
        }
        while self.samples.len() > 2
            && now - self.samples.front().map_or(now, |(t, _)| *t) > VELOCITY_WINDOW_SECS
        {
            self.samples.pop_front();
        }
        self.target = nearest_slot(&self.slot_tops, self.visual_top);
        self.step_shifts(dt);
    }

    /// 松手：按投影公式求落点最近槽位；完整动效下把释放速度交给落位弹簧（返回 `Active`，
    /// 落位完成再由 [`Self::step_animation`] 返回 `Dropped`）；减少动效立即返回 `Dropped`。
    pub fn release(&mut self, pointer_y: f32, now: f64, dt: f32) -> DragUpdate {
        if self.settle.is_some() {
            return DragUpdate::Active;
        }
        self.update_drag(pointer_y, now, dt);
        let velocity = release_velocity(&self.samples);
        let projected = self.visual_top + project_distance(velocity, PROJECTION_DECELERATION);
        let target = nearest_slot(&self.slot_tops, projected);
        self.target = target;
        self.dropped_to = Some(target);
        let target_top = self
            .slot_tops
            .get(target)
            .copied()
            .unwrap_or(self.visual_top);
        if self.reduced {
            // 减少动效：保留投影落位，但松手即换位（无落位 / 让位弹簧）。
            self.visual_top = target_top;
            self.settle = None;
            self.step_shifts(0.0);
            return DragUpdate::Dropped {
                from: self.from,
                to: target,
            };
        }
        self.step_shifts(dt);
        // 速度交接：落位弹簧（惯性预设）从当前视觉位置出发、以释放速度开始。
        let mut spring = Spring::preset(self.visual_top, MotionPreset::Momentum);
        spring.target = target_top;
        spring.vel = velocity;
        self.settle = Some(spring);
        DragUpdate::Active
    }

    /// 推进落位弹簧与让位弹簧；落位踩稳时返回 `Dropped`。
    pub fn step_animation(&mut self, dt: f32) -> DragUpdate {
        let Some(spring) = self.settle.as_mut() else {
            self.step_shifts(dt);
            return DragUpdate::None;
        };
        if self.reduced {
            spring.pos = spring.target;
            spring.vel = 0.0;
        } else {
            spring.step(dt);
        }
        self.visual_top = spring.pos;
        if spring.settled(1.0) {
            self.visual_top = spring.target;
            self.settle = None;
            self.step_shifts(dt);
            return DragUpdate::Dropped {
                from: self.from,
                to: self.target,
            };
        }
        self.step_shifts(dt);
        DragUpdate::Active
    }

    /// Esc 取消：返回 `Cancelled`，由调用方清空状态（顺序保持原样、不写盘）。
    pub fn cancel(&mut self) -> DragUpdate {
        DragUpdate::Cancelled
    }

    fn step_shifts(&mut self, dt: f32) {
        let target = self.dropped_to.unwrap_or(self.target);
        let pitch = self.pitch;
        for (index, spring) in self.shifts.iter_mut().enumerate() {
            let desired = if index == self.from {
                0.0
            } else if self.from < target && index > self.from && index <= target {
                -pitch
            } else if target < self.from && index >= target && index < self.from {
                pitch
            } else {
                0.0
            };
            spring.target = desired;
            if self.reduced {
                spring.pos = desired;
                spring.vel = 0.0;
            } else {
                spring.step(dt);
            }
        }
    }
}

/// 抬起行覆盖层 id：被拖行画在其它行之上（Middle 层）。
pub fn drag_layer_id() -> egui::LayerId {
    egui::LayerId::new(
        egui::Order::Middle,
        egui::Id::new("settings-drag-row-layer"),
    )
}

/// 抬起行背景：表面层级 raised + 阴影 + 顶缘高光。
pub fn paint_lifted_background(ui: &egui::Ui, rect: Rect, palette: &SettingsPalette) {
    let shadow = egui::epaint::Shadow {
        offset: [0, 8],
        blur: 20,
        spread: 0,
        color: Color32::from_black_alpha(72),
    };
    ui.painter().add(shadow.as_shape(rect, 8));
    ui.painter().rect_filled(rect, 8.0, palette.surface_raised);
    widgets::stroke_rect(ui, rect, 8, Stroke::new(1.0_f32, palette.edge_highlight));
    widgets::paint_edge_highlight(ui, rect, 8.0, palette.edge_highlight);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slots() -> Vec<f32> {
        vec![100.0, 172.0, 244.0]
    }

    /// 拖动 Δy 时被拖行绘制位移与指针 1:1（含 grab offset：从行内任意位置按下都不跳变）。
    #[test]
    fn dragged_row_tracks_pointer_one_to_one_with_grab_offset() {
        // 拖第 2 行（槽位顶 172），按下点在行内 190（grab offset = 18）。
        let mut drag = DragReorder::begin(1, &slots(), 172.0, 64.0, 190.0, 0.0, false);
        assert_eq!(drag.dragged_offset(), 0.0, "按下瞬间不应跳变");
        drag.update_drag(230.0, 1.0 / 60.0, 1.0 / 60.0);
        assert!(
            (drag.visual_top - 212.0).abs() < 1e-4,
            "行顶应 = 指针 y − grab offset"
        );
        assert!(
            (drag.dragged_offset() - 40.0).abs() < 1e-4,
            "Δy=40 时应 1:1 位移 40"
        );
        drag.update_drag(150.0, 2.0 / 60.0, 1.0 / 60.0);
        assert!(
            (drag.dragged_offset() - (-40.0)).abs() < 1e-4,
            "上移 Δy=−40 同样 1:1"
        );
    }

    /// 松手按指数衰减投影落最近槽位；无速度落最近行；释放速度交给落位弹簧。
    #[test]
    fn release_projects_to_nearest_slot_and_hands_velocity_to_spring() {
        // 无速度：原位附近释放应落最近槽位（不跳动）。
        let mut drag = DragReorder::begin(0, &slots(), 100.0, 64.0, 110.0, 0.0, false);
        drag.update_drag(108.0, 0.15, 0.05);
        assert_eq!(drag.release(108.0, 0.2, 0.05), DragUpdate::Active);
        let spring = drag.settle.expect("应创建落位弹簧");
        assert!((spring.target - 100.0).abs() < 1e-4, "无速度应落最近槽位 0");
        assert!(
            spring.vel.abs() < 1.0,
            "无速度时初速应接近 0：{}",
            spring.vel
        );

        // 有向下速度：投影把落点推到下一个槽位，弹簧初速等于释放速度。
        let mut drag = DragReorder::begin(0, &slots(), 100.0, 64.0, 100.0, 0.0, false);
        // 最近 100ms 内指针从 110 移到 120（100 逻辑点 / 秒）。
        drag.samples = VecDeque::from([(0.001, 110.0), (0.1, 120.0)]);
        let expected_speed = 100.0_f32;
        let projected = 120.0 + project_distance(expected_speed, PROJECTION_DECELERATION);
        assert!(
            (projected - 172.0).abs() < 10.0,
            "100px/s 的投影落点应接近下一槽位：projected={projected}"
        );
        let update = drag.release(120.0, 0.101, 0.0);
        assert_eq!(update, DragUpdate::Active);
        let spring = drag.settle.expect("应创建落位弹簧");
        assert!(
            (spring.target - 172.0).abs() < 1e-4,
            "投影落点应落最近槽位 1"
        );
        assert!(
            (spring.vel - expected_speed).abs() < 1.0,
            "释放速度应交给弹簧：vel={} expected≈{expected_speed}",
            spring.vel
        );
        assert!(
            (spring.pos - drag.visual_top).abs() < 1e-4,
            "落位弹簧应从当前视觉位置出发"
        );
        // 落位推进：原槽位 1 的行往上让位（目标 -72），最终落位完成。
        let mut finished = None;
        for _ in 0..240 {
            let update = drag.step_animation(1.0 / 60.0);
            if let DragUpdate::Dropped { from, to } = update {
                finished = Some((from, to));
                break;
            }
        }
        assert_eq!(finished, Some((0, 1)), "落位完成应报告 (from, to)");
        assert!(
            (drag.row_shift(1) + 72.0).abs() < 0.5,
            "原下一行应让位到上一槽"
        );
    }

    /// 投影公式与 Apple 指数衰减形式一致。
    #[test]
    fn projection_distance_matches_apple_exponential_decay() {
        let d = 0.998;
        assert!((project_distance(1000.0, d) - d / (1.0 - d)).abs() < 1e-3);
        assert!(project_distance(-1000.0, d) < 0.0, "负速度反向投影");
        assert_eq!(project_distance(0.0, d), 0.0);
    }

    /// 其余行以标准弹簧让位：目标槽位变化只重定目标，不重置速度。
    #[test]
    fn other_rows_spring_out_of_the_way() {
        let mut drag = DragReorder::begin(0, &slots(), 100.0, 64.0, 110.0, 0.0, false);
        // 拖到槽位 2：槽位 1、2 两行都应往上让 72。
        drag.update_drag(280.0, 1.0 / 60.0, 1.0 / 60.0);
        assert_eq!(drag.target, 2);
        let mut previous = 0.0;
        for _ in 0..90 {
            drag.update_drag(280.0, 0.0, 1.0 / 60.0);
            let shift = drag.row_shift(1);
            assert!(shift <= previous + 1e-4, "让位弹簧应单调向上移动");
            assert!(shift >= -72.01, "标准弹簧不应过冲超过目标槽位");
            previous = shift;
        }
        assert!(
            (drag.row_shift(1) + 72.0).abs() < 0.5,
            "其余行应让到目标槽位"
        );
        assert_eq!(drag.row_shift(0), 0.0, "被拖行自身不参与让位");
    }

    /// Esc 取消：返回 Cancelled，顺序工具本身不产生任何写盘结果。
    #[test]
    fn cancel_reports_cancelled_and_order_is_unchanged() {
        let mut drag = DragReorder::begin(1, &slots(), 172.0, 64.0, 180.0, 0.0, false);
        drag.update_drag(300.0, 1.0 / 60.0, 1.0 / 60.0);
        assert_eq!(drag.cancel(), DragUpdate::Cancelled);
        let order = ["a", "b", "c"];
        assert_eq!(
            reordered(&order, 1, 1),
            vec!["a", "b", "c"],
            "取消不改变顺序"
        );
    }

    /// 减少动效：保留 1:1 跟手与投影落位，松手即换位（无弹簧动画）。
    #[test]
    fn reduced_motion_keeps_direct_tracking_and_projection_without_springs() {
        let mut drag = DragReorder::begin(0, &slots(), 100.0, 64.0, 110.0, 0.0, true);
        drag.update_drag(180.0, 1.0 / 60.0, 1.0 / 60.0);
        assert!(
            (drag.dragged_offset() - 70.0).abs() < 1e-4,
            "减少动效仍应 1:1 跟手"
        );
        // 让位立即到位（无弹簧中间态）。
        assert!((drag.row_shift(1) + 72.0).abs() < 1e-4);
        // 停稳 100ms 以上再松手（释放速度衰减为 0，落点即最近槽位）。
        drag.update_drag(180.0, 0.3, 1.0 / 60.0);
        let update = drag.release(180.0, 0.4, 1.0 / 60.0);
        assert_eq!(update, DragUpdate::Dropped { from: 0, to: 1 });
        assert!(
            drag.is_dragging() && drag.settle.is_none(),
            "减少动效无落位弹簧"
        );
    }

    /// 投影落点最近槽位与槽位重排工具。
    #[test]
    fn nearest_slot_and_reorder_helpers() {
        assert_eq!(nearest_slot(&slots(), 90.0), 0);
        assert_eq!(nearest_slot(&slots(), 170.0), 1);
        assert_eq!(nearest_slot(&slots(), 999.0), 2);
        assert_eq!(
            reordered(&["a", "b", "c"], 0, 2),
            vec!["b", "c", "a"],
            "拖到末尾槽位"
        );
        assert_eq!(reordered(&["a", "b", "c"], 2, 0), vec!["c", "a", "b"]);
        assert_eq!(reordered(&["a", "b", "c"], 1, 1), vec!["a", "b", "c"]);
    }
}
