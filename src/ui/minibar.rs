//! 迷你条：贴主屏底部/任务栏空白区的紧凑监控条（plan.md §2.7、§5.8、#25/#26）。
//!
//! 数据与预览面板同源：只读 [`StatusCardStore`](crate::core::sources::status_card::StatusCardStore)
//! 的共享快照（采样线程每秒写入），迷你条自己的 deferred viewport 每秒重绘，
//! 不依赖根窗口跑帧。点击整条打开预览面板；窗口置顶、无边框、不进任务栏、
//! 不抢焦点（`WS_EX_NOACTIVATE` 由平台层补丁保证）。
//!
//! 两种放置方式：
//! - 悬浮：贴工作区底边；默认。
//! - Win11 任务栏覆盖（best-effort）：顶层置顶窗口浮在「小组件与开始按钮之间」
//!   的空白区上（Win11 的 XAML 内容层会盖住任务栏子窗口），失败时本会话回退悬浮
//!   并在设置页提示。几何与回退决策都是纯函数，便于测试。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use eframe::egui::{self, RichText, ViewportClass};

use crate::core::config::{
    parse_minibar_color, MiniBarItem, MiniBarSettings, TaskbarPosition, MINIBAR_FONT_SIZE_MIN,
};
use crate::core::sources::status_card::{shared_store, StatusCard, StatusSnapshot};
use crate::i18n::t;
use crate::platform::win::minibar::{AttachOutcome, MiniBarWindow};
use crate::platform::win::taskbar::{system_theme_tone, taskbar_tone, TaskbarTone};
use crate::ui::bubble::layout::{RectPx, WorkAreaPx};
use crate::ui::theme;

/// 迷你条高度（逻辑点）。
pub const MINIBAR_HEIGHT_PTS: f32 = 30.0;
/// 单个显示项占用的宽度（逻辑点），宽度随显示项数量自适应。
pub const MINIBAR_ITEM_WIDTH_PTS: f32 = 108.0;
/// 左右内边距（逻辑点）。
pub const MINIBAR_PADDING_PTS: f32 = 20.0;
/// 空列表时的最小宽度（逻辑点），保证仍可点击打开预览。
pub const MINIBAR_MIN_WIDTH_PTS: f32 = 72.0;
/// 与工作区底边（任务栏上沿）的间距（逻辑点）。
pub const MINIBAR_MARGIN_PTS: f32 = 8.0;
/// 嵌入任务栏时与小组件按钮/开始按钮的间距（逻辑点）。
const MINIBAR_EMBED_MARGIN_PTS: f32 = 8.0;
/// 嵌入任务栏时上下留白（逻辑点）。
const MINIBAR_EMBED_VERTICAL_MARGIN_PTS: f32 = 4.0;
/// 迷你条 viewport 的标题前缀：平台层按「前缀-序号」找到窗口补样式。
///
/// 每次重建 viewport 都用新序号，避免 `FindWindowW` 命中尚未销毁的旧窗口。
pub const MINIBAR_WINDOW_TITLE: &str = "BubbleTool-MiniBar";

/// 第 `serial` 个迷你条窗口的标题（无边框、不进任务栏，仅用于窗口查找）。
pub fn window_title(serial: u64) -> String {
    format!("{MINIBAR_WINDOW_TITLE}-{serial}")
}

/// 任务栏嵌入不可用/失败的原因：用于回退悬浮与设置页提示（#26）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EmbedFallback {
    /// 非 Windows 11，系统不支持任务栏嵌入。
    UnsupportedWindows,
    /// 找不到任务栏，或探测后任务栏被销毁。
    TaskbarUnavailable,
    /// 无法从 UI Automation 读取开始按钮/小组件布局。
    LayoutUnavailable,
    /// 任务栏纵向排列（左/右），没有可用的横向空白区。
    VerticalTaskbar,
    /// 小组件与开始按钮之间放不下迷你条。
    TooNarrow,
    /// 原生嵌入（改父窗口/定位）失败。
    AttachFailed,
}

impl EmbedFallback {
    /// 设置页提示文案的 i18n key。
    pub fn message_key(self) -> &'static str {
        match self {
            Self::UnsupportedWindows => "settings.minibar.embed.fallback.unsupported",
            Self::TaskbarUnavailable => "settings.minibar.embed.fallback.taskbar",
            Self::LayoutUnavailable => "settings.minibar.embed.fallback.layout",
            Self::VerticalTaskbar => "settings.minibar.embed.fallback.vertical",
            Self::TooNarrow => "settings.minibar.embed.fallback.narrow",
            Self::AttachFailed => "settings.minibar.embed.fallback.attach",
        }
    }

    fn as_u8(self) -> u8 {
        self as u8 + 1
    }

    fn from_u8(value: u8) -> Option<Self> {
        Some(match value {
            1 => Self::UnsupportedWindows,
            2 => Self::TaskbarUnavailable,
            3 => Self::LayoutUnavailable,
            4 => Self::VerticalTaskbar,
            5 => Self::TooNarrow,
            6 => Self::AttachFailed,
            _ => return None,
        })
    }
}

/// 任务栏嵌入的几何输入（物理像素）：任务栏客户区尺寸与两个锚点。
///
/// 平台层把 UI Automation 返回的屏幕矩形换算成任务栏客户区坐标后填充。
/// `origin` 只用于首次创建窗口时先摆到大致位置，不参与布局比较。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskbarSlot {
    /// 任务栏窗口句柄；explorer 重启换新句柄时重建迷你条窗口。
    pub taskbar: isize,
    /// 任务栏客户区原点在屏幕上的位置。
    pub origin: (i32, i32),
    /// 客户区宽度。
    pub width: i32,
    /// 客户区高度。
    pub height: i32,
    /// 小组件按钮右缘（客户区坐标）；`None` 表示任务栏没有小组件按钮。
    pub widgets_right: Option<i32>,
    /// 开始按钮左缘（客户区坐标）；`None` 表示探测不完整，本轮不可嵌入。
    pub start_left: Option<i32>,
    /// 任务栏是否完整显示（自动隐藏缩回时为 false）。
    pub visible: bool,
}

/// 迷你条窗口的放置方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiniBarPlacement {
    /// 悬浮：屏幕坐标（物理像素）。
    Floating(RectPx),
    /// 覆盖在任务栏空白区上：屏幕坐标（物理像素）+ 任务栏句柄（用于 owner 关联）。
    Embedded { taskbar: isize, rect: RectPx },
    /// 暂时隐藏：任务栏自动隐藏缩回或前台全屏应用覆盖任务栏时。
    Hidden,
}

/// 计算嵌入任务栏的矩形（任务栏客户区坐标）；不可用时给出回退原因。
///
/// 只支持水平任务栏（顶部/底部）：落在小组件按钮右侧、开始按钮左侧，
/// 宽度自适应并对齐到可用空白区，高度对齐任务栏并上下居中。
pub fn embedded_rect(
    slot: &TaskbarSlot,
    scale: f32,
    width_pts: f32,
    side: TaskbarPosition,
) -> Result<RectPx, EmbedFallback> {
    let scale = valid_scale(scale);
    if slot.width <= slot.height {
        return Err(EmbedFallback::VerticalTaskbar);
    }
    let start_left = slot.start_left.ok_or(EmbedFallback::LayoutUnavailable)?;
    let margin = (MINIBAR_EMBED_MARGIN_PTS * scale).round().max(0.0) as i32;
    let left = slot
        .widgets_right
        .map(|right| right + margin)
        .unwrap_or(margin);
    let right = start_left - margin;
    let min_width = (MINIBAR_MIN_WIDTH_PTS * scale).round().max(1.0) as i32;
    let gap = right - left;
    if gap < min_width {
        return Err(EmbedFallback::TooNarrow);
    }
    let width = ((width_pts * scale).round().max(1.0) as i32).clamp(1, gap);
    let x = match side {
        TaskbarPosition::Left => left,
        TaskbarPosition::Right => (right - width).max(left),
    };
    let vertical_margin = (MINIBAR_EMBED_VERTICAL_MARGIN_PTS * scale).round().max(0.0) as i32;
    let max_height = (slot.height - vertical_margin * 2).max(1);
    let height = ((MINIBAR_HEIGHT_PTS * scale).round().max(1.0) as i32).min(max_height);
    Ok(RectPx {
        x,
        y: ((slot.height - height) / 2).max(0),
        width,
        height,
    })
}

/// 覆盖层放置参数：停靠侧 + 是否因全屏暂时隐藏。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmbedPlan {
    pub side: TaskbarPosition,
    pub suppress: bool,
}

/// 放置决策：开关关闭 → 悬浮；请求嵌入但系统不支持/探测失败/几何不可用 → 悬浮 + 原因。
///
/// 返回的第二个值仅在「请求了嵌入但未用上」时非空，供设置页提示。
pub fn plan_placement(
    floating: RectPx,
    embed_requested: bool,
    embed_supported: bool,
    slot: Option<&TaskbarSlot>,
    scale: f32,
    width_pts: f32,
    plan: EmbedPlan,
) -> (MiniBarPlacement, Option<EmbedFallback>) {
    let EmbedPlan { side, suppress } = plan;
    // 前台全屏应用覆盖任务栏时两种模式都暂时隐藏，任务栏重新可见后恢复。
    if suppress {
        return (MiniBarPlacement::Hidden, None);
    }
    if !embed_requested {
        return (MiniBarPlacement::Floating(floating), None);
    }
    if !embed_supported {
        return (
            MiniBarPlacement::Floating(floating),
            Some(EmbedFallback::UnsupportedWindows),
        );
    }
    let Some(slot) = slot else {
        return (
            MiniBarPlacement::Floating(floating),
            Some(EmbedFallback::TaskbarUnavailable),
        );
    };
    // 任务栏自动隐藏缩回：跟着隐藏，不提示回退。
    if !slot.visible {
        return (MiniBarPlacement::Hidden, None);
    }
    match embedded_rect(slot, scale, width_pts, side) {
        Ok(rect) => (
            MiniBarPlacement::Embedded {
                taskbar: slot.taskbar,
                rect: RectPx {
                    x: rect.x + slot.origin.0,
                    y: rect.y + slot.origin.1,
                    width: rect.width,
                    height: rect.height,
                },
            },
            None,
        ),
        Err(reason) => (MiniBarPlacement::Floating(floating), Some(reason)),
    }
}

