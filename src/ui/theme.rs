//! 主题：系统字体与气泡配色。
//!
//! 字体从 `%WINDIR%\Fonts` 读取 Segoe UI（拉丁）与微软雅黑（中文）；缺失时
//! 回退到 egui 内置字体（中文会显示为方框，仅影响观感，不影响功能）。
//! M1 阶段不引入自定义主题文件，深浅色跟随 egui 的 `dark_mode`。

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId};

use crate::core::notify::Tone;

/// 标题状态词着色：成功绿、失败红（深浅卡片共用，均足够可辨）。
pub fn tone_color(tone: Tone) -> Color32 {
    match tone {
        Tone::Success => Color32::from_rgb(46, 160, 67),
        Tone::Failure => Color32::from_rgb(214, 58, 52),
    }
}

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

/// 系统粗体字体族名（Segoe UI Bold + 微软雅黑粗体）。
pub const BOLD_FONT_FAMILY: &str = "bold";

/// 系统粗体字体：`.strong()` 只增强颜色，真正的加粗需要切换到粗体字族。
pub fn bold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD_FONT_FAMILY.into()))
}

/// 设置页配色（深色 / 浅色两套，参考岛仔设计语言、保留本项目蓝色 accent）。
#[derive(Clone, Copy, Debug)]
pub struct SettingsPalette {
    /// 内容区背景。
    pub body: Color32,
    /// 侧栏背景。
    pub sidebar: Color32,
    /// 卡片背景。
    pub card: Color32,
    /// 分隔线 / 卡片描边。
    pub border: Color32,
    pub text: Color32,
    pub text_secondary: Color32,
    pub hint: Color32,
    /// 区块小标题。
    pub section: Color32,
    pub accent: Color32,
    /// 强调色上的文字色。
    pub on_accent: Color32,
    pub nav_selected: Color32,
    pub nav_hover: Color32,
    pub button: Color32,
    pub button_hover: Color32,
    /// 文本输入框背景。
    pub input_bg: Color32,
    /// 开关关闭态轨道。
    pub switch_off: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
}

pub fn settings_palette(dark: bool) -> SettingsPalette {
    if dark {
        SettingsPalette {
            body: Color32::from_rgb(24, 24, 27),
            sidebar: Color32::from_rgb(29, 29, 32),
            card: Color32::from_rgb(35, 35, 38),
            border: Color32::from_rgb(52, 52, 58),
            text: Color32::from_rgb(240, 240, 244),
            text_secondary: Color32::from_rgb(180, 180, 188),
            hint: Color32::from_rgb(150, 150, 158),
            section: Color32::from_rgb(160, 160, 168),
            accent: Color32::from_rgb(62, 163, 248),
            on_accent: Color32::from_rgb(13, 17, 23),
            nav_selected: Color32::from_rgb(43, 43, 48),
            nav_hover: Color32::from_rgb(33, 33, 37),
            button: Color32::from_rgb(50, 50, 56),
            button_hover: Color32::from_rgb(65, 65, 72),
            input_bg: Color32::from_rgb(25, 25, 28),
            switch_off: Color32::from_rgb(82, 82, 90),
            success: Color32::from_rgb(76, 196, 124),
            warning: Color32::from_rgb(238, 181, 91),
            danger: Color32::from_rgb(226, 96, 88),
        }
    } else {
        SettingsPalette {
            body: Color32::from_rgb(246, 247, 249),
            sidebar: Color32::from_rgb(237, 239, 243),
            card: Color32::WHITE,
            border: Color32::from_rgb(230, 233, 238),
            text: Color32::from_rgb(30, 34, 41),
            text_secondary: Color32::from_rgb(84, 92, 102),
            hint: Color32::from_rgb(120, 128, 138),
            section: Color32::from_rgb(96, 106, 116),
            accent: Color32::from_rgb(10, 132, 255),
            on_accent: Color32::WHITE,
            nav_selected: Color32::from_rgb(214, 221, 232),
            nav_hover: Color32::from_rgb(228, 232, 238),
            button: Color32::from_rgb(228, 231, 236),
            button_hover: Color32::from_rgb(216, 222, 231),
            input_bg: Color32::WHITE,
            switch_off: Color32::from_rgb(203, 207, 214),
            success: Color32::from_rgb(29, 122, 60),
            warning: Color32::from_rgb(139, 88, 12),
            danger: Color32::from_rgb(180, 50, 42),
        }
    }
}

