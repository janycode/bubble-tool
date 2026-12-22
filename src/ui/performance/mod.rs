//! 性能控制台：独立 deferred viewport 弹窗，展示本机实时性能。
//!
//! 由预览面板性能卡片的“打开控制台”入口打开（与 Nacos 控制台同范式）；
//! 数据来自 [`MetricsService`] 的订阅通道，控制台打开时订阅、关闭即退订。
//! 渲染层自建原语见 [`render`]，总览、详情与程序排行分别落在子模块。

pub mod detail;
pub mod overview;
pub mod process;
pub mod render;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, vec2, Align, Color32, Layout, Margin, RichText, ViewportClass};

use crate::core::sources::device::DeviceSample;
use crate::i18n::t;
use crate::platform::win::metrics::{MetricsService, MetricsSubscription};
use crate::ui::bubble::layout::WorkAreaPx;
use crate::ui::icons::ConsoleIcon;
use crate::ui::motion;
use crate::ui::performance::render::RenderPalette;
use crate::ui::settings::widgets;
use crate::ui::theme::{self, TextRole};

/// 控制台默认高度与最小尺寸（逻辑点）；宽度跟随设置窗口。
pub const CONSOLE_HEIGHT_PTS: f32 = 620.0;
/// 所有控制台统一的高度上限；超过部分靠内部滚动承载。
pub const CONSOLE_MAX_HEIGHT_PTS: f32 = 900.0;
pub const CONSOLE_MIN_WIDTH_PTS: f32 = 560.0;
pub const CONSOLE_MIN_HEIGHT_PTS: f32 = 360.0;
/// 历史样本上限，超出后丢弃最旧的一条，保证曲线长度稳定。
pub const HISTORY_LIMIT: usize = 60;
/// 程序排行最多展示的行数（两列各一半）。
pub const PROCESS_ROWS: usize = 10;

/// 控制台页签。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PerformanceTab {
    Overview,
    Cpu,
    Gpu,
    Memory,
    Disk,
    Network,
}

impl PerformanceTab {
    pub const ALL: [PerformanceTab; 6] = [
        Self::Overview,
        Self::Cpu,
        Self::Gpu,
        Self::Memory,
        Self::Disk,
        Self::Network,
    ];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Overview => "performance_console.tab.overview",
            Self::Cpu => "performance_console.tab.cpu",
            Self::Gpu => "performance_console.tab.gpu",
            Self::Memory => "performance_console.tab.memory",
            Self::Disk => "performance_console.tab.disk",
            Self::Network => "performance_console.tab.network",
        }
    }
}

/// 控制台内触发的动作；由根窗口执行副作用（打开设置、关闭）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PerformanceConsoleAction {
    Close,
    OpenSettings,
}

/// 控制台一帧的只读数据。
pub struct PerformanceView<'a> {
    /// 最新样本；`None` 表示还没收到任何数据。
    pub latest: Option<&'a DeviceSample>,
    /// 历史样本（最新在末尾），用于曲线。
    pub history: &'a [DeviceSample],
    /// 进程排行开关；关闭时不渲染程序区，也不采集。
    pub process_enabled: bool,
    /// 温度监测开关；关闭时温度显示为不可用。
    pub temperature_enabled: bool,
}

/// 页签状态在 egui 临时数据中的键。
fn tab_id() -> egui::Id {
    egui::Id::new("performance-console-tab")
}

/// 页签的默认值与读取。
fn current_tab(ctx: &egui::Context) -> PerformanceTab {
    ctx.data(|data| data.get_temp::<PerformanceTab>(tab_id()))
        .unwrap_or(PerformanceTab::Overview)
}

fn store_tab(ctx: &egui::Context, tab: PerformanceTab) {
    ctx.data_mut(|data| data.insert_temp(tab_id(), tab));
}

