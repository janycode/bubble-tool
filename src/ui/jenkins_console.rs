//! Jenkins 控制台弹窗：按 Job 展示构建明细，并提供快捷构建触发与中止。
//!
//! 由预览面板 Jenkins 卡片的「打开控制台」按钮打开，结构对齐 Nacos 控制台：
//! 独立 deferred viewport 窗口、标题栏三按钮（设置 / 刷新 / 打开网页）、内容只读共享快照。
//! 快捷触发走插件 `onAction`，宿主负责在途置灰、加速轮询与中止边界。

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, vec2, Align, Color32, Layout, Margin, RichText, Stroke, ViewportClass};

use crate::core::history;
use crate::core::sources::status_card::{shared_store, BuildCard, StatusSnapshot};
use crate::i18n::{fill, t};
use crate::ui::bubble::layout::WorkAreaPx;
use crate::ui::icons::ConsoleIcon;
use crate::ui::motion;
use crate::ui::preview::JENKINS_PLUGIN_ID;
use crate::ui::settings::widgets;
use crate::ui::theme::{self, SettingsPalette, TextRole};

/// 弹窗默认高度与最小尺寸（逻辑点）；宽度固定，与设置窗口一致。
pub const CONSOLE_HEIGHT_PTS: f32 = 640.0;
/// 所有控制台统一的高度上限；超过部分靠内部滚动承载。
pub const CONSOLE_MAX_HEIGHT_PTS: f32 = 900.0;
pub const CONSOLE_MIN_WIDTH_PTS: f32 = 560.0;
pub const CONSOLE_MIN_HEIGHT_PTS: f32 = 360.0;

/// 快捷构建类型：后端走参数化 builder，前端测试走独立 job、生产走共享 job。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JenkinsBuildKind {
    Backend,
    Frontend,
}

impl JenkinsBuildKind {
    /// 协议与在途键用的类型名。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Backend => "backend",
            Self::Frontend => "frontend",
        }
    }

    /// 解析插件回传或旧宿主缺省的类型；非 frontend 一律按后端处理。
    pub fn parse(value: &str) -> Self {
        if value == "frontend" {
            Self::Frontend
        } else {
            Self::Backend
        }
    }
}

/// 快捷构建动作：类型 + 项目名 + 环境分支。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JenkinsQuickAction {
    pub kind: JenkinsBuildKind,
    pub project: String,
    pub branch: String,
}

impl JenkinsQuickAction {
    /// 在途集合的键：`kind:project:branch`，避免前后端同名项目互相覆盖。
    pub fn key(&self) -> String {
        format!("{}:{}:{}", self.kind.as_str(), self.project, self.branch)
    }
}

/// 弹窗内触发的动作；由根窗口执行副作用（打开网页、投递触发/中止）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JenkinsConsoleAction {
    Close,
    OpenUrl(String),
    Refresh,
    OpenSettings,
    Trigger(JenkinsQuickAction),
    Stop(JenkinsQuickAction),
}

/// 弹窗一帧的只读数据。
pub struct JenkinsConsoleView<'a> {
    pub snapshot: Option<&'a StatusSnapshot>,
    /// 网页控制台链接；`None` 时不渲染「打开网页控制台」。
    pub link: Option<&'a str>,
    /// 快捷触发总开关；关闭时快捷区整体禁用。
    pub allow_trigger: bool,
    /// 后端快捷服务名清单（test 与 main 共用）。
    pub quick_services: &'a [String],
    /// 前端快捷服务名清单（test 与 main 走不同 job）。
    pub quick_web_services: &'a [String],
    /// 在途构建键集合（`kind:project:branch`），用于置灰与中止。
    pub inflight: &'a BTreeSet<String>,
    /// 本轮刷新（F5/按钮）仍在等待插件返回新状态。
    pub refreshing: bool,
}

/// 绘制控制台内容；无头测试直接调用。
pub(crate) fn console_ui(
    ui: &mut egui::Ui,
    view: &JenkinsConsoleView<'_>,
    confirm: &mut Option<JenkinsQuickAction>,
) -> Option<JenkinsConsoleAction> {
    let palette = theme::settings_palette(ui.visuals().dark_mode);
    widgets::apply_style(ui, &palette);
    let mut action = None;

    // Esc：确认框打开时由弹窗自己处理（退场后取消），否则关闭控制台。
    if ui.input(|input| input.key_pressed(egui::Key::Escape)) && confirm.is_none() {
        action = Some(JenkinsConsoleAction::Close);
    }
    // F5：立即刷新 Jenkins 构建状态。
    if ui.input(|input| input.key_pressed(egui::Key::F5)) {
        action = Some(JenkinsConsoleAction::Refresh);
    }

    ui.horizontal(|ui| {
        ui.label(
            theme::rich(TextRole::PageTitle, t("jenkins_console.title"))
                .strong()
                .color(palette.text),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // 右侧依次是「设置 / 刷新 / 打开网页控制台」；快捷区独立成行，不挤在标题行。
            if widgets::icon_button(
                ui,
                ConsoleIcon::Settings.glyph(),
                t("jenkins_console.open_settings_hint"),
                palette.text,
                22.0,
            )
            .clicked()
            {
                action = Some(JenkinsConsoleAction::OpenSettings);
            }
            if widgets::icon_button(
                ui,
                ConsoleIcon::Refresh.glyph(),
                t("jenkins_console.refresh_hint"),
                palette.text,
                22.0,
            )
            .clicked()
            {
                action = Some(JenkinsConsoleAction::Refresh);
            }
            if let Some(link) = view.link {
                if widgets::icon_button(
                    ui,
                    ConsoleIcon::ExternalLink.glyph(),
                    t("jenkins_console.open_web_hint"),
                    palette.text,
                    22.0,
                )
                .clicked()
                {
                    action = Some(JenkinsConsoleAction::OpenUrl(link.to_owned()));
                }
            }
        });
    });
    // 快捷区独占一行：左「后端」，其后测试与生产两组并排。
    quick_area(ui, view, confirm, &mut action, &palette);
    let refreshed = view
        .snapshot
        .and_then(|snapshot| {
            snapshot
                .cards
                .iter()
                .find(|card| card.id == JENKINS_PLUGIN_ID)
        })
        .and_then(|card| card.refreshed_at_unix);
    let refresh_text = match refreshed {
        Some(unix) => fill(
            "preview.last_refresh",
            &[("time", &history::format_timestamp(unix))],
        ),
        None => t("jenkins_console.no_refresh").to_owned(),
    };
    ui.label(theme::rich(TextRole::Secondary, refresh_text).color(palette.hint));
    ui.add_space(8.0);
    refresh_divider(ui, &palette, view.refreshing);
    ui.add_space(8.0);

    let builds = view
        .snapshot
        .and_then(|snapshot| {
            snapshot
                .cards
                .iter()
                .find(|card| card.id == JENKINS_PLUGIN_ID)
        })
        .map(|card| card.builds.as_slice())
        .unwrap_or_default();
    if builds.is_empty() {
        empty_state(ui, &palette);
    } else {
        // 两列构建卡片网格：明细已在入口按最近构建时间排序。
        ui.columns(2, |columns| {
            for (index, build) in builds.iter().enumerate() {
                let column = &mut columns[index % 2];
                build_card(column, build, &palette);
                column.add_space(8.0);
            }
        });
    }

    if !view.allow_trigger {
        widgets::hint(ui, t("jenkins_console.trigger_disabled"));
    }
    confirm_modal(ui, confirm, &mut action, &palette);
    action
}