/// 根窗口每帧交给迷你条的运行环境。
pub struct MiniBarContext<'a> {
    pub settings: &'a MiniBarSettings,
    /// 主屏工作区（物理像素），悬浮回退位置以它为准。
    pub work: WorkAreaPx,
    /// 目标显示器 DPI 缩放（1.0 = 96 DPI）。
    pub scale: f32,
    /// 请求嵌入时由平台层探测的任务栏布局；探测失败为 `None`。
    pub taskbar: Option<&'a TaskbarSlot>,
    /// 系统是否支持任务栏嵌入（Win11）。
    pub embed_supported: bool,
    /// 本帧是否请求嵌入（开关开启且本会话未发生运行时回退）。
    pub embed_requested: bool,
    /// 前台全屏应用覆盖任务栏：迷你条暂时隐藏（含悬浮模式）。
    pub suppress: bool,
}

/// 迷你条内触发的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiniBarAction {
    /// 点击整条：打开预览面板（与托盘左键一致）。
    OpenPreview,
}

/// 迷你条字号滑杆拖动中的草稿（设置页写入，deferred viewport 读取）。
pub(crate) fn font_size_draft_id() -> egui::Id {
    egui::Id::new("minibar-font-size-draft")
}

/// 当前生效字号：拖动中的草稿优先，否则使用已落盘值。
pub(crate) fn live_font_size(ctx: &egui::Context, committed: f32) -> f32 {
    ctx.data(|data| data.get_temp::<f32>(font_size_draft_id()))
        .unwrap_or(committed)
}

/// 迷你条一帧的只读数据。
pub struct MiniBarView<'a> {
    pub snapshot: Option<&'a StatusSnapshot>,
    pub items: &'a [MiniBarItem],
    /// 未完成待办数；由 app 在清单变化时写入共享存储，迷你条不自行轮询。
    pub todos_pending: Option<usize>,
    /// 全局字号（逻辑点，9–16）。
    pub font_size: f32,
    /// 自动反色的目标明暗（悬浮看系统主题，覆盖看任务栏明暗）。
    pub tone: TaskbarTone,
    /// 文字整体不透明度（0–100%）。
    pub opacity_percent: u8,
    /// 是否按背景明暗自动反色；关闭时用 fallback 色。
    pub auto_color: bool,
    /// 逐显示项手动文字颜色（显示项 key → `#rrggbb`），优先于自动反色。
    pub item_colors: &'a BTreeMap<String, String>,
}

/// 自动反色的文字颜色：深色底用白字，浅色底用黑字。
pub fn tone_text_color(tone: TaskbarTone) -> egui::Color32 {
    match tone {
        TaskbarTone::Dark => egui::Color32::WHITE,
        TaskbarTone::Light => egui::Color32::BLACK,
    }
}

/// 单个显示项的文字颜色：手动颜色 > 自动反色 > 默认文字色。
pub fn minibar_text_color(
    item: MiniBarItem,
    manual_colors: &BTreeMap<String, String>,
    auto_color: bool,
    tone: TaskbarTone,
    fallback: egui::Color32,
) -> egui::Color32 {
    if let Some((r, g, b)) = manual_colors
        .get(item.key())
        .and_then(|value| parse_minibar_color(value))
    {
        return egui::Color32::from_rgb(r, g, b);
    }
    if auto_color {
        tone_text_color(tone)
    } else {
        fallback
    }
}

/// 选择自动反色依据：悬浮用系统主题，任务栏覆盖用任务栏明暗。
pub fn placement_tone(
    embedded: bool,
    system_tone: TaskbarTone,
    taskbar_tone: TaskbarTone,
) -> TaskbarTone {
    if embedded {
        taskbar_tone
    } else {
        system_tone
    }
}

/// 迷你条内的一项：指标名 + 当前值（或占位）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiniBarEntry {
    pub item: MiniBarItem,
    pub label: String,
    pub value: String,
}

/// 按配置顺序生成显示项；快照/卡片/待办计数缺失或值为空时显示占位符。
///
/// 插件/远端项（天气、AI 余额、Nacos、Jenkins）只读共享状态快照，
/// 待办只读共享计数，迷你条本身不发起任何请求或写盘。
pub fn minibar_entries(
    items: &[MiniBarItem],
    snapshot: Option<&StatusSnapshot>,
    todos_pending: Option<usize>,
) -> Vec<MiniBarEntry> {
    items
        .iter()
        .map(|&item| MiniBarEntry {
            item,
            label: t(item.label_key()).to_owned(),
            value: entry_value(snapshot, todos_pending, item)
                .unwrap_or_else(|| t("status.card.value.unavailable").to_owned()),
        })
        .collect()
}

/// 从共享快照与待办计数取一项显示值；缺失时返回 `None` 由调用方显示占位。
fn entry_value(
    snapshot: Option<&StatusSnapshot>,
    todos_pending: Option<usize>,
    item: MiniBarItem,
) -> Option<String> {
    match item {
        MiniBarItem::Cpu | MiniBarItem::Memory | MiniBarItem::Network | MiniBarItem::Battery => {
            metric_value(snapshot?, item)
        }
        MiniBarItem::Weather => weather_value(snapshot?),
        MiniBarItem::AiBalance => ai_balance_value(snapshot?),
        MiniBarItem::Todos => todos_pending.map(|pending| pending.to_string()),
        MiniBarItem::Nacos => nacos_value(snapshot?),
        MiniBarItem::Jenkins => jenkins_value(snapshot?),
    }
}

/// 内置性能/电量卡片：按指标名复用预览文案。
fn metric_value(snapshot: &StatusSnapshot, item: MiniBarItem) -> Option<String> {
    let card_id = match item {
        MiniBarItem::Cpu | MiniBarItem::Memory | MiniBarItem::Network => "performance",
        MiniBarItem::Battery => "battery",
        _ => return None,
    };
    let card: &StatusCard = snapshot.cards.iter().find(|card| card.id == card_id)?;
    let label = t(item.label_key());
    let value = card
        .items
        .iter()
        .find(|row| row.label == label)?
        .value
        .trim();
    if value.is_empty() {
        return None;
    }
    // 迷你条只展示百分比：内存行是「已用 / 总量（百分比）」，提取百分数。
    if matches!(item, MiniBarItem::Cpu | MiniBarItem::Memory) {
        Some(percent_only(value).unwrap_or_else(|| value.to_owned()))
    } else {
        Some(value.to_owned())
    }
}

/// 从「……（50%）」这类文本提取「50%」；无法解析时返回 `None`。
fn percent_only(value: &str) -> Option<String> {
    let percent = value.rfind('%')?;
    let digits_start = value[..percent]
        .char_indices()
        .rev()
        .find(|(_, c)| !c.is_ascii_digit())
        .map(|(index, c)| index + c.len_utf8())
        .unwrap_or(0);
    Some(value[digits_start..=percent].to_string())
}

/// 官方天气卡片 id 前缀（共享卡片 id 即插件 id；四种官方天气包共用卡片形状）。
const WEATHER_CARD_PREFIX: &str = "official.weather-";
/// 官方 AI 余额/用量卡片 id 前缀（`ai.deepseek-balance` 等）。
const AI_CARD_PREFIX: &str = "ai.";
/// 官方 Nacos 监控卡片 id。
const NACOS_CARD_ID: &str = "nacos.monitor";
/// 官方 Jenkins 监控卡片 id。
const JENKINS_CARD_ID: &str = "jenkins.monitor";

