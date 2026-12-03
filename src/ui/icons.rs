//! 设置侧栏图标：Segoe Fluent Icons / Segoe MDL2 Assets 共有的码位。
//!
//! 两个字体在同名码位上字形一致或等价（本机已用两套字体渲染核对），
//! 因此这里只记录 MDL2 码位，字体缺失时侧栏退化为纯文字导航。

/// 设置导航页图标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavIcon {
    General,
    Appearance,
    Todos,
    Sound,
    MiniBar,
    KeyHint,
    Plugins,
    Marketplace,
    History,
    About,
}

impl NavIcon {
    pub fn glyph(self) -> char {
        match self {
            Self::General => '\u{E713}',     // Setting（齿轮）
            Self::Appearance => '\u{E790}',  // Color（调色板）
            Self::Todos => '\u{E9D5}',       // Checklist
            Self::Sound => '\u{E767}',       // Volume（扬声器）
            Self::MiniBar => '\u{E9D9}',     // Diagnostic（折线图）
            Self::KeyHint => '\u{E765}',     // KeyboardClassic
            Self::Plugins => '\u{E81E}',     // Layers
            Self::Marketplace => '\u{E719}', // Shop
            Self::History => '\u{E81C}',     // History
            Self::About => '\u{E946}',       // Info
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_nav_icon_maps_to_a_private_use_glyph() {
        let all = [
            NavIcon::General,
            NavIcon::Appearance,
            NavIcon::Todos,
            NavIcon::Sound,
            NavIcon::MiniBar,
            NavIcon::KeyHint,
            NavIcon::Plugins,
            NavIcon::Marketplace,
            NavIcon::History,
            NavIcon::About,
        ];
        for icon in all {
            let code = icon.glyph() as u32;
            assert!(
                (0xE700..=0xF8FF).contains(&code),
                "{icon:?} 应使用 MDL2 私用区码位"
            );
        }
        // 码位不得重复，避免两个页面显示同一个图标。
        let mut seen: Vec<char> = all.iter().map(|icon| icon.glyph()).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), all.len());
    }
}
