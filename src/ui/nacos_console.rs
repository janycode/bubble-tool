//! Nacos 控制台弹窗：按服务卡片展示实例，并就地配置实例备注名。
//!
//! 由预览面板 Nacos 卡片的「打开控制台」按钮打开（#14 面板的延伸）；
//! 数据只读共享状态快照，备注名写回插件配置，与预览面板的内联编辑共用同一份数据。
//! 卡片结构参考 nacos-tray：服务标题 + 在线统计 + 实例行（状态点、地址、备注）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, vec2, Align, Color32, FontId, Layout, Margin, RichText, Stroke, ViewportClass,
};

use crate::core::history;
use crate::core::plugins::config::InstanceAliasMap;
use crate::core::sources::status_card::{
    instance_last_online, instance_tone, order_services_by_pin, shared_store, InstanceCard,
    ServiceCard, StatusSnapshot, StatusTone,
};
use crate::i18n::{fill, t};
use crate::ui::bubble::layout::WorkAreaPx;
use crate::ui::icons::ConsoleIcon;
use crate::ui::motion;
use crate::ui::preview::{
    instance_ip, AliasEditState, InstanceAliasEdit, NacosInstanceWrite, NacosOperationState,
    NACOS_PLUGIN_ID,
};
use crate::ui::settings::widgets;
use crate::ui::theme::{self, SettingsPalette, TextRole};

/// 弹窗默认高度与最小尺寸（逻辑点）；宽度固定，与设置窗口一致。
pub const CONSOLE_HEIGHT_PTS: f32 = 640.0;
/// 所有控制台统一的高度上限；超过部分靠内部滚动承载。
pub const CONSOLE_MAX_HEIGHT_PTS: f32 = 900.0;
pub const CONSOLE_MIN_WIDTH_PTS: f32 = 560.0;
pub const CONSOLE_MIN_HEIGHT_PTS: f32 = 360.0;

/// 弹窗内触发的动作；由根窗口执行副作用（打开网页、写回备注名、投递上下线）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NacosConsoleAction {
    Close,
    OpenUrl(String),
    SetInstanceAlias(InstanceAliasEdit),
    NacosInstanceWrite(NacosInstanceWrite),
    /// F5：立即刷新 Nacos 服务状态。
    Refresh,
    /// 置顶/取消置顶某个服务卡片。
    TogglePin(String),
    /// 打开设置窗口并定位到「插件 → Nacos 监控」配置。
    OpenSettings,
}

/// 弹窗一帧的只读数据。
pub struct NacosConsoleView<'a> {
    pub snapshot: Option<&'a StatusSnapshot>,
    /// 已扫描实例的备注名：`IP` → 备注名。
    pub aliases: &'a InstanceAliasMap,
    /// 网页控制台链接；`None` 时不渲染「打开网页控制台」。
    pub link: Option<&'a str>,
    /// Nacos 插件配置是否允许上下线；关闭时不渲染写操作按钮。
    pub allow_write: bool,
    /// 根窗口通知：上一次写操作已结束，结束「操作中…」。
    pub action_finished: bool,
    /// 置顶的服务名（持久设置），这些服务排在卡片最前。
    pub pinned: &'a [String],
    /// 本轮刷新（F5/按钮）仍在等待插件返回新状态，用于分隔线上的进度条。
    pub refreshing: bool,
}

/// 备注名编辑状态在 egui 临时数据中的键（与预览面板的场景区分）。
fn editor_id() -> egui::Id {
    egui::Id::new("nacos-console-alias-editor")
}

/// 关闭/重开弹窗时丢弃未提交的编辑草稿，避免下次打开直接停在编辑态。
fn clear_editor(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove_temp::<AliasEditState>(editor_id()));
}