/// 系统图标字体族名（Segoe Fluent Icons，缺失时回退 Segoe MDL2 Assets）。
pub const ICON_FONT_FAMILY: &str = "icons";

/// 系统图标字体：字号即图标尺寸。
pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(ICON_FONT_FAMILY.into()))
}

/// 加载 Windows 系统字体；任何一步失败都保留 egui 默认字体。
pub fn install_fonts(ctx: &egui::Context) {
    let mut definitions = system_font_definitions();
    bind_bubble_family(&mut definitions, None);
    ctx.set_fonts(definitions);
}

/// 为迷你条加载系统字体与用户选择的字族；字族缺失时回退到系统字体链。
///
/// 迷你条是独立 deferred viewport，必须在这里显式 `set_fonts` 才会生效。
pub fn install_minibar_fonts(ctx: &egui::Context, family: &str) {
    let mut definitions = system_font_definitions();
    if let Some(bytes) = crate::platform::win::fonts::load_font_family(family) {
        let name = "minibar-selected".to_owned();
        definitions.font_data.insert(
            name.clone(),
            std::sync::Arc::new(FontData::from_owned(bytes)),
        );
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            if let Some(list) = definitions.families.get_mut(&family) {
                list.retain(|font| font != &name);
                list.insert(0, name.clone());
            }
        }
    }
    ctx.set_fonts(definitions);
}

/// 气泡字体族名：用户选择的字体单独成族，只供气泡与外观预览样例使用。
pub const BUBBLE_FONT_FAMILY: &str = "bubble-selected";

/// 安装气泡字体：加载用户选择的字族并绑定到专属族名；失败时回退系统字体。
///
/// 根窗口（外观预览样例）与气泡窗口都调用，字族变化时重新调用即可生效。
pub fn install_bubble_fonts(ctx: &egui::Context, family: &str) {
    let mut definitions = system_font_definitions();
    bind_bubble_family(&mut definitions, Some(family));
    ctx.set_fonts(definitions);
}

/// 绑定气泡专属字族：指定字族缺失时依次回退 Segoe UI、系统字体链首项。
fn bind_bubble_family(definitions: &mut FontDefinitions, family: Option<&str>) {
    let data = family
        .and_then(crate::platform::win::fonts::load_font_family)
        .map(|bytes| std::sync::Arc::new(FontData::from_owned(bytes)))
        .or_else(|| definitions.font_data.get("segoe-ui").cloned())
        .or_else(|| definitions.font_data.values().next().cloned());
    if let Some(data) = data {
        definitions
            .font_data
            .insert(BUBBLE_FONT_FAMILY.to_owned(), data);
        definitions.families.insert(
            FontFamily::Name(BUBBLE_FONT_FAMILY.into()),
            vec![BUBBLE_FONT_FAMILY.to_owned()],
        );
    }
}

/// 气泡字体：字号已按卡片缩放后的逻辑点大小。
pub fn bubble_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BUBBLE_FONT_FAMILY.into()))
}

/// 按字族安装气泡字体；已安装同字族时跳过，供每帧调用。
pub fn ensure_bubble_fonts(ctx: &egui::Context, family: &str) {
    let key = egui::Id::new("bubble-font-family");
    let installed = ctx.data(|data| data.get_temp::<String>(key));
    if installed.as_deref() == Some(family) {
        return;
    }
    install_bubble_fonts(ctx, family);
    ctx.data_mut(|data| data.insert_temp(key, family.to_owned()));
}

