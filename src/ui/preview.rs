//! 预览面板：托盘左键唤出的卡片式仪表板（plan.md §2.6、§5.7、#14）。
//!
//! 数据只读 [`StatusCardStore`](crate::core::sources::status_card::StatusCardStore)
//! 的共享快照（采样线程每秒写入，打开不新增请求）；面板自身是独立的无边框
//! viewport：贴托盘图标（失败回退主屏右下工作区）、置顶、不进任务栏，
//! 失焦或 Esc 关闭；点击卡片跳到性能区块所在的设置页。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText, Stroke, ViewportClass};

use crate::core::config::preview_card_visible;
use crate::core::plugins::config::InstanceAliasMap;
use crate::core::sources::status_card::{
    shared_store, StatusCard, StatusItem, StatusSnapshot, StatusTone,
};
use crate::i18n::{fill, t};
use crate::ui::bubble::layout::{RectPx, WorkAreaPx};
use crate::ui::settings::SettingsPage;
use crate::ui::theme;

/// 面板宽度（逻辑点）：plan.md §2.6「宽 400px」。
pub const PANEL_WIDTH_PTS: f32 = 400.0;
/// 空态的最小高度与内容过多时的上限（逻辑点）；超出后内部滚动。
pub const PANEL_MIN_HEIGHT_PTS: f32 = 240.0;
pub const PANEL_MAX_HEIGHT_PTS: f32 = 480.0;

/// 面板与托盘图标、工作区边缘的间距（逻辑点）。
const ICON_GAP_PTS: f32 = 8.0;
const WORK_MARGIN_PTS: f32 = 12.0;
/// 标题栏、每张卡片、键值行与底部提示的估算高度（逻辑点）。
const HEADER_HEIGHT_PTS: f32 = 76.0;
const CARD_BASE_HEIGHT_PTS: f32 = 62.0;
const ITEM_HEIGHT_PTS: f32 = 20.0;
const FOOTER_HEIGHT_PTS: f32 = 16.0;
/// 空白状态的内容估算高度。
const EMPTY_HEIGHT_PTS: f32 = 96.0;
/// 没有插件卡片时，占位提示行的高度（逻辑点）。
pub const NO_PLUGIN_HEIGHT_PTS: f32 = 36.0;
/// 卡片之间的间距（逻辑点）。
const CARD_GAP: f32 = 8.0;
/// 面板因子失焦关闭后，吞掉同一次托盘点击的宽限期。
pub const REOPEN_GRACE: Duration = Duration::from_millis(300);

/// 面板内触发的动作，由 `BubbleApp` 执行副作用（刷新采样/打开设置/关闭）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewAction {
    Close,
    Refresh,
    OpenSettings(SettingsTarget),
    /// 打开卡片附带的链接（如 Nacos 控制台）。
    OpenUrl(String),
    /// 实例行提交的备注名修改；根窗口写回插件配置并重启运行时。
    SetInstanceAlias(InstanceAliasEdit),
    /// 二次确认后的实例上下线请求；根窗口投递给插件 `onAction`。
    NacosInstanceWrite(NacosInstanceWrite),
}

/// 预览面板发起的 Nacos 实例上下线操作；参数已拆分为控制台接口所需字段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NacosInstanceWrite {
    pub service: String,
    pub ip: String,
    pub port: u16,
    pub cluster: String,
    /// `true` 为上线（enabled=true），`false` 为下线（enabled=false）。
    pub enable: bool,
}

/// 插件 `onAction` 回传的写操作结果，用于卡片内联展示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceOperationResult {
    pub ok: bool,
    pub message: String,
}

/// 官方 Nacos 插件 id：预览面板的实例行支持就地编辑备注名（#46）。
pub const NACOS_PLUGIN_ID: &str = "nacos.monitor";

/// 实例备注名修改请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceAliasEdit {
    pub plugin_id: String,
    pub service: String,
    pub endpoint: String,
    pub alias: String,
}

/// 面板锚定信息：托盘图标矩形（物理像素，可能拿不到）与目标显示器工作区。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewAnchor {
    pub icon: Option<RectPx>,
    pub work: WorkAreaPx,
    pub scale: f32,
}

/// 预览面板一帧的只读数据。
pub struct PreviewView<'a> {
    pub snapshot: Option<&'a StatusSnapshot>,
    pub now: Instant,
    /// 手动暂停或计划免打扰生效时，顶部显示状态条。
    pub paused: bool,
    /// 卡片可见性：`None` 为旧配置（全部可见），`Some` 为显式配置。
    pub card_visibility: Option<&'a BTreeMap<String, bool>>,
    /// 已扫描实例的备注名：`(服务名, IP:端口)` → 备注名。
    pub aliases: &'a InstanceAliasMap,
    /// Nacos 插件配置是否允许上下线；关闭时不渲染写操作按钮。
    pub allow_write: bool,
    /// 本次绘制的写操作结果；由根窗口经面板共享状态转交。
    pub operation_result: Option<&'a InstanceOperationResult>,
}

/// 实例行备注名就地编辑状态；由 egui 临时数据跨帧保存。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct AliasEditState {
    /// 正在编辑的 `(服务名, IP:端口)`。
    target: Option<(String, String)>,
    buffer: String,
}

impl AliasEditState {
    fn is_editing(&self, service: &str, endpoint: &str) -> bool {
        self.target
            .as_ref()
            .is_some_and(|(edited_service, edited_endpoint)| {
                edited_service == service && edited_endpoint == endpoint
            })
    }

    fn begin(&mut self, service: &str, endpoint: &str, alias: &str) {
        self.target = Some((service.to_owned(), endpoint.to_owned()));
        self.buffer = alias.to_owned();
    }

    fn cancel(&mut self) {
        self.target = None;
        self.buffer.clear();
    }

    /// 结束编辑并产出写回请求；空备注表示清除该实例的备注名。
    fn commit(&mut self) -> Option<InstanceAliasEdit> {
        let (service, endpoint) = self.target.take()?;
        let alias = self.buffer.trim().to_owned();
        self.buffer.clear();
        Some(InstanceAliasEdit {
            plugin_id: NACOS_PLUGIN_ID.to_owned(),
            service,
            endpoint,
            alias,
        })
    }
}

/// 实例备注名的只读查询表与就地编辑状态。
struct AliasEditor<'a> {
    aliases: &'a InstanceAliasMap,
    state: &'a mut AliasEditState,
}

/// 实例备注名编辑状态在 egui 临时数据中的键。
fn alias_editor_id() -> egui::Id {
    egui::Id::new("preview-instance-alias-editor")
}

/// 等待用户二次确认的实例上下线请求。
#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingInstanceOperation {
    service: String,
    endpoint: String,
    enable: bool,
}

/// Nacos 上下线交互状态：确认中、执行中与最近一次结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct NacosOperationState {
    confirm: Option<PendingInstanceOperation>,
    running: Option<PendingInstanceOperation>,
    result: Option<InstanceOperationResult>,
}

impl NacosOperationState {
    fn request_confirm(&mut self, service: &str, endpoint: &str, enable: bool) {
        self.confirm = Some(PendingInstanceOperation {
            service: service.to_owned(),
            endpoint: endpoint.to_owned(),
            enable,
        });
        self.result = None;
    }

    fn is_confirming(&self, service: &str, endpoint: &str) -> bool {
        self.confirm
            .as_ref()
            .is_some_and(|pending| pending.service == service && pending.endpoint == endpoint)
    }

    fn is_running(&self, service: &str, endpoint: &str) -> bool {
        self.running
            .as_ref()
            .is_some_and(|pending| pending.service == service && pending.endpoint == endpoint)
    }

    fn cancel(&mut self) {
        self.confirm = None;
    }

    /// 用户确认后产出写请求；未处于确认态时返回 `None`。
    fn take_confirmed_write(&mut self, cluster: &str) -> Option<NacosInstanceWrite> {
        let pending = self.confirm.take()?;
        let (ip, port) = split_endpoint(&pending.endpoint)?;
        self.running = Some(pending.clone());
        self.result = None;
        Some(NacosInstanceWrite {
            service: pending.service,
            ip,
            port,
            cluster: cluster.to_owned(),
            enable: pending.enable,
        })
    }

    /// 插件结果只作用于执行中的操作；预览面板重开后迟到的结果会被忽略。
    fn apply_result(&mut self, result: &InstanceOperationResult) {
        if self.running.take().is_some() {
            self.result = Some(result.clone());
        }
    }

    fn clear_pending(&mut self) {
        self.confirm = None;
        self.running = None;
    }
}

/// 预览卡片的跨帧状态：Nacos 卡展开与上下线交互。
#[derive(Clone, Debug, Default)]
struct PreviewCardState {
    expanded: BTreeSet<String>,
    operation: NacosOperationState,
}

fn card_state_id() -> egui::Id {
    egui::Id::new("preview-card-state")
}

/// 预览面板当前展开的卡片 id（跨帧保存在 egui 临时数据里，供打开时估算高度）。
pub fn expanded_cards(ctx: &egui::Context) -> BTreeSet<String> {
    ctx.data(|data| data.get_temp::<PreviewCardState>(card_state_id()))
        .map(|state| state.expanded)
        .unwrap_or_default()
}

/// 把 `IP:端口` 拆成控制台接口需要的 ip 与 port。
fn split_endpoint(endpoint: &str) -> Option<(String, u16)> {
    let (ip, port) = endpoint.rsplit_once(':')?;
    let port = port.parse::<u16>().ok().filter(|port| *port > 0)?;
    if ip.trim().is_empty() {
        return None;
    }
    Some((ip.to_owned(), port))
}

/// 面板开关状态机（纯逻辑，便于单测）。
///
/// 「失焦自动关闭」会先于托盘 `WM_LBUTTONUP` 处理同一次点击，若不设宽限期，
/// 这次点击又会把面板重新打开；[`REOPEN_GRACE`] 内的托盘点击被吞掉。
#[derive(Debug, Default)]
pub struct PreviewToggle {
    open: bool,
    last_closed: Option<Instant>,
}