/// 绘制控制台内容；无头测试直接调用。
pub(crate) fn console_ui(
    ui: &mut egui::Ui,
    view: &NacosConsoleView<'_>,
    operation: &mut NacosOperationState,
) -> Option<NacosConsoleAction> {
    let palette = theme::settings_palette(ui.visuals().dark_mode);
    widgets::apply_style(ui, &palette);
    let id = editor_id();
    let mut editor = ui
        .data(|data| data.get_temp::<AliasEditState>(id))
        .unwrap_or_default();
    let mut action = None;
    if view.action_finished {
        operation.finish_running();
    }

    // Esc：编辑中先取消编辑，否则关闭弹窗。
    if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
        if editor.is_editing_any() {
            editor.cancel();
        } else {
            action = Some(NacosConsoleAction::Close);
        }
    }
    // F5：立即刷新 Nacos 服务状态。
    if ui.input(|input| input.key_pressed(egui::Key::F5)) {
        action = Some(NacosConsoleAction::Refresh);
    }

    // 上次刷新时间取 Nacos 卡片的发布时间；无时间戳时显示「暂无」。
    let refreshed = view
        .snapshot
        .and_then(|snapshot| {
            snapshot
                .cards
                .iter()
                .find(|card| card.id == NACOS_PLUGIN_ID)
        })
        .and_then(|card| card.refreshed_at_unix);
    let refresh_text = match refreshed {
        Some(unix) => fill(
            "preview.last_refresh",
            &[("time", &history::format_timestamp(unix))],
        ),
        None => t("nacos_console.no_refresh").to_owned(),
    };

    // 顶栏壳层（概念图 C4）：卡片化标题条 + 刷新时间 + 右侧操作区。
    let header = egui::Frame::NONE
        .fill(palette.sidebar)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .corner_radius(10.0)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (badge, _) = ui.allocate_exact_size(vec2(28.0, 28.0), egui::Sense::hover());
                widgets::paint_icon_badge(ui.painter(), badge, "◈", palette.accent);
                ui.add_space(2.0);
                ui.vertical(|ui| {
                    ui.label(
                        theme::rich(TextRole::CardTitle, t("nacos_console.title"))
                            .strong()
                            .color(palette.text),
                    );
                    ui.label(theme::rich(TextRole::Caption, refresh_text).color(palette.hint));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // 关闭交给窗口标题栏/Esc；右侧依次是「设置 / 刷新 / 打开网页控制台」。
                    if widgets::icon_button(
                        ui,
                        ConsoleIcon::Settings.glyph(),
                        t("nacos_console.open_settings_hint"),
                        palette.text,
                        22.0,
                    )
                    .clicked()
                    {
                        action = Some(NacosConsoleAction::OpenSettings);
                    }
                    if widgets::icon_button(
                        ui,
                        ConsoleIcon::Refresh.glyph(),
                        t("nacos_console.refresh_hint"),
                        palette.accent,
                        22.0,
                    )
                    .clicked()
                    {
                        action = Some(NacosConsoleAction::Refresh);
                    }
                    if let Some(link) = view.link {
                        if widgets::icon_button(
                            ui,
                            ConsoleIcon::ExternalLink.glyph(),
                            t("nacos_console.open_web_hint"),
                            palette.text,
                            22.0,
                        )
                        .clicked()
                        {
                            action = Some(NacosConsoleAction::OpenUrl(link.to_owned()));
                        }
                    }
                });
            });
        });
    widgets::paint_edge_highlight(ui, header.response.rect, 10.0, palette.edge_highlight);
    ui.add_space(6.0);
    refresh_divider(ui, &palette, view.refreshing);
    ui.add_space(10.0);

    // 卡片数量有限：不再使用垂直滚动区，窗口高度按内容自适应（见 console_window）。
    let card = view
        .snapshot
        .and_then(|snapshot| {
            snapshot
                .cards
                .iter()
                .find(|card| card.id == NACOS_PLUGIN_ID)
        })
        .filter(|card| !card.services.is_empty());
    if let Some(card) = card {
        // 三列卡片网格：置顶服务排在前，其余按快照顺序；蛇形分配到三列。
        let mut ordered: Vec<&ServiceCard> = card.services.iter().collect();
        order_services_by_pin(&mut ordered, |service| &service.name, view.pinned);
        ui.columns(3, |columns| {
            for (index, service) in ordered.iter().enumerate() {
                let column = &mut columns[index % 3];
                service_card(
                    column,
                    service,
                    view.aliases,
                    &palette,
                    view.allow_write,
                    view.pinned,
                    operation,
                    &mut editor,
                    &mut action,
                );
                column.add_space(8.0);
            }
        });
        widgets::hint(ui, t("nacos_console.alias_hint"));
    } else {
        empty_state(ui, &palette);
    }

    ui.add_space(6.0);
    console_footer(ui, &palette, view);
    ui.data_mut(|data| data.insert_temp(id, editor));
    action
}

/// 底部状态栏（概念图 C4）：左侧连接状态，右侧服务 / 实例 / 健康统计。
fn console_footer(ui: &mut egui::Ui, palette: &SettingsPalette, view: &NacosConsoleView<'_>) {
    let services = view
        .snapshot
        .and_then(|snapshot| {
            snapshot
                .cards
                .iter()
                .find(|card| card.id == NACOS_PLUGIN_ID)
        })
        .map(|card| card.services.as_slice())
        .unwrap_or(&[]);
    let service_count = services.len();
    let instance_count: usize = services.iter().map(|service| service.instances.len()).sum();
    let online_count: usize = services.iter().map(|service| service.online).sum();
    egui::Frame::NONE
        .fill(palette.sidebar)
        .corner_radius(8.0)
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(dot.center(), 3.5, palette.success);
                ui.label(
                    theme::rich(TextRole::Caption, t("nacos_console.footer_connected"))
                        .color(palette.hint),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let counts = fill(
                        "nacos_console.footer_counts",
                        &[
                            ("services", &service_count.to_string()),
                            ("instances", &instance_count.to_string()),
                            ("online", &online_count.to_string()),
                        ],
                    );
                    ui.label(theme::rich(TextRole::Caption, counts).color(palette.hint));
                });
            });
        });
}

/// 标题下的分隔线；刷新进行时在线条上叠加一段往返移动的绿色进度。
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
    // 不确定进度：绿色片段按正弦在整条线上往返，提示「正在重新拉取」。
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
        ui.label(theme::rich(TextRole::CardTitle, t("nacos_console.empty")).color(palette.text));
        ui.label(
            theme::rich(TextRole::Secondary, t("nacos_console.empty_hint")).color(palette.hint),
        );
    });
}

