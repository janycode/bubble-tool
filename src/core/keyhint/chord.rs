//! 组合键模型：解析、规范化与精确匹配（plan.md §5.9）。
//!
//! 组合键 = 修饰键集合 + 一个主键。虚拟键码与 Windows `VK_*` 一致，但本模块
//! 不依赖 Win32，纯逻辑实现，便于单元测试。解析只接受完整合法的组合：
//! 未知键名、空 token、只有修饰键或重复修饰键都视为无效。

use std::fmt;

/// Caps Lock 虚拟键码（`VK_CAPITAL`）。
pub const VK_CAPITAL: u16 = 0x14;
/// Insert 虚拟键码（`VK_INSERT`）。
pub const VK_INSERT: u16 = 0x2D;

const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;
const VK_LSHIFT: u16 = 0xA0;
const VK_RSHIFT: u16 = 0xA1;
const VK_LCONTROL: u16 = 0xA2;
const VK_RCONTROL: u16 = 0xA3;
const VK_LMENU: u16 = 0xA4;
const VK_RMENU: u16 = 0xA5;
const VK_LWIN: u16 = 0x5B;
const VK_RWIN: u16 = 0x5C;

/// 组合键里可用的修饰键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modifier {
    Ctrl,
    Alt,
    Shift,
    Win,
}

/// 修饰键状态集合。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

impl Modifiers {
    pub const NONE: Self = Self {
        ctrl: false,
        alt: false,
        shift: false,
        win: false,
    };

    /// 按下修饰键。
    pub fn insert(&mut self, modifier: Modifier) {
        match modifier {
            Modifier::Ctrl => self.ctrl = true,
            Modifier::Alt => self.alt = true,
            Modifier::Shift => self.shift = true,
            Modifier::Win => self.win = true,
        }
    }

    /// 松开修饰键。
    pub fn remove(&mut self, modifier: Modifier) {
        match modifier {
            Modifier::Ctrl => self.ctrl = false,
            Modifier::Alt => self.alt = false,
            Modifier::Shift => self.shift = false,
            Modifier::Win => self.win = false,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_empty(self) -> bool {
        self == Self::NONE
    }

    /// 修饰键对应的虚拟键码（含左右分键）；其它键返回 `None`。
    pub fn modifier_of_vk(vk: u16) -> Option<Modifier> {
        match vk {
            VK_SHIFT | VK_LSHIFT | VK_RSHIFT => Some(Modifier::Shift),
            VK_CONTROL | VK_LCONTROL | VK_RCONTROL => Some(Modifier::Ctrl),
            VK_MENU | VK_LMENU | VK_RMENU => Some(Modifier::Alt),
            VK_LWIN | VK_RWIN => Some(Modifier::Win),
            _ => None,
        }
    }
}

/// 一个组合键：修饰键必须精确相等，主键也必须一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub modifiers: Modifiers,
    pub vk: u16,
}

impl Chord {
    pub const fn new(modifiers: Modifiers, vk: u16) -> Self {
        Self { modifiers, vk }
    }

    /// 解析用户输入的组合键文案，例如 `Ctrl+Shift+S`、`CapsLock`、`F5`。
    ///
    /// 修饰键大小写不敏感，允许空格；未知键名与不完整输入返回 `None`。
    pub fn parse(input: &str) -> Option<Self> {
        let tokens: Vec<&str> = input.split('+').map(str::trim).collect();
        if tokens.iter().any(|token| token.is_empty()) {
            return None;
        }
        let (key_token, modifier_tokens) = tokens.split_last()?;
        let mut modifiers = Modifiers::NONE;
        for token in modifier_tokens {
            let modifier = parse_modifier(token)?;
            let already = match modifier {
                Modifier::Ctrl => modifiers.ctrl,
                Modifier::Alt => modifiers.alt,
                Modifier::Shift => modifiers.shift,
                Modifier::Win => modifiers.win,
            };
            if already {
                return None;
            }
            modifiers.insert(modifier);
        }
        let vk = parse_key(key_token)?;
        Some(Self { modifiers, vk })
    }