impl PreviewToggle {
    /// 托盘左键：返回点击后面板是否应显示。
    pub fn on_tray_click(&mut self, now: Instant) -> bool {
        if self.open {
            self.close(now);
            return false;
        }
        if self
            .last_closed
            .is_some_and(|closed| now.saturating_duration_since(closed) < REOPEN_GRACE)
        {
            return false;
        }
        self.open = true;
        true
    }

    /// 面板已关闭（失焦、Esc、关闭按钮或跳设置）：记录时间供宽限期使用。
    pub fn on_panel_closed(&mut self, now: Instant) {
        if self.open {
            self.open = false;
            self.last_closed = Some(now);
        }
    }

    fn close(&mut self, now: Instant) {
        self.open = false;
        self.last_closed = Some(now);
    }
}

/// 按托盘图标矩形计算面板落点（物理像素，纯逻辑）。
///
/// 图标在任务栏下半区时面板贴在图标上方、右缘对齐图标右缘；任务栏在顶部
/// 时翻到图标下方。放不下时贴住工作区边缘；没有图标矩形时回退主屏右下。
pub fn panel_rect(icon: Option<RectPx>, work: WorkAreaPx, scale: f32, height_pts: f32) -> RectPx {
    let scale = valid_scale(scale);
    let width = (PANEL_WIDTH_PTS * scale).round().max(1.0) as i32;
    let height = (height_pts * scale).round().max(1.0) as i32;
    let gap = (ICON_GAP_PTS * scale).round() as i32;
    let margin = (WORK_MARGIN_PTS * scale).round() as i32;
    let max_x = (work.right - width).max(work.left);
    let max_y = (work.bottom - height).max(work.top);

    match icon {
        Some(icon) => {
            let x = (icon.right() - width).clamp(work.left, max_x);
            let icon_middle = icon.y + icon.height / 2;
            let work_middle = work.top + (work.bottom - work.top) / 2;
            let above = icon_middle >= work_middle;
            let preferred_y = if above {
                icon.y - gap - height
            } else {
                icon.bottom() + gap
            };
            let y = if above && preferred_y < work.top {
                (icon.bottom() + gap).clamp(work.top, max_y)
            } else if !above && preferred_y > max_y {
                (icon.y - gap - height).clamp(work.top, max_y)
            } else {
                preferred_y.clamp(work.top, max_y)
            };
            RectPx {
                x,
                y,
                width,
                height,
            }
        }
        None => RectPx {
            x: (work.right - width - margin).clamp(work.left, max_x),
            y: (work.bottom - height - margin).clamp(work.top, max_y),
            width,
            height,
        },
    }
}

/// 面板高度按可见卡片条目数估算（逻辑点）；空态取最小值，内容过多时内部滚动。
pub fn panel_height_pts(
    snapshot: Option<&StatusSnapshot>,
    visibility: Option<&BTreeMap<String, bool>>,
    expanded: &BTreeSet<String>,
) -> f32 {
    let cards = snapshot
        .map(|snapshot| visible_cards(&snapshot.cards, visibility))
        .unwrap_or_default();
    let (content, placeholder) = if cards.is_empty() {
        (EMPTY_HEIGHT_PTS, 0.0)
    } else {
        (
            cards
                .iter()
                .map(|card| card_height_pts(card, expanded.contains(&card.id)) + CARD_GAP)
                .sum(),
            // 只有性能/电量时，末尾还有一行「暂无插件卡片」占位。
            if cards.iter().any(|card| is_plugin_card(&card.id)) {
                0.0
            } else {
                NO_PLUGIN_HEIGHT_PTS
            },
        )
    };
    (HEADER_HEIGHT_PTS + content + placeholder + FOOTER_HEIGHT_PTS)
        .clamp(PANEL_MIN_HEIGHT_PTS, PANEL_MAX_HEIGHT_PTS)
}

/// 预览卡片点击后的设置目标：页面 + 可选的插件定位 id。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsTarget {
    pub page: SettingsPage,
    pub plugin: Option<String>,
}

/// 卡片 → 设置页：性能/电量在「通用」页；插件卡片打开「插件」页并定位到该插件。
pub fn card_settings_target(id: &str) -> SettingsTarget {
    if is_plugin_card(id) {
        SettingsTarget {
            page: SettingsPage::Plugins,
            plugin: Some(id.to_owned()),
        }
    } else {
        SettingsTarget {
            page: SettingsPage::General,
            plugin: None,
        }
    }
}

/// 内置卡片 id：性能与电量由原生采样生成，不属于插件。
pub const BUILTIN_CARD_IDS: [&str; 2] = ["performance", "battery"];

/// 是否为插件卡片；共享卡片里插件卡片的 id 即插件 id。
pub fn is_plugin_card(id: &str) -> bool {
    !BUILTIN_CARD_IDS.contains(&id)
}

/// 预览排序：性能、电量固定在前，插件卡片按标题排序（同标题按 id 保证稳定）。
pub fn ordered_cards(cards: &[StatusCard]) -> Vec<&StatusCard> {
    let mut ordered: Vec<&StatusCard> = cards.iter().collect();
    ordered.sort_by(|a, b| card_order_key(a).cmp(&card_order_key(b)));
    ordered
}

/// 按可见性过滤后的卡片，保留预览排序；不修改原始快照。
pub fn visible_cards<'a>(
    cards: &'a [StatusCard],
    visibility: Option<&BTreeMap<String, bool>>,
) -> Vec<&'a StatusCard> {
    ordered_cards(cards)
        .into_iter()
        .filter(|card| preview_card_visible(visibility, &card.id))
        .collect()
}

/// 预览面板顶部「管理卡片」按钮的目标页。
pub fn manage_cards_target() -> SettingsTarget {
    SettingsTarget {
        page: SettingsPage::Appearance,
        plugin: None,
    }
}

fn card_order_key(card: &StatusCard) -> (u8, &str, &str) {
    let rank = match card.id.as_str() {
        "performance" => 0,
        "battery" => 1,
        _ => 2,
    };
    (rank, card.title.as_str(), card.id.as_str())
}

/// 卡片中实际要显示的行：空字符串或纯空白值隐藏（如天气包无预警时的空值）。
pub fn visible_items(card: &StatusCard) -> impl Iterator<Item = &StatusItem> {
    card.items
        .iter()
        .filter(|item| !item.value.trim().is_empty())
}

/// 明细卡头部（图标+标题+更新时间+链接行）估算高度。
const SERVICE_CARD_BASE_PTS: f32 = 44.0;
/// 每个服务段（服务名 + 副标题）高度。
const SERVICE_HEADER_PTS: f32 = 34.0;
/// 每条实例行高度。
const INSTANCE_ROW_PTS: f32 = 18.0;
/// 「打开控制台」行高。
const CARD_LINK_ROW_PTS: f32 = 24.0;
/// Nacos 折叠态底部「点击卡片展开」提示行高度。
const NACOS_COLLAPSED_HINT_PTS: f32 = 18.0;

/// 卡片估算高度：明细卡（服务→实例）按行数计算，普通卡按条目数。
///
/// Nacos 卡片默认折叠，只显示摘要条目与展开提示；展开后才预留服务明细高度。
fn card_height_pts(card: &StatusCard, expanded: bool) -> f32 {
    if card.services.is_empty() {
        return CARD_BASE_HEIGHT_PTS + ITEM_HEIGHT_PTS * visible_items(card).count() as f32;
    }
    if card.id == NACOS_PLUGIN_ID && !expanded {
        return CARD_BASE_HEIGHT_PTS
            + ITEM_HEIGHT_PTS * visible_items(card).count() as f32
            + NACOS_COLLAPSED_HINT_PTS;
    }
    let mut height = SERVICE_CARD_BASE_PTS;
    for service in &card.services {
        height += SERVICE_HEADER_PTS + INSTANCE_ROW_PTS * service.instances.len() as f32;
    }
    if card.link.is_some() {
        height += CARD_LINK_ROW_PTS;
    }
    height
}

/// 插件包暂时没有图标资源时的占位图标（共享卡片模型不带 icon 字段）。
pub const PLUGIN_PLACEHOLDER_ICON: &str = "▣";

/// 卡片图标：内置卡片用色调圆点，插件卡片用占位图标。
pub fn card_icon(card: &StatusCard) -> &'static str {
    if is_plugin_card(&card.id) {
        PLUGIN_PLACEHOLDER_ICON
    } else {
        "●"
    }
}

/// 状态徽标文案；颜色由 [`tone_color`] 决定。
pub fn tone_label(tone: StatusTone) -> &'static str {
    match tone {
        StatusTone::Neutral => t("preview.tone.neutral"),
        StatusTone::Good => t("preview.tone.good"),
        StatusTone::Warning => t("preview.tone.warning"),
        StatusTone::Critical => t("preview.tone.critical"),
    }
}

/// 状态徽标色调 → 具体颜色（深浅色两套）。
pub fn tone_color(tone: StatusTone, dark: bool) -> Color32 {
    match (tone, dark) {
        (StatusTone::Neutral, true) => Color32::from_rgb(150, 150, 160),
        (StatusTone::Neutral, false) => Color32::from_rgb(110, 110, 120),
        (StatusTone::Good, true) => Color32::from_rgb(90, 200, 110),
        (StatusTone::Good, false) => Color32::from_rgb(30, 150, 70),
        (StatusTone::Warning, true) => Color32::from_rgb(240, 175, 60),
        (StatusTone::Warning, false) => Color32::from_rgb(190, 120, 30),
        (StatusTone::Critical, true) => Color32::from_rgb(245, 100, 90),
        (StatusTone::Critical, false) => Color32::from_rgb(190, 50, 40),
    }
}

/// 「更新于 N 秒前」文案；快照新鲜度 ≤5 秒，秒数不会很大。
pub fn updated_label(captured_at: Instant, now: Instant) -> String {
    let seconds = now.saturating_duration_since(captured_at).as_secs();
    fill(
        "preview.updated_seconds",
        &[("seconds", &seconds.to_string())],
    )
}

