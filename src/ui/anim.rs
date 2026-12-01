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
}