/// 天气：取首个 `official.weather-*` 卡片，拼接「天气 + 温度」两行。
///
/// 官方卡片固定为「位置 / 天气 / 温度 / 今日或预警」四行，因此按位置取第 2、3 行；
/// WMO 天气码原样显示（Open-Meteo 不返回文字描述）。多个天气包同时启用时只展示
/// 快照里的第一个（共享存储按 id 排序），请勿同时启用多个官方天气包。
fn weather_value(snapshot: &StatusSnapshot) -> Option<String> {
    let card = snapshot
        .cards
        .iter()
        .find(|card| card.id.starts_with(WEATHER_CARD_PREFIX))?;
    let condition = item_text(card, 1);
    let temperature = item_text(card, 2);
    match (condition, temperature) {
        (Some(condition), Some(temperature)) => Some(format!("{condition} · {temperature}")),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

/// AI 余额/花费：取首个 `ai.*` 卡片的首项（余额或周期花费），不展示阈值行。
fn ai_balance_value(snapshot: &StatusSnapshot) -> Option<String> {
    let card = snapshot
        .cards
        .iter()
        .find(|card| card.id.starts_with(AI_CARD_PREFIX))?;
    item_text(card, 0)
}

/// Nacos：有「采集异常」行时优先提示；否则由「在线/总数」换算异常数（如 `异常 2`）。
fn nacos_value(snapshot: &StatusSnapshot) -> Option<String> {
    let card = snapshot
        .cards
        .iter()
        .find(|card| card.id == NACOS_CARD_ID)?;
    if let Some(degraded) = card.items.get(2).filter(|row| !row.value.trim().is_empty()) {
        return Some(if degraded.label.trim().is_empty() {
            degraded.value.trim().to_owned()
        } else {
            degraded.label.trim().to_owned()
        });
    }
    let online = item_text(card, 0)?;
    let Some((online, total)) = online.split_once('/') else {
        return Some(online);
    };
    let (Ok(online), Ok(total)) = (online.trim().parse::<i64>(), total.trim().parse::<i64>())
    else {
        return Some(format!("在线 {online}/{total}"));
    };
    let abnormal = total.saturating_sub(online);
    if abnormal > 0 {
        Some(format!("异常 {abnormal}"))
    } else {
        Some(format!("在线 {online}/{total}"))
    }
}

/// Jenkins：官方卡片第三行为「失败」数，显示为「失败 N」。
fn jenkins_value(snapshot: &StatusSnapshot) -> Option<String> {
    let card = snapshot
        .cards
        .iter()
        .find(|card| card.id == JENKINS_CARD_ID)?;
    let failures = card.items.get(2)?;
    let value = failures.value.trim();
    if value.is_empty() {
        return None;
    }
    let label = failures.label.trim();
    Some(if label.is_empty() {
        value.to_owned()
    } else {
        format!("{label} {value}")
    })
}

/// 卡片第 `index` 行的非空值；越界或纯空白返回 `None`。
fn item_text(card: &StatusCard, index: usize) -> Option<String> {
    let value = card.items.get(index)?.value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// 迷你条宽度按显示项数量自适应（逻辑点）。
pub fn minibar_width_pts(items: usize) -> f32 {
    if items == 0 {
        return MINIBAR_MIN_WIDTH_PTS;
    }
    (items as f32 * MINIBAR_ITEM_WIDTH_PTS + MINIBAR_PADDING_PTS).max(MINIBAR_MIN_WIDTH_PTS)
}

/// 计算迷你条落点（物理像素）：水平居中于工作区、贴底边上方，宽度不超过工作区。
pub fn minibar_rect(work: WorkAreaPx, scale: f32, width_pts: f32) -> RectPx {
    let scale = valid_scale(scale);
    let margin = (MINIBAR_MARGIN_PTS * scale).round() as i32;
    let work_width = (work.right - work.left).max(1);
    let max_width = (work_width - margin * 2).max(1);
    let width = ((width_pts * scale).round().max(1.0) as i32).clamp(1, max_width);
    let height = (MINIBAR_HEIGHT_PTS * scale).round().max(1.0) as i32;
    let x = work.left + (work_width - width) / 2;
    let y = (work.bottom - height - margin).max(work.top);
    RectPx {
        x,
        y,
        width,
        height,
    }
}

fn valid_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale >= 0.5 {
        scale
    } else {
        1.0
    }
}

/// 绘制迷你条；返回本帧需要执行的动作。
///
/// 胶囊迷你条：圆角胶囊底 + 顶缘高光，文字颜色逐项取手动色或自动反色。
/// 宽度不足时逐级收缩字号（最低 [`MINIBAR_FONT_SIZE_MIN`]），不截断成省略号。
/// 无头测试直接在 `egui::Context` 里调用，不依赖真实窗口。
pub fn minibar_ui(ui: &mut egui::Ui, view: &MiniBarView<'_>) -> Option<MiniBarAction> {
    ui.set_opacity(f32::from(view.opacity_percent) / 100.0);
    let entries = minibar_entries(view.items, view.snapshot, view.todos_pending);
    let available = (ui.available_width() - 16.0).max(1.0);
    let font_size = fit_font_size(ui, &entries, view.font_size, available);
    let width = minibar_width_pts(entries.len()).min(ui.available_width());
    let font = egui::FontId::proportional(font_size);
    let fallback = theme::bubble_palette(ui.visuals().dark_mode).title;
    // 胶囊底：不透明深色 / 浅色圆角条 + 顶缘高光，作为悬浮与任务栏覆盖的统一容器。
    let dark = ui.visuals().dark_mode;
    let bar_rect =
        egui::Rect::from_min_size(ui.cursor().min, egui::vec2(width, MINIBAR_HEIGHT_PTS));
    let bar_fill = if dark {
        egui::Color32::from_rgb(32, 32, 36)
    } else {
        egui::Color32::from_rgb(244, 245, 247)
    };
    let bar_stroke = if dark {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 20)
    } else {
        egui::Color32::from_rgb(220, 223, 230)
    };
    ui.painter().rect_filled(
        bar_rect,
        egui::CornerRadius::same(theme::radius::MINIBAR as u8),
        bar_fill,
    );
    ui.painter().rect_stroke(
        bar_rect.shrink(0.5),
        egui::CornerRadius::same(theme::radius::MINIBAR as u8),
        egui::Stroke::new(1.0_f32, bar_stroke),
        egui::StrokeKind::Inside,
    );
    if dark {
        ui.painter().rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(bar_rect.left() + 18.0, bar_rect.top() + 0.5),
                egui::pos2(bar_rect.right() - 18.0, bar_rect.top() + 1.5),
            ),
            egui::CornerRadius::ZERO,
            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 18),
        );
    }
    let response = egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_min_width((width - 16.0).max(1.0));
            ui.set_max_width((width - 16.0).max(1.0));
            ui.horizontal_centered(|ui| {
                if entries.is_empty() {
                    let color = minibar_text_color(
                        MiniBarItem::Cpu,
                        view.item_colors,
                        view.auto_color,
                        view.tone,
                        fallback,
                    );
                    ui.add(egui::Label::new(
                        RichText::new(t("minibar.no_items"))
                            .font(font.clone())
                            .color(color),
                    ));
                }
                for entry in &entries {
                    let color = minibar_text_color(
                        entry.item,
                        view.item_colors,
                        view.auto_color,
                        view.tone,
                        fallback,
                    );
                    ui.add(egui::Label::new(
                        RichText::new(&entry.label).font(font.clone()).color(color),
                    ));
                    ui.add(egui::Label::new(
                        RichText::new(&entry.value).font(font.clone()).color(color),
                    ));
                }
            });
        })
        .response;
    let response = response.interact(egui::Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked().then_some(MiniBarAction::OpenPreview)
}

/// 按可用宽度选字号：从基准字号逐级下调，直到内容放得下或降到最小字号。
fn fit_font_size(ui: &egui::Ui, entries: &[MiniBarEntry], base: f32, available: f32) -> f32 {
    let gap = ui.spacing().item_spacing.x;
    let mut size = base;
    while size > MINIBAR_FONT_SIZE_MIN {
        let font = egui::FontId::proportional(size);
        let mut need = 0.0;
        for entry in entries {
            need += text_width(ui, &entry.label, &font) + text_width(ui, &entry.value, &font) + gap;
        }
        if !entries.is_empty() {
            need -= gap;
        }
        if need <= available {
            break;
        }
        size -= 0.5;
    }
    size
}

/// 单行文字宽度测量，供字号自适应使用。
fn text_width(ui: &egui::Ui, text: &str, font: &egui::FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE)
        .size()
        .x
}

/// viewport 回调与根窗口共享的状态。
struct MiniBarShared {
    /// 迷你条被点击：置位后由根窗口处理成一次预览切换。
    preview_requested: AtomicBool,
    /// 唤醒隐藏的根窗口（`UiWindow::poke` + egui 重绘请求）。
    wake_root: Arc<dyn Fn() + Send + Sync>,
    /// 平台层窗口补丁（置顶/嵌入、无激活、物理像素定位）。
    window: MiniBarWindow,
    /// 当前期望放置；根窗口每帧更新，回调按最新值摆放。
    placement: Mutex<MiniBarPlacement>,
    /// 悬浮回退位置（屏幕坐标）；嵌入失败时立即改用。
    floating: Mutex<RectPx>,
    /// 运行时嵌入失败原因（一次性上报给根窗口）。
    embed_failure: AtomicU8,
    /// 是否已请求显示窗口；隐藏创建、首帧绘制后才可见，避免白屏闪烁。
    revealed: AtomicBool,
    /// 当前已安装的字族；字体设置变化时重新 `set_fonts`。
    applied_font: Mutex<Option<String>>,
    /// 首次进入迷你条 viewport 时保存的原始背景色，退出该帧时恢复，避免污染其他窗口。
    saved_visuals: Mutex<Option<(egui::Color32, egui::Color32, egui::Color32)>>,
}

impl MiniBarShared {
    fn new(
        wake_root: Arc<dyn Fn() + Send + Sync>,
        title: &str,
        placement: MiniBarPlacement,
        floating: RectPx,
    ) -> Self {
        Self {
            preview_requested: AtomicBool::new(false),
            wake_root,
            window: MiniBarWindow::new(title),
            placement: Mutex::new(placement),
            floating: Mutex::new(floating),
            embed_failure: AtomicU8::new(0),
            revealed: AtomicBool::new(false),
            applied_font: Mutex::new(None),
            saved_visuals: Mutex::new(None),
        }
    }

    /// 安装当前字族；字体设置变化时重新生效。
    fn ensure_font(&self, ctx: &egui::Context, font_family: &str) {
        let mut applied = lock_or_recover(&self.applied_font);
        if applied.as_deref() != Some(font_family) {
            theme::install_minibar_fonts(ctx, font_family);
            *applied = Some(font_family.to_owned());
        }
    }