/// 绘制面板内容；返回本帧需要执行的动作。
///
/// 无头测试直接在 `egui::Context` 里调用，不依赖真实窗口。
pub fn preview_ui(ui: &mut egui::Ui, view: &PreviewView<'_>) -> Option<PreviewAction> {
    let dark = ui.visuals().dark_mode;
    let palette = theme::bubble_palette(dark);
    let mut action = None;
    let editor_id = alias_editor_id();
    let mut editor = ui
        .data(|data| data.get_temp::<AliasEditState>(editor_id))
        .unwrap_or_default();
    let state_id = card_state_id();
    let mut card_state = ui
        .data(|data| data.get_temp::<PreviewCardState>(state_id))
        .unwrap_or_default();
    if let Some(result) = view.operation_result {
        card_state.operation.apply_result(result);
    }
    if !view.allow_write {
        card_state.operation.clear_pending();
    }

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(t("preview.title"))
                .font(theme::title_font())
                .strong()
                .color(palette.title),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(t("preview.close")).clicked() {
                action = Some(PreviewAction::Close);
            }
            if ui.button(t("preview.refresh")).clicked() {
                action = Some(PreviewAction::Refresh);
            }
            if ui.button(t("preview.manage_cards")).clicked() {
                action = Some(PreviewAction::OpenSettings(manage_cards_target()));
            }
        });
    });
    if view.paused {
        ui.label(
            RichText::new(t("preview.paused"))
                .font(theme::body_font())
                .color(tone_color(StatusTone::Warning, dark)),
        );
    }
    ui.add_space(4.0);
    ui.separator();
    ui.add_space(2.0);

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| match view.snapshot {
            Some(snapshot) if !snapshot.cards.is_empty() => {
                let cards = visible_cards(&snapshot.cards, view.card_visibility);
                if cards.is_empty() {
                    if hidden_state(ui, &palette).clicked() {
                        action = Some(PreviewAction::OpenSettings(manage_cards_target()));
                    }
                    return;
                }
                let mut editor = AliasEditor {
                    aliases: view.aliases,
                    state: &mut editor,
                };
                for card in cards.iter() {
                    let is_nacos = card.id == NACOS_PLUGIN_ID;
                    let expanded = card_state.expanded.contains(&card.id);
                    let (response, row_clicked) = card_widget(
                        ui,
                        card,
                        snapshot.captured_at,
                        view.now,
                        &palette,
                        view.allow_write,
                        expanded,
                        &mut card_state.operation,
                        &mut action,
                        &mut editor,
                    );
                    if action.is_none() && !row_clicked && response.clicked() {
                        if is_nacos {
                            // Nacos 卡片就地展开/收起明细，不跳转设置页。
                            if expanded {
                                card_state.expanded.remove(&card.id);
                            } else {
                                card_state.expanded.insert(card.id.clone());
                            }
                        } else {
                            action =
                                Some(PreviewAction::OpenSettings(card_settings_target(&card.id)));
                        }
                    }
                    ui.add_space(CARD_GAP);
                }
                // 只有快照里确实没有插件卡片时才提示占位；插件卡被隐藏不算「暂无插件」。
                let has_plugin_card = snapshot.cards.iter().any(|card| is_plugin_card(&card.id));
                if !has_plugin_card && plugin_placeholder(ui, &palette).clicked() {
                    action = Some(PreviewAction::OpenSettings(SettingsTarget {
                        page: SettingsPage::Plugins,
                        plugin: None,
                    }));
                }
            }
            _ => empty_state(ui, &palette),
        });

    ui.data_mut(|data| data.insert_temp(editor_id, editor));
    ui.data_mut(|data| data.insert_temp(state_id, card_state));
    action
}

/// 面板在 viewport 回调里直接需要的运行期句柄。
///
/// 隐藏的根窗口收不到 `WM_PAINT`，面板不能等根窗口每帧转发数据或动作：
/// 刷新直接触发采样，快照直接读共享缓存；只有「跳设置」需要唤醒根窗口。
#[derive(Clone)]
pub struct PreviewRuntime {
    /// 「刷新」按钮：立即补采一次系统指标（不阻塞 UI）。
    pub refresh: Arc<dyn Fn() + Send + Sync>,
}

impl Default for PreviewRuntime {
    fn default() -> Self {
        Self {
            refresh: Arc::new(|| {}),
        }
    }
}

/// 面板回调的少量固定数据；快照每次绘制时从共享缓存现读。
struct PreviewFrame {
    paused: bool,
    card_visibility: Option<BTreeMap<String, bool>>,
    aliases: InstanceAliasMap,
    allow_write: bool,
    operation_result: Option<InstanceOperationResult>,
}

/// 面板内的待处理动作；deferred viewport 回调写，根 viewport 处理跳设置。
#[derive(Debug, Default)]
struct PanelUiState {
    close: bool,
    /// 待根窗口处理的打开链接请求。
    open_url: Option<String>,
    /// 待根窗口写回的实例备注名修改。
    alias_edit: Option<InstanceAliasEdit>,
    /// 待根窗口投递给插件的实例上下线操作。
    write: Option<NacosInstanceWrite>,
    /// 根窗口回传的插件写操作结果。
    operation_result: Option<InstanceOperationResult>,
    /// 面板自己关闭的时刻（Esc/失焦/关闭按钮），供托盘点击宽限期使用。
    closed_at: Option<Instant>,
    open_settings: Option<SettingsTarget>,
    /// 至少获得过一次焦点后才把「失焦」当作用户点击别处。
    focused_once: bool,
}

impl PanelUiState {
    fn request_close(&mut self, now: Instant) {
        self.close = true;
        self.closed_at = Some(now);
    }
}

/// 预览面板的 viewport 生命周期与运行期句柄（#14）。
pub struct PreviewPanel {
    toggle: PreviewToggle,
    runtime: PreviewRuntime,
    viewport: Option<egui::ViewportId>,
    rect: Option<RectPx>,
    scale: f32,
    shared: Arc<Mutex<PanelUiState>>,
    next_serial: u64,
}

impl PreviewPanel {
    pub fn new(runtime: PreviewRuntime) -> Self {
        Self {
            toggle: PreviewToggle::default(),
            runtime,
            viewport: None,
            rect: None,
            scale: 1.0,
            shared: Arc::new(Mutex::new(PanelUiState::default())),
            next_serial: 0,
        }
    }

    /// 托盘左键/二次启动：切换面板；返回切换后面板是否显示。
    pub fn toggle(
        &mut self,
        ctx: &egui::Context,
        now: Instant,
        anchor: PreviewAnchor,
        height_pts: f32,
    ) -> bool {
        // 面板可能已在自己的回调里关闭（Esc/失焦）；先同步状态再判定本次点击，
        // 否则会把「已关闭」误当成「仍然打开」。
        self.take_closed(ctx);
        if self.toggle.on_tray_click(now) {
            self.next_serial = self.next_serial.wrapping_add(1);
            self.viewport = Some(egui::ViewportId::from_hash_of((
                "bubble-tool-preview",
                self.next_serial,
            )));
            self.rect = Some(panel_rect(
                anchor.icon,
                anchor.work,
                anchor.scale,
                height_pts,
            ));
            self.scale = valid_scale(anchor.scale);
            self.shared = Arc::new(Mutex::new(PanelUiState::default()));
            true
        } else {
            if let Some(viewport) = self.viewport.take() {
                ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Visible(false));
            }
            self.rect = None;
            false
        }
    }

    /// 根窗口把插件写操作结果交给面板，在卡片内联展示。
    pub fn report_action_result(&self, ok: bool, message: String) {
        if let Ok(mut state) = self.shared.lock() {
            state.operation_result = Some(InstanceOperationResult { ok, message });
        }
    }

    /// 结果到达时唤醒面板重绘；根窗口保持隐藏，不显示设置页。
    pub fn request_repaint(&self, ctx: &egui::Context) {
        if let Some(viewport) = self.viewport {
            ctx.request_repaint_of(viewport);
        }
    }

    /// 根 viewport 每帧调用：处理面板动作并登记 viewport；返回需执行的动作。
    pub fn show(&mut self, ctx: &egui::Context, view: &PreviewView<'_>) -> Option<PreviewAction> {
        self.viewport?;
        if self.take_closed(ctx) {
            return None;
        }
        if let Some(page) = self.take_open_settings(ctx) {
            return Some(PreviewAction::OpenSettings(page));
        }
        if let Some(url) = self
            .shared
            .lock()
            .ok()
            .and_then(|mut state| state.open_url.take())
        {
            return Some(PreviewAction::OpenUrl(url));
        }
        if let Some(edit) = self
            .shared
            .lock()
            .ok()
            .and_then(|mut state| state.alias_edit.take())
        {
            return Some(PreviewAction::SetInstanceAlias(edit));
        }
        if let Some(write) = self
            .shared
            .lock()
            .ok()
            .and_then(|mut state| state.write.take())
        {
            return Some(PreviewAction::NacosInstanceWrite(write));
        }
        let operation_result = self
            .shared
            .lock()
            .ok()
            .and_then(|mut state| state.operation_result.take());

        let viewport = self.viewport?;
        let (Some(rect), scale) = (self.rect, self.scale) else {
            self.take_closed(ctx);
            return None;
        };
        let builder = egui::ViewportBuilder::default()
            .with_title(t("preview.title"))
            .with_inner_size([PANEL_WIDTH_PTS, rect.height as f32 / scale])
            .with_position(egui::pos2(rect.x as f32 / scale, rect.y as f32 / scale))
            .with_decorations(false)
            .with_resizable(false)
            .with_always_on_top()
            .with_taskbar(false)
            // 面板自身可获焦（Esc 与失焦关闭）；但绝不显示或激活设置窗口。
            .with_active(true)
            // 隐藏创建：Windows 会在首帧呈现前用默认白刷擦窗口，直接可见会白闪。
            .with_visible(false);

        let shared = self.shared.clone();
        let runtime = self.runtime.clone();
        let frame = PreviewFrame {
            paused: view.paused,
            card_visibility: view.card_visibility.cloned(),
            aliases: view.aliases.clone(),
            allow_write: view.allow_write,
            operation_result,
        };
        // 快照每秒由采样线程刷新；面板回调自行读取共享缓存并每秒重绘。
        ctx.request_repaint_of(viewport);
        let revealed = Arc::new(AtomicBool::new(false));
        ctx.show_viewport_deferred(viewport, builder, move |ctx, class| {
            preview_window(ctx, class, &shared, &runtime, &frame, &revealed);
        });
        None
    }

    /// 面板在自己的回调里关闭（Esc/失焦/关闭按钮）：同步开关状态并停止登记。
    fn take_closed(&mut self, ctx: &egui::Context) -> bool {
        let closed_at =
            self.shared.lock().ok().and_then(
                |state| {
                    if state.close {
                        state.closed_at
                    } else {
                        None
                    }
                },
            );
        let Some(closed_at) = closed_at else {
            return false;
        };
        if let Some(viewport) = self.viewport.take() {
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Visible(false));
        }
        self.toggle.on_panel_closed(closed_at);
        self.rect = None;
        true
    }

    /// 卡片跳设置：关闭面板并返回目标页，由根 viewport 切换设置页并显示窗口。
    fn take_open_settings(&mut self, ctx: &egui::Context) -> Option<SettingsTarget> {
        let page = self.shared.lock().ok()?.open_settings.take()?;
        if let Some(viewport) = self.viewport.take() {
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Visible(false));
        }
        self.toggle.on_panel_closed(Instant::now());
        self.rect = None;
        Some(page)
    }
}

