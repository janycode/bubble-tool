//! 生效动效档位的上下文读写（ADR-0041）。
//!
//! `app.rs` 在启动、偏好变化与唤出窗口时把 [`EffectiveMotion`] 写入 egui
//! 临时数据；控件与窗口用 [`reduced`] 判断是否降级为「减少动效」。

use std::time::Instant;

use eframe::egui;

use crate::core::config::EffectiveMotion;

fn motion_key() -> egui::Id {
    egui::Id::new("bubble-tool-effective-motion")
}

/// 控制台内容进场淡入时长（秒）。
pub const CONSOLE_INTRO_SECONDS: f32 = 0.16;
/// 设置主窗口唤出首帧淡入时长（秒）。
pub const SETTINGS_INTRO_SECONDS: f32 = 0.15;
/// 减少动效下的进场淡化时长（秒，≤120ms）。
pub const INTRO_REDUCED_SECONDS: f32 = 0.12;

/// 进场淡入的视觉快照：不透明度 + 纵向微位移（减少动效仅淡化，无位移）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IntroVisual {
    /// 当前不透明度（0..1）。
    pub opacity: f32,
    /// 自下方进入的纵向位移（逻辑点；终态为 0，减少动效恒为 0）。
    pub offset_y: f32,
    /// 仍在动画中：调用方应继续请求重绘。
    pub active: bool,
}

/// 按起始时刻计算进场淡入：`duration_seconds` 内以缓出曲线从 0 收敛到 1；
/// 位移从 `shift_pts` 同步收敛到 0。减少动效只淡化（无位移），时长取 `INTRO_REDUCED_SECONDS`。
pub fn intro_at(
    started: Instant,
    now: Instant,
    duration_seconds: f32,
    reduced: bool,
    shift_pts: f32,
) -> IntroVisual {
    let duration = if reduced {
        INTRO_REDUCED_SECONDS
    } else {
        duration_seconds.max(0.001)
    };
    let elapsed = now.saturating_duration_since(started).as_secs_f32();
    let progress = (elapsed / duration).clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - progress) * (1.0 - progress);
    IntroVisual {
        opacity: eased,
        offset_y: if reduced {
            0.0
        } else {
            shift_pts * (1.0 - eased)
        },
        active: progress < 1.0,
    }
}

/// 写入当前生效档位。
pub fn set_effective(ctx: &egui::Context, motion: EffectiveMotion) {
    ctx.data_mut(|data| data.insert_temp(motion_key(), motion));
}

/// 当前是否处于「减少动效」档位；未写入时按完整动效处理（无头首帧确定性）。
pub fn reduced(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp::<EffectiveMotion>(motion_key()))
        .unwrap_or(EffectiveMotion::Full)
        == EffectiveMotion::Reduced
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::effective_motion;
    use crate::core::config::MotionPreference;
    use std::time::Duration;

    #[test]
    fn console_intro_fades_in_over_160ms_and_moves_up_6px() {
        let t0 = Instant::now();
        let start = intro_at(t0, t0, CONSOLE_INTRO_SECONDS, false, 6.0);
        assert_eq!(start.opacity, 0.0, "进场起点 opacity 应为 0");
        assert_eq!(start.offset_y, 6.0, "进场起点应有 6px 纵向位移");
        assert!(start.active);
        let mid = intro_at(
            t0,
            t0 + Duration::from_millis(80),
            CONSOLE_INTRO_SECONDS,
            false,
            6.0,
        );
        assert!(
            mid.opacity > 0.0 && mid.opacity < 1.0,
            "中途 opacity 应在 0..1"
        );
        assert!(mid.offset_y > 0.0 && mid.offset_y < 6.0, "位移应同步收敛");
        assert!(mid.active);
        let settled = intro_at(
            t0,
            t0 + Duration::from_millis(160),
            CONSOLE_INTRO_SECONDS,
            false,
            6.0,
        );
        assert_eq!(settled.opacity, 1.0, "160ms 后控制台淡入应收敛到 1");
        assert_eq!(settled.offset_y, 0.0);
        assert!(!settled.active);
    }

    #[test]
    fn settings_window_intro_fades_in_over_150ms() {
        let t0 = Instant::now();
        let start = intro_at(t0, t0, SETTINGS_INTRO_SECONDS, false, 0.0);
        assert_eq!(start.opacity, 0.0, "设置主窗唤出首帧 opacity 应为 0");
        assert!(start.active);
        let mid = intro_at(
            t0,
            t0 + Duration::from_millis(75),
            SETTINGS_INTRO_SECONDS,
            false,
            0.0,
        );
        assert!(mid.opacity > 0.0 && mid.opacity < 1.0);
        let settled = intro_at(
            t0,
            t0 + Duration::from_millis(150),
            SETTINGS_INTRO_SECONDS,
            false,
            0.0,
        );
        assert_eq!(settled.opacity, 1.0, "150ms 后设置主窗 opacity 应收敛到 1");
        assert!(!settled.active);
    }

    #[test]
    fn reduced_motion_intro_only_fades_within_120ms() {
        let t0 = Instant::now();
        let start = intro_at(t0, t0, CONSOLE_INTRO_SECONDS, true, 6.0);
        assert_eq!(start.offset_y, 0.0, "减少动效不得有位移");
        assert_eq!(start.opacity, 0.0);
        let mid = intro_at(
            t0,
            t0 + Duration::from_millis(60),
            CONSOLE_INTRO_SECONDS,
            true,
            6.0,
        );
        assert!(mid.opacity > 0.0 && mid.opacity < 1.0);
        assert_eq!(mid.offset_y, 0.0, "减少动效全程无位移");
        let settled = intro_at(
            t0,
            t0 + Duration::from_millis(120),
            CONSOLE_INTRO_SECONDS,
            true,
            6.0,
        );
        assert_eq!(settled.opacity, 1.0, "减少动效应在 120ms 内淡入完成");
        assert_eq!(settled.offset_y, 0.0);
        assert!(!settled.active);
    }

    #[test]
    fn default_context_is_full_motion() {
        let ctx = egui::Context::default();
        assert!(!reduced(&ctx), "未写入生效档位时按完整动效处理");
    }

    #[test]
    fn effective_motion_roundtrips_through_context_data() {
        let ctx = egui::Context::default();
        set_effective(&ctx, EffectiveMotion::Reduced);
        assert!(reduced(&ctx));
        set_effective(&ctx, EffectiveMotion::Full);
        assert!(!reduced(&ctx));
    }

    #[test]
    fn system_preference_flows_into_reduced_flag() {
        let ctx = egui::Context::default();
        set_effective(&ctx, effective_motion(MotionPreference::System, false));
        assert!(reduced(&ctx), "跟随系统且系统关闭动画时应进入减少动效");
        set_effective(&ctx, effective_motion(MotionPreference::System, true));
        assert!(!reduced(&ctx));
    }
}
