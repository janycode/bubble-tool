//! 气泡样式（皮肤）：九套内置配色与形状参数预设。
//!
//! [`BubblePalette`] 只是颜色，迷你条与预览面板继续直接使用；皮肤在其上叠加圆角、描边、
//! 阴影与左侧竖条等形状参数，只作用于气泡与外观页样例。深浅不是两套皮肤，而是同一款皮肤
//! 内的两个变体，由主题模式选用（见 ADR-0018）。

use eframe::egui::Color32;
use tracing::debug;

use crate::ui::theme::BubblePalette;

/// 卡片投影风格。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowStyle {
    None,
    /// 四层半透明轮廓，模拟柔和阴影。
    Soft,
    /// 无模糊的单层偏移投影，用于像素风。
    Hard,
    /// 两层强调色外扩，用于极光与霓虹。
    Glow,
}

/// 绘制层用到的形状参数；由皮肤解出，避免绘制层关心明暗判定。
#[derive(Clone, Copy, Debug)]
pub struct SkinShape {
    pub radius: f32,
    pub border_width: f32,
    pub border_from_severity: bool,
    pub shadow: ShadowStyle,
    /// 左侧竖条宽度（逻辑点），`None` 表示不画。
    pub edge_bar: Option<f32>,
}

/// 气泡样式：一套配色加一组形状参数。
#[derive(Debug)]
pub struct BubbleSkin {
    pub id: &'static str,
    pub light: BubblePalette,
    pub dark: BubblePalette,
    /// 圆角半径（逻辑点，随气泡大小等比缩放）。
    pub radius: f32,
    /// 描边宽度（逻辑点）。
    pub border_width: f32,
    /// 描边是否取级别色（仅 native 为 true）。
    pub border_from_severity: bool,
    pub shadow: ShadowStyle,
    /// 左侧竖条宽度（逻辑点），`None` 表示不画。
    pub edge_bar: Option<f32>,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// 九款内置样式。用 `LazyLock` 是因为半透明白底需要运行期做 gamma 正确的 alpha 预乘。
static ALL: std::sync::LazyLock<Vec<BubbleSkin>> = std::sync::LazyLock::new(|| {
    vec![
        BubbleSkin {
            id: "native",
            light: BubblePalette {
                card: rgb(250, 250, 252),
                border: rgb(10, 109, 214),
                title: rgb(32, 32, 36),
                body: rgb(96, 96, 104),
                accent: rgb(10, 109, 214),
                close: rgb(120, 120, 128),
                close_hover: rgb(32, 32, 36),
                close_hover_bg: rgba(0, 0, 0, 20),
            },
            dark: BubblePalette {
                card: rgb(32, 32, 36),
                border: rgb(62, 163, 248),
                title: rgb(245, 245, 247),
                body: rgb(176, 176, 184),
                accent: rgb(62, 163, 248),
                close: rgb(158, 158, 166),
                close_hover: rgb(245, 245, 247),
                close_hover_bg: rgba(255, 255, 255, 26),
            },
            radius: 16.0,
            border_width: 1.0,
            border_from_severity: true,
            shadow: ShadowStyle::Soft,
            edge_bar: None,
        },
        BubbleSkin {
            id: "frosted",
            light: BubblePalette {
                card: rgba(252, 252, 254, 210),
                border: rgba(0, 0, 0, 26),
                title: rgb(27, 29, 34),
                body: rgb(82, 88, 101),
                accent: rgb(10, 106, 250),
                close: rgb(107, 114, 128),
                close_hover: rgb(27, 29, 34),
                close_hover_bg: rgba(0, 0, 0, 20),
            },
            dark: BubblePalette {
                card: rgba(26, 28, 34, 199),
                border: rgba(255, 255, 255, 46),
                title: rgb(242, 244, 248),
                body: rgb(198, 203, 212),
                accent: rgb(127, 178, 255),
                close: rgb(154, 161, 172),
                close_hover: rgb(242, 244, 248),
                close_hover_bg: rgba(255, 255, 255, 26),
            },
            radius: 18.0,
            border_width: 1.0,
            border_from_severity: false,
            shadow: ShadowStyle::Soft,
            edge_bar: None,
        },
        BubbleSkin {
            id: "ink",
            light: BubblePalette {
                card: rgb(247, 243, 233),
                border: rgb(216, 208, 190),
                title: rgb(30, 28, 25),
                body: rgb(85, 80, 74),
                accent: rgb(63, 107, 82),
                close: rgb(138, 130, 117),
                close_hover: rgb(30, 28, 25),
                close_hover_bg: rgba(0, 0, 0, 20),
            },
            dark: BubblePalette {
                card: rgb(25, 27, 28),
                border: rgb(44, 48, 50),
                title: rgb(237, 234, 227),
                body: rgb(168, 164, 156),
                accent: rgb(127, 168, 148),
                close: rgb(124, 121, 115),
                close_hover: rgb(237, 234, 227),
                close_hover_bg: rgba(255, 255, 255, 26),
            },
            radius: 8.0,
            border_width: 1.0,
            border_from_severity: false,
            shadow: ShadowStyle::None,
            edge_bar: None,
        },
        BubbleSkin {
            id: "sakura",
            light: BubblePalette {
                card: rgb(255, 244, 247),
                border: rgb(243, 201, 214),
                title: rgb(70, 38, 47),
                body: rgb(122, 82, 93),
                accent: rgb(187, 69, 106),
                close: rgb(158, 126, 135),
                close_hover: rgb(70, 38, 47),
                close_hover_bg: rgba(0, 0, 0, 20),
            },
            dark: BubblePalette {
                card: rgb(42, 28, 33),
                border: rgb(74, 49, 56),
                title: rgb(247, 232, 237),
                body: rgb(196, 163, 172),
                accent: rgb(255, 143, 174),
                close: rgb(156, 129, 136),
                close_hover: rgb(247, 232, 237),
                close_hover_bg: rgba(255, 255, 255, 26),
            },
            radius: 20.0,
            border_width: 1.0,
            border_from_severity: false,
            shadow: ShadowStyle::Soft,
            edge_bar: None,
        },
        BubbleSkin {
            id: "aurora",
            light: BubblePalette {
                card: rgb(246, 245, 255),
                border: rgb(139, 124, 255),
                title: rgb(30, 27, 51),
                body: rgb(90, 86, 120),
                accent: rgb(106, 85, 224),
                close: rgb(135, 132, 161),
                close_hover: rgb(30, 27, 51),
                close_hover_bg: rgba(0, 0, 0, 20),
            },
            dark: BubblePalette {
                card: rgb(18, 19, 28),
                border: rgb(139, 124, 255),
                title: rgb(237, 239, 252),
                body: rgb(169, 174, 203),
                accent: rgb(156, 140, 255),
                close: rgb(139, 144, 168),
                close_hover: rgb(237, 239, 252),
                close_hover_bg: rgba(255, 255, 255, 26),
            },
            radius: 22.0,
            border_width: 1.0,
            border_from_severity: false,
            shadow: ShadowStyle::Glow,
            edge_bar: None,
        },
        BubbleSkin {
            id: "obsidian",
            light: BubblePalette {
                card: rgb(255, 255, 255),
                border: rgb(227, 229, 233),
                title: rgb(15, 16, 19),
                body: rgb(92, 96, 104),
                accent: rgb(25, 107, 250),
                close: rgb(135, 141, 150),
                close_hover: rgb(15, 16, 19),
                close_hover_bg: rgba(0, 0, 0, 20),
            },
            dark: BubblePalette {
                card: rgb(11, 11, 14),
                border: rgb(35, 36, 41),
                title: rgb(244, 244, 246),
                body: rgb(154, 154, 162),
                accent: rgb(76, 141, 255),
                close: rgb(110, 114, 122),
                close_hover: rgb(244, 244, 246),
                close_hover_bg: rgba(255, 255, 255, 26),
            },
            radius: 10.0,
            border_width: 1.0,
            border_from_severity: false,
            shadow: ShadowStyle::None,
            edge_bar: Some(3.0),
        },
        BubbleSkin {
            id: "cream",
            light: BubblePalette {
                card: rgb(253, 248, 239),
                border: rgb(235, 223, 199),
                title: rgb(58, 50, 40),
                body: rgb(107, 95, 79),
                accent: rgb(144, 105, 47),
                close: rgb(147, 133, 114),
                close_hover: rgb(58, 50, 40),
                close_hover_bg: rgba(0, 0, 0, 20),
            },
            dark: BubblePalette {
                card: rgb(36, 32, 24),
                border: rgb(58, 52, 42),
                title: rgb(245, 238, 225),
                body: rgb(186, 174, 154),
                accent: rgb(217, 172, 104),
                close: rgb(142, 133, 119),
                close_hover: rgb(245, 238, 225),
                close_hover_bg: rgba(255, 255, 255, 26),
            },
            radius: 12.0,
            border_width: 1.0,
            border_from_severity: false,
            shadow: ShadowStyle::None,
            edge_bar: None,
        },
        BubbleSkin {
            id: "neon",
            light: BubblePalette {
                card: rgb(242, 254, 252),
                border: rgb(11, 183, 154),
                title: rgb(6, 44, 40),
                body: rgb(78, 107, 103),
                accent: rgb(8, 128, 108),
                close: rgb(112, 143, 137),
                close_hover: rgb(6, 44, 40),
                close_hover_bg: rgba(0, 0, 0, 20),
            },
            dark: BubblePalette {
                card: rgb(8, 8, 15),
                border: rgb(33, 230, 193),
                title: rgb(232, 251, 255),
                body: rgb(147, 169, 181),
                accent: rgb(33, 230, 193),
                close: rgb(127, 152, 162),
                close_hover: rgb(232, 251, 255),
                close_hover_bg: rgba(255, 255, 255, 26),
            },
            radius: 10.0,
            border_width: 1.0,
            border_from_severity: false,
            shadow: ShadowStyle::Glow,
            edge_bar: None,
        },
        BubbleSkin {
            id: "pixel",
            light: BubblePalette {
                card: rgb(242, 242, 242),
                border: rgb(17, 17, 17),
                title: rgb(17, 17, 17),
                body: rgb(74, 74, 74),
                accent: rgb(43, 104, 214),
                close: rgb(106, 106, 106),
                close_hover: rgb(17, 17, 17),
                close_hover_bg: rgba(0, 0, 0, 20),
            },
            dark: BubblePalette {
                card: rgb(16, 16, 16),
                border: rgb(58, 58, 58),
                title: rgb(245, 245, 245),
                body: rgb(160, 160, 160),
                accent: rgb(110, 168, 255),
                close: rgb(138, 138, 138),
                close_hover: rgb(245, 245, 245),
                close_hover_bg: rgba(255, 255, 255, 26),
            },
            radius: 0.0,
            border_width: 2.0,
            border_from_severity: false,
            shadow: ShadowStyle::Hard,
            edge_bar: None,
        },
    ]
});

impl BubbleSkin {
    /// 全部内置样式（按规格书顺序）。
    pub fn all() -> &'static [BubbleSkin] {
        &ALL
    }

