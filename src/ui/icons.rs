//! 设置侧栏图标：Segoe Fluent Icons / Segoe MDL2 Assets 共有的码位。
//!
//! 两个字体在同名码位上字形一致或等价（本机已用两套字体渲染核对），
//! 因此这里只记录 MDL2 码位，字体缺失时侧栏退化为纯文字导航。

use eframe::egui::Color32;

use crate::core::notify::Severity;
use crate::core::plugins::manifest::PluginCategory;

/// 设置导航页图标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavIcon {
    General,
    Dnd,
    Appearance,
    Performance,
    PreviewCards,
    Todos,
    Sound,
    MiniBar,
    KeyHint,
    Plugins,
    Marketplace,
    History,
    Reminders,
    Experimental,
    About,
}

impl NavIcon {
    pub fn glyph(self) -> char {
        match self {
            Self::General => '\u{E713}',      // Setting（齿轮）
            Self::Dnd => '\u{E708}',          // QuietHours（月亮）
            Self::Appearance => '\u{E790}',   // Color（调色板）
            Self::Performance => '\u{E9D2}',  // 折线图（性能监控）
            Self::PreviewCards => '\u{E8A5}', // ViewAll（卡片列表）
            Self::Todos => '\u{E9D5}',        // Checklist
            Self::Sound => '\u{E767}',        // Volume（扬声器）
            Self::MiniBar => '\u{E9D9}',      // Diagnostic（折线图）
            Self::KeyHint => '\u{E765}',      // KeyboardClassic
            Self::Plugins => '\u{E81E}',      // Layers
            Self::Marketplace => '\u{E719}',  // Shop
            Self::History => '\u{E81C}',      // History
            Self::Reminders => '\u{E7BA}',    // Bell
            Self::Experimental => '💥',       // 爆炸（ emoji 回退字体渲染）
            Self::About => '\u{E946}',        // Info
        }
    }
}

/// 插件分类图标：Segoe UI Symbol 单色符号（字体链已加入该字体回退）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CategoryIcon {
    Weather,
    AiBalance,
    Middleware,
    Other,
}

impl CategoryIcon {
    pub fn glyph(self) -> char {
        match self {
            Self::Weather => '\u{2601}',    // ☁
            Self::AiBalance => '\u{2756}',  // ❖
            Self::Middleware => '\u{2699}', // ⚙
            Self::Other => '\u{25A3}',      // ▣
        }
    }

    pub fn from_category(category: PluginCategory) -> Self {
        match category {
            PluginCategory::Weather => Self::Weather,
            PluginCategory::AiBalance => Self::AiBalance,
            PluginCategory::Middleware => Self::Middleware,
            PluginCategory::Other => Self::Other,
        }
    }
}

/// Nacos 控制台图标按钮（Segoe MDL2/Fluent 私用区码位）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleIcon {
    /// 置顶。
    Pin,
    /// 取消置顶。
    Unpin,
    /// 备注名。
    Alias,
    /// 上线。
    Online,
    /// 下线。
    Offline,
    /// 刷新。
    Refresh,
    /// 设置。
    Settings,
    /// 打开网页控制台（外链）。
    ExternalLink,
    /// 中止构建。
    Stop,
    /// 清除（扫把）。
    Broom,
    /// 隐藏密码（眼睛加斜线；默认明文，按住眼睛图标切换显示）。
    EyeOff,
    /// 关闭。
    Close,
}

impl ConsoleIcon {
    pub fn glyph(self) -> char {
        match self {
            Self::Pin => '\u{E718}', // Pin
            // E719 在 Fluent/MDL2 里是「公文包」；「取消置顶」是 E77A（图钉加斜线）。
            Self::Unpin => '\u{E77A}',        // Unpin
            Self::Alias => '\u{E70F}',        // Edit
            Self::Online => '\u{E768}',       // Play
            Self::Offline => '\u{E769}',      // Pause
            Self::Refresh => '\u{E72C}',      // Refresh
            Self::Settings => '\u{E713}',     // Setting（齿轮）
            Self::ExternalLink => '\u{E8A7}', // OpenInNew（外链）
            Self::Stop => '\u{E71A}',         // Stop（中止构建）
            Self::Broom => '\u{EA99}',        // Broom（扫把）
            // 1. e738 是 Remove（叉），叠加在眼睛上表示「隐藏密码」。
            // 2. Fluent 的 Hide 码位未随字体分发，避免显示成豆腐块。
            Self::EyeOff => '\u{E738}', // Remove（隐藏标记）
            Self::Close => '\u{E711}',  // Cancel（叉）
        }
    }
}

/// 拖拽排序把手（Segoe MDL2 GripperBarVertical，两列圆点竖把手）。
pub const DRAG_HANDLE_GLYPH: char = '\u{E784}';

/// 严重级别图标：提醒信息、警告三角、紧急感叹。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeverityIcon {
    /// 蓝色圆形信息图标。
    Info,
    /// 橙色三角警示图标。
    TriangleWarning,
    /// 红色圆形感叹图标。
    CircleExclamation,
}

/// 严重级别的统一视觉样式：图标种类与配色。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeverityStyle {
    pub color: Color32,
    pub icon: SeverityIcon,
}

