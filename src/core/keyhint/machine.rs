//! 按键提示规则引擎：组合键匹配、自动重复过滤与同规则节流（plan.md §5.9）。
//!
//! 引擎只接收虚拟键码与按下/松开状态，不保存按键内容，也不依赖 Win32；
//! 运行在键盘钩子线程内，命中规则时产出一条气泡文案。

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use crate::core::config::{
    KeyHintCustomRule, KeyHintPreset, KeyHintSettings, KEYHINT_STATE_PLACEHOLDER,
};
use crate::core::keyhint::chord::{Chord, Modifiers, VK_CAPITAL, VK_INSERT};
use crate::core::keyhint::RULE_COOLDOWN;
use crate::core::notify::Tone;
use crate::i18n::t;

/// 一次底层键盘事件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// 虚拟键码（与 Windows `VK_*` 一致）。
    pub vk: u16,
    /// `true` 为按下，`false` 为松开。
    pub down: bool,
    /// 注入事件（自动化/远程工具合成）不触发提示，避免反馈循环。
    pub injected: bool,
    /// Caps Lock 按下时由平台层读取并翻转后的新状态；其它事件为 `None`。
    pub toggle_on: Option<bool>,
}

/// 命中一条规则后的气泡文案。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    /// 规则 id：预设为 `copy`/`save`/`caps-lock`/`insert`，自定义为 `custom:<组合键>`。
    pub rule_id: String,
    pub text: String,
    /// `{state}` 的替换结果与着色；非切换类规则为 `None`。
    pub state: Option<HintState>,
}

/// 切换类规则的状态词与统一着色（成功绿、失败红）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HintState {
    pub word: String,
    pub tone: Tone,
}

/// 规则文案：固定文案，或按切换键状态渲染的模板。
enum RuleText {
    Static(String),
    Toggle { template: String },
}

struct CompiledRule {
    id: String,
    chord: Chord,
    text: RuleText,
}

/// 按键提示规则引擎。
pub struct KeyHintMachine {
    settings: KeyHintSettings,
    rules: Vec<CompiledRule>,
    modifiers: Modifiers,
    /// 当前按下的非修饰键；用于过滤自动重复。
    pressed: HashSet<u16>,
    caps_lock_on: bool,
    insert_on: bool,
    /// 规则 id → (最近一次提示时间, 该次文案)。
    last_fired: HashMap<String, (Instant, String)>,
}

impl KeyHintMachine {
    pub fn new(settings: KeyHintSettings) -> Self {
        let rules = compile(&settings);
        Self {
            settings,
            rules,
            modifiers: Modifiers::NONE,
            pressed: HashSet::new(),
            caps_lock_on: false,
            insert_on: false,
            last_fired: HashMap::new(),
        }
    }

    /// 应用最新设置；关闭全局开关时清空按键状态，重新启用后从干净状态开始。
    pub fn apply_settings(&mut self, settings: KeyHintSettings) {
        self.rules = compile(&settings);
        if !settings.enabled {
            self.modifiers = Modifiers::NONE;
            self.pressed.clear();
            self.last_fired.clear();
        }
        self.settings = settings;
    }

    /// 清空瞬态按键状态，供钩子重建后调用：睡眠期间丢失的 KEYUP 会残留 pressed 与 modifiers。
    pub fn reset_transient(&mut self) {
        self.modifiers = Modifiers::NONE;
        self.pressed.clear();
    }

    /// 由平台层在安装钩子时同步 Caps Lock 的实际状态。
    pub fn set_caps_lock(&mut self, on: bool) {
        self.caps_lock_on = on;
    }

    pub fn enabled(&self) -> bool {
        self.settings.enabled
    }