/// 根窗口每帧写入、弹窗回调读取的展示数据。
#[derive(Default)]
struct PerformanceFrame {
    latest: Option<DeviceSample>,
    history: Vec<DeviceSample>,
    process_enabled: bool,
    temperature_enabled: bool,
    /// 目标屏工作区高度（逻辑点）：窗口自动高度的上限。
    max_height: f32,
    /// 目标屏工作区顶部（逻辑点），用于自动高度后重新垂直居中。
    work_top: f32,
}

/// 弹窗回调写、根窗口读取的交互状态。
#[derive(Default)]
struct PerformanceUiState {
    close: bool,
    open_settings: bool,
    /// 已应用的窗口高度（逻辑点）：内容高度变化时才发 InnerSize，避免覆盖用户拖拽。
    last_height: Option<f32>,
    /// 内容进场淡入起点（首次绘制时刻）。
    intro_started: Option<Instant>,
}

struct PerformanceViewport {
    id: egui::ViewportId,
    /// 隐藏创建后的首帧显示标记，避免系统白刷擦出白屏。
    revealed: Arc<AtomicBool>,
}

/// 应用内性能控制台弹窗（独立 deferred viewport）。
pub struct PerformanceConsole {
    viewport: Option<PerformanceViewport>,
    position: egui::Pos2,
    size: egui::Vec2,
    work_top: f32,
    work_height: f32,
    serial: u64,
    icon: Option<egui::IconData>,
    frame: Arc<Mutex<PerformanceFrame>>,
    shared: Arc<Mutex<PerformanceUiState>>,
    subscription: Option<MetricsSubscription>,
}

impl Default for PerformanceConsole {
    fn default() -> Self {
        Self {
            viewport: None,
            position: egui::Pos2::ZERO,
            size: vec2(CONSOLE_MIN_WIDTH_PTS, CONSOLE_HEIGHT_PTS),
            work_top: 0.0,
            work_height: CONSOLE_HEIGHT_PTS,
            serial: 0,
            icon: crate::decode_icon(crate::APP_ICON_ICO),
            frame: Arc::new(Mutex::new(PerformanceFrame::default())),
            shared: Arc::new(Mutex::new(PerformanceUiState::default())),
            subscription: None,
        }
    }
}

impl PerformanceConsole {
    /// 打开（或重新定位）弹窗；同时订阅实时样本，句柄持有期间持续接收。
    pub fn open(
        &mut self,
        ctx: &egui::Context,
        work: WorkAreaPx,
        scale: f32,
        width_pts: f32,
        metrics: &MetricsService,
    ) {
        self.close(ctx);
        let scale = if scale.is_finite() && scale >= 0.5 {
            scale
        } else {
            1.0
        };
        let work_width = (work.right - work.left) as f32 / scale;
        let work_height = (work.bottom - work.top) as f32 / scale;
        let width = if width_pts.is_finite() && width_pts >= CONSOLE_MIN_WIDTH_PTS {
            width_pts
        } else {
            CONSOLE_MIN_WIDTH_PTS
        };
        self.size = vec2(
            width.min((work_width - 24.0).max(CONSOLE_MIN_WIDTH_PTS)),
            CONSOLE_HEIGHT_PTS.min((work_height - 24.0).max(CONSOLE_MIN_HEIGHT_PTS)),
        );
        self.position = egui::pos2(
            work.left as f32 / scale + (work_width - self.size.x).max(0.0) / 2.0,
            work.top as f32 / scale + (work_height - self.size.y).max(0.0) / 2.0,
        );
        self.work_top = work.top as f32 / scale;
        // 窗口上限统一收敛到 900，屏幕再高也不超过，超出内容靠内部滚动。
        self.work_height = work_height.min(CONSOLE_MAX_HEIGHT_PTS);
        if let Ok(mut frame) = self.frame.lock() {
            *frame = PerformanceFrame::default();
        }
        if let Ok(mut state) = self.shared.lock() {
            *state = PerformanceUiState::default();
        }
        // 重新打开时清空历史，曲线从本次打开时刻重新累积。
        self.subscription = Some(metrics.subscribe());
        self.serial = self.serial.wrapping_add(1);
        self.viewport = Some(PerformanceViewport {
            id: egui::ViewportId::from_hash_of(("bubble-tool-performance-console", self.serial)),
            revealed: Arc::new(AtomicBool::new(false)),
        });
        ctx.request_repaint();
    }