/// 气泡、历史页与外观页样例预览共用的级别配色（工单 #40 / #41）。
pub fn severity_style(severity: Severity) -> SeverityStyle {
    match severity {
        Severity::Reminder => SeverityStyle {
            color: Color32::from_rgb(30, 127, 216),
            icon: SeverityIcon::Info,
        },
        Severity::Warning => SeverityStyle {
            color: Color32::from_rgb(217, 119, 6),
            icon: SeverityIcon::TriangleWarning,
        },
        Severity::Urgent => SeverityStyle {
            color: Color32::from_rgb(214, 58, 52),
            icon: SeverityIcon::CircleExclamation,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relative_luminance(color: Color32) -> f32 {
        fn channel(value: u8) -> f32 {
            let value = value as f32 / 255.0;
            if value <= 0.039_28 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
    }

    fn contrast_ratio(a: Color32, b: Color32) -> f32 {
        let (lighter, darker) = {
            let (la, lb) = (relative_luminance(a), relative_luminance(b));
            if la >= lb {
                (la, lb)
            } else {
                (lb, la)
            }
        };
        (lighter + 0.05) / (darker + 0.05)
    }

    #[test]
    fn severity_levels_map_to_distinct_colors_and_icons() {
        let reminder = severity_style(Severity::Reminder);
        let warning = severity_style(Severity::Warning);
        let urgent = severity_style(Severity::Urgent);

        assert_eq!(reminder.color, Color32::from_rgb(30, 127, 216), "提醒蓝色");
        assert_eq!(warning.color, Color32::from_rgb(217, 119, 6), "警告橙色");
        assert_eq!(urgent.color, Color32::from_rgb(214, 58, 52), "紧急红色");
        assert_eq!(reminder.icon, SeverityIcon::Info);
        assert_eq!(warning.icon, SeverityIcon::TriangleWarning);
        assert_eq!(urgent.icon, SeverityIcon::CircleExclamation);

        let styles = [reminder, warning, urgent];
        for (index, style) in styles.iter().enumerate() {
            assert!(
                !styles[..index]
                    .iter()
                    .any(|other| other.color == style.color),
                "三个级别的配色必须互不相同：{styles:?}"
            );
        }

        // 图标用白字填充：深/浅主题下图标与边框都要能被看清（图形对比度 ≥ 3:1）。
        for style in styles {
            let ratio = contrast_ratio(style.color, Color32::WHITE);
            assert!(ratio >= 3.0, "级别配色对比度过低：{style:?} → {ratio}");
        }
    }

    #[test]
    fn every_nav_icon_maps_to_a_private_use_glyph() {
        let all = [
            NavIcon::General,
            NavIcon::Dnd,
            NavIcon::Appearance,
            NavIcon::Performance,
            NavIcon::PreviewCards,
            NavIcon::Todos,
            NavIcon::Sound,
            NavIcon::MiniBar,
            NavIcon::KeyHint,
            NavIcon::Plugins,
            NavIcon::Marketplace,
            NavIcon::History,
            NavIcon::Reminders,
            NavIcon::Experimental,
            NavIcon::About,
        ];
        for icon in all {
            if icon == NavIcon::Experimental {
                assert_eq!(icon.glyph(), '💥', "鬼畜模式用爆炸 emoji");
                continue;
            }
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

    #[test]
    fn console_icons_use_unique_private_use_glyphs() {
        let all = [
            ConsoleIcon::Pin,
            ConsoleIcon::Unpin,
            ConsoleIcon::Alias,
            ConsoleIcon::Online,
            ConsoleIcon::Offline,
            ConsoleIcon::Refresh,
            ConsoleIcon::Settings,
            ConsoleIcon::ExternalLink,
            ConsoleIcon::Stop,
            ConsoleIcon::Broom,
            ConsoleIcon::EyeOff,
            ConsoleIcon::Close,
        ];
        for icon in all {
            let code = icon.glyph() as u32;
            assert!(
                (0xE700..=0xF8FF).contains(&code),
                "{icon:?} 应使用 MDL2 私用区码位"
            );
        }
        let mut seen: Vec<char> = all.iter().map(|icon| icon.glyph()).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), all.len(), "控制台图标不得重复");
    }

    #[test]
    fn pin_icons_are_pushpin_and_slashed_pushpin() {
        // E719 在 Fluent/MDL2 里是「公文包」；已置顶必须显示图钉，取消置顶显示图钉加斜线。
        assert_eq!(ConsoleIcon::Pin.glyph(), '\u{E718}');
        assert_eq!(ConsoleIcon::Unpin.glyph(), '\u{E77A}');
    }

    #[test]
    fn broom_icon_uses_the_fluent_broom_glyph() {
        // 扫把在 Segoe Fluent Icons 中为 EA99；E81A 是 StopPoint，不是扫把。
        assert_eq!(ConsoleIcon::Broom.glyph(), '\u{EA99}');
    }

    #[test]
    fn eye_off_icon_uses_the_remove_glyph() {
        // e738 是 Remove（叉），叠加在眼睛上表示「隐藏密码」；E890 已随明文默认方案移除。
        assert_eq!(ConsoleIcon::EyeOff.glyph(), '\u{E738}');
    }

    #[test]
    fn close_icon_uses_the_cancel_glyph() {
        // E711 是 Cancel（叉），用于性能控制台关闭按钮。
        assert_eq!(ConsoleIcon::Close.glyph(), '\u{E711}');
    }

    #[test]
    fn drag_handle_uses_private_use_gripper_bar_vertical() {
        assert_eq!(DRAG_HANDLE_GLYPH, '\u{E784}');
        let code = DRAG_HANDLE_GLYPH as u32;
        assert!((0xE700..=0xF8FF).contains(&code));
    }

    #[test]
    fn category_icons_are_distinct() {
        let all = [
            CategoryIcon::Weather,
            CategoryIcon::AiBalance,
            CategoryIcon::Middleware,
            CategoryIcon::Other,
        ];
        let mut seen: Vec<char> = all.iter().map(|icon| icon.glyph()).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), all.len(), "分类图标不得重复");
        assert_eq!(
            CategoryIcon::from_category(PluginCategory::Weather),
            CategoryIcon::Weather
        );
    }
}