    /// 处理一次按键事件；命中且通过节流时返回气泡文案。
    pub fn handle_event(&mut self, event: KeyEvent, now: Instant) -> Option<Hint> {
        if !self.settings.enabled || event.injected {
            return None;
        }
        if let Some(modifier) = Modifiers::modifier_of_vk(event.vk) {
            if event.down {
                self.modifiers.insert(modifier);
            } else {
                self.modifiers.remove(modifier);
            }
            return None;
        }
        if !event.down {
            self.pressed.remove(&event.vk);
            return None;
        }
        if !self.pressed.insert(event.vk) {
            return None;
        }

        // 切换键状态先翻转：即使本次提示被节流，下一次仍基于正确状态生成文案。
        if event.vk == VK_CAPITAL {
            self.caps_lock_on = event.toggle_on.unwrap_or(!self.caps_lock_on);
        } else if event.vk == VK_INSERT {
            self.insert_on = !self.insert_on;
        }

        let chord = Chord::new(self.modifiers, event.vk);
        let index = self.rules.iter().position(|rule| rule.chord == chord)?;
        let (text, state) = self.render(index)?;
        let rule_id = self.rules[index].id.clone();
        // 只抑制「内容完全相同」的重复提示（按住自动重复）；
        // 切换类按键每次内容都不同，快速连按不会被吞掉。
        self.allow(&rule_id, &text, now).then_some(Hint {
            rule_id,
            text,
            state,
        })
    }

    /// 渲染规则文案；空白文案视为无效规则。切换类规则同时给出状态词与着色。
    fn render(&self, index: usize) -> Option<(String, Option<HintState>)> {
        let rule = &self.rules[index];
        match &rule.text {
            RuleText::Static(text) => {
                if text.trim().is_empty() {
                    None
                } else {
                    Some((text.clone(), None))
                }
            }
            RuleText::Toggle { template } => {
                let (state, tone) = match rule.chord.vk {
                    VK_CAPITAL => {
                        if self.caps_lock_on {
                            (t("keyhint.state.on"), Tone::Failure)
                        } else {
                            (t("keyhint.state.off"), Tone::Success)
                        }
                    }
                    _ => {
                        if self.insert_on {
                            (t("keyhint.state.overwrite"), Tone::Success)
                        } else {
                            (t("keyhint.state.insert"), Tone::Failure)
                        }
                    }
                };
                let word = state.to_owned();
                Some((
                    template.replace(KEYHINT_STATE_PLACEHOLDER, &word),
                    Some(HintState { word, tone }),
                ))
            }
        }
    }

    /// 同一规则在 [`RULE_COOLDOWN`] 内只提示「内容相同」的一次；顺便清理过期条目。
    fn allow(&mut self, rule_id: &str, text: &str, now: Instant) -> bool {
        if let Some((last_at, last_text)) = self.last_fired.get(rule_id) {
            if now.saturating_duration_since(*last_at) < RULE_COOLDOWN && last_text == text {
                return false;
            }
        }
        self.last_fired
            .retain(|_, (last_at, _)| now.saturating_duration_since(*last_at) < RULE_COOLDOWN);
        self.last_fired
            .insert(rule_id.to_owned(), (now, text.to_owned()));
        true
    }
}

/// 把设置编译成规则表：自定义规则在前（可覆盖预设），无效组合键/空文案跳过。
fn compile(settings: &KeyHintSettings) -> Vec<CompiledRule> {
    let mut rules = Vec::new();
    for rule in &settings.custom {
        let Some(chord) = Chord::parse(&rule.chord) else {
            continue;
        };
        if rule.text.trim().is_empty() {
            continue;
        }
        rules.push(CompiledRule {
            id: format!("custom:{}", chord.label().to_lowercase()),
            chord,
            text: RuleText::Static(rule.text.clone()),
        });
    }

    let presets = [
        (KeyHintPreset::Copy, "Ctrl+C", false),
        (KeyHintPreset::Save, "Ctrl+S", false),
        (KeyHintPreset::CapsLock, "CapsLock", true),
        (KeyHintPreset::Insert, "Insert", true),
    ];
    for (preset, chord, toggle) in presets {
        let settings = settings.preset(preset);
        if !settings.enabled || settings.text.trim().is_empty() {
            continue;
        }
        let Some(chord) = Chord::parse(chord) else {
            continue;
        };
        let text = if toggle {
            RuleText::Toggle {
                template: settings.text.clone(),
            }
        } else {
            RuleText::Static(settings.text.clone())
        };
        rules.push(CompiledRule {
            id: preset_rule_id(preset).to_owned(),
            chord,
            text,
        });
    }
    rules
}

fn preset_rule_id(preset: KeyHintPreset) -> &'static str {
    match preset {
        KeyHintPreset::Copy => "copy",
        KeyHintPreset::Save => "save",
        KeyHintPreset::CapsLock => "caps-lock",
        KeyHintPreset::Insert => "insert",
    }
}

