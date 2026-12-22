//! 生效动效档位的上下文读写（ADR-0041）。
//!
//! `app.rs` 在启动、偏好变化与唤出窗口时把 [`EffectiveMotion`] 写入 egui
//! 临时数据；控件与窗口用 [`reduced`] 判断是否降级为「减少动效」。

use eframe::egui;

use crate::core::config::EffectiveMotion;

fn motion_key() -> egui::Id {
    egui::Id::new("bubble-tool-effective-motion")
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