impl Default for PreviewPanel {
    fn default() -> Self {
        Self::new(PreviewRuntime::default())
    }
}

/// deferred viewport 回调：绘制面板，直接处理关闭/刷新，跳设置唤醒根窗口。
fn preview_window(
    ctx: &egui::Context,
    class: ViewportClass,
    shared: &Mutex<PanelUiState>,
    runtime: &PreviewRuntime,
    frame: &PreviewFrame,
    revealed: &AtomicBool,
) {
    if !matches!(class, ViewportClass::Deferred) {
        tracing::warn!("当前后端不支持 deferred viewport，预览面板无法独立显示");
        return;
    }
    // 隐藏创建；首帧绘制并被 eframe 提交后才显示，避免系统白刷擦出白屏。
    if !revealed.swap(true, Ordering::Relaxed) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    }
    let now = Instant::now();
    // 面板打开期间根窗口通常隐藏，等不到根窗口转发数据；直接读共享缓存。
    let snapshot = shared_store().snapshot(now);
    let dark = ctx.style().visuals.dark_mode;
    let palette = theme::bubble_palette(dark);
    let mut requested = None;
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(palette.card)
                .stroke(Stroke::new(1.0_f32, palette.border))
                .inner_margin(12.0),
        )
        .show(ctx, |ui| {
            requested = preview_ui(
                ui,
                &PreviewView {
                    snapshot: snapshot.as_ref(),
                    now,
                    paused: frame.paused,
                    card_visibility: frame.card_visibility.as_ref(),
                    aliases: &frame.aliases,
                    allow_write: frame.allow_write,
                    operation_result: frame.operation_result.as_ref(),
                },
            );
        });

    let focused = ctx.input(|input| input.viewport().focused);
    let close_requested = ctx.input(|input| input.viewport().close_requested());
    let escape = ctx.input(|input| input.key_pressed(egui::Key::Escape));
    let Ok(mut state) = shared.lock() else {
        return;
    };
    if panel_should_close(focused, &mut state.focused_once, close_requested, escape) {
        state.request_close(now);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }
    match requested {
        Some(PreviewAction::Close) => {
            state.request_close(now);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        Some(PreviewAction::Refresh) => (runtime.refresh)(),
        Some(PreviewAction::OpenSettings(page)) => {
            state.open_settings = Some(page);
            // 唤醒隐藏的根窗口：可见化会让 egui 收到重绘并处理跳设置。
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(true));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(PreviewAction::OpenUrl(url)) => {
            // 根窗口负责打开链接：面板自己不触碰系统 Shell。
            state.open_url = Some(url);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(PreviewAction::SetInstanceAlias(edit)) => {
            // 根窗口负责写回插件配置并重启运行时。
            state.alias_edit = Some(edit);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(PreviewAction::NacosInstanceWrite(write)) => {
            // 根窗口负责把写请求投递给插件 onAction。
            state.write = Some(write);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        None => {}
    }
    // 面板可见时每秒重绘：快照与「N 秒前更新」保持新鲜。
    ctx.request_repaint_after(Duration::from_secs(1));
}

fn empty_state(ui: &mut egui::Ui, palette: &theme::BubblePalette) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.label(
            RichText::new(t("preview.empty"))
                .font(theme::title_font())
                .color(palette.title),
        );
        ui.label(
            RichText::new(t("preview.empty_hint"))
                .font(theme::body_font())
                .color(palette.body),
        );
    });
}

/// 卡片全部隐藏（或全部未开启）时的引导：说明原因并提供管理入口。
fn hidden_state(ui: &mut egui::Ui, palette: &theme::BubblePalette) -> egui::Response {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.label(
            RichText::new(t("preview.cards_hidden"))
                .font(theme::title_font())
                .color(palette.title),
        );
        ui.label(
            RichText::new(t("preview.cards_hidden_hint"))
                .font(theme::body_font())
                .color(palette.body),
        );
        ui.add_space(8.0);
        ui.button(t("preview.manage_cards"))
    })
    .inner
}

/// 卡片背景：比面板背景略深（浅色主题为纯白），保证卡片轮廓清晰。
fn card_background(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(24, 24, 28)
    } else {
        Color32::from_rgb(255, 255, 255)
    }
}

/// 只有性能/电量时追加的插件占位行；点击打开插件设置页。
fn plugin_placeholder(ui: &mut egui::Ui, palette: &theme::BubblePalette) -> egui::Response {
    let response = egui::Frame::new()
        .fill(card_background(ui.visuals().dark_mode))
        .stroke(Stroke::new(1.0_f32, palette.border))
        .corner_radius(8.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(PLUGIN_PLACEHOLDER_ICON)
                        .small()
                        .color(palette.body),
                );
                ui.label(
                    RichText::new(t("preview.no_plugins"))
                        .font(theme::body_font())
                        .color(palette.body),
                );
            });
        })
        .response;
    let response = response.interact(egui::Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.on_hover_text(t("preview.no_plugins_hint"))
}

#[allow(clippy::too_many_arguments)]
fn card_widget(
    ui: &mut egui::Ui,
    card: &StatusCard,
    captured_at: Instant,
    now: Instant,
    palette: &theme::BubblePalette,
    allow_write: bool,
    expanded: bool,
    operation: &mut NacosOperationState,
    action: &mut Option<PreviewAction>,
    editor: &mut AliasEditor<'_>,
) -> (egui::Response, bool) {
    let dark = ui.visuals().dark_mode;
    let tone = tone_color(card.tone, dark);
    let background = card_background(dark);
    let is_nacos = card.id == NACOS_PLUGIN_ID;
    let mut row_clicked = false;
    let response = egui::Frame::new()
        .fill(background)
        .stroke(Stroke::new(1.0_f32, tone))
        .corner_radius(8.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(card_icon(card)).small().color(tone));
                ui.label(RichText::new(&card.title).strong().color(palette.title));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(tone_label(card.tone)).small().color(tone));
                });
            });
            let show_services = !card.services.is_empty() && (!is_nacos || expanded);
            if show_services {
                row_clicked =
                    services_ui(ui, card, palette, allow_write, operation, editor, action);
            } else {
                for item in visible_items(card) {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&item.label)
                                .font(theme::body_font())
                                .color(palette.body),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(&item.value)
                                    .font(theme::body_font())
                                    .color(palette.title),
                            );
                        });
                    });
                }
                if is_nacos {
                    ui.label(
                        RichText::new(t("preview.nacos.expand_hint"))
                            .small()
                            .color(palette.body),
                    );
                }
            }
            if is_nacos {
                if let Some(result) = &operation.result {
                    let (text, color) = if result.ok {
                        (result.message.clone(), tone_color(StatusTone::Good, dark))
                    } else {
                        (
                            fill(
                                "preview.operation_failed",
                                &[("message", result.message.as_str())],
                            ),
                            tone_color(StatusTone::Critical, dark),
                        )
                    };
                    ui.label(RichText::new(text).small().color(color));
                }
            }
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(updated_label(captured_at, now))
                        .small()
                        .color(palette.body),
                );
                if let Some(link) = card.link.as_deref() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(RichText::new(t("preview.open_console")).small())
                            .clicked()
                        {
                            *action = Some(PreviewAction::OpenUrl(link.to_owned()));
                        }
                    });
                }
            });
        })
        .response;
    let response = response.interact(egui::Sense::click());
    if response.hovered() && !row_clicked {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let hint = if is_nacos {
        if expanded {
            t("preview.nacos.collapse_hint")
        } else {
            t("preview.nacos.expand_hint")
        }
    } else {
        t("preview.card_hint")
    };
    (response.on_hover_text(hint), row_clicked)
}