    /// 把背景设为透明并返回首帧保存的原始值；只在首次保存，之后复用。
    fn apply_transparent_style(
        &self,
        ctx: &egui::Context,
    ) -> (egui::Color32, egui::Color32, egui::Color32) {
        let mut saved = lock_or_recover(&self.saved_visuals);
        let (panel, window, extreme) = *saved.get_or_insert_with(|| {
            let style = ctx.style();
            (
                style.visuals.panel_fill,
                style.visuals.window_fill,
                style.visuals.extreme_bg_color,
            )
        });
        ctx.style_mut(|style| {
            style.visuals.panel_fill = egui::Color32::TRANSPARENT;
            style.visuals.window_fill = egui::Color32::TRANSPARENT;
            style.visuals.extreme_bg_color = egui::Color32::TRANSPARENT;
        });
        (panel, window, extreme)
    }

    /// 恢复进入迷你条 viewport 前的背景色。
    fn restore_style(
        &self,
        ctx: &egui::Context,
        saved: (egui::Color32, egui::Color32, egui::Color32),
    ) {
        ctx.style_mut(|style| {
            style.visuals.panel_fill = saved.0;
            style.visuals.window_fill = saved.1;
            style.visuals.extreme_bg_color = saved.2;
        });
    }

    fn request_preview(&self) {
        self.preview_requested.store(true, Ordering::SeqCst);
        (self.wake_root)();
    }

    fn placement(&self) -> MiniBarPlacement {
        *lock_or_recover(&self.placement)
    }

    fn set_placement(&self, placement: MiniBarPlacement) {
        *lock_or_recover(&self.placement) = placement;
    }

    fn floating(&self) -> RectPx {
        *lock_or_recover(&self.floating)
    }

    fn set_floating(&self, rect: RectPx) {
        *lock_or_recover(&self.floating) = rect;
    }

    fn note_embed_failure(&self, reason: EmbedFallback) {
        let _ = self.embed_failure.compare_exchange(
            0,
            reason.as_u8(),
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }

    fn take_embed_failure(&self) -> Option<EmbedFallback> {
        EmbedFallback::from_u8(self.embed_failure.swap(0, Ordering::SeqCst))
    }
}

/// 互斥量中毒时仍取出内部值：迷你条状态是纯几何，无需因一次 panic 失效。
fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// viewport 布局标识：显示项、放置模式与 DPI 缩放变化时重建窗口。
///
/// 矩形本身不参与比较：任务栏上开始按钮移动只改宽高/位置，交给平台层
/// 直接 `SetWindowPos` 调整，避免窗口闪一下。
#[derive(Debug, Clone, PartialEq, Eq)]
enum MiniBarLayoutKey {
    Floating,
    Embedded(isize),
}

/// 迷你条 viewport 的生命周期与点击唤醒。
pub struct MiniBar {
    wake_root: Arc<dyn Fn() + Send + Sync>,
    shared: Option<Arc<MiniBarShared>>,
    viewport: Option<egui::ViewportId>,
    /// 当前 viewport 对应的布局；显示项、模式或缩放变化时换新 viewport。
    layout: Option<(Vec<MiniBarItem>, MiniBarLayoutKey, i32)>,
    next_serial: u64,
    /// 运行时嵌入失败：本会话不再尝试（应用可清空以重试）。
    embed_failure: Option<EmbedFallback>,
    /// 待上报给应用的回退事件。
    pending_failure: Option<EmbedFallback>,
}

impl MiniBar {
    /// `wake_root` 由应用提供：隐藏根窗口收不到重绘，点击后需要 poke 一帧。
    pub fn new(wake_root: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            wake_root,
            shared: None,
            viewport: None,
            layout: None,
            next_serial: 0,
            embed_failure: None,
            pending_failure: None,
        }
    }

    /// 取出一次点击请求（edge-triggered）。
    pub fn take_preview_request(&self) -> bool {
        self.shared
            .as_ref()
            .is_some_and(|shared| shared.preview_requested.swap(false, Ordering::SeqCst))
    }

    /// 取出一次运行时嵌入失败（edge-triggered）；取出后本会话仍保持回退。
    pub fn take_embed_fallback(&mut self) -> Option<EmbedFallback> {
        self.collect_embed_failure();
        self.pending_failure.take()
    }

    /// 用户重新打开「嵌入任务栏」时清除本会话的回退状态，允许重试。
    pub fn reset_embed_fallback(&mut self) {
        self.embed_failure = None;
        self.pending_failure = None;
    }

    /// 根 viewport 每帧调用：按设置显示/隐藏迷你条并登记 deferred viewport。
    ///
    /// 返回「请求了嵌入但本轮没用上」的原因（设置页提示用）；嵌入成功或
    /// 未请求嵌入时为 `None`。显示项/模式/DPI 变化时换新 viewport（旧窗口
    /// 先隐藏），与预览面板「每次打开用新 id」的经验一致。
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        view: MiniBarContext<'_>,
    ) -> Option<EmbedFallback> {
        self.collect_embed_failure();
        if !view.settings.enabled {
            self.close(ctx);
            return None;
        }
        let scale = valid_scale(view.scale);
        let width_pts = minibar_width_pts(view.settings.items.len());
        let floating = minibar_rect(view.work, scale, width_pts);
        // 运行时失败后本会话不再尝试嵌入；应用也应停止请求。
        let embed_requested = view.embed_requested && self.embed_failure.is_none();
        let plan = EmbedPlan {
            side: view.settings.taskbar_position,
            suppress: view.suppress,
        };
        let (placement, failure) = plan_placement(
            floating,
            embed_requested,
            view.embed_supported,
            view.taskbar,
            scale,
            width_pts,
            plan,
        );
        // Hidden 是暂时收起（任务栏缩回/全屏应用），沿用上一布局 key，
        // 避免每次隐藏/恢复都重建窗口（ADR-0003 要求廉价 hide/show）。
        let layout_key = match placement {
            MiniBarPlacement::Floating(_) => MiniBarLayoutKey::Floating,
            MiniBarPlacement::Embedded { taskbar, .. } => MiniBarLayoutKey::Embedded(taskbar),
            MiniBarPlacement::Hidden => self
                .layout
                .as_ref()
                .map(|(_, key, _)| key.clone())
                .unwrap_or(MiniBarLayoutKey::Floating),
        };
        let layout = (
            view.settings.items.clone(),
            layout_key,
            (scale * 100.0).round() as i32,
        );
        let recreate = self.viewport.is_none() || self.layout.as_ref() != Some(&layout);
        let mut created = false;
        if recreate {
            self.close(ctx);
            self.next_serial = self.next_serial.wrapping_add(1);
            self.viewport = Some(egui::ViewportId::from_hash_of((
                "bubble-tool-minibar",
                self.next_serial,
            )));
            self.layout = Some(layout);
            let title = window_title(self.next_serial);
            self.shared = Some(Arc::new(MiniBarShared::new(
                self.wake_root.clone(),
                &title,
                placement,
                floating,
            )));
            created = true;
        } else if let Some(shared) = &self.shared {
            // 同一窗口内更新落点/尺寸：平台层每秒按最新值摆放。
            shared.set_placement(placement);
            shared.set_floating(floating);
        }
        let (Some(viewport), Some(shared)) = (self.viewport, self.shared.clone()) else {
            return failure;
        };
        let builder = if created {
            // Embedded 的 rect 已是屏幕坐标；Hidden 没有可用几何，先按悬浮尺寸创建。
            let rect = match placement {
                MiniBarPlacement::Floating(rect) | MiniBarPlacement::Embedded { rect, .. } => rect,
                MiniBarPlacement::Hidden => floating,
            };
            let mut builder = egui::ViewportBuilder::default()
                .with_title(window_title(self.next_serial))
                .with_inner_size([rect.width as f32 / scale, rect.height as f32 / scale])
                .with_position(egui::pos2(rect.x as f32 / scale, rect.y as f32 / scale))
                .with_decorations(false)
                .with_resizable(false)
                .with_taskbar(false)
                // 纯文字：窗口背景透明，只绘制文字。
                .with_transparent(true)
                // 不抢焦点：创建时不激活；平台层再补 `WS_EX_NOACTIVATE`。
                .with_active(false)
                // 隐藏创建：Windows 会在首帧呈现前用默认白刷擦窗口，直接可见会白闪。
                .with_visible(false);
            if matches!(placement, MiniBarPlacement::Floating(_))
                || matches!(placement, MiniBarPlacement::Embedded { .. })
            {
                // 覆盖层与悬浮条都置顶：覆盖层要压在任务栏 XAML 内容之上。
                builder = builder.with_always_on_top();
            }
            builder
        } else {
            // 已存在的窗口不重复下发位置/尺寸：交给平台层 `SetWindowPos` 调整。
            egui::ViewportBuilder::default()
        };
        let settings = view.settings.clone();
        ctx.request_repaint_of(viewport);
        ctx.show_viewport_deferred(viewport, builder, move |ctx, class| {
            minibar_window(ctx, class, &shared, &settings);
        });
        failure
    }

    /// 把回调里记录的运行时失败并入本会话状态。
    fn collect_embed_failure(&mut self) {
        let Some(shared) = &self.shared else {
            return;
        };
        if let Some(reason) = shared.take_embed_failure() {
            if self.embed_failure.is_none() {
                self.embed_failure = Some(reason);
            }
            if self.pending_failure.is_none() {
                self.pending_failure = Some(reason);
            }
        }
    }

    /// 隐藏并释放当前 viewport；下次启用重新分配 id。
    fn close(&mut self, ctx: &egui::Context) {
        if let Some(shared) = self.shared.take() {
            if let Some(reason) = shared.take_embed_failure() {
                self.embed_failure.get_or_insert(reason);
                self.pending_failure.get_or_insert(reason);
            }
        }
        if let Some(viewport) = self.viewport.take() {
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Visible(false));
        }
        self.layout = None;
    }
}

