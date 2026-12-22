//! 动效基础件：弹簧与缓动。
//!
//! 移植自参考项目 `src/anim.rs` 的弹簧模型：目标值随时可改、速度保留，
//! 因此入场途中退场、退场途中再入场都不会跳变。

/// 二阶阻尼弹簧 `x'' = -k(x - target) - c·x'`，半隐式欧拉 + 子步长积分。
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub pos: f32,
    pub vel: f32,
    pub target: f32,
    k: f32,
    c: f32,
}

impl Spring {
    /// `stiffness` = k，`zeta` = 阻尼比（<1 有过冲，=1 临界阻尼）。
    pub fn new(value: f32, stiffness: f32, zeta: f32) -> Self {
        let mut spring = Self {
            pos: value,
            vel: 0.0,
            target: value,
            k: 0.0,
            c: 0.0,
        };
        spring.tune(stiffness, zeta);
        spring
    }

    pub fn tune(&mut self, stiffness: f32, zeta: f32) {
        self.k = stiffness;
        self.c = 2.0 * zeta * stiffness.sqrt();
    }

    /// 按共享预设构造：三档参数的唯一来源见 [`MotionPreset`]。
    pub fn preset(value: f32, preset: MotionPreset) -> Self {
        Self::new(value, preset.stiffness(), preset.damping_ratio())
    }

    /// 当前弹簧刚度 k（诊断与预设断言用）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn stiffness(&self) -> f32 {
        self.k
    }

    /// 当前阻尼比 ζ（由阻尼系数与刚度反推；诊断与预设断言用）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn damping_ratio(&self) -> f32 {
        self.c / (2.0 * self.k.sqrt())
    }

    pub fn step(&mut self, dt: f32) {
        // 掉帧时限幅，避免一帧跨太远；子步 ≤ 1/480 s，保证 30–240 Hz 下轨迹一致。
        let dt = dt.clamp(0.0, 0.1);
        let n = (dt * 480.0).ceil().max(1.0) as usize;
        let h = dt / n as f32;
        for _ in 0..n {
            let acceleration = -self.k * (self.pos - self.target) - self.c * self.vel;
            self.vel += acceleration * h;
            self.pos += self.vel * h;
        }
    }

    /// 相对 `scale` 足够接近目标且几乎静止。
    pub fn settled(&self, scale: f32) -> bool {
        (self.pos - self.target).abs() < 0.002 * scale && self.vel.abs() < 0.02 * scale
    }
}

/// 界面过渡统一使用的三档弹簧预设（ADR-0041）。
///
/// 参数取自 Apple Design 的 damping / response 映射：刚度 `k = ω²`，
/// `ω = 2π / response`；标准档临界阻尼无过冲，浮层与惯性档带轻微过冲。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionPreset {
    /// 标准（k=320、ζ=1.0，等效 response ≈0.35s）：控件反馈、页面切换、设置主窗淡入。
    Standard,
    /// 浮层（k=440、ζ=0.85，等效 response ≈0.30s）：弹窗、预览面板进出场。
    Sheet,
    /// 惯性（k=380、ζ=0.75，等效 response ≈0.32s）：拖拽释放、气泡。
    Momentum,
}

impl MotionPreset {
    /// 弹簧刚度 k。
    pub const fn stiffness(self) -> f32 {
        match self {
            Self::Standard => 320.0,
            Self::Sheet => 440.0,
            Self::Momentum => 380.0,
        }
    }

