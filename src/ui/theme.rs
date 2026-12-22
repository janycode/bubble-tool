//! 主题：系统字体与气泡配色。
//!
//! 字体从 `%WINDIR%\Fonts` 读取 Segoe UI（拉丁）与微软雅黑（中文）；缺失时
//! 回退到 egui 内置字体（中文会显示为方框，仅影响观感，不影响功能）。
//! M1 阶段不引入自定义主题文件，深浅色跟随 egui 的 `dark_mode`。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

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

/// 危险操作警示色，设置页与预览面板共用，避免同一产品里出现两种红。
pub fn danger_color(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(226, 96, 88)
    } else {
        Color32::from_rgb(180, 50, 42)
    }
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

/// 字号阶梯角色（方案 §4.4）：界面排版的集中来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextRole {
    /// 居中大标题（气泡样式合集等展示页头）。
    Display,
    PageTitle,
    CardTitle,
    Body,
    Secondary,
    Caption,
}

/// 单个角色的排版 token：字号（pt）、字号相关字距（pt）与行高倍率。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextToken {
    pub size: f32,
    pub letter_spacing: f32,
    pub line_height: f32,
}

impl TextRole {
    pub fn token(self) -> TextToken {
        match self {
            Self::Display => TextToken {
                size: 24.0,
                letter_spacing: -0.3,
                line_height: 1.2,
            },
            // 大字号收紧字距、小字号略放宽字距；正文行高放宽，标题收紧。
            Self::PageTitle => TextToken {
                size: 20.0,
                letter_spacing: -0.3,
                line_height: 1.25,
            },
            Self::CardTitle => TextToken {
                size: 13.5,
                letter_spacing: -0.1,
                line_height: 1.3,
            },
            Self::Body => TextToken {
                size: 13.0,
                letter_spacing: 0.0,
                line_height: 1.45,
            },
            Self::Secondary => TextToken {
                size: 11.5,
                letter_spacing: 0.1,
                line_height: 1.4,
            },
            Self::Caption => TextToken {
                size: 11.0,
                letter_spacing: 0.15,
                line_height: 1.35,
            },
        }
    }

    pub fn size(self) -> f32 {
        self.token().size
    }

    /// 阶梯角色对应的字体（单行 painter 绘制，不含字距与行高）。
    pub fn font(self) -> FontId {
        FontId::proportional(self.size())
    }
}

/// 按阶梯角色构造富文本：字号 + 字号相关字距 + 行高。
pub fn rich(role: TextRole, text: impl Into<String>) -> egui::RichText {
    let token = role.token();
    egui::RichText::new(text.into())
        .size(token.size)
        .extra_letter_spacing(token.letter_spacing)
        .line_height(Some(token.size * token.line_height))
}

/// 卡片标题字体（预览面板与 Jenkins 控制台沿用）；委派字号阶梯。
pub fn title_font() -> FontId {
    TextRole::CardTitle.font()
}

/// 正文字体（预览面板与 Jenkins 控制台沿用）；委派字号阶梯。
pub fn body_font() -> FontId {
    TextRole::Body.font()
}

/// 系统粗体字体族名（Segoe UI Bold + 微软雅黑粗体）。
pub const BOLD_FONT_FAMILY: &str = "bold";

/// 系统粗体字体：`.strong()` 只增强颜色，真正的加粗需要切换到粗体字族。
pub fn bold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD_FONT_FAMILY.into()))
}

/// 表面圆角 token（界面样式还原方案 §3.3）。
pub mod radius {
    pub const CARD: f32 = 10.0;
    pub const RAISED: f32 = 14.0;
    pub const CONTROL: f32 = 8.0;
    pub const MINIBAR: f32 = 16.0;
}

/// 阴影分级（界面样式还原方案 §3.3）：卡片 / 浮层 / 弹窗。
pub mod shadow {
    use eframe::egui::{Color32, Shadow};

    fn black(alpha: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(0, 0, 0, alpha)
    }

    /// 卡片：0 2px 8px rgba(0,0,0,0.22)。
    pub fn card() -> Shadow {
        Shadow {
            offset: [0, 2],
            blur: 8,
            spread: 0,
            color: black(56),
        }
    }