/// 一个服务一张卡：标题 + 端口/在线统计 + 实例行。
#[allow(clippy::too_many_arguments)]
fn service_card(
    ui: &mut egui::Ui,
    service: &ServiceCard,
    aliases: &InstanceAliasMap,
    palette: &SettingsPalette,
    allow_write: bool,
    pinned: &[String],
    operation: &mut NacosOperationState,
    editor: &mut AliasEditState,
    action: &mut Option<NacosConsoleAction>,
) {
    let card_frame = egui::Frame::NONE
        .fill(palette.card)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .corner_radius(10.0)
        .shadow(theme::shadow::card())
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // 实例行紧贴排列，贴近 nacos-tray 卡片的密度。
            ui.spacing_mut().item_spacing.y = 0.0;
            let is_pinned = pinned.iter().any(|name| name == &service.name);
            ui.horizontal(|ui| {
                // 置顶服务名用警示橙高亮，方便在一堆卡片里快速定位。
                let name_color = if is_pinned {
                    palette.warning
                } else {
                    palette.text
                };
                ui.label(
                    RichText::new(&service.name)
                        .font(theme::bold_font(14.5))
                        .color(name_color),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (pin_icon, pin_tooltip) = if is_pinned {
                        (ConsoleIcon::Unpin, t("nacos_console.unpin"))
                    } else {
                        (ConsoleIcon::Pin, t("nacos_console.pin"))
                    };
                    // 已置顶用警示橙醒目提示，未置顶用当前色。
                    let pin_color = if is_pinned {
                        palette.warning
                    } else {
                        palette.text_secondary
                    };
                    if widgets::icon_button(ui, pin_icon.glyph(), pin_tooltip, pin_color, 22.0)
                        .clicked()
                    {
                        *action = Some(NacosConsoleAction::TogglePin(service.name.clone()));
                    }
                    ui.label(
                        theme::rich(TextRole::Secondary, service_summary(service))
                            .color(palette.hint),
                    );
                });
            });
            ui.add_space(4.0);
            widgets::divider(ui);
            for (index, instance) in service.instances.iter().enumerate() {
                let alias = aliases
                    .get(instance_ip(&instance.name))
                    .map(String::as_str)
                    .unwrap_or("");
                instance_row(
                    ui,
                    service,
                    instance,
                    alias,
                    index % 2 == 1,
                    palette,
                    allow_write,
                    operation,
                    editor,
                    action,
                );
            }
        });
    widgets::paint_edge_highlight(ui, card_frame.response.rect, 10.0, palette.edge_highlight);
}

/// 服务标题右侧统计：`端口 8848 · 12/15 在线`。
fn service_summary(service: &ServiceCard) -> String {
    let counts = format!(
        "{}/{} {}",
        service.online,
        service.total,
        t("preview.service_online_count")
    );
    if service.port.trim().is_empty() {
        counts
    } else {
        format!(
            "{} {} · {}",
            t("preview.service_port"),
            service.port,
            counts
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn instance_row(
    ui: &mut egui::Ui,
    service: &ServiceCard,
    instance: &InstanceCard,
    alias: &str,
    alternate: bool,
    palette: &SettingsPalette,
    allow_write: bool,
    operation: &mut NacosOperationState,
    editor: &mut AliasEditState,
    action: &mut Option<NacosConsoleAction>,
) {
    let background = if alternate {
        palette.nav_hover
    } else {
        Color32::TRANSPARENT
    };
    let color = instance_color(instance, palette);
    let endpoint = instance.name.as_str();
    let ip = instance_ip(endpoint);
    // 最近上线时间：有值才展示，紧跟备注名之后，用小号提示色。
    let last_online = instance_last_online(instance);
    egui::Frame::NONE
        .fill(background)
        .corner_radius(6.0)
        .inner_margin(Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if editor.is_editing(ip) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").size(9.0).color(color));
                    ui.label(
                        RichText::new(ip)
                            .font(FontId::monospace(12.0))
                            .color(palette.text),
                    );
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut editor.buffer)
                            .hint_text(t("preview.alias_placeholder"))
                            .desired_width(120.0),
                    );
                    let submitted = response.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if ui.small_button(t("preview.alias_save")).clicked() || submitted {
                        if let Some(edit) = editor.commit() {
                            *action = Some(NacosConsoleAction::SetInstanceAlias(edit));
                        }
                    }
                    if ui.small_button(t("preview.alias_cancel")).clicked() {
                        editor.cancel();
                    }
                });
                return;
            }
            if allow_write && operation.is_running(&service.name, endpoint) {
                // 执行中仍展示乐观更新后的颜色，点击后立刻能看到上线/离线。
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").size(9.0).color(color));
                    ui.label(RichText::new(ip).font(FontId::monospace(12.0)).color(color));
                    if !alias.is_empty() {
                        ui.label(theme::rich(TextRole::Secondary, alias).color(palette.accent));
                    }
                    if let Some(last_online) = last_online {
                        ui.label(theme::rich(TextRole::Caption, last_online).color(palette.hint));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            theme::rich(TextRole::Caption, t("preview.operation_pending"))
                                .color(palette.hint),
                        );
                    });
                });
                return;
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("●").size(9.0).color(color));
                ui.label(RichText::new(ip).font(FontId::monospace(12.0)).color(color));
                if !alias.is_empty() {
                    ui.label(theme::rich(TextRole::Secondary, alias).color(palette.accent));
                }
                if let Some(last_online) = last_online {
                    ui.label(theme::rich(TextRole::Caption, last_online).color(palette.hint));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if allow_write {
                        let (icon, tooltip) = if instance.online {
                            (ConsoleIcon::Offline, t("preview.instance_offline_action"))
                        } else {
                            (ConsoleIcon::Online, t("preview.instance_online_action"))
                        };
                        if widgets::icon_button(
                            ui,
                            icon.glyph(),
                            tooltip,
                            palette.text_secondary,
                            18.0,
                        )
                        .clicked()
                        {
                            if let Some(write) = operation.begin_write(
                                &service.name,
                                endpoint,
                                instance.cluster.as_str(),
                                !instance.online,
                            ) {
                                *action = Some(NacosConsoleAction::NacosInstanceWrite(write));
                            }
                        }
                    }
                    // 备注编辑只保留「备注」按钮，整行不再可点。
                    if widgets::icon_button(
                        ui,
                        ConsoleIcon::Alias.glyph(),
                        t("nacos_console.alias_action"),
                        palette.text_secondary,
                        18.0,
                    )
                    .clicked()
                    {
                        editor.begin(ip, alias);
                    }
                });
            });
        });
}