    /// 规范化展示文案（`Ctrl+Alt+Shift+Win+键名`），也用作规则 id。
    pub fn label(self) -> String {
        let mut parts = Vec::new();
        if self.modifiers.ctrl {
            parts.push("Ctrl".to_owned());
        }
        if self.modifiers.alt {
            parts.push("Alt".to_owned());
        }
        if self.modifiers.shift {
            parts.push("Shift".to_owned());
        }
        if self.modifiers.win {
            parts.push("Win".to_owned());
        }
        parts.push(key_label(self.vk));
        parts.join("+")
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label())
    }
}

/// 解析修饰键 token。
fn parse_modifier(token: &str) -> Option<Modifier> {
    match normalize_token(token).as_str() {
        "ctrl" | "control" | "ctl" => Some(Modifier::Ctrl),
        "alt" | "menu" => Some(Modifier::Alt),
        "shift" => Some(Modifier::Shift),
        "win" | "windows" | "meta" | "super" | "cmd" => Some(Modifier::Win),
        _ => None,
    }
}

/// 去掉空白、连字符与下划线并转小写，便于匹配别名。
fn normalize_token(token: &str) -> String {
    token
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-' && *ch != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

/// 解析主键 token。
fn parse_key(token: &str) -> Option<u16> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    // 单字符：字母、数字与常见符号。
    let mut chars = trimmed.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        let upper = ch.to_ascii_uppercase();
        if upper.is_ascii_uppercase() {
            return Some(upper as u16);
        }
        if ch.is_ascii_digit() {
            return Some(ch as u16);
        }
        if let Some(vk) = punctuation_key(ch) {
            return Some(vk);
        }
    }
    // F1–F24。
    if let Some(rest) = trimmed
        .strip_prefix('F')
        .or_else(|| trimmed.strip_prefix('f'))
    {
        if !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit()) {
            if let Ok(index) = rest.parse::<u16>() {
                if (1..=24).contains(&index) {
                    return Some(0x70 + index - 1);
                }
            }
        }
    }
    match normalize_token(trimmed).as_str() {
        "capslock" | "caps" => Some(VK_CAPITAL),
        "insert" | "ins" => Some(VK_INSERT),
        "space" | "spacebar" => Some(0x20),
        "tab" => Some(0x09),
        "enter" | "return" => Some(0x0D),
        "esc" | "escape" => Some(0x1B),
        "backspace" | "bksp" => Some(0x08),
        "delete" | "del" => Some(0x2E),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" | "pgup" => Some(0x21),
        "pagedown" | "pgdn" => Some(0x22),
        "up" | "arrowup" => Some(0x26),
        "down" | "arrowdown" => Some(0x28),
        "left" | "arrowleft" => Some(0x25),
        "right" | "arrowright" => Some(0x27),
        "printscreen" | "prtsc" | "print" => Some(0x2C),
        "pause" | "break" => Some(0x13),
        "numlock" => Some(0x90),
        "scrolllock" | "scroll" => Some(0x91),
        "apps" | "contextmenu" => Some(0x5D),
        "minus" => Some(0xBD),
        "equal" | "plus" => Some(0xBB),
        "comma" => Some(0xBC),
        "period" => Some(0xBE),
        "slash" => Some(0xBF),
        "backslash" => Some(0xDC),
        "semicolon" => Some(0xBA),
        "quote" | "apostrophe" => Some(0xDE),
        "grave" | "backquote" | "tilde" => Some(0xC0),
        "bracketleft" => Some(0xDB),
        "bracketright" => Some(0xDD),
        _ => None,
    }
}

