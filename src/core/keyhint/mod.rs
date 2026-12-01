//! 按键提示：组合键解析、规则匹配与节流、钩子生命周期（plan.md §2.8、§5.9）。
//!
//! 内建原生能力，不是插件。只做组合键匹配，不记录、不落盘任何按键内容；
//! 全局开关默认关闭，关闭时平台层不安装键盘钩子。

pub mod chord;
mod hook_state;
mod machine;

pub use chord::{Chord, Modifier, Modifiers};
pub use hook_state::{HookAction, HookLifecycle, HookPhase};
pub use machine::{custom_rule, Hint, KeyEvent, KeyHintMachine};

use std::time::Duration;

/// 按键提示气泡的通知来源 id。
pub const KEYHINT_SOURCE: &str = "keyhint";

/// 同一规则的最短提示间隔（plan.md §5.9）。
pub const RULE_COOLDOWN: Duration = Duration::from_secs(2);
