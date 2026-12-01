//! 主题：系统字体与气泡配色。
//!
//! 字体从 `%WINDIR%\Fonts` 读取 Segoe UI（拉丁）与微软雅黑（中文）；缺失时
//! 回退到 egui 内置字体（中文会显示为方框，仅影响观感，不影响功能）。
//! M1 阶段不引入自定义主题文件，深浅色跟随 egui 的 `dark_mode`。

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId};

/// 卡片与文字配色（深色 / 浅色两套）。
#[derive(Clone, Copy, Debug)]
pub struct BubblePalette {
    pub card: Color32,
    pub border: Color32,
    pub title: Color32,
    pub body: Color32,
    pub accent: Color32,
    pub close: Color32,
    pub close_hover: Color32,
    pub close_hover_bg: Color32,
}

pub fn bubble_palette(dark: bool) -> BubblePalette {
    if dark {
        BubblePalette {
            card: Color32::from_rgb(32, 32, 36),
            border: Color32::from_rgba_unmultiplied(255, 255, 255, 18),
            title: Color32::from_rgb(245, 245, 247),
            body: Color32::from_rgb(176, 176, 184),
            accent: Color32::from_rgb(62, 163, 248),
            close: Color32::from_rgb(158, 158, 166),
            close_hover: Color32::from_rgb(245, 245, 247),
            close_hover_bg: Color32::from_rgba_unmultiplied(255, 255, 255, 26),
        }
    } else {
        BubblePalette {
            card: Color32::from_rgb(250, 250, 252),
            border: Color32::from_rgba_unmultiplied(0, 0, 0, 22),
            title: Color32::from_rgb(32, 32, 36),
            body: Color32::from_rgb(96, 96, 104),
            accent: Color32::from_rgb(10, 132, 255),
            close: Color32::from_rgb(120, 120, 128),
            close_hover: Color32::from_rgb(32, 32, 36),
            close_hover_bg: Color32::from_rgba_unmultiplied(0, 0, 0, 20),
        }
    }
}

pub fn title_font() -> FontId {
    FontId::proportional(15.5)
}

pub fn body_font() -> FontId {
    FontId::proportional(12.5)
}

/// 动作按钮文案。
pub fn action_font() -> FontId {
    FontId::proportional(12.0)
}

pub fn close_font() -> FontId {
    FontId::proportional(15.0)
}

/// 加载 Windows 系统字体；任何一步失败都保留 egui 默认字体。
pub fn install_fonts(ctx: &egui::Context) {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let fonts_dir = std::path::Path::new(&windir).join("Fonts");
    let mut definitions = FontDefinitions::default();

    if let Some(arc) = load_font(&fonts_dir.join("segoeui.ttf"), 0) {
        definitions.font_data.insert("segoe-ui".to_owned(), arc);
        add_fallback(&mut definitions, "segoe-ui");
    }
    if let Some(arc) = load_font(&fonts_dir.join("msyh.ttc"), 1) {
        definitions.font_data.insert("msyh".to_owned(), arc);
        add_fallback(&mut definitions, "msyh");
    }

    ctx.set_fonts(definitions);
}

fn load_font(path: &std::path::Path, index: u32) -> Option<std::sync::Arc<FontData>> {
    let bytes = std::fs::read(path).ok()?;
    let mut data = FontData::from_owned(bytes);
    data.index = index;
    Some(std::sync::Arc::new(data))
}

fn add_fallback(definitions: &mut FontDefinitions, name: &str) {
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        if let Some(list) = definitions.families.get_mut(&family) {
            if !list.iter().any(|font| font == name) {
                list.push(name.to_owned());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_palettes_differ_and_are_opaque() {
        let dark = bubble_palette(true);
        let light = bubble_palette(false);
        assert_ne!(dark.card, light.card);
        assert_ne!(dark.title, light.title);
        assert_eq!(dark.title.a(), 255);
        assert_eq!(light.body.a(), 255);
    }
}