/// 实例状态点颜色：三态语义由 [`instance_tone`] 统一决定。
fn instance_color(instance: &InstanceCard, palette: &SettingsPalette) -> Color32 {
    match instance_tone(instance) {
        StatusTone::Good => palette.success,
        StatusTone::Warning => palette.warning,
        StatusTone::Critical => palette.danger,
        StatusTone::Neutral => palette.text_secondary,
    }
}

struct ConsoleViewport {
    id: egui::ViewportId,
    /// 隐藏创建后的首帧显示标记，避免系统白刷擦出白屏。
    revealed: Arc<AtomicBool>,
}

/// 根窗口每帧写入、弹窗回调读取的展示数据。
#[derive(Default)]
struct ConsoleFrame {
    link: Option<String>,
    aliases: InstanceAliasMap,
    allow_write: bool,
    pinned: Vec<String>,
    /// 目标屏工作区高度（逻辑点）：窗口自动高度的上限。
    max_height: f32,
    /// 目标屏工作区顶部（逻辑点），用于自动高度后重新垂直居中。
    work_top: f32,
}

/// 刷新进度条的最短展示时长：避免极快返回时一闪而过。
const REFRESH_MIN_VISIBLE: Duration = Duration::from_millis(600);
/// 刷新进度条兜底超时：插件失败或超时时不永久停留。
const REFRESH_TIMEOUT: Duration = Duration::from_secs(15);

/// 一次 F5/刷新按钮的进度状态。
#[derive(Clone, Copy, Debug)]
struct RefreshCycle {
    started: Instant,
    /// 收到刷新后新快照的时刻；`None` 表示仍在等待插件返回。
    finished_at: Option<Instant>,
}

impl RefreshCycle {
    fn start(now: Instant) -> Self {
        Self {
            started: now,
            finished_at: None,
        }
    }

    /// 插件已回传新卡片：标记完成，但进度条仍满足最短展示时长。
    fn finish(&mut self, now: Instant) {
        self.finished_at.get_or_insert(now);
    }

    /// 进度条是否继续显示；未完成时按兜底超时结束。
    fn active(&self, now: Instant) -> bool {
        match self.finished_at {
            None => now.saturating_duration_since(self.started) < REFRESH_TIMEOUT,
            Some(finished) => now.saturating_duration_since(finished) < REFRESH_MIN_VISIBLE,
        }
    }
}

/// 弹窗回调写、根窗口读取的交互状态。
#[derive(Default)]
struct ConsoleUiState {
    close: bool,
    open_url: Option<String>,
    alias_edit: Option<InstanceAliasEdit>,
    /// 待根窗口投递给插件的实例上下线操作。
    write: Option<NacosInstanceWrite>,
    /// F5：请求根窗口立即刷新 Nacos 轮询。
    refresh: bool,
    /// F5/刷新按钮触发的进度条状态。
    refreshing: Option<RefreshCycle>,
    /// 待根窗口切换置顶的服务名。
    toggle_pin: Option<String>,
    /// 待根窗口打开设置页的「插件 → Nacos 监控」定位。
    open_settings: bool,
    /// 确认中/执行中的上下线交互状态。
    operation: NacosOperationState,
    /// 根窗口通知：写操作已结束，结束「操作中…」。
    action_finished: bool,
    /// 已应用的窗口高度（逻辑点）：内容高度变化时才发 InnerSize，避免覆盖用户拖拽。
    last_height: Option<f32>,
    /// 内容进场淡入起点（首次绘制时刻）。
    intro_started: Option<Instant>,
}

/// 应用内 Nacos 控制台弹窗（独立 deferred viewport）。
pub struct NacosConsole {
    viewport: Option<ConsoleViewport>,
    position: egui::Pos2,
    size: egui::Vec2,
    /// 目标屏工作区（逻辑点）：顶与高；用于窗口自动高度的上限与重新居中。
    work_top: f32,
    work_height: f32,
    serial: u64,
    /// 应用 logo，用于弹窗任务栏图标，与主窗口保持一致。
    icon: Option<egui::IconData>,
    frame: Arc<Mutex<ConsoleFrame>>,
    shared: Arc<Mutex<ConsoleUiState>>,
}

impl Default for NacosConsole {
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

impl NacosConsole {
    /// 打开（或重新定位）弹窗；`work` 为物理像素工作区，`scale` 为该屏 DPI 缩放，
    /// `width_pts` 为期望宽度（跟随设置窗口），屏幕放不下时自动收窄。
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
        // 窗口上限统一收敛到 900，屏幕再高也不超过，超出内容靠内部滚动。
        self.work_height = work_height.min(CONSOLE_MAX_HEIGHT_PTS);
        if let Ok(mut frame) = self.frame.lock() {
            frame.link = link;
            frame.aliases.clear();
        }
        if let Ok(mut state) = self.shared.lock() {
            *state = ConsoleUiState::default();
        }
        clear_editor(ctx);
        self.serial = self.serial.wrapping_add(1);
        self.viewport = Some(ConsoleViewport {
            id: egui::ViewportId::from_hash_of(("bubble-tool-nacos-console", self.serial)),
            revealed: Arc::new(AtomicBool::new(false)),
        });
        ctx.request_repaint();
    }

    /// 弹窗是否处于打开状态（根窗口据此决定是否同步备注名）。
    pub fn is_open(&self) -> bool {
        self.viewport.is_some()
    }