    pub fn is_open(&self) -> bool {
        self.viewport.is_some()
    }

    /// 关闭弹窗、退订样本并停止登记 viewport。
    pub fn close(&mut self, ctx: &egui::Context) {
        self.subscription = None;
        if let Some(viewport) = self.viewport.take() {
            ctx.send_viewport_cmd_to(viewport.id, egui::ViewportCommand::Visible(false));
        }
        if let Ok(mut frame) = self.frame.lock() {
            *frame = PerformanceFrame::default();
        }
        if let Ok(mut state) = self.shared.lock() {
            *state = PerformanceUiState::default();
        }
    }

    /// 取出订阅通道中的全部样本，写入历史并保留最新一条。
    fn drain_samples(&mut self) {
        let Some(subscription) = self.subscription.as_ref() else {
            return;
        };
        let samples: Vec<DeviceSample> = subscription.receiver.try_iter().collect();
        if samples.is_empty() {
            return;
        }
        if let Ok(mut frame) = self.frame.lock() {
            for sample in samples {
                frame.latest = Some(sample.clone());
                frame.history.push(sample);
            }
            if frame.history.len() > HISTORY_LIMIT {
                let excess = frame.history.len() - HISTORY_LIMIT;
                frame.history.drain(0..excess);
            }
        }
    }

    /// 根窗口每帧调用：登记 viewport、同步设置并返回待执行动作。
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        process_enabled: bool,
        temperature_enabled: bool,
    ) -> Option<PerformanceConsoleAction> {
        let viewport = self.viewport.as_ref()?;
        let id = viewport.id;
        self.drain_samples();
        if let Ok(mut frame) = self.frame.lock() {
            frame.process_enabled = process_enabled;
            frame.temperature_enabled = temperature_enabled;
            frame.max_height = self.work_height;
            frame.work_top = self.work_top;
        }
        let mut pending = None;
        if let Ok(mut state) = self.shared.lock() {
            if state.close {
                state.close = false;
                self.viewport = None;
                ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Visible(false));
                return None;
            }
            if state.open_settings {
                state.open_settings = false;
                pending = Some(PerformanceConsoleAction::OpenSettings);
            }
        }

        let viewport = self.viewport.as_ref()?;
        let builder = egui::ViewportBuilder::default()
            .with_title(t("performance_console.title"))
            .with_inner_size([self.size.x, self.size.y])
            // 宽度固定（与设置窗口一致），只允许改高度；保持 resizable 以启用最大化。
            .with_min_inner_size([self.size.x, CONSOLE_MIN_HEIGHT_PTS])
            .with_max_inner_size([self.size.x, self.work_height.max(CONSOLE_MIN_HEIGHT_PTS)])
            .with_position(self.position)
            .with_decorations(true)
            .with_resizable(true)
            .with_active(true)
            // 隐藏创建：首帧绘制完成后再显示，避免系统白刷擦出白屏。
            .with_visible(false);
        let builder = match self.icon.clone() {
            Some(icon) => builder.with_icon(icon),
            None => builder,
        };
        let frame = self.frame.clone();
        let shared = self.shared.clone();
        let revealed = viewport.revealed.clone();
        ctx.request_repaint_of(viewport.id);
        ctx.show_viewport_deferred(viewport.id, builder, move |ctx, class| {
            performance_window(ctx, class, &frame, &shared, &revealed);
        });
        // 弹窗可见时让根窗口每秒跑一帧，持续取样本；否则曲线会停在打开瞬间。
        ctx.request_repaint_after(Duration::from_secs(1));
        pending
    }
}