/// 结构化明细：每个服务一段，实例逐行（参考 nacos-tray 卡片）。
///
/// Nacos 卡片的实例行可点击就地编辑备注名；开启写操作后显示上线/下线按钮，
/// 点击只进入内联确认态，确认后才产出写请求。返回本帧是否有行内交互，
/// 供调用方抑制整卡展开/跳转。
fn services_ui(
    ui: &mut egui::Ui,
    card: &StatusCard,
    palette: &theme::BubblePalette,
    allow_write: bool,
    operation: &mut NacosOperationState,
    editor: &mut AliasEditor<'_>,
    action: &mut Option<PreviewAction>,
) -> bool {
    let editable = card.id == NACOS_PLUGIN_ID;
    let mut row_clicked = false;
    for service in &card.services {
        ui.add_space(2.0);
        ui.label(
            RichText::new(&service.name)
                .font(theme::body_font())
                .strong()
                .color(palette.title),
        );
        let subtitle = if service.port.is_empty() {
            format!(
                "{} {}/{}",
                t("preview.service_online_count"),
                service.online,
                service.total
            )
        } else {
            format!(
                "{} {} · {}/{}",
                t("preview.service_port"),
                service.port,
                service.online,
                service.total
            )
        };
        ui.label(RichText::new(subtitle).small().color(palette.body));
        for instance in &service.instances {
            let endpoint = instance.name.as_str();
            let alias = editor
                .aliases
                .get(&(service.name.clone(), endpoint.to_owned()))
                .map(String::as_str)
                .unwrap_or("");
            if editable && editor.state.is_editing(&service.name, endpoint) {
                row_clicked = true;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(endpoint).font(theme::body_font()));
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut editor.state.buffer)
                            .hint_text(t("preview.alias_placeholder"))
                            .desired_width(120.0),
                    );
                    let submitted = response.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if ui.small_button(t("preview.alias_save")).clicked() || submitted {
                        if let Some(edit) = editor.state.commit() {
                            *action = Some(PreviewAction::SetInstanceAlias(edit));
                        }
                    }
                    if ui.small_button(t("preview.alias_cancel")).clicked() {
                        editor.state.cancel();
                    }
                });
                continue;
            }
            if operation.is_confirming(&service.name, endpoint) {
                row_clicked = true;
                let enable = operation
                    .confirm
                    .as_ref()
                    .map(|pending| pending.enable)
                    .unwrap_or(false);
                let mut confirmed = false;
                let mut cancelled = false;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(endpoint).font(theme::body_font()));
                    if !alias.is_empty() {
                        ui.label(RichText::new(alias).small().color(palette.accent));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let confirm_label = if enable {
                            t("preview.instance_confirm_online")
                        } else {
                            t("preview.instance_confirm_offline")
                        };
                        if ui.small_button(confirm_label).clicked() {
                            confirmed = true;
                        }
                        if ui.small_button(t("preview.alias_cancel")).clicked() {
                            cancelled = true;
                        }
                    });
                });
                if cancelled {
                    operation.cancel();
                }
                if confirmed {
                    if let Some(write) = operation.take_confirmed_write(instance.cluster.as_str()) {
                        *action = Some(PreviewAction::NacosInstanceWrite(write));
                    }
                }
                continue;
            }
            if operation.is_running(&service.name, endpoint) {
                row_clicked = true;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(endpoint).font(theme::body_font()));
                    if !alias.is_empty() {
                        ui.label(RichText::new(alias).small().color(palette.accent));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(t("preview.operation_pending"))
                                .small()
                                .color(palette.body),
                        );
                    });
                });
                continue;
            }
            let mut write_clicked = false;
            let response = ui
                .horizontal(|ui| {
                    let online_color = if instance.online {
                        tone_color(StatusTone::Good, ui.visuals().dark_mode)
                    } else {
                        tone_color(StatusTone::Critical, ui.visuals().dark_mode)
                    };
                    ui.label(RichText::new("●").small().color(online_color));
                    ui.label(RichText::new(endpoint).font(theme::body_font()).color(
                        if instance.online {
                            palette.title
                        } else {
                            palette.body
                        },
                    ));
                    if !alias.is_empty() {
                        ui.label(RichText::new(alias).small().color(palette.accent));
                    }
                    let meta = instance_meta(instance);
                    if !meta.is_empty() {
                        ui.label(RichText::new(meta).small().color(palette.body));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if allow_write {
                            let label = if instance.online {
                                t("preview.instance_offline_action")
                            } else {
                                t("preview.instance_online_action")
                            };
                            if ui.small_button(label).clicked() {
                                operation.request_confirm(
                                    &service.name,
                                    endpoint,
                                    !instance.online,
                                );
                                write_clicked = true;
                            }
                        }
                        let status = instance_status(instance);
                        ui.label(RichText::new(status).small().color(online_color));
                    });
                })
                .response;
            if write_clicked {
                row_clicked = true;
                continue;
            }
            if editable {
                let row = response.interact(egui::Sense::click());
                if row.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if row.clicked() {
                    editor.state.begin(&service.name, endpoint, alias);
                    row_clicked = true;
                }
                row.on_hover_text(t("preview.alias_hint"));
            }
        }
    }
    row_clicked
}

/// 实例行元信息：权重 · 集群（为空则不显示）。
fn instance_meta(instance: &crate::core::sources::status_card::InstanceCard) -> String {
    let mut parts = Vec::new();
    if !instance.weight.trim().is_empty() {
        parts.push(format!(
            "{} {}",
            t("preview.instance_weight"),
            instance.weight
        ));
    }
    if !instance.cluster.trim().is_empty() {
        parts.push(instance.cluster.clone());
    }
    parts.join(" · ")
}

/// 实例状态文案，附带最近上线时间（如有）。
fn instance_status(instance: &crate::core::sources::status_card::InstanceCard) -> String {
    let status = match (instance.online, instance.healthy) {
        (true, true) => t("preview.instance_online"),
        (true, false) => t("preview.instance_unhealthy"),
        (false, _) => t("preview.instance_offline"),
    };
    if instance.last_online.trim().is_empty() {
        status.to_owned()
    } else {
        format!("{} · {}", status, instance.last_online)
    }
}

fn valid_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale >= 0.5 {
        scale
    } else {
        1.0
    }
}