    /// 根窗口通知：写操作已结束，结束卡片上的「操作中…」。
    pub fn finish_action(&self) {
        if let Ok(mut state) = self.shared.lock() {
            state.action_finished = true;
        }
    }

    /// 结果到达时唤醒弹窗重绘。
    pub fn request_repaint(&self, ctx: &egui::Context) {
        if let Some(viewport) = self.viewport.as_ref() {
            ctx.request_repaint_of(viewport.id);
        }
    }

    /// 插件回传新卡片：结束 F5/刷新按钮的等待阶段（进度条仍展示最短时长）。
    pub fn finish_refresh(&self) {
        if let Ok(mut state) = self.shared.lock() {
            if let Some(cycle) = state.refreshing.as_mut() {
                cycle.finish(Instant::now());
            }
        }
    }

    /// 关闭弹窗并停止登记 viewport。
    pub fn close(&mut self, ctx: &egui::Context) {
        if let Some(viewport) = self.viewport.take() {
            ctx.send_viewport_cmd_to(viewport.id, egui::ViewportCommand::Visible(false));
        }
        if let Ok(mut frame) = self.frame.lock() {
            frame.aliases.clear();
        }
        if let Ok(mut state) = self.shared.lock() {
            *state = ConsoleUiState::default();
        }
        clear_editor(ctx);
    }

    /// 根窗口每帧调用：登记 viewport、同步备注名并返回待执行动作。
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        aliases: &InstanceAliasMap,
        allow_write: bool,
        pinned: &[String],
    ) -> Option<NacosConsoleAction> {
        let viewport = self.viewport.as_ref().map(|viewport| viewport.id)?;
        if let Ok(mut frame) = self.frame.lock() {
            frame.aliases = aliases.clone();
            frame.allow_write = allow_write;
            frame.pinned = pinned.to_vec();
            frame.max_height = self.work_height;
            frame.work_top = self.work_top;
        }
        // 先取出待执行动作，但仍然要在本帧登记 viewport：
        // 未登记的 child viewport 会在帧末被移除，导致窗口闪断/丢失尺寸。
        let mut pending = None;
        if let Ok(mut state) = self.shared.lock() {
            if state.close {
                state.close = false;
                self.viewport = None;
                ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Visible(false));
                clear_editor(ctx);
                return None;
            }
            if let Some(url) = state.open_url.take() {
                pending = Some(NacosConsoleAction::OpenUrl(url));
            } else if let Some(edit) = state.alias_edit.take() {
                pending = Some(NacosConsoleAction::SetInstanceAlias(edit));
            } else if let Some(write) = state.write.take() {
                pending = Some(NacosConsoleAction::NacosInstanceWrite(write));
            } else if let Some(service) = state.toggle_pin.take() {
                pending = Some(NacosConsoleAction::TogglePin(service));
            } else if state.refresh {
                state.refresh = false;
                pending = Some(NacosConsoleAction::Refresh);
            } else if state.open_settings {
                state.open_settings = false;
                pending = Some(NacosConsoleAction::OpenSettings);
            }
        }

        let viewport = self.viewport.as_ref()?;
        let builder = egui::ViewportBuilder::default()
            .with_title(t("nacos_console.title"))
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
            console_window(ctx, class, &frame, &shared, &revealed);
        });
        pending
    }
}