/// deferred viewport 回调：绘制控制台内容，交互写入共享状态并唤醒根窗口。
fn performance_window(
    ctx: &egui::Context,
    class: ViewportClass,
    frame: &Mutex<PerformanceFrame>,
    shared: &Mutex<PerformanceUiState>,
    revealed: &AtomicBool,
) {
    if !matches!(class, ViewportClass::Deferred) {
        tracing::warn!("当前后端不支持 deferred viewport，性能控制台无法独立显示");
        return;
    }
    if !revealed.swap(true, Ordering::Relaxed) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    }
    let (latest, history, process_enabled, temperature_enabled, max_height, work_top) = frame
        .lock()
        .map(|frame| {
            (
                frame.latest.clone(),
                frame.history.clone(),
                frame.process_enabled,
                frame.temperature_enabled,
                frame.max_height,
                frame.work_top,
            )
        })
        .unwrap_or_default();
    let settings = theme::settings_palette(ctx.style().visuals.dark_mode);
    let palette = RenderPalette::from_settings(&settings);
    let now = Instant::now();
    // 内容进场淡入：160ms 淡入 + 6px 微位移；减少动效仅 ≤120ms 淡化。
    let reduced = motion::reduced(ctx);
    let intro_started = shared
        .lock()
        .ok()
        .map(|mut state| *state.intro_started.get_or_insert(now))
        .unwrap_or(now);
    let intro = motion::intro_at(
        intro_started,
        now,
        motion::CONSOLE_INTRO_SECONDS,
        reduced,
        6.0,
    );
    let mut requested = None;
    let mut content_height = 0.0;
    egui::CentralPanel::default()
        .frame(
            egui::Frame::NONE
                .fill(settings.body)
                .inner_margin(Margin::same(14)),
        )
        .show(ctx, |ui| {
            requested = ui
                .with_visual_transform(
                    egui::emath::TSTransform::from_translation(vec2(0.0, intro.offset_y)),
                    |ui| {
                        ui.set_opacity(intro.opacity);
                        console_ui(
                            ui,
                            &PerformanceView {
                                latest: latest.as_ref(),
                                history: &history,
                                process_enabled,
                                temperature_enabled,
                            },
                            &palette,
                        )
                    },
                )
                .inner;
            content_height = ui.min_rect().height();
        });

    // 窗口高度按内容自适应：内容变化时调整内高并重新垂直居中；用户手动拖高时不覆盖。
    let max_height = if max_height >= CONSOLE_MIN_HEIGHT_PTS {
        max_height
    } else {
        CONSOLE_HEIGHT_PTS
    };
    let viewport_info = ctx.input(|input| input.viewport().clone());
    // 最大化时窗口铺满显示器（宽度会变），此时绝不能发 InnerSize。
    let maximized = viewport_info.maximized.unwrap_or(false);
    let inner_width = viewport_info
        .inner_rect
        .map(|rect| rect.width())
        .unwrap_or(CONSOLE_MIN_WIDTH_PTS);
    let desired_height = (content_height + 28.0).clamp(CONSOLE_MIN_HEIGHT_PTS, max_height);
    {
        let mut state = shared.lock().ok();
        let height_changed = state
            .as_ref()
            .and_then(|state| state.last_height)
            .is_none_or(|last| (desired_height - last).abs() > 0.5);
        if height_changed && !maximized {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(
                inner_width,
                desired_height,
            )));
            if let (Some(inner), Some(outer)) = (viewport_info.inner_rect, viewport_info.outer_rect)
            {
                let decoration = outer.min.y - inner.min.y;
                let centered_y =
                    work_top + (max_height - (desired_height + decoration)).max(0.0) / 2.0;
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
                    outer.min.x,
                    centered_y,
                )));
            }
            if let Some(state) = state.as_mut() {
                state.last_height = Some(desired_height);
            }
        }
    }

    let close_requested = ctx.input(|input| input.viewport().close_requested());
    let requested_close = matches!(requested, Some(PerformanceConsoleAction::Close));
    if let Ok(mut state) = shared.lock() {
        if let Some(PerformanceConsoleAction::OpenSettings) = requested {
            state.open_settings = true;
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        if close_requested || requested_close {
            state.close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }
    // 弹窗可见时每秒重绘：样本到达与时间文案保持新鲜。
    // 弹窗可见时每秒重绘；进场淡入期间保持 60fps。
    if intro.active {
        ctx.request_repaint_after(Duration::from_millis(16));
    } else {
        ctx.request_repaint_after(Duration::from_secs(1));
    }
}

/// 绘制控制台内容；无头测试直接调用。
pub(crate) fn console_ui(
    ui: &mut egui::Ui,
    view: &PerformanceView<'_>,
    palette: &RenderPalette,
) -> Option<PerformanceConsoleAction> {
    widgets::apply_style(ui, &theme::settings_palette(ui.visuals().dark_mode));
    let mut tab = current_tab(ui.ctx());
    let mut action = None;

    // Esc：关闭弹窗。
    if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
        action = Some(PerformanceConsoleAction::Close);
    }

    console_header(ui, view, palette, &mut action);
    ui.add_space(8.0);
    tab_bar(ui, palette, &mut tab);
    ui.add_space(8.0);
    widgets::divider(ui);

    match tab {
        PerformanceTab::Overview => {
            overview::overview_ui(ui, palette, view, &mut tab);
        }
        PerformanceTab::Cpu => detail::cpu_page(ui, palette, view, &mut tab),
        PerformanceTab::Gpu => detail::gpu_page(ui, palette, view, &mut tab),
        PerformanceTab::Memory => detail::memory_page(ui, palette, view, &mut tab),
        PerformanceTab::Disk => detail::disk_page(ui, palette, view, &mut tab),
        PerformanceTab::Network => detail::network_page(ui, palette, view, &mut tab),
    }

    store_tab(ui.ctx(), tab);
    action
}