/// 快捷区：后端组与前端组上下排列，每组标题独占一行，其下测试与生产各占一行。
fn quick_area(
    ui: &mut egui::Ui,
    view: &JenkinsConsoleView<'_>,
    confirm: &mut Option<JenkinsQuickAction>,
    action: &mut Option<JenkinsConsoleAction>,
    palette: &SettingsPalette,
) {
    if view.quick_services.is_empty() && view.quick_web_services.is_empty() {
        return;
    }
    ui.add_enabled_ui(view.allow_trigger, |ui| {
        if !view.quick_services.is_empty() {
            ui.label(
                theme::rich(TextRole::Secondary, t("jenkins_console.quick_group"))
                    .color(palette.hint),
            );
            quick_group(
                ui,
                JenkinsBuildKind::Backend,
                view.quick_services,
                "test",
                view.inflight,
                confirm,
                action,
                palette,
            );
            quick_group(
                ui,
                JenkinsBuildKind::Backend,
                view.quick_services,
                "main",
                view.inflight,
                confirm,
                action,
                palette,
            );
        }
        if !view.quick_web_services.is_empty() {
            ui.add_space(4.0);
            ui.label(
                theme::rich(TextRole::Secondary, t("jenkins_console.quick_group_web"))
                    .color(palette.hint),
            );
            quick_group(
                ui,
                JenkinsBuildKind::Frontend,
                view.quick_web_services,
                "test",
                view.inflight,
                confirm,
                action,
                palette,
            );
            quick_group(
                ui,
                JenkinsBuildKind::Frontend,
                view.quick_web_services,
                "main",
                view.inflight,
                confirm,
                action,
                palette,
            );
        }
    });
}

/// 单个分支组独占一行：组标签 + 各服务名按钮；在途变中止，生产首次点击进入确认。
#[allow(clippy::too_many_arguments)]
fn quick_group(
    ui: &mut egui::Ui,
    kind: JenkinsBuildKind,
    services: &[String],
    branch: &str,
    inflight: &BTreeSet<String>,
    confirm: &mut Option<JenkinsQuickAction>,
    action: &mut Option<JenkinsConsoleAction>,
    palette: &SettingsPalette,
) {
    let label = if branch == "main" {
        t("jenkins_console.quick_main")
    } else {
        t("jenkins_console.quick_test")
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
        ui.label(theme::rich(TextRole::Secondary, label).color(palette.hint));
        for service in services {
            let quick = JenkinsQuickAction {
                kind,
                project: service.clone(),
                branch: branch.to_owned(),
            };
            let is_inflight = inflight.contains(&quick.key());
            let text = if is_inflight {
                format!(
                    "{} {service}（{}）",
                    ConsoleIcon::Stop.glyph(),
                    t("jenkins_console.building")
                )
            } else {
                service.clone()
            };
            let color = if is_inflight {
                palette.hint
            } else {
                palette.text
            };
            let response = ui.button(RichText::new(text).font(theme::body_font()).color(color));
            if response.clicked() {
                if is_inflight {
                    // 在途再点击为中止。
                    *action = Some(JenkinsConsoleAction::Stop(quick));
                } else if branch == "main" {
                    // 生产构建先二次确认。
                    widgets::prepare_modal_open(
                        ui.ctx(),
                        jenkins_confirm_modal_id(),
                        Some(response.rect.center()),
                    );
                    *confirm = Some(quick);
                } else {
                    *action = Some(JenkinsConsoleAction::Trigger(quick));
                }
            }
        }
    });
}

/// 生产构建二次确认弹窗 id。
fn jenkins_confirm_modal_id() -> egui::Id {
    egui::Id::new("jenkins-confirm-modal")
}