/// deferred viewport 回调：绘制卡片内容，交互写入共享状态并唤醒根窗口。
fn console_window(
    ctx: &egui::Context,
    class: ViewportClass,
    frame: &Mutex<ConsoleFrame>,
    shared: &Mutex<ConsoleUiState>,
    revealed: &AtomicBool,
) {
    if !matches!(class, ViewportClass::Deferred) {
        tracing::warn!("当前后端不支持 deferred viewport，Nacos 控制台无法独立显示");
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
    let (link, aliases, allow_write, pinned, max_height, work_top) = frame
        .lock()
        .map(|frame| {
            (
                frame.link.clone(),
                frame.aliases.clone(),
                frame.allow_write,
                frame.pinned.clone(),
                frame.max_height,
                frame.work_top,
            )
        })
        .unwrap_or_default();
    let mut operation = shared
        .lock()
        .map(|state| state.operation.clone())
        .unwrap_or_default();
    let action_finished = shared
        .lock()
        .ok()
        .map(|mut state| std::mem::take(&mut state.action_finished))
        .unwrap_or(false);
    // 刷新进度条：插件回传新卡片（finish_refresh）后仍保证最短展示时长。
    let mut refreshing = shared.lock().ok().and_then(|state| state.refreshing);
    if let Some(cycle) = refreshing.as_ref() {
        if !cycle.active(now) {
            refreshing = None;
        }
    }
    if refreshing.is_some() {
        // 加快根窗口收取插件事件，刷新结束后及时关闭进度条。
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    if !allow_write {
        operation.clear_pending();
    }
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
                            &NacosConsoleView {
                                snapshot: snapshot.as_ref(),
                                aliases: &aliases,
                                link: link.as_deref(),
                                allow_write,
                                action_finished,
                                pinned: &pinned,
                                refreshing: refreshing.is_some(),
                            },
                            &mut operation,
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
    // 最大化时窗口铺满显示器（宽度会变），此时绝不能发 InnerSize：
    // winit 的 request_inner_size 会顺手清除 MAXIMIZED 标志，把窗口打回普通尺寸。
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
    let requested_close = matches!(requested, Some(NacosConsoleAction::Close));
    if let Ok(mut state) = shared.lock() {
        state.operation = operation;
        state.refreshing = refreshing;
        match requested {
            Some(NacosConsoleAction::OpenUrl(url)) => {
                state.open_url = Some(url);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            Some(NacosConsoleAction::SetInstanceAlias(edit)) => {
                state.alias_edit = Some(edit);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            Some(NacosConsoleAction::NacosInstanceWrite(write)) => {
                state.write = Some(write);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            Some(NacosConsoleAction::Refresh) => {
                state.refresh = true;
                state.refreshing = Some(RefreshCycle::start(Instant::now()));
                ctx.request_repaint_of(egui::ViewportId::ROOT);
                // 立刻重绘弹窗，进度条不等下一次定时刷新。
                ctx.request_repaint();
            }
            Some(NacosConsoleAction::TogglePin(service)) => {
                state.toggle_pin = Some(service);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            Some(NacosConsoleAction::OpenSettings) => {
                state.open_settings = true;
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            Some(NacosConsoleAction::Close) | None => {}
        }
        if close_requested || requested_close {
            state.close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }
    // 弹窗可见时每秒重绘：快照与「N 秒前更新」保持新鲜；进场淡入期间保持 60fps。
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

    fn service() -> ServiceCard {
        ServiceCard {
            name: "svc-a".to_owned(),
            port: "8080".to_owned(),
            online: 1,
            total: 1,
            instances: vec![InstanceCard {
                name: "10.0.0.1:8080".to_owned(),
                online: true,
                healthy: true,
                weight: "1".to_owned(),
                cluster: "ShenZhen".to_owned(),
                last_online: String::new(),
            }],
        }
    }

    fn snapshot(services: Vec<ServiceCard>) -> StatusSnapshot {
        StatusSnapshot {
            cards: vec![StatusCard {
                id: NACOS_PLUGIN_ID.to_owned(),
                title: "Nacos".to_owned(),
                items: Vec::new(),
                tone: StatusTone::Neutral,
                category: Some(PluginCategory::Middleware),
                services,
                builds: Vec::new(),
                link: Some("http://127.0.0.1:8848/nacos".to_owned()),
                refreshed_at_unix: Some(0),
            }],
            captured_at: Instant::now(),
        }
    }

    /// 运行一帧并返回可见文字及其矩形；`click` 为点击坐标。
    fn run(
        ctx: &egui::Context,
        view: &NacosConsoleView<'_>,
        click: Option<egui::Pos2>,
    ) -> (Vec<(String, egui::Rect)>, Option<NacosConsoleAction>) {
        let (texts, action, _) = run_collect(ctx, view, click, &mut NacosOperationState::default());
        (texts, action)
    }

    /// 同上，但允许指定上下线交互状态并保留绘制输出。
    fn run_collect(
        ctx: &egui::Context,
        view: &NacosConsoleView<'_>,
        click: Option<egui::Pos2>,
        operation: &mut NacosOperationState,
    ) -> (
        Vec<(String, egui::Rect)>,
        Option<NacosConsoleAction>,
        egui::FullOutput,
    ) {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(880.0, 640.0),
            )),
            ..Default::default()
        };
        if let Some(pos) = click {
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
        let mut action = None;
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                action = console_ui(ui, view, operation);
            });
        });
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(shape) = &clipped.shape {
                texts.push((
                    shape.galley.text().to_owned(),
                    shape.galley.rect.translate(shape.pos.to_vec2()),
                ));
            }
        }
        (texts, action, output)
    }

    fn find_rect(texts: &[(String, egui::Rect)], label: &str) -> egui::Rect {
        texts
            .iter()
            .find(|(text, _)| text.trim() == label)
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| panic!("未找到文字 {label:?}"))
    }

    #[test]
    fn console_lists_services_and_instances() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let snapshot = snapshot(vec![service()]);
        let aliases = InstanceAliasMap::new();
        let view = NacosConsoleView {
            snapshot: Some(&snapshot),
            aliases: &aliases,
            link: Some("http://127.0.0.1:8848/nacos"),
            allow_write: false,
            action_finished: false,
            refreshing: false,
            pinned: &[],
        };
        let (texts, action) = run(&ctx, &view, None);
        assert!(action.is_none(), "无点击时不应产生动作");
        let pin_glyph = ConsoleIcon::Pin.glyph().to_string();
        let alias_glyph = ConsoleIcon::Alias.glyph().to_string();
        let refresh_glyph = ConsoleIcon::Refresh.glyph().to_string();
        let settings_glyph = ConsoleIcon::Settings.glyph().to_string();
        let external_glyph = ConsoleIcon::ExternalLink.glyph().to_string();
        for label in [
            t("nacos_console.title"),
            t("nacos_console.footer_connected"),
            "svc-a",
            "10.0.0.1",
            pin_glyph.as_str(),
            alias_glyph.as_str(),
            refresh_glyph.as_str(),
            settings_glyph.as_str(),
            external_glyph.as_str(),
        ] {
            assert!(
                texts.iter().any(|(text, _)| text.trim() == label),
                "缺少 {label:?}：{texts:?}"
            );
        }
        assert!(
            !texts
                .iter()
                .any(|(text, _)| text.trim() == t("preview.close")),
            "头部不再渲染关闭按钮：{texts:?}"
        );
        assert!(
            texts.iter().any(|(text, _)| text.starts_with("上次刷新 ")),
            "顶部应显示「上次刷新 <时间>」：{texts:?}"
        );
    }

    #[test]
    fn console_uses_three_columns() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let mut services = Vec::new();
        for index in 0..6 {
            let mut card = service();
            card.name = format!("svc-{index}");
            services.push(card);
        }
        let snapshot = snapshot(services);
        let aliases = InstanceAliasMap::new();
        let view = NacosConsoleView {
            snapshot: Some(&snapshot),
            aliases: &aliases,
            link: Some("http://127.0.0.1:8848/nacos"),
            allow_write: false,
            action_finished: false,
            refreshing: false,
            pinned: &[],
        };
        let (texts, _) = run(&ctx, &view, None);
        let y_of = |name: &str| {
            texts
                .iter()
                .find(|(text, _)| text.trim() == name)
                .map(|(_, rect)| rect.center().y)
                .unwrap_or_else(|| panic!("缺少服务名 {name}：{texts:?}"))
        };
        assert!(
            (y_of("svc-0") - y_of("svc-1")).abs() < 1.0,
            "前两张服务卡应同行：{texts:?}"
        );
        assert!(
            (y_of("svc-0") - y_of("svc-2")).abs() < 1.0,
            "前三张服务卡应同行：{texts:?}"
        );
        assert!(
            y_of("svc-3") > y_of("svc-0") + 10.0,
            "第四张服务卡应进入第二行：{texts:?}"
        );
    }

    #[test]
    fn clicking_refresh_button_requests_a_refresh() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let snapshot = snapshot(vec![service()]);
        let aliases = InstanceAliasMap::new();
        let view = NacosConsoleView {
            snapshot: Some(&snapshot),
            aliases: &aliases,
            link: Some("http://127.0.0.1:8848/nacos"),
            allow_write: false,
            action_finished: false,
            refreshing: false,
            pinned: &[],
        };
        let (texts, _) = run(&ctx, &view, None);
        let button = find_rect(&texts, ConsoleIcon::Refresh.glyph().to_string().as_str());
        let (_, action) = run(&ctx, &view, Some(button.center()));
        assert_eq!(action, Some(NacosConsoleAction::Refresh));
    }

    #[test]
    fn clicking_settings_button_requests_open_settings() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let snapshot = snapshot(vec![service()]);
        let aliases = InstanceAliasMap::new();
        let view = NacosConsoleView {
            snapshot: Some(&snapshot),
            aliases: &aliases,
            link: Some("http://127.0.0.1:8848/nacos"),
            allow_write: false,
            action_finished: false,
            refreshing: false,
            pinned: &[],
        };
        let (texts, _) = run(&ctx, &view, None);
        let button = find_rect(&texts, ConsoleIcon::Settings.glyph().to_string().as_str());
        let (_, action) = run(&ctx, &view, Some(button.center()));
        assert_eq!(action, Some(NacosConsoleAction::OpenSettings));
    }

    #[test]
    fn console_shows_empty_state_without_services() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let snapshot = snapshot(Vec::new());
        let aliases = InstanceAliasMap::new();
        let view = NacosConsoleView {
            snapshot: Some(&snapshot),
            aliases: &aliases,
            link: None,
            allow_write: false,
            action_finished: false,
            refreshing: false,
            pinned: &[],
        };
        let (texts, _) = run(&ctx, &view, None);
        assert!(
            texts
                .iter()
                .any(|(text, _)| text.trim() == t("nacos_console.empty")),
            "无服务时应展示空态：{texts:?}"
        );
        let external_glyph = ConsoleIcon::ExternalLink.glyph().to_string();
        assert!(
            !texts.iter().any(|(text, _)| text.trim() == external_glyph),
            "没有链接时不渲染网页控制台按钮"
        );
    }

    #[test]
    fn clicking_alias_button_saves_inline_edit() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let snapshot = snapshot(vec![service()]);
        let aliases = InstanceAliasMap::new();
        let view = NacosConsoleView {
            snapshot: Some(&snapshot),
            aliases: &aliases,
            link: Some("http://127.0.0.1:8848/nacos"),
            allow_write: false,
            action_finished: false,
            refreshing: false,
            pinned: &[],
        };

        let (texts, _) = run(&ctx, &view, None);
        let alias_glyph = ConsoleIcon::Alias.glyph().to_string();
        let button = find_rect(&texts, &alias_glyph);
        let (_, action) = run(&ctx, &view, Some(button.center()));
        assert!(action.is_none(), "点击备注只进入编辑态");

        let (texts, _) = run(&ctx, &view, None);
        assert!(
            texts
                .iter()
                .any(|(text, _)| text.trim() == t("preview.alias_save")),
            "编辑态应显示保存按钮：{texts:?}"
        );
        let save = find_rect(&texts, t("preview.alias_save"));
        let (_, action) = run(&ctx, &view, Some(save.center()));
        assert_eq!(
            action,
            Some(NacosConsoleAction::SetInstanceAlias(InstanceAliasEdit {
                plugin_id: NACOS_PLUGIN_ID.to_owned(),
                ip: "10.0.0.1".to_owned(),
                alias: String::new(),
            })),
            "保存后应产出写回请求"
        );
    }

    #[test]
    fn clicking_instance_row_does_not_start_alias_edit() {
        // 备注编辑只保留「备注」按钮：点 IP 行其它位置不进入编辑态。
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let snapshot = snapshot(vec![service()]);
        let aliases = InstanceAliasMap::new();
        let pinned: Vec<String> = Vec::new();
        let view = NacosConsoleView {
            snapshot: Some(&snapshot),
            aliases: &aliases,
            link: Some("http://127.0.0.1:8848/nacos"),
            allow_write: false,
            action_finished: false,
            refreshing: false,
            pinned: &pinned,
        };
        let (texts, _) = run(&ctx, &view, None);
        let ip = find_rect(&texts, "10.0.0.1");
        let (_, action) = run(&ctx, &view, Some(ip.center()));
        assert!(action.is_none(), "整行点击不应产出动作");
        let (texts, _) = run(&ctx, &view, None);
        assert!(
            !texts
                .iter()
                .any(|(text, _)| text.trim() == t("preview.alias_save")),
            "整行点击不应进入备注编辑：{texts:?}"
        );
    }

    #[test]
    fn clicking_pin_toggles_service_pin() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let snapshot = snapshot(vec![service()]);
        let aliases = InstanceAliasMap::new();
        let pinned: Vec<String> = Vec::new();
        let view = NacosConsoleView {
            snapshot: Some(&snapshot),
            aliases: &aliases,
            link: Some("http://127.0.0.1:8848/nacos"),
            allow_write: false,
            action_finished: false,
            refreshing: false,
            pinned: &pinned,
        };
        let (texts, _) = run(&ctx, &view, None);
        let pin_glyph = ConsoleIcon::Pin.glyph().to_string();
        let pin = find_rect(&texts, &pin_glyph);
        let (_, action) = run(&ctx, &view, Some(pin.center()));
        assert_eq!(
            action,
            Some(NacosConsoleAction::TogglePin("svc-a".to_owned()))
        );
    }

    #[test]
    fn clicking_write_button_executes_without_confirm() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let snapshot = snapshot(vec![service()]);
        let aliases = InstanceAliasMap::new();
        let pinned: Vec<String> = Vec::new();
        let view = NacosConsoleView {
            snapshot: Some(&snapshot),
            aliases: &aliases,
            link: Some("http://127.0.0.1:8848/nacos"),
            allow_write: true,
            action_finished: false,
            refreshing: false,
            pinned: &pinned,
        };
        let (texts, _) = run(&ctx, &view, None);
        let offline_glyph = ConsoleIcon::Offline.glyph().to_string();
        let offline = find_rect(&texts, &offline_glyph);
        let (_, action) = run(&ctx, &view, Some(offline.center()));
        assert_eq!(
            action,
            Some(NacosConsoleAction::NacosInstanceWrite(NacosInstanceWrite {
                service: "svc-a".to_owned(),
                ip: "10.0.0.1".to_owned(),
                port: 8080,
                cluster: "ShenZhen".to_owned(),
                enable: false,
            })),
            "控制台点击上下线应直接产出写请求，无需二次确认"
        );
    }

    #[test]
    fn refresh_cycle_keeps_progress_visible_after_result() {
        let start = Instant::now();
        let mut cycle = RefreshCycle::start(start);
        assert!(cycle.active(start), "刷新开始后应显示进度条");
        cycle.finish(start + Duration::from_millis(100));
        assert!(
            cycle.active(start + Duration::from_millis(500)),
            "结果返回后仍保证最短展示时长"
        );
        assert!(
            !cycle.active(start + Duration::from_millis(800)),
            "超过最短展示时长后关闭进度条"
        );

        let cycle = RefreshCycle::start(start);
        assert!(
            !cycle.active(start + REFRESH_TIMEOUT),
            "插件无响应时进度条应超时关闭"
        );
    }

    #[test]
    fn refreshing_draws_green_progress_on_divider() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let snapshot = snapshot(vec![service()]);
        let aliases = InstanceAliasMap::new();
        let view = NacosConsoleView {
            snapshot: Some(&snapshot),
            aliases: &aliases,
            link: Some("http://127.0.0.1:8848/nacos"),
            allow_write: false,
            action_finished: false,
            refreshing: true,
            pinned: &[],
        };
        let (_, _, output) = run_collect(&ctx, &view, None, &mut NacosOperationState::default());
        let green = theme::settings_palette(ctx.style().visuals.dark_mode).success;
        let green_progress = output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::epaint::Shape::Rect(rect) if rect.fill == green)
        });
        assert!(green_progress, "刷新中应在分隔线上绘制绿色进度条");
    }

    #[test]
    fn running_write_keeps_offline_color_without_status_text() {
        // 点击上下线后乐观更新立即生效：执行中 IP 与状态点同色，且不再出现状态词。
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let mut offline = service();
        offline.online = 0;
        let instance = &mut offline.instances[0];
        instance.online = false;
        instance.healthy = false;
        let snapshot = snapshot(vec![offline]);
        let aliases = InstanceAliasMap::new();
        let view = NacosConsoleView {
            snapshot: Some(&snapshot),
            aliases: &aliases,
            link: Some("http://127.0.0.1:8848/nacos"),
            allow_write: true,
            action_finished: false,
            refreshing: false,
            pinned: &[],
        };
        let mut operation = NacosOperationState::default();
        assert!(
            operation
                .begin_write("svc-a", "10.0.0.1:8080", "ShenZhen", true)
                .is_some(),
            "执行态应接受写请求"
        );
        let (texts, action, output) = run_collect(&ctx, &view, None, &mut operation);
        assert!(action.is_none());
        let danger = theme::settings_palette(ctx.style().visuals.dark_mode).danger;
        // 颜色落在 galley 的段落格式上，而非 override_text_color。
        let ip_colored = output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::epaint::Shape::Text(shape)
                if shape.galley.text() == "10.0.0.1"
                    && shape
                        .galley
                        .job
                        .sections
                        .first()
                        .is_some_and(|section| section.format.color == danger))
        });
        assert!(ip_colored, "执行中离线实例 IP 应为红色");
        assert!(
            !texts
                .iter()
                .any(|(text, _)| text.trim() == t("preview.instance_offline")),
            "实例行不再显示离线文字：{texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|(text, _)| text.trim() == t("preview.operation_pending")),
            "执行中仍提示操作进行中：{texts:?}"
        );
    }
}