/// 标题行：标题 + 设备名 + 设置/关闭按钮。
fn console_header(
    ui: &mut egui::Ui,
    view: &PerformanceView<'_>,
    palette: &RenderPalette,
    action: &mut Option<PerformanceConsoleAction>,
) {
    ui.horizontal(|ui| {
        ui.label(
            theme::rich(TextRole::PageTitle, t("performance_console.title"))
                .strong()
                .color(palette.text),
        );
        let subtitle = view
            .latest
            .map(|sample| sample.name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| t("performance_console.local_device").to_owned());
        ui.label(theme::rich(TextRole::Secondary, subtitle).color(palette.hint));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::icon_button(
                ui,
                ConsoleIcon::Settings.glyph(),
                t("performance_console.open_settings_hint"),
                palette.text,
                22.0,
            )
            .clicked()
            {
                *action = Some(PerformanceConsoleAction::OpenSettings);
            }
            if widgets::icon_button(
                ui,
                ConsoleIcon::Close.glyph(),
                t("performance_console.close_hint"),
                palette.text,
                22.0,
            )
            .clicked()
            {
                *action = Some(PerformanceConsoleAction::Close);
            }
        });
    });
}

/// 页签行：总览与五个详情页。
fn tab_bar(ui: &mut egui::Ui, palette: &RenderPalette, tab: &mut PerformanceTab) {
    ui.horizontal(|ui| {
        for candidate in PerformanceTab::ALL {
            let selected = candidate == *tab;
            let text = t(candidate.label_key());
            let color = if selected {
                palette.accent
            } else {
                palette.text_secondary
            };
            if ui
                .selectable_label(selected, RichText::new(text).color(color))
                .clicked()
            {
                *tab = candidate;
            }
            ui.add_space(4.0);
        }
    });
}