/// 是否应关闭面板：Esc、窗口关闭请求，或获得过焦点后的失焦。
///
/// 窗口创建初期的 `Some(false)` 是噪音；只有真正获得过焦点后失焦才算用户点了别处。
fn panel_should_close(
    focused: Option<bool>,
    focused_once: &mut bool,
    close_requested: bool,
    escape: bool,
) -> bool {
    if focused == Some(true) {
        *focused_once = true;
    }
    let lost_focus = focused == Some(false) && *focused_once;
    close_requested || escape || lost_focus
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plugins::config::ConfigRepository;
    use crate::core::plugins::http::tests::{response, FakeTransport};
    use crate::core::plugins::install::PluginStore;
    use crate::core::plugins::runtime::{PluginRuntime, RuntimeEvent};
    use crate::core::sources::status_card::StatusItem;
    use crate::test_support::TempDir;
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::path::Path;

    fn work() -> WorkAreaPx {
        WorkAreaPx {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    }

    fn icon() -> RectPx {
        // 底部任务栏里的图标：矩形在工作区之外（任务栏从 1040 开始）。
        RectPx {
            x: 1800,
            y: 1048,
            width: 24,
            height: 24,
        }
    }

    fn card(id: &'static str, title: &str, items: usize) -> StatusCard {
        StatusCard {
            id: id.to_owned(),
            title: title.to_owned(),
            items: (0..items)
                .map(|index| StatusItem {
                    label: format!("指标 {index}"),
                    value: format!("{index}%"),
                })
                .collect(),
            tone: StatusTone::Neutral,
            services: Vec::new(),
            link: None,
        }
    }

    fn snapshot(cards: Vec<StatusCard>, captured_at: Instant) -> StatusSnapshot {
        StatusSnapshot { cards, captured_at }
    }

    fn plugin_card(id: &'static str, title: &str) -> StatusCard {
        StatusCard {
            id: id.to_owned(),
            title: title.to_owned(),
            items: vec![StatusItem {
                label: "余额".to_owned(),
                value: "8.20".to_owned(),
            }],
            tone: StatusTone::Neutral,
            services: Vec::new(),
            link: None,
        }
    }

    fn nacos_service_card(online: bool) -> StatusCard {
        StatusCard {
            services: vec![crate::core::sources::status_card::ServiceCard {
                name: "svc-a".to_owned(),
                port: "8080".to_owned(),
                online: usize::from(online),
                total: 1,
                instances: vec![crate::core::sources::status_card::InstanceCard {
                    name: "10.0.0.1:8080".to_owned(),
                    online,
                    healthy: online,
                    weight: "1".to_owned(),
                    cluster: "ShenZhen".to_owned(),
                    last_online: String::new(),
                }],
            }],
            link: Some("http://127.0.0.1:8848/nacos".to_owned()),
            ..plugin_card(NACOS_PLUGIN_ID, "Nacos 监控")
        }
    }

    fn seed_card_state(ctx: &egui::Context, expanded: bool, operation: NacosOperationState) {
        let mut state = PreviewCardState {
            operation,
            ..Default::default()
        };
        if expanded {
            state.expanded.insert(NACOS_PLUGIN_ID.to_owned());
        }
        ctx.data_mut(|data| data.insert_temp(card_state_id(), state));
    }

    fn render_preview_texts(ctx: &egui::Context, view: &PreviewView<'_>) -> Vec<String> {
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let action = preview_ui(ui, view);
                assert!(action.is_none(), "无点击时不应产生动作");
            });
        });
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) => Some(shape.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn nacos_card_shows_services_only_after_expansion() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![nacos_service_card(true)], at);
        let aliases = InstanceAliasMap::new();
        let view = PreviewView {
            snapshot: Some(&snapshot),
            now: at,
            paused: false,
            card_visibility: None,
            aliases: &aliases,
            allow_write: false,
            operation_result: None,
        };

        let collapsed = render_preview_texts(&ctx, &view);
        assert!(
            collapsed
                .iter()
                .any(|text| text.trim() == t("preview.nacos.expand_hint")),
            "折叠态应提示点击展开：{collapsed:?}"
        );
        assert!(
            !collapsed.iter().any(|text| text.trim() == "svc-a"),
            "折叠态不应渲染服务明细：{collapsed:?}"
        );

        seed_card_state(&ctx, true, NacosOperationState::default());
        let expanded = render_preview_texts(&ctx, &view);
        assert!(
            expanded.iter().any(|text| text.trim() == "svc-a"),
            "展开态应在原地渲染服务与实例：{expanded:?}"
        );
        assert!(
            expanded.iter().any(|text| text.trim() == "10.0.0.1:8080"),
            "展开态应渲染实例行：{expanded:?}"
        );
    }

    #[test]
    fn allow_write_controls_instance_action_buttons() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        seed_card_state(&ctx, true, NacosOperationState::default());
        let at = Instant::now();
        let snapshot = snapshot(vec![nacos_service_card(true)], at);
        let aliases = InstanceAliasMap::new();

        for (allow_write, expected) in [(false, false), (true, true)] {
            let view = PreviewView {
                snapshot: Some(&snapshot),
                now: at,
                paused: false,
                card_visibility: None,
                aliases: &aliases,
                allow_write,
                operation_result: None,
            };
            let texts = render_preview_texts(&ctx, &view);
            let has_offline = texts
                .iter()
                .any(|text| text.trim() == t("preview.instance_offline_action"));
            assert_eq!(
                has_offline, expected,
                "allow_write={allow_write} 时下线按钮显示应匹配：{texts:?}"
            );
        }
    }

    #[test]
    fn instance_write_requires_confirmation_and_cancel_emits_nothing() {
        let mut operation = NacosOperationState::default();
        operation.request_confirm("svc-a", "10.0.0.1:8080", false);
        operation.cancel();
        assert!(
            operation.take_confirmed_write("ShenZhen").is_none(),
            "取消后不得产出写请求"
        );
        assert!(operation.running.is_none());

        operation.request_confirm("svc-a", "10.0.0.1:8080", false);
        let write = operation
            .take_confirmed_write("ShenZhen")
            .expect("确认后产出写请求");
        assert_eq!(write.service, "svc-a");
        assert_eq!(write.ip, "10.0.0.1");
        assert_eq!(write.port, 8080);
        assert!(!write.enable, "下线对应 enabled=false");
        assert_eq!(write.cluster, "ShenZhen");
        assert!(operation.confirm.is_none());
        assert!(operation.is_running("svc-a", "10.0.0.1:8080"));

        operation.apply_result(&InstanceOperationResult {
            ok: true,
            message: "实例已下线".to_owned(),
        });
        assert!(!operation.is_running("svc-a", "10.0.0.1:8080"));
        assert_eq!(
            operation
                .result
                .as_ref()
                .map(|result| result.message.as_str()),
            Some("实例已下线")
        );
    }

    #[test]
    fn action_failure_is_rendered_inline_in_the_nacos_card() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        seed_card_state(
            &ctx,
            true,
            NacosOperationState {
                result: Some(InstanceOperationResult {
                    ok: false,
                    message: "权限不足（HTTP 403）：请检查账号权限".to_owned(),
                }),
                ..Default::default()
            },
        );
        let at = Instant::now();
        let snapshot = snapshot(vec![nacos_service_card(true)], at);
        let aliases = InstanceAliasMap::new();
        let view = PreviewView {
            snapshot: Some(&snapshot),
            now: at,
            paused: false,
            card_visibility: None,
            aliases: &aliases,
            allow_write: true,
            operation_result: None,
        };
        let texts = render_preview_texts(&ctx, &view);
        assert!(
            texts.iter().any(|text| text.contains("操作失败")
                && text.contains("403")
                && text.contains("权限")),
            "失败原因应内联显示：{texts:?}"
        );
    }

    #[test]
    fn service_cards_render_headlessly_and_measure_height() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let card = StatusCard {
            services: vec![
                crate::core::sources::status_card::ServiceCard {
                    name: "demo-service".to_owned(),
                    port: "8080".to_owned(),
                    online: 1,
                    total: 2,
                    instances: vec![
                        crate::core::sources::status_card::InstanceCard {
                            name: "10.0.0.1:8080".to_owned(),
                            online: true,
                            healthy: true,
                            weight: "1".to_owned(),
                            cluster: "DEFAULT".to_owned(),
                            last_online: "10:00:01".to_owned(),
                        },
                        crate::core::sources::status_card::InstanceCard {
                            name: "10.0.0.2:8080".to_owned(),
                            online: false,
                            healthy: false,
                            weight: "1".to_owned(),
                            cluster: "DEFAULT".to_owned(),
                            last_online: String::new(),
                        },
                    ],
                },
                crate::core::sources::status_card::ServiceCard {
                    name: "order-service".to_owned(),
                    port: String::new(),
                    online: 0,
                    total: 0,
                    instances: Vec::new(),
                },
            ],
            link: Some("http://127.0.0.1:8848/nacos".to_owned()),
            ..plugin_card(NACOS_PLUGIN_ID, "Nacos 监控")
        };
        let snapshot = StatusSnapshot {
            cards: vec![card],
            captured_at: Instant::now(),
        };
        let height = panel_height_pts(Some(&snapshot), None, &BTreeSet::new());
        assert!(height > 120.0, "明细卡应显著增高：{height}");
        let palette = theme::bubble_palette(false);
        let mut action = None;
        let mut editor = AliasEditState::default();
        let aliases = InstanceAliasMap::from([(
            ("demo-service".to_owned(), "10.0.0.1:8080".to_owned()),
            "订单主节点".to_owned(),
        )]);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut alias_editor = AliasEditor {
                    aliases: &aliases,
                    state: &mut editor,
                };
                let _ = card_widget(
                    ui,
                    &snapshot.cards[0],
                    snapshot.captured_at,
                    Instant::now(),
                    &palette,
                    false,
                    true,
                    &mut NacosOperationState::default(),
                    &mut action,
                    &mut alias_editor,
                );
            });
        });

        // 编辑态同样可无头渲染（输入框、保存与取消按钮）。
        editor.begin("demo-service", "10.0.0.1:8080", "订单主节点");
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut alias_editor = AliasEditor {
                    aliases: &aliases,
                    state: &mut editor,
                };
                let _ = card_widget(
                    ui,
                    &snapshot.cards[0],
                    snapshot.captured_at,
                    Instant::now(),
                    &palette,
                    false,
                    true,
                    &mut NacosOperationState::default(),
                    &mut action,
                    &mut alias_editor,
                );
            });
        });
        assert!(action.is_none(), "无点击时不应产生动作");
    }

    #[test]
    fn alias_editor_commits_the_edited_instance_and_cancels() {
        let mut editor = AliasEditState::default();
        assert!(!editor.is_editing("svc-a", "10.0.0.1:8080"));
        editor.begin("svc-a", "10.0.0.1:8080", "旧备注");
        assert!(editor.is_editing("svc-a", "10.0.0.1:8080"));
        assert!(!editor.is_editing("svc-b", "10.0.0.1:8080"));

        editor.buffer = "  订单主节点  ".to_owned();
        let edit = editor.commit().expect("提交");
        assert_eq!(edit.plugin_id, NACOS_PLUGIN_ID);
        assert_eq!(edit.service, "svc-a");
        assert_eq!(edit.endpoint, "10.0.0.1:8080");
        assert_eq!(edit.alias, "订单主节点", "备注名两端空白被裁剪");
        assert!(
            !editor.is_editing("svc-a", "10.0.0.1:8080"),
            "提交后退出编辑"
        );

        editor.begin("svc-a", "10.0.0.1:8080", "旧备注");
        editor.cancel();
        assert!(!editor.is_editing("svc-a", "10.0.0.1:8080"));
        assert!(editor.commit().is_none(), "取消后没有可提交的编辑");
    }

    #[test]
    fn panel_orders_builtin_cards_first_then_plugins_by_title() {
        let cards = vec![
            plugin_card("demo.zeta", "Zeta"),
            card("battery", "电量", 1),
            plugin_card("demo.alpha", "Alpha"),
            card("performance", "性能", 1),
            // 同标题按 id 决定顺序，保证每次渲染稳定。
            plugin_card("demo.beta", "Alpha"),
        ];
        let ids: Vec<&str> = ordered_cards(&cards)
            .iter()
            .map(|card| card.id.as_str())
            .collect();
        assert_eq!(
            ids,
            [
                "performance",
                "battery",
                "demo.alpha",
                "demo.beta",
                "demo.zeta"
            ]
        );
    }

    #[test]
    fn manage_cards_button_targets_the_appearance_page() {
        assert_eq!(
            manage_cards_target(),
            SettingsTarget {
                page: SettingsPage::Appearance,
                plugin: None,
            },
            "预览面板的管理卡片入口应直达卡片可见性列表"
        );
    }

    #[test]
    fn visibility_filters_cards_while_keeping_the_preview_order() {
        let cards = vec![
            plugin_card("demo.zeta", "Zeta"),
            card("battery", "电量", 1),
            card("performance", "性能", 1),
            plugin_card("demo.alpha", "Alpha"),
        ];
        let visibility = BTreeMap::from([
            ("performance".to_owned(), true),
            ("demo.zeta".to_owned(), true),
            ("battery".to_owned(), false),
        ]);
        let ids: Vec<&str> = visible_cards(&cards, Some(&visibility))
            .iter()
            .map(|card| card.id.as_str())
            .collect();
        assert_eq!(ids, ["performance", "demo.zeta"], "过滤后保留原排序");
    }

    #[test]
    fn fresh_install_visibility_shows_no_cards_and_uses_the_empty_height() {
        let at = Instant::now();
        let cards = snapshot(
            vec![card("performance", "性能", 4), card("battery", "电量", 2)],
            at,
        );
        let all_off = BTreeMap::new();
        assert!(visible_cards(&cards.cards, Some(&all_off)).is_empty());
        assert_eq!(
            panel_height_pts(Some(&cards), Some(&all_off), &BTreeSet::new()),
            PANEL_MIN_HEIGHT_PTS,
            "全部隐藏时按空态高度显示"
        );

        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let aliases = InstanceAliasMap::new();
        let view = PreviewView {
            snapshot: Some(&cards),
            now: at,
            paused: false,
            card_visibility: Some(&all_off),
            aliases: &aliases,
            allow_write: false,
            operation_result: None,
        };
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let action = preview_ui(ui, &view);
                assert!(action.is_none(), "空态首帧不应触发动作");
            });
        });
        let texts: Vec<String> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) => Some(shape.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        assert!(texts
            .iter()
            .any(|text| text.trim() == t("preview.cards_hidden")));
        assert!(texts
            .iter()
            .any(|text| text.trim() == t("preview.manage_cards")));
    }

    #[test]
    fn snapshot_without_cards_shows_the_empty_state_not_hidden_state() {
        let at = Instant::now();
        let empty = snapshot(Vec::new(), at);
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let aliases = InstanceAliasMap::new();
        let view = PreviewView {
            snapshot: Some(&empty),
            now: at,
            paused: false,
            card_visibility: None,
            aliases: &aliases,
            allow_write: false,
            operation_result: None,
        };
        let texts = render_preview_texts(&ctx, &view);
        assert!(
            texts.iter().any(|text| text.trim() == t("preview.empty")),
            "尚未采集时应显示空态：{texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|text| text.trim() == t("preview.cards_hidden")),
            "无卡片不等于全部隐藏：{texts:?}"
        );
    }

    #[test]
    fn hidden_plugin_cards_do_not_report_no_plugins_placeholder() {
        let at = Instant::now();
        let cards = snapshot(
            vec![
                card("performance", "性能", 2),
                plugin_card("official.weather", "天气"),
            ],
            at,
        );
        let visibility = BTreeMap::from([
            ("performance".to_owned(), true),
            ("official.weather".to_owned(), false),
        ]);
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let aliases = InstanceAliasMap::new();
        let view = PreviewView {
            snapshot: Some(&cards),
            now: at,
            paused: false,
            card_visibility: Some(&visibility),
            aliases: &aliases,
            allow_write: false,
            operation_result: None,
        };
        let texts = render_preview_texts(&ctx, &view);
        assert!(
            texts.iter().any(|text| text.trim() == "性能"),
            "可见的内置卡片应正常渲染：{texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|text| text.trim() == t("preview.no_plugins")),
            "插件卡只是被隐藏，不应误报「暂无插件卡片」：{texts:?}"
        );
    }

    #[test]
    fn hiding_cards_only_filters_the_view_and_leaves_the_snapshot_untouched() {
        let at = Instant::now();
        let snapshot = snapshot(
            vec![
                card("performance", "性能", 2),
                plugin_card("official.weather", "天气"),
            ],
            at,
        );
        let all_off = BTreeMap::new();
        let visible = visible_cards(&snapshot.cards, Some(&all_off));
        assert!(visible.is_empty());
        assert_eq!(snapshot.cards.len(), 2, "隐藏只影响预览视图，不改共享快照");
        assert_eq!(
            ordered_cards(&snapshot.cards).len(),
            2,
            "采集侧卡片不受可见性影响"
        );
    }

    fn items(pairs: &[(&str, &str)]) -> Vec<StatusItem> {
        pairs
            .iter()
            .map(|(label, value)| StatusItem {
                label: (*label).to_owned(),
                value: (*value).to_owned(),
            })
            .collect()
    }

    #[test]
    fn empty_value_items_are_hidden_from_the_card_and_its_height() {
        let mut weather = plugin_card("official.weather", "天气");
        weather.items = items(&[
            ("位置", "杭州"),
            ("预警", ""),
            ("天气", "晴"),
            ("备注", "   "),
        ]);
        let labels: Vec<&str> = visible_items(&weather)
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(labels, ["位置", "天气"], "空字符串与纯空白值都不显示");

        let mut compact = plugin_card("official.weather", "天气");
        compact.items = items(&[("位置", "杭州"), ("天气", "晴")]);
        let at = Instant::now();
        assert_eq!(
            panel_height_pts(Some(&snapshot(vec![weather], at)), None, &BTreeSet::new()),
            panel_height_pts(Some(&snapshot(vec![compact], at)), None, &BTreeSet::new()),
            "隐藏的空值行不应占用面板高度"
        );
    }

    #[test]
    fn tray_click_opens_and_closes_the_panel() {
        let mut toggle = PreviewToggle::default();
        let t0 = Instant::now();
        assert!(!toggle.open);
        assert!(toggle.on_tray_click(t0), "首次左键应打开");
        assert!(toggle.open);
        assert!(
            !toggle.on_tray_click(t0 + Duration::from_secs(2)),
            "再次左键应关闭"
        );
        assert!(!toggle.open);
    }

    #[test]
    fn focus_loss_swallows_the_same_tray_click() {
        let mut toggle = PreviewToggle::default();
        let t0 = Instant::now();
        assert!(toggle.on_tray_click(t0));

        // 点托盘时面板先失焦关闭，紧接着 WM_LBUTTONUP 到达。
        toggle.on_panel_closed(t0 + Duration::from_millis(50));
        assert!(
            !toggle.on_tray_click(t0 + Duration::from_millis(60)),
            "同一次点托盘不应把面板重新打开"
        );

        // 超过宽限期后再次左键正常打开。
        assert!(toggle.on_tray_click(t0 + Duration::from_millis(60) + REOPEN_GRACE));
        assert!(toggle.open);
    }

    #[test]
    fn panel_rect_sits_above_and_right_aligned_to_a_bottom_tray_icon() {
        let rect = panel_rect(Some(icon()), work(), 1.0, 352.0);
        assert_eq!(rect.width, 400);
        assert_eq!(rect.height, 352);
        assert_eq!(rect.x, icon().right() - 400, "右缘对齐图标右缘");
        assert_eq!(rect.y, icon().y - 8 - 352, "贴在图标上方");
        assert!(rect.bottom() <= icon().y, "不遮挡图标");
    }

    #[test]
    fn panel_rect_falls_back_to_the_bottom_right_of_the_work_area() {
        let rect = panel_rect(None, work(), 1.0, 300.0);
        assert_eq!(rect.width, 400);
        assert_eq!(rect.height, 300);
        assert_eq!(rect.right(), work().right - 12);
        assert_eq!(rect.bottom(), work().bottom - 12);
    }

    #[test]
    fn panel_rect_flips_below_a_top_tray_icon() {
        let top_work = WorkAreaPx {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let top_icon = RectPx {
            x: -100,
            y: 10,
            width: 24,
            height: 24,
        };
        let rect = panel_rect(Some(top_icon), top_work, 1.0, 320.0);
        assert_eq!(
            rect.y,
            top_icon.bottom() + 8,
            "顶部任务栏时面板应在图标下方"
        );
        assert_eq!(rect.x, top_icon.right() - 400, "右缘对齐图标右缘");
    }

    #[test]
    fn panel_rect_clamps_a_left_edge_icon_into_the_work_area() {
        let edge_icon = RectPx {
            x: 2,
            y: 1050,
            width: 24,
            height: 24,
        };
        let rect = panel_rect(Some(edge_icon), work(), 1.0, 320.0);
        assert_eq!(rect.x, work().left, "面板不应越过工作区左缘");
        assert!(rect.right() <= work().right, "面板不应越过工作区右缘");
    }

    #[test]
    fn panel_rect_applies_the_monitor_scale() {
        let rect = panel_rect(Some(icon()), work(), 1.5, 300.0);
        assert_eq!(rect.width, 600, "400 逻辑点 × 1.5 DPI");
        assert_eq!(rect.height, 450);
        assert_eq!(rect.y, icon().y - 12 - 450, "间距同样按 DPI 缩放");
    }

    #[test]
    fn panel_height_grows_with_cards_and_clamps_to_the_limits() {
        let at = Instant::now();
        assert_eq!(
            panel_height_pts(None, None, &BTreeSet::new()),
            PANEL_MIN_HEIGHT_PTS,
            "空态取最小高度"
        );
        let two_cards = snapshot(
            vec![card("performance", "性能", 4), card("battery", "电量", 2)],
            at,
        );
        let height = panel_height_pts(Some(&two_cards), None, &BTreeSet::new());
        assert!(
            height > PANEL_MIN_HEIGHT_PTS && height < PANEL_MAX_HEIGHT_PTS,
            "两张卡片应得到自适应高度：{height}"
        );

        let many = snapshot(
            (0..12)
                .map(|index| card("performance", "性能", 8 + index))
                .collect(),
            at,
        );
        assert_eq!(
            panel_height_pts(Some(&many), None, &BTreeSet::new()),
            PANEL_MAX_HEIGHT_PTS,
            "内容过多时封顶并由内部滚动"
        );
    }

    #[test]
    fn nacos_card_height_uses_collapsed_rows_until_expanded() {
        let nacos = nacos_service_card(true);
        assert!(
            card_height_pts(&nacos, false) < card_height_pts(&nacos, true),
            "折叠态只预留摘要与展开提示，不应按服务明细估高"
        );

        let at = Instant::now();
        let cards = snapshot(
            vec![card("performance", "性能", 2), nacos_service_card(true)],
            at,
        );
        let collapsed = panel_height_pts(Some(&cards), None, &BTreeSet::new());
        let expanded_set = BTreeSet::from([NACOS_PLUGIN_ID.to_owned()]);
        let expanded = panel_height_pts(Some(&cards), None, &expanded_set);
        assert!(
            collapsed < expanded,
            "展开后应收起空白预留：{collapsed} vs {expanded}"
        );
        assert!(collapsed >= PANEL_MIN_HEIGHT_PTS && expanded < PANEL_MAX_HEIGHT_PTS);
    }

    #[test]
    fn plugin_card_clicks_target_the_plugin_page_and_select_the_plugin() {
        let general = SettingsTarget {
            page: SettingsPage::General,
            plugin: None,
        };
        assert_eq!(card_settings_target("performance"), general);
        assert_eq!(card_settings_target("battery"), general);
        assert_eq!(
            card_settings_target("official.weather-open-meteo"),
            SettingsTarget {
                page: SettingsPage::Plugins,
                plugin: Some("official.weather-open-meteo".to_owned()),
            },
            "插件卡片应打开插件设置并定位到该插件"
        );
    }

    #[test]
    fn plugin_cards_use_a_placeholder_icon_and_show_a_tone_badge() {
        let plugin = plugin_card("demo.plugin", "演示");
        let performance = card("performance", "性能", 1);
        assert_eq!(card_icon(&plugin), PLUGIN_PLACEHOLDER_ICON);
        assert_ne!(
            card_icon(&performance),
            PLUGIN_PLACEHOLDER_ICON,
            "内置卡片保留状态点图标"
        );
        assert_eq!(tone_label(StatusTone::Neutral), t("preview.tone.neutral"));
        assert_eq!(tone_label(StatusTone::Good), t("preview.tone.good"));
        assert_eq!(tone_label(StatusTone::Warning), t("preview.tone.warning"));
        assert_eq!(tone_label(StatusTone::Critical), t("preview.tone.critical"));
    }

    #[test]
    fn panel_ui_renders_plugin_cards_and_the_no_plugin_placeholder_headlessly() {
        let at = Instant::now();
        let with_plugin = snapshot(
            vec![
                card("performance", "性能", 4),
                plugin_card("official.weather", "天气 · 和风"),
            ],
            at,
        );
        let builtins_only = snapshot(
            vec![card("performance", "性能", 4), card("battery", "电量", 2)],
            at,
        );
        assert!(with_plugin
            .cards
            .iter()
            .any(|card| is_plugin_card(&card.id)));
        assert!(!builtins_only
            .cards
            .iter()
            .any(|card| is_plugin_card(&card.id)));

        // 同样的卡片内容：当作内置卡片（无插件）时多出占位行的高度。
        let mut as_builtin = plugin_card("official.weather", "天气 · 和风");
        as_builtin.id = "performance".to_owned();
        let no_plugin = snapshot(
            vec![
                card("performance", "性能", 2),
                card("battery", "电量", 2),
                as_builtin,
            ],
            at,
        );
        let with_builtin_lookalike = snapshot(
            vec![
                card("performance", "性能", 2),
                card("battery", "电量", 2),
                plugin_card("official.weather", "天气 · 和风"),
            ],
            at,
        );
        assert_eq!(
            panel_height_pts(Some(&no_plugin), None, &BTreeSet::new())
                - panel_height_pts(Some(&with_builtin_lookalike), None, &BTreeSet::new()),
            NO_PLUGIN_HEIGHT_PTS,
            "没有插件卡片时预留占位行的高度"
        );

        let aliases = InstanceAliasMap::new();
        for (snapshot, paused) in [
            (Some(&with_plugin), false),
            (Some(&builtins_only), false),
            (Some(&builtins_only), true),
        ] {
            let ctx = egui::Context::default();
            let view = PreviewView {
                snapshot,
                now: at + Duration::from_secs(2),
                paused,
                card_visibility: None,
                aliases: &aliases,
                allow_write: false,
                operation_result: None,
            };
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let action = preview_ui(ui, &view);
                    assert!(action.is_none(), "首帧不应触发动作");
                });
            });
        }
    }

    #[test]
    fn installed_official_weather_pack_reaches_the_preview_snapshot() {
        const ID: &str = "official.weather-qweather";
        let dir = TempDir::new("preview-official-pack");
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins/official/weather/qweather");
        let store = PluginStore::new(dir.path().join("plugins"));
        store.install_from_dir(&source).expect("安装官方天气包");
        let secrets = dir.path().join("secrets.bin");
        let manifest = store.load_manifest(ID).expect("读取 manifest");
        let repo = ConfigRepository::new(&secrets);
        let values = BTreeMap::from([
            ("dataSource".to_owned(), json!("和风天气")),
            ("city".to_owned(), json!("杭州")),
            ("apiKey".to_owned(), json!("test-key")),
            ("tempHigh".to_owned(), json!(35)),
            ("tempLow".to_owned(), json!(-10)),
        ]);
        repo.save_for(&store, &manifest, &values).expect("保存配置");

        shared_store().remove_ids(&[ID.to_owned()]);
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(response(
                200,
                r#"{"code":"200","location":[{"name":"杭州","id":"101210101"}]}"#,
            )),
            Ok(response(
                200,
                r#"{"code":"200","now":{"temp":"12","text":"多云"}}"#,
            )),
            // 无预警：卡片「预警」项的模板渲染为空字符串。
            Ok(response(200, r#"{"code":"200","warning":[]}"#)),
        ]));
        let runtime = PluginRuntime::spawn_with(store, secrets, transport);

        let mut published = None;
        for _ in 0..10 {
            match runtime.recv_event_timeout(Duration::from_secs(2)) {
                Some(RuntimeEvent::Card { plugin_id, card }) if plugin_id == ID => {
                    published = Some(card);
                    break;
                }
                Some(_) => {}
                None => break,
            }
        }
        assert!(published.is_some(), "运行时应发布插件卡片");

        let snapshot = shared_store()
            .snapshot(Instant::now())
            .expect("共享快照应新鲜");
        let card = snapshot
            .cards
            .iter()
            .find(|card| card.id == ID)
            .expect("共享快照应包含插件卡片");
        assert_eq!(card.title, "天气 · 和风天气");
        let labels: Vec<&str> = visible_items(card)
            .map(|item| item.label.as_str())
            .collect();
        assert!(!labels.contains(&"预警"), "无预警时隐藏空值行");
        assert!(labels.contains(&"温度"));

        let ordered = ordered_cards(&snapshot.cards);
        let plugin_at = ordered
            .iter()
            .position(|card| card.id == ID)
            .expect("排序结果应包含插件卡片");
        for (index, card) in ordered.iter().enumerate() {
            if BUILTIN_CARD_IDS.contains(&card.id.as_str()) {
                assert!(index < plugin_at, "性能/电量应排在插件卡片之前");
            }
        }

        shared_store().remove_ids(&[ID.to_owned()]);
    }

    #[test]
    fn tones_map_to_distinct_colors_in_both_themes() {
        for dark in [true, false] {
            let colors = [
                tone_color(StatusTone::Neutral, dark),
                tone_color(StatusTone::Good, dark),
                tone_color(StatusTone::Warning, dark),
                tone_color(StatusTone::Critical, dark),
            ];
            for (index, color) in colors.iter().enumerate() {
                assert!(
                    !colors[..index].contains(color),
                    "色调颜色应互不相同：{colors:?}"
                );
            }
        }
    }

    #[test]
    fn updated_label_reads_seconds_since_the_snapshot() {
        let at = Instant::now();
        assert_eq!(updated_label(at, at + Duration::from_secs(3)), "3 秒前更新");
        assert_eq!(updated_label(at, at), "0 秒前更新");
    }

    #[test]
    fn panel_ui_renders_empty_and_populated_states_headlessly() {
        let at = Instant::now();
        let cards = snapshot(
            vec![card("performance", "性能", 4), card("battery", "电量", 2)],
            at,
        );
        let aliases = InstanceAliasMap::new();
        for (snapshot, paused) in [(None, false), (Some(&cards), false), (Some(&cards), true)] {
            let ctx = egui::Context::default();
            let view = PreviewView {
                snapshot,
                now: at + Duration::from_secs(2),
                paused,
                card_visibility: None,
                aliases: &aliases,
                allow_write: false,
                operation_result: None,
            };
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let action = preview_ui(ui, &view);
                    assert!(action.is_none(), "首帧不应触发动作");
                });
            });
        }
    }

    #[test]
    fn panel_closes_on_escape_or_focus_loss_after_being_focused() {
        let mut focused_once = false;
        assert!(
            !panel_should_close(Some(false), &mut focused_once, false, false),
            "窗口创建初期的 Some(false) 不能当作失焦"
        );
        assert!(!panel_should_close(None, &mut focused_once, false, false));
        assert!(
            !panel_should_close(Some(true), &mut focused_once, false, false),
            "获得焦点本身不关闭"
        );
        assert!(focused_once);
        assert!(
            panel_should_close(Some(false), &mut focused_once, false, false),
            "获得过焦点后失焦应关闭"
        );

        let mut focused_once = false;
        assert!(
            panel_should_close(Some(false), &mut focused_once, false, true),
            "Esc 无需焦点也应关闭"
        );
        assert!(
            panel_should_close(None, &mut focused_once, true, false),
            "关闭请求"
        );
    }

    #[test]
    fn panel_close_is_recorded_with_its_timestamp() {
        let mut state = PanelUiState::default();
        let at = Instant::now();
        assert!(!state.close);
        state.request_close(at);
        assert!(state.close);
        assert_eq!(state.closed_at, Some(at), "关闭时刻用于托盘点击宽限期");
    }

    #[test]
    fn panel_toggle_uses_a_fresh_viewport_per_opening() {
        let ctx = egui::Context::default();
        let anchor = PreviewAnchor {
            icon: Some(icon()),
            work: work(),
            scale: 1.0,
        };
        let mut panel = PreviewPanel::new(PreviewRuntime::default());
        let t0 = Instant::now();
        assert!(panel.toggle(&ctx, t0, anchor, 320.0));
        assert!(panel.viewport.is_some());
        let first = panel.viewport.expect("应分配 viewport");
        let rect = panel.rect.expect("应计算落点");
        assert_eq!(rect.y, icon().y - 8 - 320);

        assert!(!panel.toggle(&ctx, t0 + Duration::from_secs(1), anchor, 320.0));
        assert!(panel.viewport.is_none());

        // 宽限期后再打开，viewport id 必须换新，避免复用已销毁的窗口。
        assert!(panel.toggle(
            &ctx,
            t0 + Duration::from_secs(1) + REOPEN_GRACE,
            anchor,
            320.0
        ));
        assert_ne!(panel.viewport, Some(first));
    }
}