/// 生产构建二次确认框：`egui::Modal` 遮罩拦截背景、点遮罩不关闭；
/// Esc / 取消 / 确认都先播退场动画，结束后再清空确认或发出触发动作。
fn confirm_modal(
    ui: &mut egui::Ui,
    confirm: &mut Option<JenkinsQuickAction>,
    action: &mut Option<JenkinsConsoleAction>,
    palette: &SettingsPalette,
) {
    let Some(quick) = confirm.clone() else {
        return;
    };
    let ctx = ui.ctx().clone();
    let modal_id = jenkins_confirm_modal_id();
    let anim = widgets::modal_animation(&ctx, modal_id, motion::reduced(&ctx));
    if anim.finished {
        if anim.close_kind == widgets::ModalCloseKind::Confirm {
            *action = Some(JenkinsConsoleAction::Trigger(quick));
        }
        *confirm = None;
        return;
    }
    widgets::modal_show(&ctx, modal_id, &anim, palette, |ui| {
        ui.set_width(520.0);
        // 标题行：蓝色提示徽标 + 标题（概念图 C5）。
        ui.horizontal(|ui| {
            let (badge, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
            widgets::paint_icon_badge(ui.painter(), badge, "!", palette.accent);
            ui.add_space(2.0);
            ui.label(
                theme::rich(TextRole::CardTitle, t("jenkins_console.confirm_main_title"))
                    .strong()
                    .color(palette.text),
            );
        });
        ui.add_space(12.0);
        // 摘要卡：项目 / 分支 / 构建参数。
        egui::Frame::NONE
            .fill(palette.input_bg)
            .stroke(Stroke::new(1.0_f32, palette.border))
            .corner_radius(10.0)
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                let params = match quick.kind {
                    JenkinsBuildKind::Backend => t("jenkins_console.confirm_params_backend"),
                    JenkinsBuildKind::Frontend => t("jenkins_console.confirm_params_frontend"),
                };
                for (label, value, color) in [
                    (
                        t("jenkins_console.confirm_row_project"),
                        quick.project.as_str(),
                        palette.accent,
                    ),
                    (
                        t("jenkins_console.confirm_row_branch"),
                        quick.branch.as_str(),
                        palette.success,
                    ),
                    (
                        t("jenkins_console.confirm_row_params"),
                        params,
                        palette.warning,
                    ),
                ] {
                    ui.horizontal(|ui| {
                        let (dot, _) =
                            ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.5, color);
                        ui.label(theme::rich(TextRole::Secondary, label).color(palette.hint));
                        ui.label(theme::rich(TextRole::Body, value).color(palette.text));
                    });
                }
            });
        ui.add_space(12.0);
        ui.label(
            theme::rich(TextRole::Secondary, t("jenkins_console.confirm_main_body"))
                .color(palette.text_secondary),
        );
        ui.add_space(16.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::danger_filled_button(ui, t("jenkins_console.confirm_ok")).clicked() {
                widgets::request_modal_close(&ctx, modal_id, widgets::ModalCloseKind::Confirm);
            }
            if widgets::ghost_button(ui, t("jenkins_console.confirm_cancel")).clicked() {
                widgets::request_modal_close(&ctx, modal_id, widgets::ModalCloseKind::Cancel);
            }
        });
    });
}

/// 标题下的分隔线；刷新进行时叠加往返移动的绿色进度。
fn refresh_divider(ui: &mut egui::Ui, palette: &SettingsPalette, refreshing: bool) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 3.0), egui::Sense::hover());
    ui.painter().rect_filled(
        egui::Rect::from_center_size(rect.center(), vec2(width, 1.0)),
        0.0,
        palette.border,
    );
    if !refreshing {
        return;
    }
    let time = ui.input(|input| input.time);
    let travel = (time * std::f64::consts::PI).sin() as f32;
    let bar_width = (width * 0.3).max(60.0).min(width);
    let x = rect.left() + (travel * 0.5 + 0.5) * (width - bar_width).max(0.0);
    ui.painter().rect_filled(
        egui::Rect::from_min_size(egui::pos2(x, rect.center().y - 1.0), vec2(bar_width, 2.0)),
        1.0,
        palette.success,
    );
    ui.ctx().request_repaint();
}

fn empty_state(ui: &mut egui::Ui, palette: &SettingsPalette) {
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        ui.label(theme::rich(TextRole::CardTitle, t("jenkins_console.empty")).color(palette.text));
        ui.label(
            theme::rich(TextRole::Secondary, t("jenkins_console.empty_hint")).color(palette.hint),
        );
    });
}

/// 一张构建卡：状态点 + 名称 + 父路径 + `#号 · 分支` + 时间行。
fn build_card(ui: &mut egui::Ui, build: &BuildCard, palette: &SettingsPalette) {
    egui::Frame::NONE
        .fill(palette.card)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .corner_radius(10.0)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.horizontal(|ui| {
                ui.label(
                    theme::rich(TextRole::CardTitle, build_status_dot(build))
                        .color(build_status_color(build, palette)),
                );
                ui.label(
                    RichText::new(&build.name)
                        .font(theme::bold_font(15.0))
                        .color(palette.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        theme::rich(TextRole::Secondary, build_number_branch(build))
                            .color(palette.text_secondary),
                    );
                });
            });
            if !build.folder.is_empty() {
                ui.label(theme::rich(TextRole::Caption, &build.folder).color(palette.hint));
            }
            ui.label(
                theme::rich(TextRole::Secondary, build_time_line(build))
                    .color(palette.text_secondary),
            );
        });
}

fn build_status_dot(build: &BuildCard) -> char {
    if build.building {
        return '\u{E768}';
    }
    match build.result.as_str() {
        "SUCCESS" => '\u{E73E}',
        "FAILURE" => '\u{E787}',
        "" => '\u{E73E}',
        _ => '\u{E787}',
    }
}