    /// 浮层 / 拖拽抬起：0 12px 32px rgba(0,0,0,0.45)。
    pub fn float() -> Shadow {
        Shadow {
            offset: [0, 12],
            blur: 32,
            spread: 0,
            color: black(115),
        }
    }

    /// 模态：0 18px 48px rgba(0,0,0,0.55)。
    pub fn modal() -> Shadow {
        Shadow {
            offset: [0, 18],
            blur: 48,
            spread: 0,
            color: black(140),
        }
    }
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
    /// 浮层表面（比卡片高一档，用于拖拽抬起等浮层元素）。
    pub surface_raised: Color32,
    /// 卡片顶缘 1px 高光。
    pub edge_highlight: Color32,
    /// 模态弹窗遮罩色（黑色半透明，拦截背景交互）。
    pub scrim: Color32,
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
            surface_raised: Color32::from_rgb(44, 44, 48),
            edge_highlight: Color32::from_rgba_unmultiplied(255, 255, 255, 18),
            scrim: Color32::from_rgba_unmultiplied(0, 0, 0, 122),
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
            danger: danger_color(true),
        }
    } else {
        SettingsPalette {
            body: Color32::from_rgb(246, 247, 249),
            sidebar: Color32::from_rgb(237, 239, 243),
            card: Color32::WHITE,
            surface_raised: Color32::WHITE,
            edge_highlight: Color32::from_rgba_unmultiplied(255, 255, 255, 200),
            scrim: Color32::from_rgba_unmultiplied(0, 0, 0, 71),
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
            danger: danger_color(false),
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
    let cjk_fonts = bind_cjk_fallback(&mut definitions);
    bind_bubble_family(&mut definitions, None, cjk_fonts);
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

/// 候选中文字体文件名（按优先级），用于兜底字族绑定。
const CJK_FONT_FILES: [(&str, u32); 3] = [("msyh.ttc", 1), ("simhei.ttf", 0), ("simsun.ttc", 1)];

/// 安装气泡字体：在系统字体定义上追加用户选择字族，再整份下发。
///
/// 根窗口（外观预览样例）与气泡窗口都调用，字族变化时重新调用即可生效。
/// 复用 `system_font_definitions()` 是为了保留其中的中文字形，避免用户字体缺字时退化为问号。
pub fn install_bubble_fonts(ctx: &egui::Context, family: &str) {
    let mut definitions = system_font_definitions();
    let cjk_fonts = bind_cjk_fallback(&mut definitions);
    bind_bubble_family(&mut definitions, Some(family), cjk_fonts);
    ctx.set_fonts(definitions);
}

/// 绑定气泡专属字族：主字体在前，中文字体随后，其余系统链兜底。
///
/// egui 的字族列表元素是「字体名」而非「字族名」，不支持族中套族；
/// 因此中文字体名必须平铺进同一列表，否则会因找不到同名字体数据而 panic。
fn bind_bubble_family(
    definitions: &mut FontDefinitions,
    family: Option<&str>,
    cjk_fonts: Vec<String>,
) {
    let data = family
        .and_then(crate::platform::win::fonts::load_font_family)
        .map(|bytes| std::sync::Arc::new(FontData::from_owned(bytes)))
        .or_else(|| definitions.font_data.get("segoe-ui").cloned())
        .or_else(|| definitions.font_data.values().next().cloned());
    if let Some(data) = data {
        definitions
            .font_data
            .insert(BUBBLE_FONT_FAMILY.to_owned(), data);
        let mut chain = vec![BUBBLE_FONT_FAMILY.to_owned()];
        chain.extend(cjk_fonts);
        // 系统字体链兜底：处理 emoji 等既非用户字体也非中文字体的符号。
        if let Some(system) = definitions.families.get(&FontFamily::Proportional) {
            for name in system {
                if !chain.iter().any(|font| font == name) {
                    chain.push(name.clone());
                }
            }
        }
        definitions
            .families
            .insert(FontFamily::Name(BUBBLE_FONT_FAMILY.into()), chain);
    }
}

/// 载入中文字体并登记到 font_data，返回其名字（按优先级）。
///
/// 名字将直接平铺进气泡字族链；全部缺失时返回空表，由系统链兜底。
/// 1. 中文字体是互斥的兜底关系，只取第一个可用文件：全量载入会白占几十 MB。
fn bind_cjk_fallback(definitions: &mut FontDefinitions) -> Vec<String> {
    let fonts_dir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let fonts_dir = std::path::Path::new(&fonts_dir).join("Fonts");
    let Some(&(name, index)) = CJK_FONT_FILES
        .iter()
        .find(|(name, _)| fonts_dir.join(name).is_file())
    else {
        return Vec::new();
    };
    match load_font(&fonts_dir.join(name), index) {
        Some(arc) => {
            definitions.font_data.insert(name.to_owned(), arc);
            vec![name.to_owned()]
        }
        None => Vec::new(),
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
    // 单色符号：仅在图标字体缺失时兜底登记，已有 SegoeIcons 时不再白占 2.4 MB。
    if !install_icon_font(&mut definitions, &fonts_dir) {
        if let Some(arc) = load_font(&fonts_dir.join("seguisym.ttf"), 0) {
            definitions.font_data.insert("segoe-symbol".to_owned(), arc);
            add_fallback(&mut definitions, "segoe-symbol");
        }
    }
    definitions
}

/// 图标字体独立成族，不混入正文回退链；Win11 用 Fluent Icons，Win10 回退 MDL2。
/// 两个字体文件都缺失时用正文回退链兜底：图标退化为缺字方块但不 panic。
/// 返回是否找到了专用图标字体，供调用方决定是否补载 Segoe UI Symbol。
fn install_icon_font(definitions: &mut FontDefinitions, fonts_dir: &std::path::Path) -> bool {
    let mut family_fonts: Vec<String> = Vec::new();
    let mut found = false;
    for file in ["SegoeIcons.ttf", "segmdl2.ttf"] {
        if let Some(arc) = load_font(&fonts_dir.join(file), 0) {
            definitions
                .font_data
                .insert(ICON_FONT_FAMILY.to_owned(), arc);
            family_fonts.push(ICON_FONT_FAMILY.to_owned());
            found = true;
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
    found
}

/// 单个字体文件的字节上限：超过即视为异常文件，拒绝载入。
const MAX_FONT_BYTES: u64 = 64 * 1024 * 1024;

/// 字体缓存键：文件路径加 collection 内索引。
type FontCacheKey = (PathBuf, u32);
/// 已载入字体缓存：同一文件（含 collection 索引）只读盘一次。
///
/// 字体定义会在启动、迷你条 viewport 初始化与用户切换气泡字族时反复构建，
/// 没有缓存会把同一份 18.8 MB 的 msyh.ttc 反复读入并同时持有两份。
fn loaded_fonts() -> &'static Mutex<HashMap<FontCacheKey, Arc<FontData>>> {
    static CACHE: OnceLock<Mutex<HashMap<FontCacheKey, Arc<FontData>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn load_font(path: &std::path::Path, index: u32) -> Option<std::sync::Arc<FontData>> {
    // 读盘与回填在同一把锁内完成，避免并发构建字体定义时重复读入同一文件。
    let mut cache = loaded_fonts()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let key = (path.to_path_buf(), index);
    if let Some(cached) = cache.get(&key) {
        return Some(cached.clone());
    }
    let arc = read_font_file(path, index)?;
    cache.insert(key, arc.clone());
    Some(arc)
}

/// 读盘并解析字体数据；文件大小异常时返回 `None`。
fn read_font_file(path: &std::path::Path, index: u32) -> Option<std::sync::Arc<FontData>> {
    let len = std::fs::metadata(path).ok()?.len();
    if len == 0 || len > MAX_FONT_BYTES {
        tracing::warn!(path = %path.display(), len, "字体文件大小异常，跳过载入");
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let mut data = FontData::from_owned(bytes);
    data.index = index;
    Some(Arc::new(data))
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

    #[test]
    fn bubble_font_chain_includes_cjk_fallback_for_chinese_glyphs() {
        // 用户选择的字体通常只含拉丁字形；中文必须由兜底族补齐，否则显示为问号。
        let definitions = test_bubble_definitions("JetBrains Mono");
        let chain = definitions
            .families
            .get(&FontFamily::Name(BUBBLE_FONT_FAMILY.into()))
            .expect("气泡字族应已绑定");
        assert_eq!(chain.first().map(String::as_str), Some(BUBBLE_FONT_FAMILY));
        // 1. 中文字体名必须平铺在链中（egui 不支持族中套族），且位于系统链之前。
        let cjk_first = chain
            .iter()
            .position(|name| CJK_FONT_FILES.iter().any(|(file, _)| file == name))
            .expect("气泡字族缺少中文字体");
        let system_first = chain
            .iter()
            .position(|name| name == "Ubuntu-Light")
            .unwrap_or(chain.len());
        assert!(
            cjk_first < system_first,
            "中文字体须早于系统链，否则中文仍会退化为问号：{chain:?}"
        );
        for (file, _) in CJK_FONT_FILES {
            if chain.iter().any(|name| name == file) {
                assert!(
                    definitions.font_data.contains_key(file),
                    "链中的中文字体 {file} 没有对应数据"
                );
            }
        }
    }

    #[test]
    fn bubble_chinese_text_renders_without_panicking() {
        let ctx = egui::Context::default();
        install_bubble_fonts(&ctx, "BubbleTool Not A Real Font");
        // 首帧完成字体管线初始化（默认 Context 首次 run 才建立 Fonts）。
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.label("warmup");
            });
        });
        let mut rendered = false;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.label(egui::RichText::new("Nacos 服务上线").font(bubble_font(18.0)));
                rendered = true;
            });
        });
        assert!(rendered, "气泡中文渲染不得 panic");
    }

    #[test]
    fn cjk_fallback_registers_only_the_first_available_font() {
        let mut definitions = system_font_definitions();
        let cjk_fonts = bind_cjk_fallback(&mut definitions);
        // 1. 中文字体是互斥兜底，只能登记一个，否则会白占几十 MB。
        assert!(cjk_fonts.len() <= 1, "中文字体不应全量登记：{cjk_fonts:?}");
        let registered = CJK_FONT_FILES
            .iter()
            .filter(|(name, _)| definitions.font_data.contains_key(*name))
            .count();
        assert_eq!(registered, 1, "已安装中文字体时应且只应登记首个可用文件");
    }

    #[test]
    fn symbol_font_is_only_loaded_when_no_icon_font_exists() {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_owned());
        let fonts_dir = std::path::Path::new(&windir).join("Fonts");
        let has_icon_font = ["SegoeIcons.ttf", "segmdl2.ttf"]
            .iter()
            .any(|file| fonts_dir.join(file).is_file());
        let definitions = system_font_definitions();
        let has_symbol = definitions.font_data.contains_key("segoe-symbol");
        assert_eq!(
            has_symbol, !has_icon_font,
            "有专用图标字体时不应再载入 Segoe UI Symbol；都没有时必须兜底"
        );
    }

    #[test]
    fn load_font_rejects_oversized_or_missing_files() {
        let dir = std::env::temp_dir().join(format!(
            "bubble-font-guard-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).expect("创建临时目录");
        let path = dir.join("oversized.ttf");
        let oversized = vec![0u8; MAX_FONT_BYTES as usize + 1];
        std::fs::write(&path, oversized).expect("写入超大字体文件");
        assert!(load_font(&path, 0).is_none(), "超限字体必须被拒绝");
        assert!(load_font(&dir.join("missing.ttf"), 0).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repeated_font_builds_reuse_the_same_bytes() {
        let first = system_font_definitions();
        let second = system_font_definitions();
        let first_msyh = first.font_data.get("msyh").expect("本机应能载入 msyh");
        let second_msyh = second.font_data.get("msyh").expect("本机应能载入 msyh");
        assert!(
            Arc::ptr_eq(first_msyh, second_msyh),
            "重复构建字体定义应复用同一份字节"
        );
    }

    /// 构造与 `install_bubble_fonts` 相同的字体定义，供断言字族链。
    fn test_bubble_definitions(family: &str) -> FontDefinitions {
        let mut definitions = system_font_definitions();
        let cjk_fonts = bind_cjk_fallback(&mut definitions);
        bind_bubble_family(&mut definitions, Some(family), cjk_fonts);
        definitions
    }

    fn luminance(color: Color32) -> f32 {
        0.2126 * f32::from(color.r())
            + 0.7152 * f32::from(color.g())
            + 0.0722 * f32::from(color.b())
    }

    #[test]
    fn surface_elevation_is_monotonic_per_theme() {
        let dark = settings_palette(true);
        assert!(
            luminance(dark.body) < luminance(dark.sidebar)
                && luminance(dark.sidebar) < luminance(dark.card)
                && luminance(dark.card) < luminance(dark.surface_raised),
            "深色主题：窗口底 → 侧栏 → 卡片 → 浮层应逐级变亮"
        );
        let light = settings_palette(false);
        assert!(
            luminance(light.card) >= luminance(light.body)
                && luminance(light.surface_raised) >= luminance(light.card),
            "浅色主题：卡片与浮层不应暗于内容区底色"
        );
        assert_ne!(dark.surface_raised, dark.card, "浮层与卡片应可区分");
    }

    #[test]
    fn scrim_and_edge_highlight_tokens_stay_in_expected_range() {
        for (dark, palette) in [
            (true, settings_palette(true)),
            (false, settings_palette(false)),
        ] {
            let scrim_alpha = palette.scrim.a();
            let (low, high) = if dark { (60, 130) } else { (40, 90) };
            assert!(
                (low..=high).contains(&scrim_alpha),
                "dark={dark} 遮罩透明度 {scrim_alpha} 应在 {low}–{high} 内"
            );
            assert!(palette.edge_highlight.a() > 0, "dark={dark} 顶缘高光应可见");
        }
    }

    #[test]
    fn type_scale_is_monotonic_with_size_specific_tracking() {
        let roles = [
            TextRole::Display,
            TextRole::PageTitle,
            TextRole::CardTitle,
            TextRole::Body,
            TextRole::Secondary,
            TextRole::Caption,
        ];
        let sizes: Vec<f32> = roles.iter().map(|role| role.size()).collect();
        assert_eq!(
            sizes,
            vec![24.0, 20.0, 13.5, 13.0, 11.5, 11.0],
            "六个角色字号单调递减"
        );
        assert!(
            TextRole::Display.token().letter_spacing < 0.0,
            "展示大标题应负字距"
        );
        for window in sizes.windows(2) {
            assert!(window[0] > window[1], "字号阶梯应严格递减：{sizes:?}");
        }
        assert!(
            TextRole::PageTitle.token().letter_spacing < 0.0,
            "大字号应负字距"
        );
        assert!(
            TextRole::CardTitle.token().letter_spacing < 0.0,
            "卡片标题应负字距"
        );
        assert_eq!(TextRole::Body.token().letter_spacing, 0.0);
        assert!(
            TextRole::Secondary.token().letter_spacing > 0.0,
            "小字号应微正字距"
        );
        assert!(
            TextRole::Caption.token().letter_spacing > TextRole::Secondary.token().letter_spacing,
            "字号越小字距越松"
        );
        for role in roles {
            let token = role.token();
            assert!(
                (1.2..=1.5).contains(&token.line_height),
                "{role:?} 行高倍率应在 1.2–1.5：{}",
                token.line_height
            );
        }
        assert!(
            TextRole::Body.token().line_height > TextRole::PageTitle.token().line_height,
            "正文行高应比大标题宽松"
        );
    }

    #[test]
    fn rich_text_keeps_content_and_role_font_matches_scale() {
        assert_eq!(rich(TextRole::PageTitle, "外观").text(), "外观");
        assert_eq!(TextRole::Body.font().size, 13.0);
        assert_eq!(TextRole::CardTitle.font().size, 13.5);
        assert_eq!(TextRole::Secondary.font().size, 11.5);
        assert_eq!(TextRole::Caption.font().size, 11.0);
        assert_eq!(TextRole::PageTitle.font().size, 20.0);
    }
}