/// 构造自定义规则的便捷函数（测试与设置页「添加规则」共用）。
pub fn custom_rule(chord: impl Into<String>, text: impl Into<String>) -> KeyHintCustomRule {
    KeyHintCustomRule {
        chord: chord.into(),
        text: text.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::notify::Tone;
    use std::time::Duration;

    fn state(word: &str, tone: Tone) -> Option<HintState> {
        Some(HintState {
            word: word.to_owned(),
            tone,
        })
    }

    const VK_CONTROL: u16 = 0x11;
    const VK_SHIFT: u16 = 0x10;
    const VK_MENU: u16 = 0x12;
    const VK_LWIN: u16 = 0x5B;

    fn enabled_settings() -> KeyHintSettings {
        KeyHintSettings {
            enabled: true,
            ..KeyHintSettings::default()
        }
    }

    fn event(vk: u16, down: bool) -> KeyEvent {
        KeyEvent {
            vk,
            down,
            injected: false,
            toggle_on: None,
        }
    }

    fn hold(machine: &mut KeyHintMachine, vk: u16, down: bool, now: Instant) {
        let _ = machine.handle_event(event(vk, down), now);
    }

    /// 模拟完整按下并松开一个组合键，返回主键按下时可能产生的提示。
    fn press(machine: &mut KeyHintMachine, input: &str, now: Instant) -> Option<Hint> {
        let chord = Chord::parse(input).unwrap_or_else(|| panic!("无效组合键 {input}"));
        let modifier_vks: Vec<u16> = [
            (chord.modifiers.ctrl, VK_CONTROL),
            (chord.modifiers.alt, VK_MENU),
            (chord.modifiers.shift, VK_SHIFT),
            (chord.modifiers.win, VK_LWIN),
        ]
        .into_iter()
        .filter_map(|(pressed, vk)| pressed.then_some(vk))
        .collect();
        for vk in &modifier_vks {
            hold(machine, *vk, true, now);
        }
        let hint = machine.handle_event(event(chord.vk, true), now);
        hold(machine, chord.vk, false, now);
        for vk in modifier_vks.iter().rev() {
            hold(machine, *vk, false, now);
        }
        hint
    }

    fn at(base: Instant, seconds: u64) -> Instant {
        base + Duration::from_secs(seconds)
    }

    #[test]
    fn disabled_global_switch_emits_nothing() {
        let mut machine = KeyHintMachine::new(KeyHintSettings::default());
        assert!(!machine.enabled());
        assert_eq!(press(&mut machine, "Ctrl+C", Instant::now()), None);
    }

    #[test]
    fn ctrl_c_and_ctrl_s_presets_emit_their_texts() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        let t0 = Instant::now();
        assert_eq!(
            press(&mut machine, "Ctrl+C", t0),
            Some(Hint {
                rule_id: "copy".to_owned(),
                text: "复制成功".to_owned(),
                state: None,
            })
        );
        assert_eq!(
            press(&mut machine, "Ctrl+S", at(t0, 1)),
            Some(Hint {
                rule_id: "save".to_owned(),
                text: "保存成功".to_owned(),
                state: None,
            })
        );
    }

    #[test]
    fn extra_modifiers_do_not_match_a_preset() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        assert_eq!(
            press(&mut machine, "Ctrl+Shift+C", Instant::now()),
            None,
            "Ctrl+C 预设必须精确匹配修饰键"
        );
    }

    #[test]
    fn auto_repeat_is_ignored() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        let t0 = Instant::now();
        assert!(press(&mut machine, "Ctrl+C", t0).is_some());

        // 不松开 C 的重复 WM_KEYDOWN：第一次之后全部忽略，也不会刷新节流。
        hold(&mut machine, VK_CONTROL, true, at(t0, 1));
        hold(&mut machine, 0x43, true, at(t0, 1));
        assert_eq!(machine.handle_event(event(0x43, true), at(t0, 1)), None);
        hold(&mut machine, 0x43, false, at(t0, 1));
        hold(&mut machine, VK_CONTROL, false, at(t0, 1));

        assert!(
            press(&mut machine, "Ctrl+C", at(t0, 2)).is_some(),
            "松开后的新按键不受自动重复影响"
        );
    }

    #[test]
    fn same_rule_is_throttled_for_two_seconds() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        let t0 = Instant::now();
        assert!(press(&mut machine, "Ctrl+C", t0).is_some());
        assert_eq!(
            press(&mut machine, "Ctrl+C", t0 + Duration::from_millis(1_999)),
            None
        );
        assert!(
            press(&mut machine, "Ctrl+C", at(t0, 2)).is_some(),
            "正好 2 秒后允许再次提示"
        );
    }

    #[test]
    fn different_rules_have_independent_throttles() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        let t0 = Instant::now();
        assert!(press(&mut machine, "Ctrl+C", t0).is_some());
        assert!(
            press(&mut machine, "Ctrl+S", t0).is_some(),
            "不同规则互不影响"
        );
    }

    #[test]
    fn caps_lock_alternates_between_on_and_off_text() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        let t0 = Instant::now();
        assert_eq!(
            press(&mut machine, "CapsLock", t0),
            Some(Hint {
                rule_id: "caps-lock".to_owned(),
                text: "大写锁定：开".to_owned(),
                state: state("开", Tone::Failure),
            })
        );
        assert_eq!(
            press(&mut machine, "CapsLock", at(t0, 2)),
            Some(Hint {
                rule_id: "caps-lock".to_owned(),
                text: "大写锁定：关".to_owned(),
                state: state("关", Tone::Success),
            })
        );
    }

    #[test]
    fn caps_lock_rapid_toggle_is_not_throttled() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        let t0 = Instant::now();
        assert!(press(&mut machine, "CapsLock", t0).is_some());
        // 连按两下内容不同（开 → 关），都不应被 2 秒节流吞掉。
        assert_eq!(
            press(&mut machine, "CapsLock", at(t0, 1)),
            Some(Hint {
                rule_id: "caps-lock".to_owned(),
                text: "大写锁定：关".to_owned(),
                state: state("关", Tone::Success),
            })
        );
        assert_eq!(
            press(&mut machine, "CapsLock", at(t0, 2)),
            Some(Hint {
                rule_id: "caps-lock".to_owned(),
                text: "大写锁定：开".to_owned(),
                state: state("开", Tone::Failure),
            }),
            "第三下又回到「开」，与上一内容不同，仍应提示"
        );
    }

    #[test]
    fn identical_text_is_still_throttled() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        let t0 = Instant::now();
        assert!(press(&mut machine, "Ctrl+C", t0).is_some());
        assert_eq!(
            press(&mut machine, "Ctrl+C", at(t0, 1)),
            None,
            "内容相同的重复提示仍按 2 秒节流"
        );
    }

    #[test]
    fn caps_lock_uses_the_platform_toggle_state() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        machine.set_caps_lock(true);
        let event = KeyEvent {
            vk: VK_CAPITAL,
            down: true,
            injected: false,
            toggle_on: Some(false),
        };
        let hint = machine.handle_event(event, Instant::now()).expect("应命中");
        assert_eq!(hint.text, "大写锁定：关");
    }

    #[test]
    fn insert_alternates_between_insert_and_overwrite() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        let t0 = Instant::now();
        assert_eq!(
            press(&mut machine, "Insert", t0),
            Some(Hint {
                rule_id: "insert".to_owned(),
                text: "输入模式：改写".to_owned(),
                state: state("改写", Tone::Success),
            })
        );
        assert_eq!(
            press(&mut machine, "Insert", at(t0, 2)),
            Some(Hint {
                rule_id: "insert".to_owned(),
                text: "输入模式：插入".to_owned(),
                state: state("插入", Tone::Failure),
            })
        );
    }

    #[test]
    fn disabled_presets_do_not_fire() {
        let mut settings = enabled_settings();
        settings.copy.enabled = false;
        let mut machine = KeyHintMachine::new(settings);
        assert_eq!(press(&mut machine, "Ctrl+C", Instant::now()), None);
    }

    #[test]
    fn custom_rules_match_exact_modifiers_and_emit_their_text() {
        let mut settings = enabled_settings();
        settings.custom = vec![custom_rule("Ctrl+Alt+P", "命令面板")];
        let mut machine = KeyHintMachine::new(settings);
        let t0 = Instant::now();
        assert_eq!(
            press(&mut machine, "Ctrl+Alt+P", t0),
            Some(Hint {
                rule_id: "custom:ctrl+alt+p".to_owned(),
                text: "命令面板".to_owned(),
                state: None,
            })
        );
        assert_eq!(
            press(&mut machine, "Ctrl+Alt+Shift+P", at(t0, 1)),
            None,
            "多按 Shift 不算精确匹配"
        );
        assert_eq!(
            press(&mut machine, "Ctrl+P", at(t0, 1)),
            None,
            "少按 Alt 不算精确匹配"
        );
    }

    #[test]
    fn custom_rules_take_precedence_over_presets() {
        let mut settings = enabled_settings();
        settings.custom = vec![custom_rule("Ctrl+C", "自定义复制")];
        let mut machine = KeyHintMachine::new(settings);
        assert_eq!(
            press(&mut machine, "Ctrl+C", Instant::now()),
            Some(Hint {
                rule_id: "custom:ctrl+c".to_owned(),
                text: "自定义复制".to_owned(),
                state: None,
            })
        );
    }

    #[test]
    fn invalid_and_empty_custom_rules_are_ignored() {
        let mut settings = enabled_settings();
        settings.custom = vec![
            custom_rule("NotAKey", "无效"),
            custom_rule("Ctrl+K", "   "),
            custom_rule("", "空组合键"),
        ];
        let mut machine = KeyHintMachine::new(settings);
        assert_eq!(press(&mut machine, "Ctrl+K", Instant::now()), None);
    }

    #[test]
    fn injected_events_are_ignored() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        let event = KeyEvent {
            vk: 0x43,
            down: true,
            injected: true,
            toggle_on: None,
        };
        hold(&mut machine, VK_CONTROL, true, Instant::now());
        assert_eq!(machine.handle_event(event, Instant::now()), None);
    }

    #[test]
    fn toggle_template_without_placeholder_is_used_verbatim() {
        let mut settings = enabled_settings();
        settings.caps_lock.text = "大写状态已切换".to_owned();
        let mut machine = KeyHintMachine::new(settings);
        assert_eq!(
            press(&mut machine, "CapsLock", Instant::now())
                .map(|hint| hint.text)
                .as_deref(),
            Some("大写状态已切换")
        );
    }

    #[test]
    fn disabling_clears_stuck_keys_so_reenabling_works() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        let t0 = Instant::now();
        // C 按下但没松开，然后关闭再打开：不能因为残留的 pressed 状态吞掉新按键。
        hold(&mut machine, VK_CONTROL, true, t0);
        hold(&mut machine, 0x43, true, t0);
        let mut disabled = enabled_settings();
        disabled.enabled = false;
        machine.apply_settings(disabled);
        machine.apply_settings(enabled_settings());
        assert!(press(&mut machine, "Ctrl+C", at(t0, 1)).is_some());
    }

    #[test]
    fn reset_transient_clears_stuck_keys_after_lost_keyup() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        let t0 = Instant::now();
        // 模拟睡眠前按下 C 后丢失 KEYUP，唤醒后第一次 Ctrl+C 被误判为自动重复。
        hold(&mut machine, 0x43, true, t0);
        hold(&mut machine, VK_CONTROL, true, at(t0, 1));
        assert_eq!(
            machine.handle_event(event(0x43, true), at(t0, 1)),
            None,
            "残留的 C 会吞掉新按键"
        );
        machine.reset_transient();
        hold(&mut machine, VK_CONTROL, true, at(t0, 2));
        assert!(
            machine.handle_event(event(0x43, true), at(t0, 2)).is_some(),
            "重建清空瞬态状态后应恢复命中"
        );
    }

    #[test]
    fn reset_transient_clears_stuck_modifiers_after_lost_keyup() {
        let mut machine = KeyHintMachine::new(enabled_settings());
        let t0 = Instant::now();
        // 模拟睡眠前按下 Shift 后丢失 KEYUP，残留修饰键会让组合键精确匹配失败。
        hold(&mut machine, VK_SHIFT, true, t0);
        assert_eq!(
            press(&mut machine, "Ctrl+C", at(t0, 1)),
            None,
            "残留 Shift 导致 Ctrl+C 不匹配"
        );
        machine.reset_transient();
        assert!(
            press(&mut machine, "Ctrl+C", at(t0, 2)).is_some(),
            "重建清空瞬态状态后应恢复命中"
        );
    }
}