/// 单字符符号键（美式布局的 OEM 键位）。
fn punctuation_key(ch: char) -> Option<u16> {
    match ch {
        '-' => Some(0xBD),
        '=' => Some(0xBB),
        ',' => Some(0xBC),
        '.' => Some(0xBE),
        '/' => Some(0xBF),
        '\\' => Some(0xDC),
        ';' => Some(0xBA),
        '\'' => Some(0xDE),
        '`' => Some(0xC0),
        '[' => Some(0xDB),
        ']' => Some(0xDD),
        _ => None,
    }
}

/// 虚拟键码的规范化名称。
fn key_label(vk: u16) -> String {
    match vk {
        0x30..=0x39 => char::from_u32(u32::from(vk))
            .map(|ch| ch.to_string())
            .unwrap_or_else(|| format!("VK_{vk:02X}")),
        0x41..=0x5A => char::from_u32(u32::from(vk))
            .map(|ch| ch.to_string())
            .unwrap_or_else(|| format!("VK_{vk:02X}")),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        VK_CAPITAL => "CapsLock".to_owned(),
        VK_INSERT => "Insert".to_owned(),
        other => match other {
            0x20 => "Space".to_owned(),
            0x09 => "Tab".to_owned(),
            0x0D => "Enter".to_owned(),
            0x1B => "Esc".to_owned(),
            0x08 => "Backspace".to_owned(),
            0x2E => "Delete".to_owned(),
            0x24 => "Home".to_owned(),
            0x23 => "End".to_owned(),
            0x21 => "PageUp".to_owned(),
            0x22 => "PageDown".to_owned(),
            0x26 => "Up".to_owned(),
            0x28 => "Down".to_owned(),
            0x25 => "Left".to_owned(),
            0x27 => "Right".to_owned(),
            0x2C => "PrintScreen".to_owned(),
            0x13 => "Pause".to_owned(),
            0x90 => "NumLock".to_owned(),
            0x91 => "ScrollLock".to_owned(),
            0x5D => "Apps".to_owned(),
            0xBD => "Minus".to_owned(),
            0xBB => "Equal".to_owned(),
            0xBC => "Comma".to_owned(),
            0xBE => "Period".to_owned(),
            0xBF => "Slash".to_owned(),
            0xDC => "Backslash".to_owned(),
            0xBA => "Semicolon".to_owned(),
            0xDE => "Quote".to_owned(),
            0xC0 => "Grave".to_owned(),
            0xDB => "BracketLeft".to_owned(),
            0xDD => "BracketRight".to_owned(),
            _ => format!("VK_{other:02X}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(ctrl: bool, alt: bool, shift: bool, win: bool, vk: u16) -> Chord {
        Chord::new(
            Modifiers {
                ctrl,
                alt,
                shift,
                win,
            },
            vk,
        )
    }

    #[test]
    fn parses_letters_digits_and_function_keys() {
        assert_eq!(
            Chord::parse("C"),
            Some(chord(false, false, false, false, 0x43))
        );
        assert_eq!(
            Chord::parse("7"),
            Some(chord(false, false, false, false, 0x37))
        );
        assert_eq!(
            Chord::parse("F1"),
            Some(chord(false, false, false, false, 0x70))
        );
        assert_eq!(
            Chord::parse("F24"),
            Some(chord(false, false, false, false, 0x87))
        );
        assert_eq!(Chord::parse("F25"), None, "超出 F1–F24");
        assert_eq!(Chord::parse("F0"), None);
    }

    #[test]
    fn parses_modifiers_case_insensitively_and_ignores_spaces() {
        assert_eq!(
            Chord::parse(" ctrl + shift + s "),
            Some(chord(true, false, true, false, 0x53))
        );
        assert_eq!(
            Chord::parse("CONTROL+ALT+DELETE"),
            Some(chord(true, true, false, false, 0x2E))
        );
        assert_eq!(
            Chord::parse("Win+Space"),
            Some(chord(false, false, false, true, 0x20))
        );
        for alias in ["Meta", "Super", "Cmd", "Windows"] {
            assert_eq!(
                Chord::parse(&format!("{alias}+P")),
                Some(chord(false, false, false, true, 0x50)),
                "{alias}"
            );
        }
    }

    #[test]
    fn parses_named_and_symbol_keys() {
        let cases = [
            ("CapsLock", VK_CAPITAL),
            ("Caps Lock", VK_CAPITAL),
            ("Insert", VK_INSERT),
            ("Ins", VK_INSERT),
            ("PageUp", 0x21),
            ("pgdn", 0x22),
            ("PrintScreen", 0x2C),
            ("Enter", 0x0D),
            ("Esc", 0x1B),
            ("Space", 0x20),
            ("Tab", 0x09),
            ("Backspace", 0x08),
            ("Delete", 0x2E),
            ("Up", 0x26),
            ("Left", 0x25),
            ("Home", 0x24),
            ("End", 0x23),
            ("Pause", 0x13),
            ("-", 0xBD),
            ("/", 0xBF),
            ("`", 0xC0),
        ];
        for (input, vk) in cases {
            assert_eq!(
                Chord::parse(input),
                Some(chord(false, false, false, false, vk)),
                "{input}"
            );
        }
    }

    #[test]
    fn rejects_empty_unknown_and_modifier_only_input() {
        for input in [
            "",
            "   ",
            "+",
            "Ctrl+",
            "+C",
            "Ctrl++C",
            "Ctrl+Nope",
            "Hyper+C",
        ] {
            assert_eq!(Chord::parse(input), None, "{input:?}");
        }
        assert_eq!(Chord::parse("Ctrl"), None, "只有修饰键不构成组合键");
        assert_eq!(Chord::parse("Shift"), None);
    }

    #[test]
    fn rejects_duplicate_modifiers() {
        assert_eq!(Chord::parse("Ctrl+Control+C"), None);
        assert_eq!(Chord::parse("Shift+Shift+F1"), None);
        assert_eq!(Chord::parse("Meta+Win+P"), None);
    }

    #[test]
    fn display_is_canonical_and_roundtrips() {
        let parsed = Chord::parse("shift + win + ctrl + alt + p").expect("合法组合");
        assert_eq!(parsed.label(), "Ctrl+Alt+Shift+Win+P");
        assert_eq!(Chord::parse(&parsed.label()), Some(parsed));

        let toggle = Chord::parse("caps lock").expect("Caps Lock");
        assert_eq!(toggle.label(), "CapsLock");
        assert_eq!(Chord::parse(&toggle.label()), Some(toggle));
    }

    #[test]
    fn modifier_keys_map_to_bits() {
        for vk in [0x10, 0xA0, 0xA1] {
            assert_eq!(Modifiers::modifier_of_vk(vk), Some(Modifier::Shift));
        }
        for vk in [0x11, 0xA2, 0xA3] {
            assert_eq!(Modifiers::modifier_of_vk(vk), Some(Modifier::Ctrl));
        }
        for vk in [0x12, 0xA4, 0xA5] {
            assert_eq!(Modifiers::modifier_of_vk(vk), Some(Modifier::Alt));
        }
        for vk in [0x5B, 0x5C] {
            assert_eq!(Modifiers::modifier_of_vk(vk), Some(Modifier::Win));
        }
        assert_eq!(Modifiers::modifier_of_vk(0x43), None, "字母 C 不是修饰键");

        let mut modifiers = Modifiers::NONE;
        modifiers.insert(Modifier::Ctrl);
        modifiers.insert(Modifier::Shift);
        modifiers.remove(Modifier::Ctrl);
        assert!(modifiers.shift && !modifiers.ctrl);
        assert!(!modifiers.is_empty());
        modifiers.remove(Modifier::Shift);
        assert!(modifiers.is_empty());
    }

    #[test]
    fn extra_modifiers_make_the_chord_different() {
        let plain = Chord::parse("Ctrl+C").expect("Ctrl+C");
        assert_ne!(plain, Chord::parse("Ctrl+Shift+C").expect("Ctrl+Shift+C"));
        assert_ne!(plain, Chord::parse("C").expect("C"));
    }
}