fn build_status_color(build: &BuildCard, palette: &SettingsPalette) -> Color32 {
    if build.building {
        return palette.warning;
    }
    match build.result.as_str() {
        "SUCCESS" => palette.success,
        "FAILURE" => palette.danger,
        "" => palette.hint,
        _ => palette.warning,
    }
}

fn build_number_branch(build: &BuildCard) -> String {
    if build.number > 0 {
        format!("#{} · {}", build.number, build.branch)
    } else {
        t("jenkins_console.never_built").to_owned()
    }
}

fn build_time_line(build: &BuildCard) -> String {
    if build.building {
        return t("jenkins_console.building").to_owned();
    }
    if build.timestamp <= 0 {
        return String::new();
    }
    let start = history::format_timestamp(build.timestamp / 1000);
    let duration = format_duration_ms(build.duration);
    if duration.is_empty() {
        start
    } else {
        fill(
            "jenkins_console.time_line",
            &[("start", &start), ("duration", &duration)],
        )
    }
}

/// 耗时格式化：不足一分按秒，超过按分秒。
fn format_duration_ms(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let total_seconds = ms / 1000;
    let minutes = total_seconds / 60;
    let seconds = total_seconds % 60;
    if minutes > 0 {
        fill(
            "jenkins_console.duration_minutes",
            &[
                ("minutes", &minutes.to_string()),
                ("seconds", &seconds.to_string()),
            ],
        )
    } else {
        fill(
            "jenkins_console.duration_seconds",
            &[("seconds", &seconds.to_string())],
        )
    }
}

/// 刷新进度条的最短展示时长与兜底超时。
const REFRESH_MIN_VISIBLE: Duration = Duration::from_millis(600);
const REFRESH_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug)]
struct RefreshCycle {
    started: Instant,
    finished_at: Option<Instant>,
}

impl RefreshCycle {
    fn start(now: Instant) -> Self {
        Self {
            started: now,
            finished_at: None,
        }
    }

    fn finish(&mut self, now: Instant) {
        self.finished_at.get_or_insert(now);
    }

    fn active(&self, now: Instant) -> bool {
        match self.finished_at {
            None => now.saturating_duration_since(self.started) < REFRESH_TIMEOUT,
            Some(finished) => now.saturating_duration_since(finished) < REFRESH_MIN_VISIBLE,
        }
    }
}

/// 根窗口每帧写入、弹窗回调读取的展示数据。
#[derive(Default)]
struct ConsoleFrame {
    link: Option<String>,
    allow_trigger: bool,
    quick_services: Vec<String>,
    quick_web_services: Vec<String>,
    inflight: BTreeSet<String>,
    max_height: f32,
    work_top: f32,
}

/// 弹窗回调写、根窗口读取的交互状态。
#[derive(Default)]
struct ConsoleUiState {
    close: bool,
    open_url: Option<String>,
    refresh: bool,
    refreshing: Option<RefreshCycle>,
    open_settings: bool,
    trigger: Option<JenkinsQuickAction>,
    stop: Option<JenkinsQuickAction>,
    confirm: Option<JenkinsQuickAction>,
    last_height: Option<f32>,
    /// 内容进场淡入起点（首次绘制时刻）。
    intro_started: Option<Instant>,
}

struct ConsoleViewport {
    id: egui::ViewportId,
    revealed: Arc<AtomicBool>,
}

/// 应用内 Jenkins 控制台弹窗（独立 deferred viewport）。
pub struct JenkinsConsole {
    viewport: Option<ConsoleViewport>,
    position: egui::Pos2,
    size: egui::Vec2,
    work_top: f32,
    work_height: f32,
    serial: u64,
    icon: Option<egui::IconData>,
    frame: Arc<Mutex<ConsoleFrame>>,
    shared: Arc<Mutex<ConsoleUiState>>,
}

impl Default for JenkinsConsole {
    fn default() -> Self {
        Self {
            viewport: None,
            position: egui::Pos2::ZERO,
            size: vec2(CONSOLE_MIN_WIDTH_PTS, CONSOLE_HEIGHT_PTS),
            work_top: 0.0,
            work_height: CONSOLE_HEIGHT_PTS,
            serial: 0,
            icon: crate::decode_icon(crate::APP_ICON_ICO),
            frame: Arc::new(Mutex::new(ConsoleFrame::default())),
            shared: Arc::new(Mutex::new(ConsoleUiState::default())),
        }
    }
}

impl JenkinsConsole {
    /// 打开（或重新定位）弹窗；参数与 Nacos 控制台一致。
    pub fn open(
        &mut self,
        ctx: &egui::Context,
        work: WorkAreaPx,
        scale: f32,
        width_pts: f32,
        link: Option<String>,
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
        // 1. 窗口上限统一收敛到 900，屏幕再高也不超过，超出内容靠内部滚动。
        self.work_height = work_height.min(CONSOLE_MAX_HEIGHT_PTS);
        if let Ok(mut frame) = self.frame.lock() {
            frame.link = link;
        }
        if let Ok(mut state) = self.shared.lock() {
            *state = ConsoleUiState::default();
        }
        self.serial = self.serial.wrapping_add(1);
        self.viewport = Some(ConsoleViewport {
            id: egui::ViewportId::from_hash_of(("bubble-tool-jenkins-console", self.serial)),
            revealed: Arc::new(AtomicBool::new(false)),
        });
        ctx.request_repaint();
    }

    pub fn is_open(&self) -> bool {
        self.viewport.is_some()
    }

    pub fn request_repaint(&self, ctx: &egui::Context) {
        if let Some(viewport) = self.viewport.as_ref() {
            ctx.request_repaint_of(viewport.id);
        }
    }