    /// 按 id 解析皮肤：先精确匹配，再忽略大小写与首尾空格；仍未命中回退 native 并记日志。
    pub fn by_id(id: &str) -> &'static BubbleSkin {
        let all = Self::all();
        if let Some(skin) = all.iter().find(|skin| skin.id == id) {
            return skin;
        }
        let folded = id.trim().to_ascii_lowercase();
        if let Some(skin) = all
            .iter()
            .find(|skin| skin.id.eq_ignore_ascii_case(folded.as_str()))
        {
            return skin;
        }
        debug!(id, "未知的 bubble_style，回退 native");
        all.iter()
            .find(|skin| skin.id == "native")
            .expect("native 必须存在")
    }

    pub fn palette(&self, dark: bool) -> BubblePalette {
        if dark {
            self.dark
        } else {
            self.light
        }
    }

    pub fn shape(&self) -> SkinShape {
        SkinShape {
            radius: self.radius,
            border_width: self.border_width,
            border_from_severity: self.border_from_severity,
            shadow: self.shadow,
            edge_bar: self.edge_bar,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Color32) -> f32 {
        let channel = |value: u8| {
            let value = value as f32 / 255.0;
            if value <= 0.040_45 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
    }

    fn contrast(foreground: Color32, background: Color32) -> f32 {
        let (high, low) = (
            luminance(foreground).max(luminance(background)),
            luminance(foreground).min(luminance(background)),
        );
        (high + 0.05) / (low + 0.05)
    }

    /// 把半透明卡片合成到参考底色上，得到实际可读的卡片颜色。
    ///
    /// `Color32` 内部是预乘 alpha，直接加上底色 × (1-alpha) 即得不透明的合成结果。
    /// 半透明皮肤（磨砂玻璃）的有效背景取决于桌面，这里按浅/深主题取白/黑作保守近似；
    /// 不透明卡片原样返回。
    fn composited_card(card: Color32, dark: bool) -> Color32 {
        let alpha = card.a() as f32 / 255.0;
        if alpha >= 1.0 {
            return card;
        }
        let backdrop = if dark { 0.0 } else { 255.0 };
        let mix = |value: u8| {
            (value as f32 + backdrop * (1.0 - alpha))
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Color32::from_rgb(mix(card.r()), mix(card.g()), mix(card.b()))
    }

    #[test]
    fn all_skins_meet_the_contrast_floor_for_both_variants() {
        assert_eq!(BubbleSkin::all().len(), 9);
        for skin in BubbleSkin::all() {
            for dark in [false, true] {
                let palette = skin.palette(dark);
                let background = composited_card(palette.card, dark);
                // 正文/标题/强调色对卡片背景不低于 4.5，关闭图标不低于 3.0。
                for (name, color) in [
                    ("title", palette.title),
                    ("body", palette.body),
                    ("accent", palette.accent),
                ] {
                    assert!(
                        contrast(color, background) >= 4.5,
                        "{} {} 的 {name} 对比度不足：{}",
                        skin.id,
                        if dark { "深" } else { "浅" },
                        contrast(color, background)
                    );
                }
                assert!(
                    contrast(palette.close, background) >= 3.0,
                    "{} {} 的关闭图标对比度不足",
                    skin.id,
                    if dark { "深" } else { "浅" }
                );
            }
        }
    }

    #[test]
    fn only_native_derives_the_border_from_severity() {
        for skin in BubbleSkin::all() {
            assert_eq!(
                skin.border_from_severity,
                skin.id == "native",
                "{} 的描边来源应符合规格",
                skin.id
            );
        }
    }

    #[test]
    fn by_id_falls_back_to_native_without_panicking() {
        assert_eq!(BubbleSkin::by_id("native").id, "native");
        assert_eq!(BubbleSkin::by_id("Native").id, "native");
        assert_eq!(BubbleSkin::by_id(" native ").id, "native");
        assert_eq!(BubbleSkin::by_id("").id, "native");
        assert_eq!(BubbleSkin::by_id("foo").id, "native");
        assert_eq!(BubbleSkin::by_id("INK").id, "ink");
    }

    #[test]
    fn close_hover_follows_title_in_every_variant() {
        for skin in BubbleSkin::all() {
            for dark in [false, true] {
                let palette = skin.palette(dark);
                assert_eq!(palette.close_hover, palette.title, "{}", skin.id);
            }
        }
    }
}
