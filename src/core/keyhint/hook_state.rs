//! 键盘钩子生命周期状态机（plan.md §5.9）。
//!
//! 纯逻辑：只描述「期望开关」与「当前挂钩状态」之间的迁移，由平台层执行
//! `SetWindowsHookExW`/`UnhookWindowsHookEx` 并把结果回灌。这样启用/停用、
//! 钩子失败重试与唤醒/会话切换后的重建都能在单元测试里覆盖。

/// 钩子当前阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookPhase {
    /// 未挂钩（全局开关关闭或已卸载）。
    Disabled,
    /// 已挂钩并接收按键。
    Active,
    /// 最近一次挂载失败；保留期望开关供重试。
    Failed,
}

/// 状态机要求平台层执行的动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookAction {
    None,
    Install,
    Uninstall,
    /// 先卸载再重新挂载（唤醒/会话切换后重建）。
    Reinstall,
}

/// 期望开关与挂钩阶段的纯状态机。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HookLifecycle {
    desired: bool,
    phase: HookPhase,
}

impl Default for HookLifecycle {
    fn default() -> Self {
        Self {
            desired: false,
            phase: HookPhase::Disabled,
        }
    }
}

impl HookLifecycle {
    /// 设置全局开关；返回平台层需要执行的动作。
    ///
    /// 重复启用已生效的钩子不重复安装；启用失败后再次启用会重试安装。
    pub fn set_enabled(&mut self, enabled: bool) -> HookAction {
        self.desired = enabled;
        if enabled {
            if self.phase == HookPhase::Active {
                return HookAction::None;
            }
            return HookAction::Install;
        }
        match self.phase {
            HookPhase::Active | HookPhase::Failed => {
                self.phase = HookPhase::Disabled;
                HookAction::Uninstall
            }
            HookPhase::Disabled => HookAction::None,
        }
    }

    /// 唤醒/会话切换后重建钩子；全局关闭时什么也不做。
    pub fn rebuild(&mut self) -> HookAction {
        if self.desired {
            HookAction::Reinstall
        } else {
            HookAction::None
        }
    }

    /// 安装结果回灌。
    pub fn install_result(&mut self, success: bool) {
        if success {
            self.phase = HookPhase::Active;
        } else if self.desired {
            self.phase = HookPhase::Failed;
        } else {
            self.phase = HookPhase::Disabled;
        }
    }

    /// 卸载结果回灌；失败时保留失败态，等待下次启用重试。
    pub fn uninstall_result(&mut self, success: bool) {
        self.phase = if success || !self.desired {
            HookPhase::Disabled
        } else {
            HookPhase::Failed
        };
    }

    pub fn phase(self) -> HookPhase {
        self.phase
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_enabled(self) -> bool {
        self.desired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_disabled() {
        let mut lifecycle = HookLifecycle::default();
        assert_eq!(lifecycle.phase(), HookPhase::Disabled);
        assert!(!lifecycle.is_enabled());
        assert_eq!(lifecycle.rebuild(), HookAction::None, "关闭时不重建");
    }

    #[test]
    fn enabling_installs_and_success_activates() {
        let mut lifecycle = HookLifecycle::default();
        assert_eq!(lifecycle.set_enabled(true), HookAction::Install);
        assert!(lifecycle.is_enabled());
        assert_eq!(lifecycle.phase(), HookPhase::Disabled, "结果回灌前尚未生效");
        lifecycle.install_result(true);
        assert_eq!(lifecycle.phase(), HookPhase::Active);
        assert_eq!(
            lifecycle.set_enabled(true),
            HookAction::None,
            "重复启用不重复安装"
        );
    }

    #[test]
    fn failed_install_keeps_desire_and_retries() {
        let mut lifecycle = HookLifecycle::default();
        lifecycle.set_enabled(true);
        lifecycle.install_result(false);
        assert_eq!(lifecycle.phase(), HookPhase::Failed);
        assert!(lifecycle.is_enabled(), "失败后仍保留启用意图");
        assert_eq!(
            lifecycle.set_enabled(true),
            HookAction::Install,
            "再次启用重试"
        );
        lifecycle.install_result(true);
        assert_eq!(lifecycle.phase(), HookPhase::Active);
    }

    #[test]
    fn disabling_uninstalls_and_returns_to_disabled() {
        let mut lifecycle = HookLifecycle::default();
        lifecycle.set_enabled(true);
        lifecycle.install_result(true);
        assert_eq!(lifecycle.set_enabled(false), HookAction::Uninstall);
        assert!(!lifecycle.is_enabled());
        lifecycle.uninstall_result(true);
        assert_eq!(lifecycle.phase(), HookPhase::Disabled);
        assert_eq!(
            lifecycle.set_enabled(false),
            HookAction::None,
            "重复停用不重复卸载"
        );
    }

    #[test]
    fn disabling_a_failed_hook_also_uninstalls() {
        let mut lifecycle = HookLifecycle::default();
        lifecycle.set_enabled(true);
        lifecycle.install_result(false);
        assert_eq!(lifecycle.set_enabled(false), HookAction::Uninstall);
        lifecycle.uninstall_result(true);
        assert_eq!(lifecycle.phase(), HookPhase::Disabled);
    }

    #[test]
    fn rebuild_reinstalls_only_when_enabled() {
        let mut lifecycle = HookLifecycle::default();
        lifecycle.set_enabled(true);
        lifecycle.install_result(true);
        assert_eq!(lifecycle.rebuild(), HookAction::Reinstall);
        lifecycle.install_result(true);
        assert_eq!(lifecycle.phase(), HookPhase::Active);

        lifecycle.set_enabled(false);
        lifecycle.uninstall_result(true);
        assert_eq!(lifecycle.rebuild(), HookAction::None);
    }

    #[test]
    fn rebuild_after_failure_retries_install() {
        let mut lifecycle = HookLifecycle::default();
        lifecycle.set_enabled(true);
        lifecycle.install_result(false);
        assert_eq!(lifecycle.rebuild(), HookAction::Reinstall);
        lifecycle.install_result(true);
        assert_eq!(lifecycle.phase(), HookPhase::Active);
    }

    #[test]
    fn uninstall_failure_while_disabled_still_reports_disabled() {
        let mut lifecycle = HookLifecycle::default();
        lifecycle.set_enabled(true);
        lifecycle.install_result(true);
        lifecycle.set_enabled(false);
        lifecycle.uninstall_result(false);
        assert_eq!(lifecycle.phase(), HookPhase::Disabled);
    }
}