    /// 插件回传新卡片：结束刷新等待阶段。
    pub fn finish_refresh(&self) {
        if let Ok(mut state) = self.shared.lock() {
            if let Some(cycle) = state.refreshing.as_mut() {
                cycle.finish(Instant::now());
            }
        }
    }

    pub fn close(&mut self, ctx: &egui::Context) {
        if let Some(viewport) = self.viewport.take() {
            ctx.send_viewport_cmd_to(viewport.id, egui::ViewportCommand::Visible(false));
        }
        if let Ok(mut state) = self.shared.lock() {
            *state = ConsoleUiState::default();
        }
    }

    /// 根窗口每帧调用：同步在途集合与快捷配置，并返回待执行动作。
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        inflight: &BTreeSet<String>,
        allow_trigger: bool,
        quick_services: &[String],
        quick_web_services: &[String],
    ) -> Option<JenkinsConsoleAction> {
        let viewport = self.viewport.as_ref().map(|viewport| viewport.id)?;
        if let Ok(mut frame) = self.frame.lock() {
            frame.inflight = inflight.clone();
            frame.allow_trigger = allow_trigger;
            frame.quick_services = quick_services.to_vec();
            frame.quick_web_services = quick_web_services.to_vec();
            frame.max_height = self.work_height;
            frame.work_top = self.work_top;
        }
        // 先取出待执行动作，但仍要在本帧登记 viewport，避免窗口闪断。
        let mut pending = None;
        if let Ok(mut state) = self.shared.lock() {
            if state.close {
                state.close = false;
                self.viewport = None;
                ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Visible(false));
                return None;
            }
            if let Some(url) = state.open_url.take() {
                pending = Some(JenkinsConsoleAction::OpenUrl(url));
            } else if state.refresh {
                state.refresh = false;
                pending = Some(JenkinsConsoleAction::Refresh);
            } else if let Some(quick) = state.trigger.take() {
                pending = Some(JenkinsConsoleAction::Trigger(quick));
            } else if let Some(quick) = state.stop.take() {
                pending = Some(JenkinsConsoleAction::Stop(quick));
            } else if state.open_settings {
                state.open_settings = false;
                pending = Some(JenkinsConsoleAction::OpenSettings);
            }
        }

        let viewport = self.viewport.as_ref()?;
        let builder = egui::ViewportBuilder::default()
            .with_title(t("jenkins_console.title"))
            .with_inner_size([self.size.x, self.size.y])
            .with_min_inner_size([self.size.x, CONSOLE_MIN_HEIGHT_PTS])
            .with_max_inner_size([self.size.x, self.work_height.max(CONSOLE_MIN_HEIGHT_PTS)])
            .with_position(self.position)
            .with_decorations(true)
            .with_resizable(true)
            .with_active(true)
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
            console_window(ctx, class, &frame, &shared, &revealed);
        });
        pending
    }
}