/// deferred viewport 回调：绘制迷你条，并每秒重绘保持数据新鲜。
fn minibar_window(
    ctx: &egui::Context,
    class: ViewportClass,
    shared: &MiniBarShared,
    settings: &MiniBarSettings,
) {
    if !matches!(class, ViewportClass::Deferred) {
        tracing::warn!("当前后端不支持 deferred viewport，迷你条无法独立显示");
        return;
    }
    // 隐藏创建；首帧绘制并被 eframe 提交后才显示，避免系统白刷擦出白屏。
    if !shared.revealed.swap(true, Ordering::Relaxed) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    }
    shared.ensure_font(ctx, &settings.minibar_font_family);
    // 透明背景只在本 viewport 这一帧生效，退出即恢复，避免污染根窗口与其他弹窗。
    let saved_visuals = shared.apply_transparent_style(ctx);
    let now = Instant::now();
    let snapshot = shared_store().snapshot(now);
    let todos_pending = shared_store().todos_pending();
    let placement = shared.placement();
    let embedded = matches!(placement, MiniBarPlacement::Embedded { .. });
    let tone = placement_tone(embedded, system_theme_tone(), taskbar_tone());
    let mut action = None;
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            action = minibar_ui(
                ui,
                &MiniBarView {
                    snapshot: snapshot.as_ref(),
                    items: &settings.items,
                    todos_pending,
                    font_size: live_font_size(ctx, settings.minibar_font_size),
                    tone,
                    opacity_percent: settings.minibar_opacity_percent,
                    auto_color: settings.minibar_auto_color,
                    item_colors: &settings.minibar_item_colors,
                },
            );
        });
    if let AttachOutcome::EmbedFailed(reason) = shared.window.attach(&placement) {
        shared.note_embed_failure(reason);
        // 立即回退悬浮：改用共享的悬浮矩形重新摆放，根窗口下一帧同步设置页提示。
        let floating = MiniBarPlacement::Floating(shared.floating());
        shared.set_placement(floating);
        let _ = shared.window.attach(&floating);
    }
    if action == Some(MiniBarAction::OpenPreview) {
        shared.request_preview();
    }
    shared.restore_style(ctx, saved_visuals);
    // 迷你条按设置频率重绘：共享快照由采样线程按同一间隔刷新。
    ctx.request_repaint_after(settings.refresh_interval());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plugins::manifest::PluginCategory;
    use crate::core::sources::status_card::{StatusItem, StatusTone};
    use crate::ui::settings::widgets;
    use std::collections::BTreeMap;

    fn work() -> WorkAreaPx {
        WorkAreaPx {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
            taskbar: 0,
        }
    }

    fn row(label_key: &'static str, value: &str) -> StatusItem {
        StatusItem {
            label: t(label_key).to_owned(),
            value: value.to_owned(),
        }
    }

    fn performance_card() -> StatusCard {
        StatusCard {
            id: "performance".to_owned(),
            title: t("status.card.performance.title").to_owned(),
            items: vec![
                row("status.card.cpu", "23%"),
                row("status.card.memory", "8.0 GB / 16.0 GB（50%）"),
                row("status.card.disk", "100.0 GB 可用（20%）"),
                row("status.card.network", "↓ 1.5 MB/s  ↑ 300.0 KB/s"),
            ],
            tone: StatusTone::Neutral,
            services: Vec::new(),
            builds: Vec::new(),
            link: None,
            category: None,
            refreshed_at_unix: None,
        }
    }

    fn battery_card(level: &str) -> StatusCard {
        StatusCard {
            id: "battery".to_owned(),
            title: t("status.card.battery.title").to_owned(),
            items: vec![
                row("status.card.battery.level", level),
                row("status.card.battery.state", "使用电池"),
            ],
            tone: StatusTone::Neutral,
            services: Vec::new(),
            builds: Vec::new(),
            link: None,
            category: None,
            refreshed_at_unix: None,
        }
    }

    fn weather_card(id: &str, condition: &str, temperature: &str) -> StatusCard {
        StatusCard {
            id: id.to_owned(),
            title: "天气 · Open-Meteo".to_owned(),
            items: vec![
                text_item("位置", "杭州"),
                text_item("天气", condition),
                text_item("温度", temperature),
                text_item("今日", "21.0 ~ 30.0 °C"),
            ],
            tone: StatusTone::Neutral,
            services: Vec::new(),
            builds: Vec::new(),
            link: None,
            category: Some(PluginCategory::Weather),
            refreshed_at_unix: None,
        }
    }

    fn ai_card(id: &str, balance: &str) -> StatusCard {
        StatusCard {
            id: id.to_owned(),
            title: "DeepSeek 余额".to_owned(),
            items: vec![text_item("余额", balance), text_item("告警阈值", "10 CNY")],
            tone: StatusTone::Neutral,
            services: Vec::new(),
            builds: Vec::new(),
            link: None,
            category: Some(PluginCategory::AiBalance),
            refreshed_at_unix: None,
        }
    }

    fn nacos_card(online: &str, degraded: Option<&str>) -> StatusCard {
        let mut items = vec![text_item("在线实例", online), text_item("服务", "5")];
        if let Some(degraded) = degraded {
            items.push(text_item("采集异常", degraded));
        }
        StatusCard {
            id: NACOS_CARD_ID.to_owned(),
            title: "Nacos".to_owned(),
            items,
            services: Vec::new(),
            builds: Vec::new(),
            link: None,
            tone: if degraded.is_some() {
                StatusTone::Warning
            } else {
                StatusTone::Good
            },
            category: Some(PluginCategory::Middleware),
            refreshed_at_unix: None,
        }
    }

    fn jenkins_card(failures: &str) -> StatusCard {
        StatusCard {
            id: JENKINS_CARD_ID.to_owned(),
            title: "Jenkins".to_owned(),
            items: vec![
                text_item("Job", "12"),
                text_item("构建中", "1"),
                text_item("失败", failures),
                text_item("最近结果", "api #42 成功"),
            ],
            tone: StatusTone::Neutral,
            services: Vec::new(),
            builds: Vec::new(),
            link: None,
            category: Some(PluginCategory::Middleware),
            refreshed_at_unix: None,
        }
    }

    fn text_item(label: &str, value: &str) -> StatusItem {
        StatusItem {
            label: label.to_owned(),
            value: value.to_owned(),
        }
    }

    fn snapshot(cards: Vec<StatusCard>) -> StatusSnapshot {
        StatusSnapshot {
            cards,
            captured_at: Instant::now(),
        }
    }

    fn settings(enabled: bool, embed: bool, items: Vec<MiniBarItem>) -> MiniBarSettings {
        MiniBarSettings {
            enabled,
            embed_in_taskbar: embed,
            taskbar_position: crate::core::config::TaskbarPosition::Right,
            items,
            ..MiniBarSettings::default()
        }
    }

    fn context<'a>(
        settings: &'a MiniBarSettings,
        slot: Option<&'a TaskbarSlot>,
    ) -> MiniBarContext<'a> {
        MiniBarContext {
            settings,
            work: work(),
            scale: 1.0,
            taskbar: slot,
            embed_supported: true,
            embed_requested: settings.embed_in_taskbar,
            suppress: false,
        }
    }

    fn taskbar_slot() -> TaskbarSlot {
        TaskbarSlot {
            taskbar: 99,
            origin: (0, 1392),
            width: 2560,
            height: 48,
            widgets_right: Some(158),
            start_left: Some(818),
            visible: true,
        }
    }

    #[test]
    fn entries_follow_the_configured_order_and_snapshot_values() {
        let cards = snapshot(vec![performance_card(), battery_card("85%")]);
        let items = [
            MiniBarItem::Battery,
            MiniBarItem::Cpu,
            MiniBarItem::Network,
            MiniBarItem::Memory,
        ];
        let entries = minibar_entries(&items, Some(&cards), None);
        let order: Vec<MiniBarItem> = entries.iter().map(|entry| entry.item).collect();
        assert_eq!(
            order,
            vec![
                MiniBarItem::Battery,
                MiniBarItem::Cpu,
                MiniBarItem::Network,
                MiniBarItem::Memory
            ],
            "显示项必须按配置顺序排布"
        );
        let value = |item: MiniBarItem| {
            entries
                .iter()
                .find(|entry| entry.item == item)
                .map(|entry| entry.value.clone())
                .unwrap()
        };
        assert_eq!(value(MiniBarItem::Battery), "85%");
        assert_eq!(value(MiniBarItem::Cpu), "23%");
        assert_eq!(value(MiniBarItem::Network), "↓ 1.5 MB/s  ↑ 300.0 KB/s");
        assert_eq!(value(MiniBarItem::Memory), "50%");
        assert_eq!(
            entries[1].label,
            t("status.card.cpu"),
            "标签复用状态卡片文案"
        );
    }

    #[test]
    fn entries_show_placeholders_without_a_fresh_snapshot() {
        let entries = minibar_entries(&MiniBarItem::ALL, None, None);
        assert_eq!(entries.len(), MiniBarItem::ALL.len());
        for entry in &entries {
            assert_eq!(
                entry.value,
                t("status.card.value.unavailable"),
                "{:?} 在快照缺失时应显示占位",
                entry.item
            );
        }
    }

    #[test]
    fn entries_show_placeholders_when_cards_or_values_are_missing() {
        let cards = snapshot(vec![battery_card("42%")]);
        let entries = minibar_entries(&MiniBarItem::ALL, Some(&cards), None);
        let value = |item: MiniBarItem| {
            entries
                .iter()
                .find(|entry| entry.item == item)
                .map(|entry| entry.value.clone())
                .unwrap()
        };
        assert_eq!(value(MiniBarItem::Battery), "42%");
        for item in [
            MiniBarItem::Cpu,
            MiniBarItem::Memory,
            MiniBarItem::Network,
            MiniBarItem::Weather,
            MiniBarItem::AiBalance,
            MiniBarItem::Todos,
            MiniBarItem::Nacos,
            MiniBarItem::Jenkins,
        ] {
            assert_eq!(value(item), t("status.card.value.unavailable"));
        }

        // 卡片存在但该行缺失或为空白时同样显示占位。
        let mut performance = performance_card();
        performance
            .items
            .retain(|row| row.label != t("status.card.network"));
        performance.items[0].value = "   ".to_owned();
        let cards = snapshot(vec![performance]);
        let entries = minibar_entries(&MiniBarItem::ALL, Some(&cards), None);
        let value = |item: MiniBarItem| {
            entries
                .iter()
                .find(|entry| entry.item == item)
                .map(|entry| entry.value.clone())
                .unwrap()
        };
        assert_eq!(value(MiniBarItem::Cpu), t("status.card.value.unavailable"));
        assert_eq!(
            value(MiniBarItem::Network),
            t("status.card.value.unavailable")
        );
    }

    #[test]
    fn plugin_entries_map_shared_cards_and_todo_count() {
        let cards = snapshot(vec![
            performance_card(),
            battery_card("85%"),
            weather_card("official.weather-open-meteo", "WMO 2", "27.3 °C"),
            ai_card("ai.deepseek-balance", "110.00 CNY"),
            nacos_card("23/25", None),
            jenkins_card("2"),
        ]);
        let items = [
            MiniBarItem::Weather,
            MiniBarItem::AiBalance,
            MiniBarItem::Todos,
            MiniBarItem::Nacos,
            MiniBarItem::Jenkins,
        ];
        let entries = minibar_entries(&items, Some(&cards), Some(3));
        let value = |item: MiniBarItem| {
            entries
                .iter()
                .find(|entry| entry.item == item)
                .map(|entry| entry.value.clone())
                .unwrap()
        };
        assert_eq!(value(MiniBarItem::Weather), "WMO 2 · 27.3 °C");
        assert_eq!(value(MiniBarItem::AiBalance), "110.00 CNY");
        assert_eq!(value(MiniBarItem::Todos), "3");
        assert_eq!(value(MiniBarItem::Nacos), "异常 2", "23/25 → 异常 2");
        assert_eq!(value(MiniBarItem::Jenkins), "失败 2");
        assert_eq!(
            entries[2].label,
            t("minibar.item.todos"),
            "设置页与迷你条共用文案"
        );
    }

    #[test]
    fn plugin_entries_prefer_the_first_card_and_flag_nacos_degradation() {
        let cards = snapshot(vec![
            weather_card("official.weather-open-meteo", "WMO 2", "27.3 °C"),
            weather_card("official.weather-qweather", "晴", "30 °C"),
            ai_card("ai.deepseek-balance", "110.00 CNY"),
            ai_card("ai.openai-usage", "$12.34"),
            nacos_card("23/25", Some("2 个服务")),
        ]);
        let items = [
            MiniBarItem::Weather,
            MiniBarItem::AiBalance,
            MiniBarItem::Nacos,
        ];
        let entries = minibar_entries(&items, Some(&cards), None);
        let value = |item: MiniBarItem| {
            entries
                .iter()
                .find(|entry| entry.item == item)
                .map(|entry| entry.value.clone())
                .unwrap()
        };
        assert_eq!(
            value(MiniBarItem::Weather),
            "WMO 2 · 27.3 °C",
            "多个天气包同时启用时取快照首个"
        );
        assert_eq!(value(MiniBarItem::AiBalance), "110.00 CNY");
        assert_eq!(
            value(MiniBarItem::Nacos),
            "采集异常",
            "有采集异常行时优先提示"
        );
    }

    #[test]
    fn plugin_entries_show_placeholders_for_empty_or_non_matching_cards() {
        // 非官方 id（用户自建插件）不参与映射。
        let mut weather = weather_card("demo.weather", "WMO 2", "27.3 °C");
        weather.items[1].value.clear();
        weather.items[2].value = "  ".to_owned();
        let mut ai = ai_card("demo.ai", "9.99");
        ai.items.clear();
        let mut nacos = nacos_card("", None);
        nacos.items[0].value.clear();
        let mut jenkins = jenkins_card("2");
        jenkins.items[2].value.clear();
        let cards = snapshot(vec![weather, ai, nacos, jenkins]);
        let items = [
            MiniBarItem::Weather,
            MiniBarItem::AiBalance,
            MiniBarItem::Nacos,
            MiniBarItem::Jenkins,
        ];
        let entries = minibar_entries(&items, Some(&cards), Some(0));
        let value = |item: MiniBarItem| {
            entries
                .iter()
                .find(|entry| entry.item == item)
                .map(|entry| entry.value.clone())
                .unwrap()
        };
        for item in [
            MiniBarItem::Weather,
            MiniBarItem::AiBalance,
            MiniBarItem::Nacos,
            MiniBarItem::Jenkins,
        ] {
            assert_eq!(
                value(item),
                t("status.card.value.unavailable"),
                "{item:?} 无有效数据时应显示占位"
            );
        }

        // 待办 0 是有效计数，不能显示占位。
        let entries = minibar_entries(&[MiniBarItem::Todos], None, Some(0));
        assert_eq!(entries[0].value, "0");
    }

    #[test]
    fn plugin_entries_follow_snapshot_updates_without_extra_polling() {
        let items = [MiniBarItem::Weather, MiniBarItem::Jenkins];
        let first = snapshot(vec![
            weather_card("official.weather-open-meteo", "WMO 2", "27.3 °C"),
            jenkins_card("0"),
        ]);
        let second = snapshot(vec![
            weather_card("official.weather-open-meteo", "WMO 61", "25.0 °C"),
            jenkins_card("3"),
        ]);
        let value = |entries: &[MiniBarEntry], item: MiniBarItem| {
            entries
                .iter()
                .find(|entry| entry.item == item)
                .map(|entry| entry.value.clone())
                .unwrap()
        };
        let before = minibar_entries(&items, Some(&first), None);
        assert_eq!(value(&before, MiniBarItem::Weather), "WMO 2 · 27.3 °C");
        assert_eq!(value(&before, MiniBarItem::Jenkins), "失败 0");
        let after = minibar_entries(&items, Some(&second), None);
        assert_eq!(
            value(&after, MiniBarItem::Weather),
            "WMO 61 · 25.0 °C",
            "共享快照更新后下一帧直接反映新值"
        );
        assert_eq!(value(&after, MiniBarItem::Jenkins), "失败 3");
    }

    #[test]
    fn empty_item_list_produces_no_entries() {
        let cards = snapshot(vec![performance_card()]);
        assert!(minibar_entries(&[], Some(&cards), None).is_empty());
    }

    #[test]
    fn width_grows_with_items_and_the_bar_sits_above_the_work_area_bottom() {
        assert_eq!(minibar_width_pts(0), MINIBAR_MIN_WIDTH_PTS);
        assert!(
            minibar_width_pts(4) > minibar_width_pts(1),
            "显示项越多越宽"
        );

        let rect = minibar_rect(work(), 1.0, minibar_width_pts(4));
        assert_eq!(rect.height, MINIBAR_HEIGHT_PTS as i32);
        assert_eq!(
            rect.bottom(),
            work().bottom - 8,
            "贴工作区底边（任务栏上方）"
        );
        assert_eq!(
            rect.x + rect.width / 2,
            (work().left + work().right) / 2,
            "水平居中"
        );
    }

    #[test]
    fn rect_scales_with_dpi_and_clamps_to_the_work_area() {
        let scaled = minibar_rect(work(), 1.5, 200.0);
        assert_eq!(scaled.width, 300);
        assert_eq!(scaled.height, 45);
        assert_eq!(scaled.bottom(), work().bottom - 12, "间距同样按 DPI 缩放");

        let clamped = minibar_rect(work(), 1.0, 100_000.0);
        assert_eq!(clamped.width, 1920 - 16, "宽度不超过工作区（含两侧间距）");
        assert_eq!(clamped.x, work().left + 8);
    }

    #[test]
    fn tone_maps_dark_and_light_to_white_and_black_for_all_text() {
        assert_eq!(tone_text_color(TaskbarTone::Dark), egui::Color32::WHITE);
        assert_eq!(tone_text_color(TaskbarTone::Light), egui::Color32::BLACK);
    }

    #[test]
    fn text_color_prefers_manual_over_auto_tone_and_fallback() {
        let item = MiniBarItem::Cpu;
        let manual = BTreeMap::from([("cpu".to_owned(), "#ff8800".to_owned())]);
        assert_eq!(
            minibar_text_color(
                item,
                &manual,
                true,
                TaskbarTone::Dark,
                egui::Color32::YELLOW
            ),
            egui::Color32::from_rgb(255, 136, 0),
            "手动颜色优先于自动反色"
        );
        assert_eq!(
            minibar_text_color(
                item,
                &BTreeMap::new(),
                true,
                TaskbarTone::Dark,
                egui::Color32::YELLOW
            ),
            egui::Color32::WHITE,
            "未配置手动色时按自动反色"
        );
        assert_eq!(
            minibar_text_color(
                item,
                &BTreeMap::new(),
                false,
                TaskbarTone::Dark,
                egui::Color32::YELLOW
            ),
            egui::Color32::YELLOW,
            "关闭自动反色时退回默认文字色"
        );
        let invalid = BTreeMap::from([("cpu".to_owned(), "not-a-color".to_owned())]);
        assert_eq!(
            minibar_text_color(
                item,
                &invalid,
                true,
                TaskbarTone::Light,
                egui::Color32::YELLOW
            ),
            egui::Color32::BLACK,
            "非法手动色按未配置处理"
        );
    }

    #[test]
    fn font_size_shrinks_for_long_content_but_never_below_min() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let entries = vec![
            MiniBarEntry {
                item: MiniBarItem::Cpu,
                label: "处理器".to_owned(),
                value: "100%".to_owned(),
            },
            MiniBarEntry {
                item: MiniBarItem::Memory,
                label: "内存".to_owned(),
                value: "15.9 GB / 16.0 GB（99%）".to_owned(),
            },
            MiniBarEntry {
                item: MiniBarItem::Network,
                label: "网络".to_owned(),
                value: "↓ 999.9 MB/s  ↑ 999.9 MB/s".to_owned(),
            },
        ];
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1920.0, 1080.0),
            )),
            ..Default::default()
        };
        let mut fitted_wide = 0.0;
        let mut fitted_narrow = 0.0;
        let mut fitted_tiny = 0.0;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                widgets::apply_style(ui, &widgets::palette(ui));
                fitted_wide = fit_font_size(ui, &entries, 12.0, 800.0);
                fitted_narrow = fit_font_size(ui, &entries, 12.0, 260.0);
                fitted_tiny = fit_font_size(ui, &entries, 12.0, 40.0);
            });
        });
        assert_eq!(fitted_wide, 12.0, "宽度充足时保持基准字号");
        assert!(
            fitted_narrow < 12.0,
            "宽度不足时应下调字号，实际 {fitted_narrow}"
        );
        assert!(
            fitted_tiny >= MINIBAR_FONT_SIZE_MIN,
            "极窄时也不低于最小字号 {MINIBAR_FONT_SIZE_MIN}，实际 {fitted_tiny}"
        );
    }

    #[test]
    fn placement_tone_uses_system_theme_for_floating_and_taskbar_for_embedded() {
        assert_eq!(
            placement_tone(false, TaskbarTone::Dark, TaskbarTone::Light),
            TaskbarTone::Dark,
            "悬浮模式按系统主题反色"
        );
        assert_eq!(
            placement_tone(true, TaskbarTone::Dark, TaskbarTone::Light),
            TaskbarTone::Light,
            "任务栏覆盖按任务栏明暗反色"
        );
    }

    #[test]
    fn minibar_draws_rounded_pill_background() {
        fn has_fill(shape: &egui::epaint::Shape, fill: egui::Color32) -> bool {
            match shape {
                egui::epaint::Shape::Rect(rect) => rect.fill == fill && rect.corner_radius.nw > 0,
                egui::epaint::Shape::Vec(list) => list.iter().any(|shape| has_fill(shape, fill)),
                _ => false,
            }
        }
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        ctx.set_visuals(egui::Visuals::dark());
        let items = vec![MiniBarItem::Cpu];
        let view = MiniBarView {
            snapshot: None,
            items: &items,
            todos_pending: None,
            font_size: crate::core::config::MINIBAR_FONT_SIZE_DEFAULT,
            tone: TaskbarTone::Dark,
            opacity_percent: 100,
            auto_color: true,
            item_colors: &BTreeMap::new(),
        };
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(480.0, MINIBAR_HEIGHT_PTS),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = minibar_ui(ui, &view);
                });
            },
        );
        let pill = egui::Color32::from_rgb(32, 32, 36);
        assert!(
            output
                .shapes
                .iter()
                .any(|clipped| has_fill(&clipped.shape, pill)),
            "迷你条应绘制深色圆角胶囊底"
        );
    }

    #[test]
    fn minibar_ui_renders_headlessly_for_every_state() {
        let cards = snapshot(vec![
            performance_card(),
            battery_card("85%"),
            weather_card(WEATHER_CARD_PREFIX, "WMO 2", "27.3 °C"),
            ai_card(AI_CARD_PREFIX, "110.00 CNY"),
            nacos_card("23/25", Some("2 个服务")),
            jenkins_card("2"),
        ]);
        let states: Vec<(Vec<MiniBarItem>, Option<&StatusSnapshot>, Option<usize>)> = vec![
            (MiniBarItem::ALL.to_vec(), Some(&cards), Some(3)),
            (MiniBarItem::ALL.to_vec(), None, None),
            (vec![MiniBarItem::Battery], Some(&cards), Some(0)),
            (Vec::new(), Some(&cards), None),
        ];
        for (items, snapshot, todos_pending) in states {
            let ctx = egui::Context::default();
            let view = MiniBarView {
                snapshot,
                items: &items,
                todos_pending,
                font_size: crate::core::config::MINIBAR_FONT_SIZE_DEFAULT,
                tone: TaskbarTone::Dark,
                opacity_percent: 100,
                auto_color: true,
                item_colors: &BTreeMap::new(),
            };
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let action = minibar_ui(ui, &view);
                    assert!(action.is_none(), "首帧不应触发动作");
                });
            });
        }
    }

    #[test]
    fn live_font_size_prefers_the_drag_draft_over_committed_value() {
        let ctx = egui::Context::default();
        assert_eq!(live_font_size(&ctx, 12.0), 12.0, "无草稿时使用已落盘值");
        ctx.data_mut(|data| data.insert_temp::<f32>(font_size_draft_id(), 15.5));
        assert_eq!(live_font_size(&ctx, 12.0), 15.5, "拖动中的字号即时生效");
        ctx.data_mut(|data| data.remove_temp::<f32>(font_size_draft_id()));
        assert_eq!(live_font_size(&ctx, 12.0), 12.0, "松手后回到已落盘值");
    }

    #[test]
    fn percent_only_handles_full_width_parens_and_plain_values() {
        assert_eq!(percent_only("23%").as_deref(), Some("23%"));
        assert_eq!(
            percent_only("8.0 GB / 16.0 GB（50%）").as_deref(),
            Some("50%")
        );
        assert_eq!(percent_only("无百分比").as_deref(), None);
    }

    #[test]
    fn update_registers_reuses_and_closes_the_viewport_with_the_settings() {
        let ctx = egui::Context::default();
        let mut minibar = MiniBar::new(Arc::new(|| {}));
        let enabled = settings(true, false, vec![MiniBarItem::Cpu, MiniBarItem::Battery]);

        minibar.update(&ctx, context(&enabled, None));
        let first = minibar.viewport.expect("启用后应登记 viewport");
        // 相同布局不重建窗口。
        minibar.update(&ctx, context(&enabled, None));
        assert_eq!(minibar.viewport, Some(first));

        minibar.update(&ctx, context(&MiniBarSettings::default(), None));
        assert!(minibar.viewport.is_none(), "关闭后应停止登记");
        assert!(!minibar.take_preview_request(), "没有点击时不产生请求");

        // 再次启用必须换新 id（与预览面板同一经验，避免复用已销毁窗口）。
        minibar.update(&ctx, context(&enabled, None));
        assert_ne!(minibar.viewport, Some(first));
    }

    #[test]
    fn embedded_rect_fills_the_gap_between_widgets_and_start() {
        let slot = taskbar_slot();
        // 期望宽度 4 项 452pt × 1.5 = 678px，但空白区只有 636px。
        let rect =
            embedded_rect(&slot, 1.5, 452.0, TaskbarPosition::Left).expect("任务栏空白区可用");
        assert_eq!(rect.x, 170, "从小组件按钮右缘 + 间距起排");
        assert_eq!(rect.right(), 806, "到开始按钮左缘 - 间距为止");
        assert_eq!(rect.width, 636, "宽度被空白区截断");
        assert_eq!(rect.height, 36, "任务栏高度 48 - 上下各 6");
        assert_eq!(rect.y, 6, "在任务栏内垂直居中");
    }

    #[test]
    fn embedded_rect_anchors_to_taskbar_left_without_widgets() {
        let slot = TaskbarSlot {
            widgets_right: None,
            start_left: Some(400),
            ..taskbar_slot()
        };
        let rect = embedded_rect(&slot, 1.0, 200.0, TaskbarPosition::Left)
            .expect("无小组件时从任务栏左缘起排");
        assert_eq!(rect.x, 8);
        assert_eq!(rect.width, 200, "空白区足够时按显示项宽度");
        assert!(rect.right() <= 392, "不越过开始按钮左侧间距");
    }

    #[test]
    fn embedded_rect_reports_unusable_taskbars() {
        let mut slot = taskbar_slot();
        slot.start_left = None;
        assert_eq!(
            embedded_rect(&slot, 1.5, 200.0, TaskbarPosition::Left),
            Err(EmbedFallback::LayoutUnavailable),
            "拿不到开始按钮时不可嵌入"
        );

        let vertical = TaskbarSlot {
            width: 48,
            height: 1440,
            widgets_right: None,
            start_left: Some(400),
            ..taskbar_slot()
        };
        assert_eq!(
            embedded_rect(&vertical, 1.0, 200.0, TaskbarPosition::Left),
            Err(EmbedFallback::VerticalTaskbar),
            "纵向任务栏没有横向空白区"
        );

        let narrow = TaskbarSlot {
            widgets_right: Some(158),
            start_left: Some(250),
            ..taskbar_slot()
        };
        assert_eq!(
            embedded_rect(&narrow, 1.5, 452.0, TaskbarPosition::Left),
            Err(EmbedFallback::TooNarrow),
            "空白区小于最小宽度时回退"
        );
    }

    #[test]
    fn embedded_rect_right_side_anchors_before_start_button() {
        let slot = taskbar_slot();
        let left = embedded_rect(&slot, 1.0, 200.0, TaskbarPosition::Left).expect("左侧可用");
        let right = embedded_rect(&slot, 1.0, 200.0, TaskbarPosition::Right).expect("右侧可用");
        assert_eq!(left.x, 166, "左侧贴小组件按钮");
        assert_eq!(right.right(), 810, "右侧贴开始按钮左缘 - 间距");
        assert_eq!(right.x, 610, "右侧从右缘往回排");
        assert!(right.x > left.x);
    }

    #[test]
    fn plan_placement_converts_embedded_rect_to_screen_coordinates() {
        let floating = minibar_rect(work(), 1.0, 200.0);
        let slot = taskbar_slot();
        let (placement, failure) = plan_placement(
            floating,
            true,
            true,
            Some(&slot),
            1.0,
            200.0,
            EmbedPlan {
                side: TaskbarPosition::Left,
                suppress: false,
            },
        );
        assert_eq!(failure, None);
        match placement {
            MiniBarPlacement::Embedded { taskbar, rect } => {
                assert_eq!(taskbar, 99);
                assert_eq!(rect.y, 9 + 1392, "屏幕坐标 = 客户区 + 任务栏原点");
            }
            other => panic!("应嵌入任务栏：{other:?}"),
        }
    }

    #[test]
    fn plan_placement_hides_when_taskbar_retracted_or_fullscreen() {
        let floating = minibar_rect(work(), 1.0, 200.0);
        let mut slot = taskbar_slot();
        slot.visible = false;
        assert_eq!(
            plan_placement(
                floating,
                true,
                true,
                Some(&slot),
                1.0,
                200.0,
                EmbedPlan {
                    side: TaskbarPosition::Left,
                    suppress: false
                },
            ),
            (MiniBarPlacement::Hidden, None),
            "任务栏自动隐藏缩回时跟着隐藏，不提示回退"
        );
        // 全屏应用覆盖任务栏：两种模式都隐藏。
        assert_eq!(
            plan_placement(
                floating,
                true,
                true,
                Some(&slot),
                1.0,
                200.0,
                EmbedPlan {
                    side: TaskbarPosition::Left,
                    suppress: true
                },
            ),
            (MiniBarPlacement::Hidden, None)
        );
        assert_eq!(
            plan_placement(
                floating,
                false,
                true,
                Some(&slot),
                1.0,
                200.0,
                EmbedPlan {
                    side: TaskbarPosition::Left,
                    suppress: true
                },
            ),
            (MiniBarPlacement::Hidden, None),
            "悬浮模式同样在全屏时隐藏"
        );
    }

    #[test]
    fn plan_placement_explains_every_embed_fallback() {
        let floating = minibar_rect(work(), 1.0, 200.0);
        let slot = taskbar_slot();

        assert_eq!(
            plan_placement(
                floating,
                false,
                true,
                Some(&slot),
                1.0,
                200.0,
                EmbedPlan {
                    side: TaskbarPosition::Left,
                    suppress: false
                },
            ),
            (MiniBarPlacement::Floating(floating), None),
            "未请求嵌入时直接悬浮"
        );
        assert_eq!(
            plan_placement(
                floating,
                true,
                false,
                Some(&slot),
                1.0,
                200.0,
                EmbedPlan {
                    side: TaskbarPosition::Left,
                    suppress: false
                },
            ),
            (
                MiniBarPlacement::Floating(floating),
                Some(EmbedFallback::UnsupportedWindows)
            )
        );
        assert_eq!(
            plan_placement(
                floating,
                true,
                true,
                None,
                1.0,
                200.0,
                EmbedPlan {
                    side: TaskbarPosition::Left,
                    suppress: false
                },
            ),
            (
                MiniBarPlacement::Floating(floating),
                Some(EmbedFallback::TaskbarUnavailable)
            )
        );
        let (placement, failure) = plan_placement(
            floating,
            true,
            true,
            Some(&slot),
            1.5,
            200.0,
            EmbedPlan {
                side: TaskbarPosition::Left,
                suppress: false,
            },
        );
        assert!(matches!(
            placement,
            MiniBarPlacement::Embedded { taskbar: 99, .. }
        ));
        assert_eq!(failure, None);
    }

    #[test]
    fn embedded_layout_tracks_the_gap_without_recreating_the_window() {
        let ctx = egui::Context::default();
        let mut minibar = MiniBar::new(Arc::new(|| {}));
        let settings = settings(true, true, MiniBarItem::DEFAULT.to_vec());
        let slot = TaskbarSlot {
            width: 1000,
            widgets_right: Some(40),
            start_left: Some(700),
            ..taskbar_slot()
        };
        minibar.update(&ctx, context(&settings, Some(&slot)));
        let viewport = minibar.viewport.expect("应登记 viewport");
        let first = match minibar.shared.as_ref().map(|shared| shared.placement()) {
            Some(MiniBarPlacement::Embedded { rect, .. }) => rect,
            other => panic!("应嵌入任务栏：{other:?}"),
        };
        assert_eq!(first.width, 452, "空白区足够时按 4 个显示项自适应");

        // 开始按钮左移：宽度收窄，但同一次会话不重建窗口（避免闪烁）。
        let narrower = TaskbarSlot {
            start_left: Some(400),
            ..slot
        };
        minibar.update(&ctx, context(&settings, Some(&narrower)));
        assert_eq!(minibar.viewport, Some(viewport), "只改变尺寸不重建窗口");
        match minibar.shared.as_ref().map(|shared| shared.placement()) {
            Some(MiniBarPlacement::Embedded { rect, .. }) => {
                assert_eq!(rect.width, 344, "宽度跟随空白区收窄");
            }
            other => panic!("应保持嵌入：{other:?}"),
        }

        // DPI 变化：迷你条窗口的字体缩放来自创建时的 winit 窗口，必须重建。
        let mut scaled = context(&settings, Some(&slot));
        scaled.scale = 1.5;
        minibar.update(&ctx, scaled);
        assert_ne!(minibar.viewport, Some(viewport), "DPI 变化应重建窗口");
    }

    #[test]
    fn embed_failure_is_reported_once_and_forces_floating() {
        let ctx = egui::Context::default();
        let mut minibar = MiniBar::new(Arc::new(|| {}));
        let settings = settings(true, true, vec![MiniBarItem::Cpu]);
        let slot = taskbar_slot();
        minibar.update(&ctx, context(&settings, Some(&slot)));
        let shared = minibar.shared.clone().expect("应登记 viewport");

        // 回调里原生嵌入失败：置位后由应用读取一次。
        shared.note_embed_failure(EmbedFallback::AttachFailed);
        assert_eq!(
            minibar.take_embed_fallback(),
            Some(EmbedFallback::AttachFailed)
        );
        assert_eq!(minibar.take_embed_fallback(), None, "回退事件只上报一次");

        // 本会话不再尝试嵌入，即使配置仍开启、探测仍可用。
        let failure = minibar.update(&ctx, context(&settings, Some(&slot)));
        assert_eq!(failure, None, "应用已知道回退原因，不再重复上报");
        assert!(
            matches!(
                minibar
                    .shared
                    .as_ref()
                    .expect("回退后的 viewport")
                    .placement(),
                MiniBarPlacement::Floating(_)
            ),
            "失败后必须回退悬浮"
        );

        // 重新打开开关后允许重试。
        minibar.reset_embed_fallback();
        minibar.update(&ctx, context(&settings, Some(&slot)));
        assert!(matches!(
            minibar
                .shared
                .as_ref()
                .expect("重试后的 viewport")
                .placement(),
            MiniBarPlacement::Embedded { .. }
        ));
    }

    #[test]
    fn minibar_ui_click_opens_the_preview() {
        let cards = snapshot(vec![performance_card(), battery_card("85%")]);
        let ctx = egui::Context::default();
        let view = MiniBarView {
            snapshot: Some(&cards),
            items: &MiniBarItem::ALL,
            todos_pending: Some(1),
            font_size: crate::core::config::MINIBAR_FONT_SIZE_DEFAULT,
            tone: TaskbarTone::Dark,
            opacity_percent: 100,
            auto_color: true,
            item_colors: &BTreeMap::new(),
        };
        let mut clicks = 0;
        for pass in 0..2 {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, MINIBAR_HEIGHT_PTS),
                )),
                ..Default::default()
            };
            if pass == 1 {
                let pos = egui::pos2(60.0, MINIBAR_HEIGHT_PTS / 2.0);
                input.events.push(egui::Event::PointerMoved(pos));
                for pressed in [true, false] {
                    input.events.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::default(),
                    });
                }
            }
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if minibar_ui(ui, &view) == Some(MiniBarAction::OpenPreview) {
                        clicks += 1;
                    }
                });
            });
        }
        assert_eq!(clicks, 1, "点击整条应触发一次打开预览");
    }
}