/// 系统字体链：Segoe UI（拉丁）+ 微软雅黑（中文）+ 图标字体。
fn system_font_definitions() -> FontDefinitions {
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
    // 粗体独立成族：`.strong()` 只改颜色，服务名等需要真正加粗的场景用 bold_font。
    // 只加载 Segoe UI Bold（≈0.9MB）；中文等未覆盖字形回退到常规字重，避免缺字方块。
    let mut bold_fonts: Vec<String> = Vec::new();
    if let Some(arc) = load_font(&fonts_dir.join("segoeuib.ttf"), 0) {
        definitions
            .font_data
            .insert("segoe-ui-bold".to_owned(), arc);
        bold_fonts.push("segoe-ui-bold".to_owned());
    }
    if !bold_fonts.is_empty() {
        if let Some(list) = definitions.families.get(&FontFamily::Proportional) {
            for font in list {
                if !bold_fonts.contains(font) {
                    bold_fonts.push(font.clone());
                }
            }
        }
        definitions
            .families
            .insert(FontFamily::Name(BOLD_FONT_FAMILY.into()), bold_fonts);
    } else if let Some(list) = definitions.families.get(&FontFamily::Proportional) {
        // 粗体字体缺失时退化为普通字重，避免 FontFamily 未绑定导致 panic。
        definitions
            .families
            .insert(FontFamily::Name(BOLD_FONT_FAMILY.into()), list.clone());
    }
    // 单色符号（分类图标用）：Segoe UI Symbol，缺失时由正文链兜底。
    if let Some(arc) = load_font(&fonts_dir.join("seguisym.ttf"), 0) {
        definitions.font_data.insert("segoe-symbol".to_owned(), arc);
        add_fallback(&mut definitions, "segoe-symbol");
    }
    install_icon_font(&mut definitions, &fonts_dir);
    definitions
}

/// 图标字体独立成族，不混入正文回退链；Win11 用 Fluent Icons，Win10 回退 MDL2。
/// 两个字体文件都缺失时用正文回退链兜底：图标退化为缺字方块但不 panic。
fn install_icon_font(definitions: &mut FontDefinitions, fonts_dir: &std::path::Path) {
    let mut family_fonts: Vec<String> = Vec::new();
    for file in ["SegoeIcons.ttf", "segmdl2.ttf"] {
        if let Some(arc) = load_font(&fonts_dir.join(file), 0) {
            definitions
                .font_data
                .insert(ICON_FONT_FAMILY.to_owned(), arc);
            family_fonts.push(ICON_FONT_FAMILY.to_owned());
            break;
        }
    }
    if family_fonts.is_empty() {
        if let Some(list) = definitions.families.get(&FontFamily::Proportional) {
            family_fonts = list.clone();
        }
    }
    // 图标字体未覆盖的字形（如鬼畜模式的 💥）回退到 egui 内置 emoji 字体。
    for emoji in ["NotoEmoji-Regular", "emoji-icon-font"] {
        if definitions.font_data.contains_key(emoji)
            && !family_fonts.iter().any(|font| font == emoji)
        {
            family_fonts.push(emoji.to_owned());
        }
    }
    definitions
        .families
        .insert(FontFamily::Name(ICON_FONT_FAMILY.into()), family_fonts);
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

    #[test]
    fn missing_minibar_font_falls_back_without_panicking() {
        let ctx = egui::Context::default();
        install_minibar_fonts(&ctx, "BubbleTool Not A Real Font");
        let mut rendered = false;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.label("正常渲染");
                rendered = true;
            });
        });
        assert!(rendered, "字体缺失时仍应使用 egui 默认字体渲染");
    }

    #[test]
    fn bold_font_family_is_bound_and_renders() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let mut rendered = false;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.label(egui::RichText::new("加粗服务名").font(bold_font(16.0)));
                rendered = true;
            });
        });
        assert!(rendered, "粗体字族未绑定会 panic");
    }
}