fn console_window(
    ctx: &egui::Context,
    class: ViewportClass,
    frame: &Mutex<ConsoleFrame>,
    shared: &Mutex<ConsoleUiState>,
    revealed: &AtomicBool,
) {
    if !matches!(class, ViewportClass::Deferred) {
        tracing::warn!("当前后端不支持 deferred viewport，Jenkins 控制台无法独立显示");
        return;
    }
    if !revealed.swap(true, Ordering::Relaxed) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    }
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
    let snapshot = shared_store().snapshot(now);
    let (link, allow_trigger, quick_services, quick_web_services, inflight, max_height, work_top) =
        frame
            .lock()
            .map(|frame| {
                (
                    frame.link.clone(),
                    frame.allow_trigger,
                    frame.quick_services.clone(),
                    frame.quick_web_services.clone(),
                    frame.inflight.clone(),
                    frame.max_height,
                    frame.work_top,
                )
            })
            .unwrap_or_default();
    // 锁只在本语句内有效：后续几何自适应与动作回写还要再次加锁，命名 guard 会跨作用域存活导致重入死锁。
    let mut refreshing = shared.lock().ok().and_then(|state| state.refreshing);
    if let Some(cycle) = refreshing.as_ref() {
        if !cycle.active(now) {
            refreshing = None;
        }
    }
    if refreshing.is_some() {
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    let mut confirm = shared.lock().ok().and_then(|state| state.confirm.clone());
    let palette = theme::settings_palette(ctx.style().visuals.dark_mode);
    let mut requested = None;
    let mut content_height = 0.0;
    egui::CentralPanel::default()
        .frame(
            egui::Frame::NONE
                .fill(palette.body)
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
                            &JenkinsConsoleView {
                                snapshot: snapshot.as_ref(),
                                link: link.as_deref(),
                                allow_trigger,
                                quick_services: &quick_services,
                                quick_web_services: &quick_web_services,
                                inflight: &inflight,
                                refreshing: refreshing.is_some(),
                            },
                            &mut confirm,
                        )
                    },
                )
                .inner;
            content_height = ui.min_rect().height();
        });

    let max_height = if max_height >= CONSOLE_MIN_HEIGHT_PTS {
        max_height
    } else {
        CONSOLE_HEIGHT_PTS
    };
    let viewport_info = ctx.input(|input| input.viewport().clone());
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
    let requested_close = matches!(requested, Some(JenkinsConsoleAction::Close));
    if let Ok(mut state) = shared.lock() {
        state.refreshing = refreshing;
        state.confirm = confirm;
        match requested {
            Some(JenkinsConsoleAction::OpenUrl(url)) => {
                state.open_url = Some(url);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            Some(JenkinsConsoleAction::Refresh) => {
                state.refresh = true;
                state.refreshing = Some(RefreshCycle::start(Instant::now()));
                ctx.request_repaint_of(egui::ViewportId::ROOT);
                ctx.request_repaint();
            }
            Some(JenkinsConsoleAction::Trigger(quick)) => {
                state.trigger = Some(quick);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            Some(JenkinsConsoleAction::Stop(quick)) => {
                state.stop = Some(quick);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            Some(JenkinsConsoleAction::OpenSettings) => {
                state.open_settings = true;
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            Some(JenkinsConsoleAction::Close) | None => {}
        }
        if close_requested || requested_close {
            state.close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }
    // 弹窗可见时每秒重绘；进场淡入期间保持 60fps。
    if intro.active {
        ctx.request_repaint_after(Duration::from_millis(16));
    } else {
        ctx.request_repaint_after(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plugins::manifest::PluginCategory;
    use crate::core::sources::status_card::{StatusCard, StatusTone};

    fn build(job: &str, number: u32, result: &str, timestamp: i64) -> BuildCard {
        BuildCard {
            job: job.to_owned(),
            name: job.to_owned(),
            folder: "folder".to_owned(),
            number,
            building: false,
            result: result.to_owned(),
            branch: "test".to_owned(),
            project: "om".to_owned(),
            timestamp,
            duration: 65_000,
            url: String::new(),
        }
    }

    fn snapshot(builds: Vec<BuildCard>) -> StatusSnapshot {
        StatusSnapshot {
            cards: vec![StatusCard {
                id: JENKINS_PLUGIN_ID.to_owned(),
                title: "Jenkins".to_owned(),
                items: Vec::new(),
                tone: StatusTone::Neutral,
                services: Vec::new(),
                builds,
                link: None,
                category: Some(PluginCategory::Middleware),
                refreshed_at_unix: None,
            }],
            captured_at: Instant::now(),
        }
    }

    fn run(view: &JenkinsConsoleView<'_>) -> (Vec<String>, Option<JenkinsConsoleAction>) {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        // 首帧为 sizing pass，空跑一帧再断言。
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut confirm = None;
                console_ui(ui, view, &mut confirm);
            });
        });
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut confirm = None;
                console_ui(ui, view, &mut confirm);
            });
        });
        let texts = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                _ => None,
            })
            .collect();
        (texts, None)
    }

    /// 渲染两帧并返回第二帧的形状：首帧是窗口 sizing pass，不绘制内容。
    fn render_shapes(
        view: &JenkinsConsoleView<'_>,
        confirm: &mut Option<JenkinsQuickAction>,
    ) -> (Vec<egui::epaint::ClippedShape>, bool) {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        // 1. 首帧 sizing pass；2. 次帧才是可断言的真实内容。
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                console_ui(ui, view, confirm);
            });
        });
        let dark = ctx.style().visuals.dark_mode;
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                console_ui(ui, view, confirm);
            });
        });
        (output.shapes, dark)
    }

    /// 断言指定文案的首个段落颜色等于期望值。
    fn assert_text_color(
        shapes: &[egui::epaint::ClippedShape],
        text: &str,
        expected: Color32,
    ) -> bool {
        shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::epaint::Shape::Text(shape)
                if shape.galley.text() == text
                    && shape
                        .galley
                        .job
                        .sections
                        .first()
                        .is_some_and(|section| section.format.color == expected))
        })
    }

    #[test]
    fn renders_build_cards_without_panicking() {
        let snapshot = snapshot(vec![
            build("folder/om", 12, "SUCCESS", 1_700_000_000_000),
            build("folder/wm", 7, "FAILURE", 1_700_000_001_000),
        ]);
        let inflight = BTreeSet::new();
        let services = vec!["om".to_owned(), "wm".to_owned()];
        let view = JenkinsConsoleView {
            snapshot: Some(&snapshot),
            link: Some("http://jenkins"),
            allow_trigger: true,
            quick_services: &services,
            quick_web_services: &[],
            inflight: &inflight,
            refreshing: false,
        };
        let (texts, _) = run(&view);
        assert!(texts.iter().any(|text| text.contains("folder/om")));
        assert!(texts.iter().any(|text| text.contains("#12")));
        assert!(texts.iter().any(|text| text.contains("测试")));
        assert!(texts.iter().any(|text| text.contains("生产")));
    }

    /// 快捷区后端组与前端组上下排列，每组标题独占一行，其下测试与生产各占一行。
    #[test]
    fn quick_area_groups_stack_on_separate_rows() {
        let snapshot = snapshot(vec![build("folder/om", 12, "SUCCESS", 1_700_000_000_000)]);
        let inflight = BTreeSet::new();
        let services = vec!["om".to_owned()];
        let web_services = vec!["om-web".to_owned()];
        let view = JenkinsConsoleView {
            snapshot: Some(&snapshot),
            link: Some("http://jenkins"),
            allow_trigger: true,
            quick_services: &services,
            quick_web_services: &web_services,
            inflight: &inflight,
            refreshing: false,
        };
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        // 空跑两帧后再断言几何。
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut confirm = None;
                console_ui(ui, &view, &mut confirm);
            });
        });
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut confirm = None;
                console_ui(ui, &view, &mut confirm);
            });
        });
        // 取文本在视口中的绝对视觉矩形：galley 内部坐标加 shape 原点。
        // 注意 galley.rect 顶部恒为 0，横向布局同一行的多个 label 会被合并成一个 galley，
        // 因此必须用 mesh_bounds（首字符起算）而不是 rect 起点。
        let visual_rects = |needle: &str| -> Vec<egui::Rect> {
            let mut rects: Vec<egui::Rect> = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.job.text == needle => {
                        Some(text.galley.mesh_bounds.translate(text.pos.to_vec2()))
                    }
                    _ => None,
                })
                .collect();
            rects.sort_by(|left, right| left.top().partial_cmp(&right.top()).unwrap());
            rects
        };
        let mut title_rects = visual_rects("Jenkins 控制台");
        let title_rect = title_rects.remove(0);
        let mut group_rects = visual_rects("后端");
        let group_rect = group_rects.remove(0);
        let test_rows = visual_rects("测试");
        let prod_rows = visual_rects("生产");
        let mut web_rects = visual_rects("前端");
        let web_rect = web_rects.remove(0);
        assert!(
            test_rows.len() >= 2 && prod_rows.len() >= 2,
            "后端与前端应各有一组测试/生产：test={test_rows:?} prod={prod_rows:?}"
        );
        let test_rect = test_rows[0];
        let prod_rect = prod_rows[0];
        let web_test_rect = test_rows[1];
        let web_prod_rect = prod_rows[1];
        assert!(
            group_rect.top() > title_rect.bottom(),
            "「后端」标题应在标题行之下：title={title_rect:?} group={group_rect:?}"
        );
        assert!(
            test_rect.top() >= group_rect.bottom(),
            "后端测试组应独占一行、排在「后端」之下：group={group_rect:?} test={test_rect:?}"
        );
        assert!(
            prod_rect.top() >= test_rect.bottom(),
            "后端生产组应独占一行、排在测试组之下：test={test_rect:?} prod={prod_rect:?}"
        );
        assert!(
            web_rect.top() >= prod_rect.bottom(),
            "「前端」标题应排在后端生产组之下：prod={prod_rect:?} web={web_rect:?}"
        );
        assert!(
            web_test_rect.top() >= web_rect.bottom(),
            "前端测试组应排在「前端」之下：web={web_rect:?} test={web_test_rect:?}"
        );
        assert!(
            web_prod_rect.top() >= web_test_rect.bottom(),
            "前端生产组应排在前端测试组之下：test={web_test_rect:?} prod={web_prod_rect:?}"
        );
    }

    /// 子 viewport 一帧所需的宿主输入（裸 Context 不产生这些元信息）。
    fn child_input(id: egui::ViewportId) -> egui::RawInput {
        let inner = CONSOLE_MIN_WIDTH_PTS;
        let mut input = egui::RawInput {
            viewport_id: id,
            ..Default::default()
        };
        input.viewports.insert(
            id,
            egui::ViewportInfo {
                parent: Some(egui::ViewportId::ROOT),
                title: None,
                events: Vec::new(),
                native_pixels_per_point: Some(1.0),
                monitor_size: Some(vec2(1920.0, 1080.0)),
                inner_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(inner, CONSOLE_HEIGHT_PTS),
                )),
                outer_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(inner, CONSOLE_HEIGHT_PTS + 32.0),
                )),
                minimized: Some(false),
                maximized: Some(false),
                fullscreen: Some(false),
                focused: Some(true),
            },
        );
        input
    }

    /// 按 eframe 的调度方式跑三帧：根窗口登记 deferred viewport，再为其单开帧执行回调。
    ///
    /// 必须在独立线程里执行并配看门狗，否则任何重入死锁都会把测试进程整体挂死。
    #[test]
    fn deferred_console_frames_complete_without_deadlock() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        // 默认 Context 会嵌入子 viewport，那样不会走真实 deferred 路径。
        ctx.set_embed_viewports(false);
        let mut console = JenkinsConsole::default();
        let work = WorkAreaPx {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
            taskbar: 0,
        };
        console.open(
            &ctx,
            work,
            1.0,
            CONSOLE_MIN_WIDTH_PTS,
            Some("http://jenkins".to_owned()),
        );
        let inflight = BTreeSet::new();
        let services: Vec<String> = Vec::new();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            for _ in 0..3 {
                let output = ctx.run(egui::RawInput::default(), |ctx| {
                    console.show(ctx, &inflight, true, &services, &[]);
                });
                let callbacks: Vec<_> = output
                    .viewport_output
                    .iter()
                    .filter_map(|(id, out)| out.viewport_ui_cb.as_ref().map(|cb| (*id, cb.clone())))
                    .collect();
                for (id, callback) in callbacks {
                    let _ = ctx.run(child_input(id), |ctx| callback(ctx));
                }
            }
            let _ = done_tx.send(());
        });
        let finished = done_rx.recv_timeout(Duration::from_secs(20)).is_ok();
        if !finished {
            // 保留卡死线程等待测试进程退出，避免它继续持有 Context。
            panic!("Jenkins 控制台 deferred 帧未在 20 秒内完成，疑似重入死锁");
        }
        worker.join().expect("渲染线程应正常结束");
    }

    #[test]
    fn empty_state_renders_hint() {
        let snapshot = snapshot(Vec::new());
        let inflight = BTreeSet::new();
        let services: Vec<String> = Vec::new();
        let view = JenkinsConsoleView {
            snapshot: Some(&snapshot),
            link: None,
            allow_trigger: false,
            quick_services: &services,
            quick_web_services: &[],
            inflight: &inflight,
            refreshing: false,
        };
        let (texts, _) = run(&view);
        assert!(texts.iter().any(|text| text.contains("暂无构建数据")));
    }

    #[test]
    fn prod_confirm_modal_ok_button_uses_danger_color() {
        fn has_text(shape: &egui::epaint::Shape, expected: &str) -> bool {
            match shape {
                egui::epaint::Shape::Text(text) => text.galley.text() == expected,
                egui::epaint::Shape::Vec(list) => list.iter().any(|s| has_text(s, expected)),
                _ => false,
            }
        }
        let snapshot = snapshot(Vec::new());
        let inflight = BTreeSet::new();
        let services = vec!["om".to_owned()];
        let view = JenkinsConsoleView {
            snapshot: Some(&snapshot),
            link: None,
            allow_trigger: true,
            quick_services: &services,
            quick_web_services: &[],
            inflight: &inflight,
            refreshing: false,
        };
        let mut confirm = Some(JenkinsQuickAction {
            kind: JenkinsBuildKind::Backend,
            project: "om".to_owned(),
            branch: "main".to_owned(),
        });
        let (shapes, dark) = render_shapes(&view, &mut confirm);
        for expected in [
            t("jenkins_console.confirm_main_title"),
            t("jenkins_console.confirm_main_body"),
            t("jenkins_console.confirm_row_project"),
            "om",
            t("jenkins_console.confirm_row_branch"),
            "main",
            t("jenkins_console.confirm_row_params"),
            t("jenkins_console.confirm_params_backend"),
        ] {
            assert!(
                shapes
                    .iter()
                    .any(|clipped| has_text(&clipped.shape, expected)),
                "确认弹窗应展示摘要内容：{expected}"
            );
        }
        let danger = theme::danger_color(dark);
        assert!(
            assert_text_color(&shapes, t("jenkins_console.confirm_ok"), Color32::WHITE),
            "生产二次确认的「确认构建」按钮应为危险红底白字"
        );
        fn has_fill(shape: &egui::epaint::Shape, fill: Color32) -> bool {
            match shape {
                egui::epaint::Shape::Rect(rect) => rect.fill == fill,
                egui::epaint::Shape::Vec(list) => list.iter().any(|shape| has_fill(shape, fill)),
                _ => false,
            }
        }
        assert!(
            shapes
                .iter()
                .any(|clipped| has_fill(&clipped.shape, danger)),
            "生产二次确认应绘制危险红填充的确认按钮"
        );
        assert!(
            !assert_text_color(&shapes, t("jenkins_console.confirm_cancel"), danger),
            "「取消」按钮不应使用危险色"
        );
    }

    /// 生产构建确认框：Esc 取消、点击确认都先播退场动画再清空确认 / 发出触发，遮罩拦截背景点击。
    #[test]
    fn prod_confirm_modal_cancels_or_confirms_after_exit_animation() {
        fn frame(
            ctx: &egui::Context,
            view: &JenkinsConsoleView<'_>,
            confirm: &mut Option<JenkinsQuickAction>,
            events: Vec<egui::Event>,
            screen: egui::Rect,
        ) -> (Option<JenkinsConsoleAction>, Vec<(String, egui::Rect)>) {
            let mut action = None;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        action = console_ui(ui, view, confirm);
                    });
                },
            );
            let texts = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::epaint::Shape::Text(shape) => Some((
                        shape.galley.text().to_owned(),
                        shape.galley.rect.translate(shape.pos.to_vec2()),
                    )),
                    _ => None,
                })
                .collect();
            (action, texts)
        }

        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let snapshot = snapshot(Vec::new());
        let inflight = BTreeSet::new();
        let services = vec!["om".to_owned()];
        let view = JenkinsConsoleView {
            snapshot: Some(&snapshot),
            link: None,
            allow_trigger: true,
            quick_services: &services,
            quick_web_services: &[],
            inflight: &inflight,
            refreshing: false,
        };
        let quick = JenkinsQuickAction {
            kind: JenkinsBuildKind::Backend,
            project: "om".to_owned(),
            branch: "main".to_owned(),
        };
        let mut confirm = Some(quick.clone());
        // 首帧 sizing pass + 稳定帧。
        frame(&ctx, &view, &mut confirm, vec![], screen);
        frame(&ctx, &view, &mut confirm, vec![], screen);
        assert!(confirm.is_some());

        // Esc：不关闭控制台（action 非 Close），发起退场后清空确认。
        let esc = vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }];
        let (action, _) = frame(&ctx, &view, &mut confirm, esc, screen);
        assert!(
            action.is_none(),
            "Esc 帧只开始退场，不应立刻发动作：{action:?}"
        );
        assert!(confirm.is_some(), "退场动画结束前确认态仍应保留");
        let mut cancelled = false;
        for _ in 0..16 {
            let (action, _) = frame(&ctx, &view, &mut confirm, vec![], screen);
            assert!(action.is_none(), "取消退场后不应触发构建：{action:?}");
            if confirm.is_none() {
                cancelled = true;
                break;
            }
        }
        assert!(cancelled, "Esc 退场结束后应清空确认");

        // 再次打开并点击「确认」：先退场，结束后发出 Trigger。
        confirm = Some(quick.clone());
        let mut ok_center = None;
        for _ in 0..3 {
            let (_, texts) = frame(&ctx, &view, &mut confirm, vec![], screen);
            if let Some(rect) = texts
                .iter()
                .find(|(text, _)| text == t("jenkins_console.confirm_ok"))
                .map(|(_, rect)| *rect)
            {
                ok_center = Some(rect.center());
                break;
            }
        }
        let ok_center = ok_center.expect("应渲染确认按钮");
        let mut click = vec![egui::Event::PointerMoved(ok_center)];
        for pressed in [true, false] {
            click.push(egui::Event::PointerButton {
                pos: ok_center,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let (action, _) = frame(&ctx, &view, &mut confirm, click, screen);
        assert!(action.is_none(), "点击确认帧只开始退场：{action:?}");
        assert!(confirm.is_some());
        let mut triggered = None;
        for _ in 0..16 {
            let (action, _) = frame(&ctx, &view, &mut confirm, vec![], screen);
            if let Some(action) = action {
                triggered = Some(action);
                break;
            }
        }
        assert!(
            matches!(triggered, Some(JenkinsConsoleAction::Trigger(_))),
            "退场结束后应发出生产构建触发：{triggered:?}"
        );
        assert!(confirm.is_none(), "触发退场结束后应清空确认");
    }
}