/// 从历史样本中按窗口最大值归一化，用于曲线。
pub(crate) fn spark_values(
    history: &[DeviceSample],
    pick: impl Fn(&DeviceSample) -> Option<f32>,
) -> Vec<f32> {
    let values: Vec<f32> = history.iter().filter_map(pick).collect();
    let max = values.iter().copied().fold(0.0_f32, f32::max).max(1.0);
    values
        .into_iter()
        .map(|value| (value / max).clamp(0.0, 1.0))
        .collect()
}

/// 百分比文案；无数据返回“不可用”。
pub(crate) fn format_percent(value: Option<f32>) -> String {
    match value {
        Some(value) => format!("{value:.1}{}", t("unit.percent")),
        None => t("performance_console.unavailable").to_owned(),
    }
}

/// 整数百分比（0–100），用于进度条与环比。
pub(crate) fn percent_fraction(value: Option<f32>) -> f32 {
    value
        .map(|value| (value / 100.0).clamp(0.0, 1.0))
        .unwrap_or(0.0)
}

/// 容量格式化：二进制单位，与任务管理器口径一致。
pub(crate) fn format_bytes(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    let bytes = bytes as f64;
    if bytes >= GIB {
        format!("{:.1} GB", bytes / GIB)
    } else if bytes >= MIB {
        format!("{:.0} MB", bytes / MIB)
    } else {
        format!("{:.0} KB", bytes / 1024.0)
    }
}

/// 速率格式化：十进制单位，与常见网速显示一致。
pub(crate) fn format_rate(bytes_per_second: u64) -> String {
    let value = bytes_per_second as f64;
    if value >= 1_000_000.0 {
        format!("{:.1} MB/s", value / 1_000_000.0)
    } else if value >= 1_000.0 {
        format!("{:.1} KB/s", value / 1_000.0)
    } else {
        format!("{bytes_per_second} B/s")
    }
}

/// 链路速率格式化：比特/秒。
pub(crate) fn format_link_speed(bits_per_second: u64) -> String {
    let value = bits_per_second as f64;
    if value >= 1_000_000_000.0 {
        format!("{:.0} Gb/s", value / 1_000_000_000.0)
    } else if value >= 1_000_000.0 {
        format!("{:.0} Mb/s", value / 1_000_000.0)
    } else {
        format!("{:.0} Kb/s", value / 1_000.0)
    }
}

/// 频率格式化：GHz / MHz。
pub(crate) fn format_frequency(mhz: f32) -> String {
    if mhz >= 1000.0 {
        format!("{:.2} GHz", mhz / 1000.0)
    } else {
        format!("{:.0} MHz", mhz)
    }
}

/// 温度格式化。
pub(crate) fn format_temperature(celsius: f32) -> String {
    format!("{celsius:.0}{}", t("unit.celsius"))
}

/// 键值行：左标签、右数值，逐行排列。
pub(crate) fn kv_rows(ui: &mut egui::Ui, palette: &RenderPalette, rows: &[(String, String)]) {
    for (label, value) in rows {
        ui.horizontal(|ui| {
            ui.label(theme::rich(TextRole::Secondary, label).color(palette.text_secondary));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(theme::rich(TextRole::Secondary, value).color(palette.text));
            });
        });
    }
}

/// 进度条：底色轨道 + 按比例填充，颜色随占用档位变化。
pub(crate) fn progress_bar(
    ui: &mut egui::Ui,
    palette: &RenderPalette,
    fraction: f32,
    color: Color32,
    height: f32,
) {
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
    render::rounded_fill(ui.painter(), rect, height / 2.0, palette.border);
    let fill_width = (rect.width() * fraction.clamp(0.0, 1.0)).max(height);
    let fill_rect = egui::Rect::from_min_size(rect.min, vec2(fill_width, rect.height()));
    render::rounded_fill(ui.painter(), fill_rect, height / 2.0, color);
}

#[cfg(test)]
mod tests;