    /// 阻尼比 ζ；1.0 为临界阻尼（无过冲）。
    pub const fn damping_ratio(self) -> f32 {
        match self {
            Self::Standard => 1.0,
            Self::Sheet => 0.85,
            Self::Momentum => 0.75,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn underdamped_spring_overshoots_then_settles() {
        let mut spring = Spring::new(0.0, 320.0, 0.7);
        spring.target = 1.0;
        let mut peak: f32 = 0.0;
        for _ in 0..120 {
            spring.step(1.0 / 60.0);
            peak = peak.max(spring.pos);
        }
        assert!(peak > 1.02 && peak < 1.08, "peak {peak}");
        assert!(spring.settled(1.0));
    }

    #[test]
    fn critically_damped_never_overshoots() {
        let mut spring = Spring::new(1.0, 560.0, 1.0);
        spring.target = 0.0;
        for _ in 0..60 {
            spring.step(1.0 / 60.0);
            assert!(spring.pos > -1e-4, "pos {}", spring.pos);
        }
    }

    #[test]
    fn frame_rate_independent() {
        let mut at_30 = Spring::new(0.0, 300.0, 0.75);
        let mut at_144 = at_30;
        at_30.target = 1.0;
        at_144.target = 1.0;
        for _ in 0..30 {
            at_30.step(1.0 / 30.0);
        }
        for _ in 0..144 {
            at_144.step(1.0 / 144.0);
        }
        assert!((at_30.pos - at_144.pos).abs() < 0.01);
    }

    #[test]
    fn retarget_keeps_velocity_so_motion_does_not_jump() {
        let mut spring = Spring::new(0.0, 320.0, 0.7);
        spring.target = 1.0;
        for _ in 0..8 {
            spring.step(1.0 / 60.0);
        }
        let pos = spring.pos;
        let vel = spring.vel;
        spring.target = 0.0;
        assert_eq!(spring.pos, pos, "换目标不应改变当前位置");
        assert_eq!(spring.vel, vel, "换目标不应清零速度");
    }

    #[test]
    fn motion_presets_use_shared_parameters() {
        assert_eq!(
            (
                MotionPreset::Standard.stiffness(),
                MotionPreset::Standard.damping_ratio()
            ),
            (320.0, 1.0)
        );
        assert_eq!(
            (
                MotionPreset::Sheet.stiffness(),
                MotionPreset::Sheet.damping_ratio()
            ),
            (440.0, 0.85)
        );
        assert_eq!(
            (
                MotionPreset::Momentum.stiffness(),
                MotionPreset::Momentum.damping_ratio()
            ),
            (380.0, 0.75)
        );
    }

    #[test]
    fn standard_preset_settles_without_overshoot() {
        let mut spring = Spring::preset(0.0, MotionPreset::Standard);
        spring.target = 1.0;
        for _ in 0..120 {
            spring.step(1.0 / 60.0);
            assert!(spring.pos <= 1.0 + 1e-4, "标准预设不得过冲：{}", spring.pos);
        }
        assert!(spring.settled(1.0));
    }

    #[test]
    fn sheet_and_momentum_presets_overshoot_within_bounds_then_settle() {
        // 理论阶跃过冲：ζ=0.85 约 0.6%，ζ=0.75 约 2.8%。
        for (preset, max_overshoot) in [(MotionPreset::Sheet, 1.05), (MotionPreset::Momentum, 1.12)]
        {
            let mut spring = Spring::preset(0.0, preset);
            spring.target = 1.0;
            let mut peak: f32 = 0.0;
            for _ in 0..180 {
                spring.step(1.0 / 60.0);
                peak = peak.max(spring.pos);
            }
            assert!(peak > 1.001, "{preset:?} 应有轻微过冲，peak {peak}");
            assert!(peak < max_overshoot, "{preset:?} 过冲应有界，peak {peak}");
            assert!(spring.settled(1.0), "{preset:?} 应收敛");
        }
    }

    #[test]
    fn motion_presets_are_frame_rate_independent() {
        for preset in [
            MotionPreset::Standard,
            MotionPreset::Sheet,
            MotionPreset::Momentum,
        ] {
            let mut at_30 = Spring::preset(0.0, preset);
            let mut at_144 = at_30;
            at_30.target = 1.0;
            at_144.target = 1.0;
            for _ in 0..30 {
                at_30.step(1.0 / 30.0);
            }
            for _ in 0..144 {
                at_144.step(1.0 / 144.0);
            }
            assert!(
                (at_30.pos - at_144.pos).abs() < 0.01,
                "{preset:?} 应帧率无关：{} vs {}",
                at_30.pos,
                at_144.pos
            );
        }
    }
}
