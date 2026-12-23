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
use crate::core::history::{self, RecentStore};
use crate::core::notify::Severity;
use crate::core::plugins::config::InstanceAliasMap;
use crate::core::sources::status_card::{
    instance_last_online, instance_tone, order_cards, order_services_by_pin, shared_store,
    ServiceCard, StatusCard, StatusItem, StatusSnapshot, StatusTone,
};
use crate::i18n::{fill, t};
use crate::ui::anim::{MotionPreset, Spring};
use crate::ui::bubble::layout::{RectPx, WorkAreaPx};
use crate::ui::icons::{CategoryIcon, ConsoleIcon};
use crate::ui::jenkins_console::{JenkinsBuildKind, JenkinsQuickAction};
use crate::ui::motion;
use crate::ui::plugin_icon;
use crate::ui::settings::widgets;
use crate::ui::settings::{self, SettingsPage};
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
/// 内建卡片折叠态显示的条目数：性能显示 CPU/内存，电量显示百分比。
const BUILTIN_COLLAPSED_ITEMS: usize = 2;
const FOOTER_HEIGHT_PTS: f32 = 16.0;
/// 空白状态的内容估算高度。
const EMPTY_HEIGHT_PTS: f32 = 96.0;
/// 没有插件卡片时，占位提示行的高度（逻辑点）。
pub const NO_PLUGIN_HEIGHT_PTS: f32 = 36.0;
/// 卡片之间的间距（逻辑点）。
const CARD_GAP: f32 = 8.0;
/// 卡片画框内边距（逻辑点）：用于在展开动画中把内容高度换算成整卡高度。
const CARD_FRAME_MARGIN: f32 = 10.0;
/// 面板底部内边距（逻辑点）：实测内容底边到窗口底边，用于换算窗口内高。
const PANEL_BOTTOM_MARGIN_PTS: f32 = 12.0;
/// 内容极少时的兜底内高（逻辑点）：避免测量异常把窗口压到不可用。
const PANEL_FALLBACK_HEIGHT_PTS: f32 = 80.0;
/// 面板因子失焦关闭后，吞掉同一次托盘点击的宽限期。
pub const REOPEN_GRACE: Duration = Duration::from_millis(300);
/// 面板进场起始缩放（0.96→1.0）。
pub const PANEL_OPEN_SCALE: f32 = 0.96;
/// 面板进场纵向位移（逻辑点）：自托盘锚点侧滑入 8px。
pub const PANEL_OPEN_SHIFT_PTS: f32 = 8.0;
/// 面板进场动画时长（秒）。
pub const PANEL_OPEN_SECONDS: f32 = 0.18;
/// 面板退场动画时长上限（秒）：硬性 ≤140ms，避免失焦关闭产生可感延迟。
pub const PANEL_CLOSE_SECONDS: f32 = 0.14;
/// 减少动效下进场 / 退场的交叉淡化时长（秒，≤120ms）。
pub const PANEL_REDUCED_SECONDS: f32 = 0.12;

/// 面板内触发的动作，由 `BubbleApp` 执行副作用（刷新采样/打开设置/关闭）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewAction {
    Close,
    Refresh,
    OpenSettings(SettingsTarget),
    /// 打开卡片附带的链接（如 Nacos 控制台）。
    OpenUrl(String),
    /// Nacos 卡片「打开控制台」：打开应用内控制台弹窗，参数为网页控制台链接。
    OpenNacosConsole(String),
    /// Jenkins 卡片「打开控制台」：打开应用内控制台弹窗，参数为网页控制台链接。
    OpenJenkinsConsole(String),
    /// 内建性能卡片“打开控制台”：打开应用内性能控制台弹窗。
    OpenPerformanceConsole,
    /// 二次确认后的实例上下线请求；根窗口投递给插件 `onAction`。
    NacosInstanceWrite(NacosInstanceWrite),
    /// 置顶/取消置顶某个 Nacos 服务卡片。
    ToggleNacosPin(String),
    /// Jenkins 卡片快捷服务名：在途为中止，否则为触发；由 app 侧按在途集合判定。
    JenkinsQuick {
        kind: JenkinsBuildKind,
        project: String,
        branch: String,
    },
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

/// 官方 Nacos 插件 id：备注名编辑只在控制台进行，预览面板只读展示（#46）。
pub const NACOS_PLUGIN_ID: &str = "nacos.monitor";

/// 官方 Jenkins 插件 id：预览面板标题行提供应用内控制台入口。
pub const JENKINS_PLUGIN_ID: &str = "jenkins.monitor";

/// 实例备注名修改请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceAliasEdit {
    pub plugin_id: String,
    pub ip: String,
    pub alias: String,
}

/// 面板锚定信息：托盘图标矩形（物理像素，可能拿不到）与目标显示器工作区。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewAnchor {
    pub icon: Option<RectPx>,
    pub work: WorkAreaPx,
    pub scale: f32,
}

/// 空在途集合：默认视图与无在途构建时共用，避免每次构造临时集合。
static EMPTY_JENKINS_INFLIGHT: BTreeSet<String> = BTreeSet::new();

/// Jenkins 卡片快捷区只读数据；与 Jenkins 控制台同一来源（插件配置 + 在途集合）。
#[derive(Clone, Copy, Debug)]
pub(crate) struct JenkinsQuickView<'a> {
    /// 快捷触发开关；关闭时快捷区整体禁用。
    pub allow_trigger: bool,
    /// 后端快捷服务名清单（test 与 main 共用）。
    pub services: &'a [String],
    /// 前端快捷服务名清单（test 与 main 走不同 job）。
    pub web_services: &'a [String],
    /// 在途构建键集合（`kind:project:branch`），用于置灰与中止。
    pub inflight: &'a BTreeSet<String>,
}

impl Default for JenkinsQuickView<'_> {
    fn default() -> Self {
        Self {
            allow_trigger: false,
            services: &[],
            web_services: &[],
            inflight: &EMPTY_JENKINS_INFLIGHT,
        }
    }
}

/// 预览面板一帧的只读数据。
pub struct PreviewView<'a> {
    pub snapshot: Option<&'a StatusSnapshot>,
    /// 手动暂停或计划免打扰生效时，顶部显示状态条。
    pub paused: bool,
    /// 卡片可见性：`None` 为旧配置（全部可见），`Some` 为显式配置。
    pub card_visibility: Option<&'a BTreeMap<String, bool>>,
    /// 用户自定义卡片顺序；空切片表示回退默认排序。
    pub card_order: &'a [String],
    /// 已扫描实例的备注名：`IP` → 备注名。
    pub aliases: &'a InstanceAliasMap,
    /// Nacos 插件配置是否允许上下线；关闭时不渲染写操作按钮。
    pub allow_write: bool,
    /// 根窗口通知：上一次写操作已结束，结束「操作中…」。
    pub action_finished: bool,
    /// 置顶的服务名（持久设置），这些服务排在明细最前。
    pub pinned: &'a [String],
    /// 进程内最近通知：摘要卡展开时按来源取最近几条。
    pub recent: &'a RecentStore,
    /// Jenkins 快捷区数据；仅 Jenkins 卡片消费。
    pub jenkins: JenkinsQuickView<'a>,
}

/// 实例行备注名就地编辑状态；由 egui 临时数据跨帧保存。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AliasEditState {
    /// 正在编辑的实例 IP。
    target: Option<String>,
    pub(crate) buffer: String,
}

impl AliasEditState {
    pub(crate) fn is_editing(&self, ip: &str) -> bool {
        self.target.as_deref() == Some(ip)
    }

    pub(crate) fn begin(&mut self, ip: &str, alias: &str) {
        self.target = Some(ip.to_owned());
        self.buffer = alias.to_owned();
    }

    pub(crate) fn cancel(&mut self) {
        self.target = None;
        self.buffer.clear();
    }

    /// 是否有实例正在编辑（控制台弹窗据此决定 Esc 先取消编辑还是关闭窗口）。
    pub(crate) fn is_editing_any(&self) -> bool {
        self.target.is_some()
    }

    /// 结束编辑并产出写回请求；空备注表示清除该实例的备注名。
    pub(crate) fn commit(&mut self) -> Option<InstanceAliasEdit> {
        let ip = self.target.take()?;
        let alias = self.buffer.trim().to_owned();
        self.buffer.clear();
        Some(InstanceAliasEdit {
            plugin_id: NACOS_PLUGIN_ID.to_owned(),
            ip,
            alias,
        })
    }
}

/// 从实例行的 `IP:端口` 中取出 IP（IPv6 按最后一个 `:` 拆分）。
pub(crate) fn instance_ip(endpoint: &str) -> &str {
    endpoint
        .rsplit_once(':')
        .map(|(ip, _)| ip)
        .unwrap_or(endpoint)
}

/// 等待用户二次确认的实例上下线请求。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingInstanceOperation {
    pub(crate) service: String,
    pub(crate) endpoint: String,
    pub(crate) enable: bool,
}

/// Nacos 上下线交互状态：确认中、执行中与最近一次结果。
/// 预览面板与 Nacos 控制台共用，语义一致。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NacosOperationState {
    pub(crate) confirm: Option<PendingInstanceOperation>,
    pub(crate) running: Option<PendingInstanceOperation>,
}

impl NacosOperationState {
    pub(crate) fn request_confirm(&mut self, service: &str, endpoint: &str, enable: bool) {
        self.confirm = Some(PendingInstanceOperation {
            service: service.to_owned(),
            endpoint: endpoint.to_owned(),
            enable,
        });
    }

    pub(crate) fn is_confirming(&self, service: &str, endpoint: &str) -> bool {
        self.confirm
            .as_ref()
            .is_some_and(|pending| pending.service == service && pending.endpoint == endpoint)
    }

    pub(crate) fn is_running(&self, service: &str, endpoint: &str) -> bool {
        self.running
            .as_ref()
            .is_some_and(|pending| pending.service == service && pending.endpoint == endpoint)
    }

    pub(crate) fn cancel(&mut self) {
        self.confirm = None;
    }

    /// 用户确认后产出写请求；未处于确认态时返回 `None`。
    pub(crate) fn take_confirmed_write(&mut self, cluster: &str) -> Option<NacosInstanceWrite> {
        let pending = self.confirm.take()?;
        let (ip, port) = split_endpoint(&pending.endpoint)?;
        self.running = Some(pending.clone());
        Some(NacosInstanceWrite {
            service: pending.service,
            ip,
            port,
            cluster: cluster.to_owned(),
            enable: pending.enable,
        })
    }

    /// 直接进入执行态并产出写请求（控制台点击按钮免二次确认）。
    pub(crate) fn begin_write(
        &mut self,
        service: &str,
        endpoint: &str,
        cluster: &str,
        enable: bool,
    ) -> Option<NacosInstanceWrite> {
        let (ip, port) = split_endpoint(endpoint)?;
        self.running = Some(PendingInstanceOperation {
            service: service.to_owned(),
            endpoint: endpoint.to_owned(),
            enable,
        });
        Some(NacosInstanceWrite {
            service: service.to_owned(),
            ip,
            port,
            cluster: cluster.to_owned(),
            enable,
        })
    }

    /// 插件回传写结果后结束「操作中…」；结果本身改由宿主气泡提示。
    pub(crate) fn finish_running(&mut self) {
        self.running = None;
    }

    pub(crate) fn clear_pending(&mut self) {
        self.confirm = None;
        self.running = None;
    }
}

/// 预览卡片的跨帧状态：Nacos 卡展开与上下线交互。
#[derive(Clone, Debug, Default)]
struct PreviewCardState {
    expanded: BTreeSet<String>,
    /// 是否已按插件配置初始化过默认展开状态（避免用户手动折叠后被重新展开）。
    initialized: bool,
    operation: NacosOperationState,
    /// Jenkins 生产分支的行内二次确认目标；`Some` 期间按钮变为「确认生产」。
    jenkins_confirm: Option<JenkinsQuickAction>,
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

/// 首次打开始化卡片展开状态：按各插件实例 `cardExpanded` 配置决定默认展开。
pub fn ensure_card_state(ctx: &egui::Context, defaults: &BTreeSet<String>) {
    let id = card_state_id();
    let mut state = ctx
        .data(|data| data.get_temp::<PreviewCardState>(id))
        .unwrap_or_default();
    if state.initialized {
        return;
    }
    state.initialized = true;
    state.expanded.extend(defaults.iter().cloned());
    ctx.data_mut(|data| data.insert_temp(id, state));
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
    // 高度自适应内容，但不超过工作区（屏幕高度减去任务栏），超出部分面板内部滚动。
    let work_height = (work.bottom - work.top).max(1);
    let height = ((height_pts * scale).round().max(1.0) as i32).min(work_height);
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

fn panel_ease(progress: f32) -> f32 {
    let t = progress.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t)
}

/// 预览面板当前帧的进退场视觉参数。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelVisual {
    /// 退场动画已播完：调用方应移除内容并发 `Visible(false)`。
    pub finished: bool,
    /// 仍在动画中：调用方应持续请求重绘。
    pub animating: bool,
    /// 是否仍接受输入（退场期间为 false，点击被忽略）。
    pub accepts_input: bool,
    /// 面板整体不透明度（0..1）。
    pub opacity: f32,
    /// 以面板中心为原点的缩放（0.96..1.0；减少动效恒 1.0）。
    pub scale: f32,
    /// 自托盘锚点侧进入的位移（逻辑点；减少动效恒为 0）。
    pub shift: egui::Vec2,
}

/// 推进并计算预览面板的进退场视觉：
/// - 进场：`PANEL_OPEN_SECONDS` 内 0.96→1.0 缩放 + 8px 位移 + 淡入；
/// - 退场：`PANEL_CLOSE_SECONDS`（硬性 ≤140ms）内同路径反向缩回淡出，播完标记 `finished`；
/// - 减少动效：仅 ≤120ms 交叉淡化，无缩放无位移。
fn panel_visual(
    state: &mut PanelUiState,
    now: Instant,
    reduced: bool,
    open_dir: egui::Vec2,
) -> PanelVisual {
    if let Some(exit_started) = state.exit_started {
        let close_seconds = if reduced {
            PANEL_REDUCED_SECONDS
        } else {
            PANEL_CLOSE_SECONDS
        };
        let elapsed = now.saturating_duration_since(exit_started).as_secs_f32();
        if elapsed >= close_seconds {
            state.exit_started = None;
            state.request_close(now);
            return PanelVisual {
                finished: true,
                animating: false,
                accepts_input: false,
                opacity: 0.0,
                scale: 1.0,
                shift: egui::Vec2::ZERO,
            };
        }
        let remain = (1.0 - elapsed / close_seconds).clamp(0.0, 1.0);
        let eased = panel_ease(remain);
        return PanelVisual {
            finished: false,
            animating: true,
            accepts_input: false,
            opacity: eased,
            scale: if reduced {
                1.0
            } else {
                PANEL_OPEN_SCALE + (1.0 - PANEL_OPEN_SCALE) * eased
            },
            shift: if reduced {
                egui::Vec2::ZERO
            } else {
                open_dir * PANEL_OPEN_SHIFT_PTS * (1.0 - eased)
            },
        };
    }
    let enter_started = *state.enter_started.get_or_insert(now);
    let open_seconds = if reduced {
        PANEL_REDUCED_SECONDS
    } else {
        PANEL_OPEN_SECONDS
    };
    let elapsed = now.saturating_duration_since(enter_started).as_secs_f32();
    let progress = (elapsed / open_seconds).clamp(0.0, 1.0);
    let eased = panel_ease(progress);
    PanelVisual {
        finished: false,
        animating: progress < 1.0,
        accepts_input: true,
        opacity: eased,
        scale: if reduced {
            1.0
        } else {
            PANEL_OPEN_SCALE + (1.0 - PANEL_OPEN_SCALE) * eased
        },
        shift: if reduced {
            egui::Vec2::ZERO
        } else {
            open_dir * PANEL_OPEN_SHIFT_PTS * (1.0 - eased)
        },
    }
}

/// 退场期间忽略面板内操作：点击 / 按钮一律不生效。
fn panel_gate_requested(
    visual: &PanelVisual,
    requested: Option<PreviewAction>,
) -> Option<PreviewAction> {
    if visual.accepts_input {
        requested
    } else {
        None
    }
}

/// 面板进场位移方向：从面板中心指向托盘锚点中心的单位向量（无图标时回退正下方）。
fn panel_open_direction(anchor: Option<&PreviewAnchor>) -> egui::Vec2 {
    let down = egui::vec2(0.0, 1.0);
    let Some(anchor) = anchor else {
        return down;
    };
    let rect = panel_rect(
        anchor.icon,
        anchor.work,
        anchor.scale,
        PANEL_FALLBACK_HEIGHT_PTS,
    );
    let panel_center = egui::vec2(
        rect.x as f32 + rect.width as f32 / 2.0,
        rect.y as f32 + rect.height as f32 / 2.0,
    );
    let icon_center = match anchor.icon {
        Some(icon) => egui::vec2(
            icon.x as f32 + icon.width as f32 / 2.0,
            icon.y as f32 + icon.height as f32 / 2.0,
        ),
        None => egui::vec2(panel_center.x, anchor.work.bottom as f32),
    };
    let delta = icon_center - panel_center;
    let length = delta.length();
    if length.is_finite() && length > 0.5 {
        delta / length
    } else {
        down
    }
}

/// 按实测内容高度换算窗口内高（逻辑点）：内容底边加底部内边距，再夹到工作区以内。
///
/// 面板高度不再由静态估算常量决定，避免内容与窗口之间留下固定空白。
fn desired_panel_height(content_height_pts: f32, anchor: PreviewAnchor) -> f32 {
    let scale = valid_scale(anchor.scale);
    let work_height_pts = ((anchor.work.bottom - anchor.work.top).max(1) as f32 / scale).max(1.0);
    (content_height_pts + PANEL_BOTTOM_MARGIN_PTS).clamp(PANEL_FALLBACK_HEIGHT_PTS, work_height_pts)
}

/// 面板高度按可见卡片条目数估算（逻辑点）；空态取最小值，内容过多时内部滚动。
#[allow(clippy::too_many_arguments)]
pub fn panel_height_pts(
    snapshot: Option<&StatusSnapshot>,
    visibility: Option<&BTreeMap<String, bool>>,
    card_order: &[String],
    expanded: &BTreeSet<String>,
    recent: &RecentStore,
    jenkins_services: &[String],
    jenkins_web_services: &[String],
    max_height_pts: f32,
) -> f32 {
    let cards = snapshot
        .map(|snapshot| visible_cards(&snapshot.cards, visibility, card_order))
        .unwrap_or_default();
    let (content, placeholder) = if cards.is_empty() {
        (EMPTY_HEIGHT_PTS, 0.0)
    } else {
        (
            cards
                .iter()
                .map(|card| {
                    let is_expanded = expanded.contains(&card.id);
                    let recent_count = if is_expanded && card.services.is_empty() {
                        recent.recent_for(&card.id, RECENT_NOTIFICATION_LIMIT).len()
                    } else {
                        0
                    };
                    card_height_pts(
                        card,
                        is_expanded,
                        recent_count,
                        jenkins_services,
                        jenkins_web_services,
                    ) + CARD_GAP
                })
                .sum(),
            // 只有性能/电量时，末尾还有一行「暂无插件卡片」占位。
            if cards.iter().any(|card| is_plugin_card(&card.id)) {
                0.0
            } else {
                NO_PLUGIN_HEIGHT_PTS
            },
        )
    };
    // 上限取工作区高度（屏幕高减去任务栏），未指定时回退到固定上限。
    let max = if max_height_pts.is_finite() && max_height_pts > 0.0 {
        max_height_pts.max(PANEL_MIN_HEIGHT_PTS)
    } else {
        PANEL_MAX_HEIGHT_PTS
    };
    (HEADER_HEIGHT_PTS + content + placeholder + FOOTER_HEIGHT_PTS).clamp(PANEL_MIN_HEIGHT_PTS, max)
}

/// 预览卡片点击后的设置目标：页面 + 可选的插件定位 id。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsTarget {
    pub page: SettingsPage,
    pub plugin: Option<String>,
}

/// 卡片 → 设置页：性能/电量在「通用」页；插件卡片打开「插件」页并定位到该插件。
#[cfg(test)]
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

/// 性能卡片 id：内建采样卡片，标题行带“打开控制台”入口。
pub const PERFORMANCE_CARD_ID: &str = "performance";

/// 内置卡片 id：性能与电量由原生采样生成，不属于插件。
pub const BUILTIN_CARD_IDS: [&str; 2] = [PERFORMANCE_CARD_ID, "battery"];

/// 是否为插件卡片；共享卡片里插件卡片的 id 即插件 id。
pub fn is_plugin_card(id: &str) -> bool {
    !BUILTIN_CARD_IDS.contains(&id)
}

/// 是否为内建卡片（性能/电量）。
pub fn is_builtin_card(id: &str) -> bool {
    BUILTIN_CARD_IDS.contains(&id)
}

/// 预览排序：按用户自定义顺序重排；顺序为空时回退默认键（内建在前、分类、标题、id）。
pub fn ordered_cards<'a>(cards: &'a [StatusCard], card_order: &[String]) -> Vec<&'a StatusCard> {
    let refs: Vec<&StatusCard> = cards.iter().collect();
    order_cards(&refs, card_order)
}

/// 按可见性过滤后的卡片，保留预览排序；不修改原始快照。
pub fn visible_cards<'a>(
    cards: &'a [StatusCard],
    visibility: Option<&BTreeMap<String, bool>>,
    card_order: &[String],
) -> Vec<&'a StatusCard> {
    ordered_cards(cards, card_order)
        .into_iter()
        .filter(|card| preview_card_visible(visibility, &card.id))
        .collect()
}

/// 预览面板顶部「管理卡片」按钮的目标页。
pub fn manage_cards_target() -> SettingsTarget {
    SettingsTarget {
        page: SettingsPage::PreviewCards,
        plugin: None,
    }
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
/// 明细卡折叠态底部「点击卡片展开」提示行高度。
const DETAIL_COLLAPSED_HINT_PTS: f32 = 18.0;
/// 摘要卡展开时「最近通知」标题与每行高度。
const RECENT_SECTION_PTS: f32 = 20.0;
const RECENT_ROW_PTS: f32 = 17.0;
/// 摘要卡展开时最多展示的最近通知条数。
pub const RECENT_NOTIFICATION_LIMIT: usize = 5;
/// Jenkins 快捷区每行高度（逻辑点）。
const JENKINS_QUICK_ROW_PTS: f32 = 26.0;
/// 快捷区估算可用宽度（逻辑点）：面板 400 − 卡片内边距 20 − 组标签。
const JENKINS_QUICK_WIDTH_PTS: f32 = 240.0;

/// 卡片估算高度：明细卡（服务→实例）按行数计算，摘要卡展开时按最近通知行数计算。
/// 内建卡片折叠态只按前两条指标加展开提示估算，展开后才计入全部指标。
fn card_height_pts(
    card: &StatusCard,
    expanded: bool,
    recent_count: usize,
    jenkins_services: &[String],
    jenkins_web_services: &[String],
) -> f32 {
    let item_count = visible_items(card).count();
    let is_builtin = is_builtin_card(&card.id);
    // Jenkins 快捷区折叠态也渲染，高度需在两种状态下一致计入，避免展开时跳动。
    let quick_height = if card.id == JENKINS_PLUGIN_ID {
        JENKINS_QUICK_ROW_PTS * jenkins_quick_rows(jenkins_services, jenkins_web_services) as f32
    } else {
        0.0
    };
    if card.services.is_empty() {
        let shown = if expanded || !is_builtin {
            item_count
        } else {
            item_count.min(BUILTIN_COLLAPSED_ITEMS)
        };
        let mut height = CARD_BASE_HEIGHT_PTS + ITEM_HEIGHT_PTS * shown as f32 + quick_height;
        if is_builtin && !expanded {
            height += DETAIL_COLLAPSED_HINT_PTS;
        }
        if expanded && is_plugin_card(&card.id) {
            return height + RECENT_SECTION_PTS + RECENT_ROW_PTS * recent_count.max(1) as f32;
        }
        return height;
    }
    if !expanded {
        let summary = CARD_BASE_HEIGHT_PTS + ITEM_HEIGHT_PTS * item_count as f32;
        return summary + DETAIL_COLLAPSED_HINT_PTS + quick_height;
    }
    let mut height = SERVICE_CARD_BASE_PTS;
    for service in &card.services {
        height += SERVICE_HEADER_PTS + INSTANCE_ROW_PTS * service.instances.len() as f32;
    }
    if card.link.is_some() {
        height += CARD_LINK_ROW_PTS;
    }
    height + quick_height
}

/// 估算快捷区行数：后端组与前端组各「标题 1 行 + 测试行数 + 生产行数」，空清单的组不计。
fn jenkins_quick_rows(backend: &[String], frontend: &[String]) -> usize {
    let backend_rows = if backend.is_empty() {
        0
    } else {
        1 + jenkins_group_rows(t("jenkins_console.quick_test"), backend)
            + jenkins_group_rows(t("jenkins_console.quick_main"), backend)
    };
    let frontend_rows = if frontend.is_empty() {
        0
    } else {
        1 + jenkins_group_rows(t("jenkins_console.quick_test"), frontend)
            + jenkins_group_rows(t("jenkins_console.quick_main"), frontend)
    };
    backend_rows + frontend_rows
}

/// 单个分支组的行数：组标签占首行，服务名按钮按累计宽度换行。
fn jenkins_group_rows(label: &str, services: &[String]) -> usize {
    let mut width = jenkins_text_width(label);
    let mut rows = 1;
    for service in services {
        let item = jenkins_quick_button_width(service) + 6.0;
        if width + item > JENKINS_QUICK_WIDTH_PTS {
            rows += 1;
            width = item;
        } else {
            width += item;
        }
    }
    rows
}

/// 按钮宽度粗估：非 ASCII 按 12pt、ASCII 按 7pt，外加左右内边距。
fn jenkins_quick_button_width(text: &str) -> f32 {
    jenkins_text_width(text) + 16.0
}

/// 文本宽度粗估：非 ASCII 按 12pt、ASCII 按 7pt。
fn jenkins_text_width(text: &str) -> f32 {
    let chars = text.chars().count().max(1) as f32;
    let cjk = text.chars().filter(|ch| !ch.is_ascii()).count() as f32;
    cjk * 12.0 + (chars - cjk) * 7.0
}

/// 插件包暂时没有图标资源时的占位图标（共享卡片模型不带 icon 字段）。
pub const PLUGIN_PLACEHOLDER_ICON: &str = "▣";

/// 卡片图标（纹理缺失时的回退）：内置卡片用圆点，插件卡片用分类图标。
pub fn card_icon(card: &StatusCard) -> char {
    match card.category {
        Some(category) => CategoryIcon::from_category(category).glyph(),
        None => '●',
    }
}

/// 卡片头部图标：彩色圆角方形图标容器（28×28）；有插件纹理时优先纹理。
fn card_header_icon(ui: &mut egui::Ui, card: &StatusCard, tone: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::hover());
    let badge = Color32::from_rgba_unmultiplied(tone.r(), tone.g(), tone.b(), 44);
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(8), badge);
    if let Some(texture) = plugin_icon::get(&card.id) {
        ui.painter().image(
            texture.id(),
            rect.shrink(6.0),
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            card_icon(card).to_string(),
            egui::FontId::proportional(14.0),
            tone,
        );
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

/// 「上次刷新 YYYY-MM-DD HH:MM:SS」；无时间戳返回 `None`（卡片不显示该行）。
pub fn refresh_label(refreshed_at_unix: Option<i64>) -> Option<String> {
    refreshed_at_unix.map(|unix| {
        fill(
            "preview.last_refresh",
            &[("time", &history::format_timestamp(unix))],
        )
    })
}

/// 面板渲染结果：本帧动作 + 内容实际高度（逻辑点）。
///
/// `content_height` 从窗口内顶量到内容底边（含顶部内边距），供窗口按内容伸缩；
/// 静态估算常量与真实渲染存在系统性偏差，不能直接当窗口高度用。
#[derive(Debug, Clone)]
pub struct PreviewUiOutcome {
    /// 本帧需要执行的动作；无交互时为 `None`。
    pub action: Option<PreviewAction>,
    /// 内容实际高度（逻辑点）。
    pub content_height: f32,
}

/// 绘制面板内容；返回本帧动作与内容实际高度。
///
/// 无头测试直接在 `egui::Context` 里调用，不依赖真实窗口。
pub fn preview_ui(ui: &mut egui::Ui, view: &PreviewView<'_>) -> PreviewUiOutcome {
    let dark = ui.visuals().dark_mode;
    let palette = theme::bubble_palette(dark);
    let mut action = None;
    let state_id = card_state_id();
    let mut card_state = ui
        .data(|data| data.get_temp::<PreviewCardState>(state_id))
        .unwrap_or_default();
    if !view.allow_write {
        card_state.operation.clear_pending();
    }
    // 触发开关关闭时清掉行内确认态，避免恢复后仍停在「确认生产」。
    if !view.jenkins.allow_trigger {
        card_state.jenkins_confirm = None;
    }
    if view.action_finished {
        card_state.operation.finish_running();
    }

    ui.horizontal(|ui| {
        // 品牌水滴图标。
        let (icon_rect, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
        let center = icon_rect.center();
        ui.painter().circle_filled(center, 9.0, palette.accent);
        ui.painter().circle_filled(
            center + egui::vec2(-2.5, -3.0),
            3.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 160),
        );
        ui.add_space(2.0);
        ui.label(
            RichText::new(t("preview.title"))
                .font(theme::bold_font(14.0))
                .color(palette.title),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // 关闭：视觉为 × 图标按钮，命名与提示保留「关闭」。
            let close = ui
                .add(
                    egui::Button::new(RichText::new("×").size(16.0).color(palette.body))
                        .frame(false),
                )
                .on_hover_text(t("preview.close"))
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if close.clicked() {
                action = Some(PreviewAction::Close);
            }
            if widgets::icon_button(ui, '↻', t("preview.refresh"), palette.body, 20.0).clicked() {
                action = Some(PreviewAction::Refresh);
            }
            let manage = ui
                .add(
                    egui::Button::new(
                        RichText::new(t("preview.manage_cards"))
                            .font(theme::TextRole::Secondary.font())
                            .color(palette.accent),
                    )
                    .frame(false),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if manage.clicked() {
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
    ui.add_space(6.0);
    // 滚动区起点（窗口内顶到标题区底边）；内容高度 = 该起点 + 滚动区内容高度。
    let scroll_top = ui.cursor().top();
    let mut scroll_height = 0.0;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            match view.snapshot {
                Some(snapshot) if !snapshot.cards.is_empty() => {
                    let cards =
                        visible_cards(&snapshot.cards, view.card_visibility, view.card_order);
                    if cards.is_empty() {
                        if hidden_state(ui, &palette).clicked() {
                            action = Some(PreviewAction::OpenSettings(manage_cards_target()));
                        }
                    } else {
                        // 卡片之间才留间距：末尾不留，避免面板底部多出一段空白。
                        for (index, card) in cards.iter().enumerate() {
                            if index > 0 {
                                ui.add_space(CARD_GAP);
                            }
                            let expanded = card_state.expanded.contains(&card.id);
                            let (response, row_clicked, expand_clicked) = card_widget(
                                ui,
                                card,
                                &palette,
                                view.allow_write,
                                expanded,
                                view.recent,
                                &view.jenkins,
                                &mut card_state.operation,
                                &mut card_state.jenkins_confirm,
                                &mut action,
                                view.aliases,
                                view.pinned,
                            );
                            if action.is_none()
                                && ((!row_clicked && response.clicked()) || expand_clicked)
                            {
                                // 所有卡片就地展开/收起：内建显示全部指标，插件显示明细或最近通知。
                                if expanded {
                                    card_state.expanded.remove(&card.id);
                                } else {
                                    card_state.expanded.insert(card.id.clone());
                                }
                            }
                        }
                        // 只有快照里确实没有插件卡片时才提示占位；插件卡被隐藏不算「暂无插件」。
                        let has_plugin_card =
                            snapshot.cards.iter().any(|card| is_plugin_card(&card.id));
                        if !has_plugin_card {
                            ui.add_space(CARD_GAP);
                            if plugin_placeholder(ui, &palette).clicked() {
                                action = Some(PreviewAction::OpenSettings(SettingsTarget {
                                    page: SettingsPage::Plugins,
                                    plugin: None,
                                }));
                            }
                        }
                    }
                }
                _ => empty_state(ui, &palette),
            }
            // 底部品牌条（概念图 C3）：浮层卡片 + 水滴图标 + 固定品牌文案。
            ui.add_space(CARD_GAP);
            preview_brand_footer(ui, &palette);
            // 滚动区子 ui 的 min_rect 是内容包围盒（未经 CentralPanel 的整高撑满），
            // 且不受滚动位移影响，可直接作为内容总高。
            scroll_height = ui.min_rect().height();
        });

    ui.data_mut(|data| data.insert_temp(state_id, card_state));
    PreviewUiOutcome {
        action,
        content_height: scroll_top + scroll_height,
    }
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
    card_order: Vec<String>,
    aliases: InstanceAliasMap,
    allow_write: bool,
    action_finished: bool,
    pinned: Vec<String>,
    jenkins_allow_trigger: bool,
    jenkins_quick_services: Vec<String>,
    jenkins_quick_web_services: Vec<String>,
    jenkins_inflight: BTreeSet<String>,
    /// 托盘锚点：高度变化后按新高度重算落点，保持面板底部贴住图标。
    anchor: Option<PreviewAnchor>,
}

/// 面板内的待处理动作；deferred viewport 回调写，根 viewport 处理跳设置。
#[derive(Debug, Default)]
struct PanelUiState {
    close: bool,
    /// 待根窗口处理的打开链接请求。
    open_url: Option<String>,
    /// 待根窗口打开的应用内 Nacos 控制台（附网页控制台链接）。
    open_console: Option<String>,
    /// 待根窗口打开的应用内 Jenkins 控制台（附网页控制台链接）。
    open_jenkins_console: Option<String>,
    /// 待根窗口打开应用内性能控制台。
    open_performance: bool,
    /// 待根窗口投递给插件的实例上下线操作。
    write: Option<NacosInstanceWrite>,
    /// 待根窗口执行的 Jenkins 快捷触发/中止。
    jenkins_quick: Option<JenkinsQuickAction>,
    /// 待根窗口落盘的 Nacos 服务置顶切换。
    toggle_pin: Option<String>,
    /// 根窗口通知：写操作已结束，结束「操作中…」。
    action_finished: bool,
    /// 面板自己关闭的时刻（Esc/失焦/关闭按钮），供托盘点击宽限期使用。
    closed_at: Option<Instant>,
    open_settings: Option<SettingsTarget>,
    /// 至少获得过一次焦点后才把「失焦」当作用户点击别处。
    focused_once: bool,
    /// 已发起跳设置：等待根窗口处理期间忽略失焦关闭，避免跳转被丢弃。
    navigating: bool,
    /// 已应用的面板高度（逻辑点）：只在变化时发尺寸命令，避免每帧抖动。
    last_height: Option<f32>,
    /// 进场动画起点（viewport 首次绘制时刻）。
    enter_started: Option<Instant>,
    /// 退场动画起点；`Some` 表示正在退场（期间忽略输入，播完才隐藏）。
    exit_started: Option<Instant>,
    /// 进场位移方向：面板中心指向托盘锚点中心（首次渲染时按锚点锁定）。
    open_dir: Option<egui::Vec2>,
}

impl PanelUiState {
    /// 立即记录关闭（退场播完 / 单测直接使用）。
    fn request_close(&mut self, now: Instant) {
        self.close = true;
        self.closed_at = Some(now);
    }

    /// 开始退场动画：不立即隐藏 viewport，由动画播完（≤140ms）后再发 `Visible(false)`。
    fn begin_exit(&mut self, now: Instant) {
        if self.exit_started.is_none() && !self.close {
            self.exit_started = Some(now);
        }
    }
}

/// 预览面板的 viewport 生命周期与运行期句柄（#14）。
pub struct PreviewPanel {
    toggle: PreviewToggle,
    runtime: PreviewRuntime,
    viewport: Option<egui::ViewportId>,
    rect: Option<RectPx>,
    scale: f32,
    anchor: Option<PreviewAnchor>,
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
            anchor: None,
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
            self.anchor = Some(anchor);
            self.shared = Arc::new(Mutex::new(PanelUiState::default()));
            true
        } else {
            // 再点托盘：与 Esc / 失焦 / 关闭按钮同一路径，先播 ≤140ms 退场动画再隐藏。
            self.begin_exit(ctx, now);
            false
        }
    }

    /// 根窗口通知：写操作已结束，结束卡片上的「操作中…」。
    pub fn finish_action(&self) {
        if let Ok(mut state) = self.shared.lock() {
            state.action_finished = true;
        }
    }

    /// 结果到达时唤醒面板重绘；根窗口保持隐藏，不显示设置页。
    pub fn request_repaint(&self, ctx: &egui::Context) {
        if let Some(viewport) = self.viewport {
            ctx.request_repaint_of(viewport);
        }
    }

    /// 请求退场：不立即隐藏，等 viewport 回调播完 ≤140ms 退场动画后再 `Visible(false)`。
    fn begin_exit(&mut self, ctx: &egui::Context, now: Instant) {
        let Some(viewport) = self.viewport else {
            return;
        };
        if let Ok(mut state) = self.shared.lock() {
            state.begin_exit(now);
        }
        ctx.request_repaint_of(viewport);
    }

    /// 主动收起面板（如打开应用内 Nacos 控制台），走与失焦关闭相同的退场动画。
    pub fn dismiss(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toggle.on_panel_closed(now);
        self.begin_exit(ctx, now);
    }

    /// 根 viewport 每帧调用：处理面板动作并登记 viewport；返回需执行的动作。
    pub fn show(&mut self, ctx: &egui::Context, view: &PreviewView<'_>) -> Option<PreviewAction> {
        self.viewport?;
        // 先取跳设置：跳转会唤醒根窗口并让面板失焦，失焦关闭可能已置位；
        // 若先判 close 会把待处理跳转丢掉（「管理卡片」点击无反应）。
        if let Some(page) = self.take_open_settings(ctx) {
            return Some(PreviewAction::OpenSettings(page));
        }
        if self.take_closed(ctx) {
            return None;
        }
        if let Some(link) = self
            .shared
            .lock()
            .ok()
            .and_then(|mut state| state.open_console.take())
        {
            return Some(PreviewAction::OpenNacosConsole(link));
        }
        if let Some(link) = self
            .shared
            .lock()
            .ok()
            .and_then(|mut state| state.open_jenkins_console.take())
        {
            return Some(PreviewAction::OpenJenkinsConsole(link));
        }
        if self
            .shared
            .lock()
            .ok()
            .map(|mut state| std::mem::take(&mut state.open_performance))
            .unwrap_or(false)
        {
            return Some(PreviewAction::OpenPerformanceConsole);
        }
        if let Some(url) = self
            .shared
            .lock()
            .ok()
            .and_then(|mut state| state.open_url.take())
        {
            return Some(PreviewAction::OpenUrl(url));
        }
        if let Some(write) = self
            .shared
            .lock()
            .ok()
            .and_then(|mut state| state.write.take())
        {
            return Some(PreviewAction::NacosInstanceWrite(write));
        }
        if let Some(quick) = self
            .shared
            .lock()
            .ok()
            .and_then(|mut state| state.jenkins_quick.take())
        {
            return Some(PreviewAction::JenkinsQuick {
                kind: quick.kind,
                project: quick.project,
                branch: quick.branch,
            });
        }
        if let Some(service) = self
            .shared
            .lock()
            .ok()
            .and_then(|mut state| state.toggle_pin.take())
        {
            return Some(PreviewAction::ToggleNacosPin(service));
        }
        let action_finished = self
            .shared
            .lock()
            .ok()
            .map(|mut state| std::mem::take(&mut state.action_finished))
            .unwrap_or(false);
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
            card_order: view.card_order.to_vec(),
            aliases: view.aliases.clone(),
            allow_write: view.allow_write,
            action_finished,
            pinned: view.pinned.to_vec(),
            jenkins_allow_trigger: view.jenkins.allow_trigger,
            jenkins_quick_services: view.jenkins.services.to_vec(),
            jenkins_quick_web_services: view.jenkins.web_services.to_vec(),
            jenkins_inflight: view.jenkins.inflight.clone(),
            anchor: self.anchor,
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

    /// 卡片跳设置：开始退场并返回目标页，由根 viewport 切换设置页并显示窗口。
    fn take_open_settings(&mut self, ctx: &egui::Context) -> Option<SettingsTarget> {
        let page = self.shared.lock().ok()?.open_settings.take()?;
        let now = Instant::now();
        if let Ok(mut state) = self.shared.lock() {
            state.navigating = true;
            state.begin_exit(now);
        }
        if let Some(viewport) = self.viewport {
            ctx.request_repaint_of(viewport);
        }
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
    // 隐藏创建；首帧绘制并定位好高度后再显示，避免系统白刷与估算高度闪跳。
    let first_frame = !revealed.swap(true, Ordering::Relaxed);
    let now = Instant::now();
    let reduced = motion::reduced(ctx);
    // 进退场视觉：进场 0.96→1.0 + 8px 位移 + 淡入；退场同路径反向，播完才隐藏。
    let visual = {
        let Ok(mut state) = shared.lock() else {
            // 锁失效属异常路径：仍要保证面板可见，避免首帧后卡在隐藏状态。
            if first_frame {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            }
            return;
        };
        state.enter_started.get_or_insert(now);
        let direction = match state.open_dir {
            Some(direction) => direction,
            None => {
                let direction = panel_open_direction(frame.anchor.as_ref());
                state.open_dir = Some(direction);
                direction
            }
        };
        panel_visual(&mut state, now, reduced, direction)
    };
    if visual.finished {
        // 退场播完：移除内容并隐藏 viewport（关闭时刻已由 panel_visual 记录）。
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        return;
    }
    // 退场期间忽略输入：清空当帧事件，点击 / 按键不再作用到面板控件。
    if !visual.accepts_input {
        ctx.input_mut(|input| input.events.clear());
    }
    // 面板打开期间根窗口通常隐藏，等不到根窗口转发数据；直接读共享缓存。
    let snapshot = shared_store().snapshot(now);
    let dark = ctx.style().visuals.dark_mode;
    let palette = theme::bubble_palette(dark);
    let mut outcome = PreviewUiOutcome {
        action: None,
        content_height: 0.0,
    };
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            let center = ui.max_rect().center();
            let transform = egui::emath::TSTransform::new(
                center.to_vec2() * (1.0 - visual.scale) + visual.shift,
                visual.scale,
            );
            ui.with_visual_transform(transform, |ui| {
                ui.set_opacity(visual.opacity);
                egui::Frame::new()
                    .fill(palette.card)
                    .stroke(Stroke::new(1.0_f32, palette.border))
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        outcome = preview_ui(
                            ui,
                            &PreviewView {
                                snapshot: snapshot.as_ref(),
                                paused: frame.paused,
                                card_visibility: frame.card_visibility.as_ref(),
                                card_order: &frame.card_order,
                                aliases: &frame.aliases,
                                allow_write: frame.allow_write,
                                action_finished: frame.action_finished,
                                pinned: &frame.pinned,
                                recent: history::shared_recent(),
                                jenkins: JenkinsQuickView {
                                    allow_trigger: frame.jenkins_allow_trigger,
                                    services: &frame.jenkins_quick_services,
                                    web_services: &frame.jenkins_quick_web_services,
                                    inflight: &frame.jenkins_inflight,
                                },
                            },
                        );
                    });
            });
        });
    // 退场期间忽略面板内请求（面板内动作一律不生效）。
    let requested = panel_gate_requested(&visual, outcome.action);
    let content_height = outcome.content_height;

    let focused = ctx.input(|input| input.viewport().focused);
    let close_requested = ctx.input(|input| input.viewport().close_requested());
    let escape = ctx.input(|input| input.key_pressed(egui::Key::Escape));
    let Ok(mut state) = shared.lock() else {
        return;
    };
    if visual.accepts_input
        && !state.navigating
        && panel_should_close(focused, &mut state.focused_once, close_requested, escape)
    {
        // Esc / 失焦 / 关闭请求统一走退场动画，播完再 Visible(false)。
        state.begin_exit(now);
        ctx.request_repaint();
    }
    match requested {
        Some(PreviewAction::Close) => {
            state.begin_exit(now);
            ctx.request_repaint();
        }
        Some(PreviewAction::Refresh) => (runtime.refresh)(),
        Some(PreviewAction::OpenSettings(page)) => {
            state.open_settings = Some(page);
            state.navigating = true;
            // 唤醒隐藏的根窗口：可见化会让 egui 收到重绘并处理跳设置。
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(true));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(PreviewAction::OpenUrl(url)) => {
            // 根窗口负责打开链接：面板自己不触碰系统 Shell。
            state.open_url = Some(url);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(PreviewAction::OpenNacosConsole(link)) => {
            // 根窗口负责创建应用内控制台弹窗。
            state.open_console = Some(link);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(PreviewAction::OpenJenkinsConsole(link)) => {
            // 根窗口负责创建应用内 Jenkins 控制台弹窗。
            state.open_jenkins_console = Some(link);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(PreviewAction::OpenPerformanceConsole) => {
            // 根窗口负责创建应用内性能控制台弹窗。
            state.open_performance = true;
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(PreviewAction::NacosInstanceWrite(write)) => {
            // 根窗口负责把写请求投递给插件 onAction。
            state.write = Some(write);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(PreviewAction::JenkinsQuick {
            kind,
            project,
            branch,
        }) => {
            // 根窗口负责触发/中止 Jenkins 构建。
            state.jenkins_quick = Some(JenkinsQuickAction {
                kind,
                project,
                branch,
            });
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(PreviewAction::ToggleNacosPin(service)) => {
            // 根窗口负责把置顶状态写回持久设置。
            state.toggle_pin = Some(service);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        None => {}
    }
    // 按内容伸缩窗口：先改内尺寸（winit 保持落点），再按新高度重算锚定落点。
    if let Some(anchor) = frame.anchor {
        let desired = desired_panel_height(content_height, anchor);
        let height_changed = state
            .last_height
            .is_none_or(|last| (desired - last).abs() > 0.5);
        if height_changed {
            let scale = valid_scale(anchor.scale);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                PANEL_WIDTH_PTS,
                desired,
            )));
            let rect = panel_rect(anchor.icon, anchor.work, scale, desired);
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
                rect.x as f32 / scale,
                rect.y as f32 / scale,
            )));
            state.last_height = Some(desired);
        }
    }
    if first_frame && visual.accepts_input {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    }
    // 动画期间保持 60fps 重绘；否则面板可见时每秒重绘，快照保持新鲜。
    if visual.animating {
        ctx.request_repaint_after(Duration::from_millis(16));
    } else {
        ctx.request_repaint_after(Duration::from_secs(1));
    }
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

/// 卡片背景：比面板背景略亮（浅色主题为纯白），保证卡片与面板分层。
fn card_background(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(35, 35, 38)
    } else {
        Color32::from_rgb(255, 255, 255)
    }
}

/// 预览面板底部品牌条：与卡片同底色（便于内容高度测量一致）+ 水滴 + 品牌文案。
fn preview_brand_footer(ui: &mut egui::Ui, palette: &theme::BubblePalette) {
    let dark = ui.visuals().dark_mode;
    let fill = card_background(dark);
    let frame = egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .corner_radius(12.0)
        .shadow(theme::shadow::card())
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::hover());
                let center = rect.center();
                ui.painter().circle_filled(center, 12.0, palette.accent);
                ui.painter().circle_filled(
                    center + egui::vec2(-3.5, -4.0),
                    4.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 160),
                );
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(t("preview.footer_title"))
                            .font(theme::TextRole::Body.font())
                            .color(palette.title),
                    );
                    ui.label(
                        RichText::new(t("preview.footer_subtitle"))
                            .font(theme::TextRole::Caption.font())
                            .color(palette.body),
                    );
                });
            });
        });
    widgets::paint_edge_highlight(
        ui,
        frame.response.rect,
        12.0,
        widgets::tint(palette.title, 18),
    );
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
/// 可展开卡片的展开动画：标准弹簧进度 0（折叠）..1（展开）与实测高度缓存。
#[derive(Clone, Copy, Debug)]
struct CardExpandAnim {
    spring: Spring,
    /// 折叠态整卡实测高度（逻辑点）。
    collapsed_height: Option<f32>,
    /// 展开态整卡实测高度（逻辑点）。
    expanded_height: Option<f32>,
}

impl CardExpandAnim {
    fn fresh(expanded: bool) -> Self {
        let target = if expanded { 1.0 } else { 0.0 };
        Self {
            spring: Spring::preset(target, MotionPreset::Standard),
            collapsed_height: None,
            expanded_height: None,
        }
    }
}

fn card_expand_key(id: &str) -> egui::Id {
    egui::Id::new(("preview-card-expand", id))
}

/// 可展开卡片的折叠箭头：字形固定为向下箭头，随展开进度（0..1）旋转 0..π；
/// 命中区补足到 24×24，悬停 / 按压反馈与图标按钮一致。
fn card_chevron_button(
    ui: &mut egui::Ui,
    progress: f32,
    color: Color32,
    tooltip: &str,
) -> egui::Response {
    let size = 18.0;
    let (id, rect) = ui.allocate_space(egui::vec2(size, size));
    let response = ui.interact(
        settings::widgets::expand_hit_rect(rect, settings::widgets::MIN_HIT_TARGET),
        id,
        egui::Sense::click(),
    );
    let pressed = settings::widgets::press_down(&response);
    if ui.is_rect_visible(rect) {
        let hover_t = settings::widgets::feedback_t(ui, id.with("hover"), response.hovered());
        let hover_bg = ui.visuals().widgets.hovered.bg_fill;
        let bg = if pressed {
            settings::widgets::darken(hover_bg, 0.86)
        } else {
            settings::widgets::fade_in_color(hover_bg, hover_t)
        };
        if bg.a() > 0 {
            ui.painter().rect_filled(rect, 4.0, bg);
        }
        let paint_rect = if pressed {
            settings::widgets::scaled_rect(rect, 0.94)
        } else {
            rect
        };
        let glyph_color = if pressed {
            settings::widgets::darken(color, 0.82)
        } else {
            color
        };
        let glyph_size = (size * 0.72).clamp(10.0, 16.0) * if pressed { 0.94 } else { 1.0 };
        let galley = ui.painter().layout_no_wrap(
            "\u{E70D}".to_owned(),
            theme::icon_font(glyph_size),
            glyph_color,
        );
        let angle = progress.clamp(0.0, 1.0) * std::f32::consts::PI;
        // TextShape 绕左上角旋转：把左上角放到反向偏移处，让字形绕按钮中心旋转。
        let half = galley.size() / 2.0;
        let rotated_half = egui::vec2(
            half.x * angle.cos() - half.y * angle.sin(),
            half.x * angle.sin() + half.y * angle.cos(),
        );
        let pos = paint_rect.center() - rotated_half;
        ui.painter()
            .add(egui::epaint::TextShape::new(pos, galley, glyph_color).with_angle(angle));
    }
    response
        .on_hover_text(tooltip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[allow(clippy::too_many_arguments)]
fn card_widget(
    ui: &mut egui::Ui,
    card: &StatusCard,
    palette: &theme::BubblePalette,
    allow_write: bool,
    expanded: bool,
    recent: &RecentStore,
    jenkins: &JenkinsQuickView<'_>,
    operation: &mut NacosOperationState,
    jenkins_confirm: &mut Option<JenkinsQuickAction>,
    action: &mut Option<PreviewAction>,
    aliases: &InstanceAliasMap,
    pinned: &[String],
) -> (egui::Response, bool, bool) {
    let dark = ui.visuals().dark_mode;
    let tone = tone_color(card.tone, dark);
    let background = card_background(dark);
    let is_nacos = card.id == NACOS_PLUGIN_ID;
    // 内建与插件卡片都支持在面板内展开：内建展开显示全部指标，插件展开显示明细/最近通知。
    let expandable = is_builtin_card(&card.id) || is_plugin_card(&card.id);
    let is_builtin = is_builtin_card(&card.id);
    // 展开动画：标准弹簧驱动高度与折叠箭头旋转；减少动效直接切换（无中间态）。
    let expand_key = card_expand_key(&card.id);
    let reduced = motion::reduced(ui.ctx());
    let mut expand_anim = ui
        .data(|data| data.get_temp::<CardExpandAnim>(expand_key))
        .unwrap_or_else(|| CardExpandAnim::fresh(expanded));
    let target = if expanded { 1.0 } else { 0.0 };
    expand_anim.spring.target = target;
    if reduced {
        expand_anim.spring.pos = target;
        expand_anim.spring.vel = 0.0;
    }
    let mut animating = !reduced
        && !(expand_anim.spring.settled(1.0) && (expand_anim.spring.pos - target).abs() < 0.002);
    if animating {
        expand_anim
            .spring
            .step(ui.input(|input| input.stable_dt).clamp(0.0, 0.1));
        if expand_anim.spring.settled(1.0) && (expand_anim.spring.pos - target).abs() < 0.002 {
            animating = false;
        } else {
            ui.ctx().request_repaint();
        }
    }
    let progress = if reduced || !animating {
        target
    } else {
        expand_anim.spring.pos.clamp(0.0, 1.0)
    };
    // 动画期间把整卡高度锁定在弹簧插值上（内容按目标态渲染并被裁剪），稳定后回归自然布局。
    let forced_inner = if expandable && animating {
        let estimate = |expanded_state: bool| -> f32 {
            let recent_count =
                if expanded_state && card.services.is_empty() && is_plugin_card(&card.id) {
                    recent
                        .recent_for(&card.id, RECENT_NOTIFICATION_LIMIT)
                        .len()
                        .max(1)
                } else {
                    0
                };
            card_height_pts(
                card,
                expanded_state,
                recent_count,
                jenkins.services,
                jenkins.web_services,
            )
        };
        let collapsed_h = expand_anim
            .collapsed_height
            .unwrap_or_else(|| estimate(false));
        let expanded_h = expand_anim
            .expanded_height
            .unwrap_or_else(|| estimate(true));
        let height = collapsed_h + (expanded_h - collapsed_h) * progress;
        Some((height - CARD_FRAME_MARGIN * 2.0).max(1.0))
    } else {
        None
    };
    let mut natural_inner_height = 0.0_f32;
    let mut row_clicked = false;
    let mut expand_clicked = false;
    let mut body = |ui: &mut egui::Ui| -> egui::Response {
        ui.set_width(ui.available_width());
        // 只有标题行响应整卡点击：卡片正文里的链接、实例行与上下线按钮必须能拿到点击。
        let header = ui
            .horizontal(|ui| {
                card_header_icon(ui, card, tone);
                ui.label(
                    RichText::new(&card.title)
                        .font(theme::bold_font(13.5))
                        .color(palette.title),
                );
                if is_nacos {
                    // 「打开控制台」放在标题右侧；点击由 action 处理，不触发整行展开。
                    if let Some(link) = card.link.as_deref() {
                        let button =
                            ui.small_button(RichText::new(t("preview.open_console")).small());
                        if button.clicked() {
                            *action = Some(PreviewAction::OpenNacosConsole(link.to_owned()));
                        }
                    }
                }
                // Jenkins 卡片同样在标题行提供应用内控制台入口。
                if card.id == JENKINS_PLUGIN_ID {
                    if let Some(link) = card.link.as_deref() {
                        let button =
                            ui.small_button(RichText::new(t("preview.open_console")).small());
                        if button.clicked() {
                            *action = Some(PreviewAction::OpenJenkinsConsole(link.to_owned()));
                        }
                    }
                }
                // 内建性能卡片同样提供入口：打开应用内性能控制台。
                if is_builtin && card.id == PERFORMANCE_CARD_ID {
                    let button = ui.small_button(RichText::new(t("preview.open_console")).small());
                    if button.clicked() {
                        *action = Some(PreviewAction::OpenPerformanceConsole);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if expandable {
                        // 折叠箭头：独立可点，随展开弹簧进度旋转 0..π。
                        let hint = if expanded {
                            t("preview.card.collapse_hint")
                        } else {
                            t("preview.card.expand_hint")
                        };
                        if card_chevron_button(ui, progress, tone, hint).clicked() {
                            expand_clicked = true;
                        }
                    }
                    widgets::status_pill(ui, tone_label(card.tone), tone);
                });
            })
            .response
            .interact(egui::Sense::click());
        let show_services = !card.services.is_empty() && expanded;
        if show_services {
            row_clicked = services_ui(
                ui,
                card,
                palette,
                allow_write,
                operation,
                aliases,
                pinned,
                action,
            );
        } else {
            // 内建卡片折叠态只显示前两条指标，展开后才列出全部。
            let shown: Vec<_> = if is_builtin && !expanded {
                visible_items(card).take(BUILTIN_COLLAPSED_ITEMS).collect()
            } else {
                visible_items(card).collect()
            };
            for item in shown {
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
            // Jenkins 快捷区：折叠态也可见，点击触发构建、在途再点为中止。
            if card.id == JENKINS_PLUGIN_ID {
                jenkins_quick_area(ui, jenkins, palette, jenkins_confirm, action);
            }
            if !card.services.is_empty() && expandable {
                let hint = if is_nacos {
                    t("preview.nacos.expand_hint")
                } else {
                    t("preview.card.expand_hint")
                };
                ui.label(RichText::new(hint).small().color(palette.body));
            } else if is_builtin && !expanded {
                ui.label(
                    RichText::new(t("preview.card.expand_hint"))
                        .small()
                        .color(palette.body),
                );
            }
            // 插件摘要卡展开：显示该来源最近 5 条通知；内建卡无通知来源。
            if expanded && card.services.is_empty() && is_plugin_card(&card.id) {
                recent_notifications_ui(ui, &card.id, recent, palette);
            }
        }
        // Nacos 的「打开控制台」在标题行；Jenkins 同理，且用户明确要求去掉卡片内的跳转入口。
        let entry_in_header = is_nacos || card.id == JENKINS_PLUGIN_ID;
        if card.refreshed_at_unix.is_some() || (card.link.is_some() && !entry_in_header) {
            ui.horizontal(|ui| {
                if let Some(label) = refresh_label(card.refreshed_at_unix) {
                    ui.label(RichText::new(label).small().color(palette.body));
                }
                if let (false, Some(link)) = (entry_in_header, card.link.as_deref()) {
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
        }
        header
    };
    let frame = egui::Frame::new()
        .fill(background)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .corner_radius(12.0)
        .shadow(theme::shadow::card())
        .inner_margin(CARD_FRAME_MARGIN)
        .show(ui, |ui| {
            if let Some(inner_height) = forced_inner {
                // 展开 / 收起动画中：内容按目标态自然排版，视口高度跟弹簧收敛并被裁剪。
                let output = egui::ScrollArea::vertical()
                    .max_height(inner_height)
                    .min_scrolled_height(inner_height)
                    .auto_shrink([false, false])
                    .enable_scrolling(false)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| body(ui));
                natural_inner_height = output.content_size.y;
                output.inner
            } else {
                let header = body(ui);
                natural_inner_height = ui.min_rect().height();
                header
            }
        });
    // 缓存实测整卡高度：稳定态与动画中都按当前目标态内容更新。
    if natural_inner_height > 0.5 {
        let natural_height = natural_inner_height + CARD_FRAME_MARGIN * 2.0;
        if expanded {
            expand_anim.expanded_height = Some(natural_height);
        } else {
            expand_anim.collapsed_height = Some(natural_height);
        }
    }
    ui.data_mut(|data| data.insert_temp(expand_key, expand_anim));
    // 标题行含可点按钮的卡片只让标题行响应展开/收起：整卡点击层会盖住按钮，
    // 命中测试里按钮抢不到点击（Nacos 链接按钮、内建性能控制台按钮同此）。
    let header_has_button =
        is_nacos || card.id == JENKINS_PLUGIN_ID || (is_builtin && card.id == PERFORMANCE_CARD_ID);
    let response = if header_has_button {
        frame.inner
    } else {
        frame.response.interact(egui::Sense::click())
    };
    if response.hovered() && !row_clicked {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let hint = if is_nacos {
        if expanded {
            t("preview.nacos.collapse_hint")
        } else {
            t("preview.nacos.expand_hint")
        }
    } else if expandable {
        if expanded {
            t("preview.card.collapse_hint")
        } else {
            t("preview.card.expand_hint")
        }
    } else {
        t("preview.card_hint")
    };
    (response.on_hover_text(hint), row_clicked, expand_clicked)
}

/// 摘要卡展开内容：该来源最近 5 条通知（相对时间 + 级别 + 标题）。
fn recent_notifications_ui(
    ui: &mut egui::Ui,
    source: &str,
    recent: &RecentStore,
    palette: &theme::BubblePalette,
) {
    ui.add_space(2.0);
    ui.label(
        RichText::new(t("preview.recent_notifications"))
            .small()
            .color(palette.body),
    );
    let entries = recent.recent_for(source, RECENT_NOTIFICATION_LIMIT);
    if entries.is_empty() {
        ui.label(
            RichText::new(t("preview.no_notifications"))
                .small()
                .color(palette.body),
        );
        return;
    }
    let dark = ui.visuals().dark_mode;
    let now = history::now_unix_seconds();
    for entry in entries {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(t(entry.severity.label_key()))
                    .small()
                    .color(severity_color(entry.severity, dark)),
            );
            ui.add(
                egui::Label::new(RichText::new(&entry.title).small().color(palette.title))
                    .truncate(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(relative_time_label(entry.timestamp, now))
                        .small()
                        .color(palette.body),
                );
            });
        });
    }
}

/// 通知级别对应的展示色。
fn severity_color(severity: Severity, dark: bool) -> Color32 {
    match severity {
        Severity::Reminder => tone_color(StatusTone::Good, dark),
        Severity::Warning => tone_color(StatusTone::Warning, dark),
        Severity::Urgent => tone_color(StatusTone::Critical, dark),
    }
}

/// 相对时间文案：刚刚 / N 分钟前 / N 小时前 / N 天前。
pub fn relative_time_label(unix: i64, now: i64) -> String {
    let seconds = now.saturating_sub(unix).max(0);
    if seconds < 60 {
        return t("preview.recent.just_now").to_owned();
    }
    if seconds < 3600 {
        return fill(
            "preview.recent.minutes_ago",
            &[("n", &(seconds / 60).to_string())],
        );
    }
    if seconds < 86400 {
        return fill(
            "preview.recent.hours_ago",
            &[("n", &(seconds / 3600).to_string())],
        );
    }
    fill(
        "preview.recent.days_ago",
        &[("n", &(seconds / 86400).to_string())],
    )
}

/// 结构化明细：每个服务一段，实例逐行（参考 nacos-tray 卡片）。
///
/// Nacos 卡片明细：服务名右侧同行显示端口与在线数；实例行只读展示 IP、备注名与最近上线时间，
/// 开启写操作后显示上线/下线按钮，点击只进入内联确认态，确认后才产出写请求。
/// 返回本帧是否有行内交互，供调用方抑制整卡展开/跳转。
#[allow(clippy::too_many_arguments)]
fn services_ui(
    ui: &mut egui::Ui,
    card: &StatusCard,
    palette: &theme::BubblePalette,
    allow_write: bool,
    operation: &mut NacosOperationState,
    aliases: &InstanceAliasMap,
    pinned: &[String],
    action: &mut Option<PreviewAction>,
) -> bool {
    let mut row_clicked = false;
    // 置顶服务排在前，其余保持插件返回顺序；与 Nacos 控制台共用同一排序规则。
    let mut ordered: Vec<&ServiceCard> = card.services.iter().collect();
    order_services_by_pin(&mut ordered, |service| &service.name, pinned);
    for service in ordered {
        ui.add_space(2.0);
        let is_pinned = pinned.iter().any(|name| name == &service.name);
        ui.horizontal(|ui| {
            // 置顶服务名用强调色高亮，方便快速定位。
            let name_color = if is_pinned {
                palette.accent
            } else {
                palette.title
            };
            ui.label(
                RichText::new(&service.name)
                    .font(theme::body_font())
                    .strong()
                    .color(name_color),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (pin_icon, pin_tooltip) = if is_pinned {
                    (ConsoleIcon::Unpin, t("nacos_console.unpin"))
                } else {
                    (ConsoleIcon::Pin, t("nacos_console.pin"))
                };
                // 已置顶用强调色醒目提示，未置顶用正文色。
                let pin_color = if is_pinned {
                    palette.accent
                } else {
                    palette.body
                };
                if settings::widgets::icon_button(
                    ui,
                    pin_icon.glyph(),
                    pin_tooltip,
                    pin_color,
                    18.0,
                )
                .clicked()
                {
                    *action = Some(PreviewAction::ToggleNacosPin(service.name.clone()));
                    row_clicked = true;
                }
                let count = format!("{}/{}", service.online, service.total);
                let subtitle = if service.port.is_empty() {
                    format!("{} {}", t("preview.service_online_count"), count)
                } else {
                    format!(
                        "{} {} · {} {}",
                        t("preview.service_port"),
                        service.port,
                        t("preview.service_online_count"),
                        count
                    )
                };
                ui.label(RichText::new(subtitle).small().color(palette.body));
            });
        });
        for instance in &service.instances {
            let endpoint = instance.name.as_str();
            let ip = instance_ip(endpoint);
            let alias = aliases.get(ip).map(String::as_str).unwrap_or("");
            let instance_color = tone_color(instance_tone(instance), ui.visuals().dark_mode);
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
                    ui.label(RichText::new(ip).font(theme::body_font()));
                    if !alias.is_empty() {
                        ui.label(
                            RichText::new(alias)
                                .font(theme::body_font())
                                .color(palette.accent),
                        );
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
                    ui.label(RichText::new(ip).font(theme::body_font()));
                    if !alias.is_empty() {
                        ui.label(
                            RichText::new(alias)
                                .font(theme::body_font())
                                .color(palette.accent),
                        );
                    }
                    if let Some(last_online) = instance_last_online(instance) {
                        ui.label(RichText::new(last_online).small().color(palette.body));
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
            ui.horizontal(|ui| {
                ui.label(RichText::new("●").small().color(instance_color));
                ui.label(
                    RichText::new(ip)
                        .font(theme::body_font())
                        .color(instance_color),
                );
                if !alias.is_empty() {
                    ui.label(
                        RichText::new(alias)
                            .font(theme::body_font())
                            .color(palette.accent),
                    );
                }
                if let Some(last_online) = instance_last_online(instance) {
                    ui.label(RichText::new(last_online).small().color(palette.body));
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if allow_write {
                        // 上下线用图标：上线 Play、下线 Pause，与控制台同一字形。
                        let (icon, tooltip) = if instance.online {
                            (ConsoleIcon::Offline, t("preview.instance_offline_action"))
                        } else {
                            (ConsoleIcon::Online, t("preview.instance_online_action"))
                        };
                        if settings::widgets::icon_button(
                            ui,
                            icon.glyph(),
                            tooltip,
                            palette.body,
                            18.0,
                        )
                        .clicked()
                        {
                            operation.request_confirm(&service.name, endpoint, !instance.online);
                            write_clicked = true;
                        }
                    }
                });
            });
            if write_clicked {
                row_clicked = true;
                continue;
            }
        }
    }
    row_clicked
}

/// Jenkins 卡片快捷区：后端组与前端组上下排列，每组标题独占一行，其下测试与生产各占一行。
/// 折叠态同样渲染；点击即触发，在途再点为中止，结果由插件气泡提示。
fn jenkins_quick_area(
    ui: &mut egui::Ui,
    jenkins: &JenkinsQuickView<'_>,
    palette: &theme::BubblePalette,
    confirm: &mut Option<JenkinsQuickAction>,
    action: &mut Option<PreviewAction>,
) {
    if jenkins.services.is_empty() && jenkins.web_services.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.add_enabled_ui(jenkins.allow_trigger, |ui| {
        if !jenkins.services.is_empty() {
            ui.label(
                RichText::new(t("jenkins_console.quick_group"))
                    .small()
                    .color(palette.body),
            );
            jenkins_quick_group(
                ui,
                JenkinsBuildKind::Backend,
                jenkins.services,
                "test",
                jenkins,
                palette,
                confirm,
                action,
            );
            jenkins_quick_group(
                ui,
                JenkinsBuildKind::Backend,
                jenkins.services,
                "main",
                jenkins,
                palette,
                confirm,
                action,
            );
        }
        if !jenkins.web_services.is_empty() {
            ui.add_space(4.0);
            ui.label(
                RichText::new(t("jenkins_console.quick_group_web"))
                    .small()
                    .color(palette.body),
            );
            jenkins_quick_group(
                ui,
                JenkinsBuildKind::Frontend,
                jenkins.web_services,
                "test",
                jenkins,
                palette,
                confirm,
                action,
            );
            jenkins_quick_group(
                ui,
                JenkinsBuildKind::Frontend,
                jenkins.web_services,
                "main",
                jenkins,
                palette,
                confirm,
                action,
            );
        }
    });
    if !jenkins.allow_trigger {
        ui.label(
            RichText::new(t("jenkins_console.trigger_disabled"))
                .small()
                .color(palette.body),
        );
    }
}

/// 单个分支组独占一行：组标签 + 各服务名按钮；在途变中止，生产首次点击进入行内确认。
/// 行内确认期间仅保留正在确认的入口与取消按钮，隐藏同组其余入口，避免按钮变宽换行挤压后续行导致误触。
#[allow(clippy::too_many_arguments)]
fn jenkins_quick_group(
    ui: &mut egui::Ui,
    kind: JenkinsBuildKind,
    services: &[String],
    branch: &str,
    jenkins: &JenkinsQuickView<'_>,
    palette: &theme::BubblePalette,
    confirm: &mut Option<JenkinsQuickAction>,
    action: &mut Option<PreviewAction>,
) {
    let label = if branch == "main" {
        t("jenkins_console.quick_main")
    } else {
        t("jenkins_console.quick_test")
    };
    // 1. 确认态只作用于同类型、同分支且目标仍在清单中的分组；2. 目标缺失时保持整行可见，避免行内空缺。
    let confirming_group = confirm.as_ref().is_some_and(|quick| {
        quick.kind == kind && quick.branch == branch && services.contains(&quick.project)
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
        ui.label(RichText::new(label).small().color(palette.body));
        for service in services {
            let quick = JenkinsQuickAction {
                kind,
                project: service.clone(),
                branch: branch.to_owned(),
            };
            let inflight = jenkins.inflight.contains(&quick.key());
            let confirming = confirm.as_ref() == Some(&quick);
            if confirming_group && !confirming {
                continue;
            }
            let text = if inflight {
                format!(
                    "{} {service}（{}）",
                    ConsoleIcon::Stop.glyph(),
                    t("jenkins_console.building")
                )
            } else if confirming {
                fill(
                    "jenkins_console.confirm_inline",
                    &[("service", service.as_str())],
                )
            } else {
                service.clone()
            };
            // 1. 生产确认态用危险色并加粗，提醒谨慎点击；2. 非确认态沿用原色，不改变既有观感。
            let color = if confirming {
                theme::danger_color(ui.visuals().dark_mode)
            } else if inflight {
                palette.body
            } else {
                palette.title
            };
            let mut label = RichText::new(text).small().color(color);
            if confirming {
                label = label.strong();
            }
            if ui.small_button(label).clicked() {
                // 1. 在途再点击为中止；2. 生产首次点击只进入确认态；3. 其余直接触发。
                if inflight || !(branch == "main" && !confirming) {
                    *confirm = None;
                    *action = Some(PreviewAction::JenkinsQuick {
                        kind: quick.kind,
                        project: quick.project,
                        branch: quick.branch,
                    });
                } else {
                    *confirm = Some(quick);
                }
            }
            if confirming
                && ui
                    .small_button(t("jenkins_console.confirm_cancel"))
                    .clicked()
            {
                *confirm = None;
            }
        }
    });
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
    use crate::core::plugins::manifest::PluginCategory;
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
            taskbar: 0,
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
            builds: Vec::new(),
            link: None,
            category: None,
            refreshed_at_unix: None,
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
            builds: Vec::new(),
            link: None,
            category: Some(PluginCategory::AiBalance),
            refreshed_at_unix: None,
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
            category: Some(PluginCategory::Middleware),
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
                let action = preview_ui(ui, view).action;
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

    fn render_preview_text_rects(
        ctx: &egui::Context,
        view: &PreviewView<'_>,
    ) -> Vec<(String, egui::Rect)> {
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = preview_ui(ui, view);
            });
        });
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) => Some((
                    shape.galley.text().to_owned(),
                    shape.galley.rect.translate(shape.pos.to_vec2()),
                )),
                _ => None,
            })
            .collect()
    }

    /// 渲染并取文本的绝对视觉矩形：用 mesh_bounds 而非 rect，避免同行 label 合并 galley 的干扰。
    fn render_preview_visual_rects(
        ctx: &egui::Context,
        view: &PreviewView<'_>,
    ) -> Vec<(String, egui::Rect)> {
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = preview_ui(ui, view);
            });
        });
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) => Some((
                    shape.galley.text().to_owned(),
                    shape.galley.mesh_bounds.translate(shape.pos.to_vec2()),
                )),
                _ => None,
            })
            .collect()
    }

    /// 渲染预览并返回（内容高度, 卡片背景矩形的最大底边）。
    ///
    /// 卡片背景色与面板底色不同，据此从形状里筛出真实卡片矩形，用来交叉验证内容高度。
    fn render_preview_metrics(ctx: &egui::Context, view: &PreviewView<'_>) -> (f32, f32) {
        let card_fill = card_background(ctx.style().visuals.dark_mode);
        let mut content_height = 0.0;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(PANEL_WIDTH_PTS, 800.0),
            )),
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().inner_margin(12.0))
                .show(ctx, |ui| {
                    content_height = preview_ui(ui, view).content_height;
                });
        });
        fn max_fill_bottom(shape: &egui::epaint::Shape, fill: egui::Color32, bottom: &mut f32) {
            match shape {
                egui::epaint::Shape::Rect(rect) if rect.fill == fill => {
                    *bottom = bottom.max(rect.rect.bottom());
                }
                egui::epaint::Shape::Vec(list) => {
                    for shape in list {
                        max_fill_bottom(shape, fill, bottom);
                    }
                }
                _ => {}
            }
        }
        let mut content_bottom = f32::NEG_INFINITY;
        for clipped in &output.shapes {
            max_fill_bottom(&clipped.shape, card_fill, &mut content_bottom);
        }
        (content_height, content_bottom)
    }

    fn metrics_view<'a>(
        snapshot: &'a StatusSnapshot,
        aliases: &'a InstanceAliasMap,
        recent: &'a RecentStore,
    ) -> PreviewView<'a> {
        PreviewView {
            snapshot: Some(snapshot),
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent,
            jenkins: JenkinsQuickView::default(),
        }
    }

    #[test]
    fn preview_content_height_matches_rendered_content_bottom() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let snapshot = snapshot(
            vec![card("performance", "性能", 4), card("battery", "电量", 2)],
            Instant::now(),
        );
        let aliases = InstanceAliasMap::new();
        let recent = RecentStore::default();
        let view = metrics_view(&snapshot, &aliases, &recent);
        let (content_height, content_bottom) = render_preview_metrics(&ctx, &view);
        assert!(content_bottom.is_finite(), "应渲染出卡片背景矩形");
        // 内容高度从窗口内顶量到卡片底边（含顶部内边距），与卡片实际底边应一致。
        assert!(
            (content_height - content_bottom).abs() < 1.0,
            "内容高度应贴合真实内容底边：content_height={content_height} content_bottom={content_bottom}"
        );
    }

    #[test]
    fn preview_panel_shows_brand_footer_and_status_pills() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let snapshot = snapshot(
            vec![
                card("performance", "性能", 3),
                plugin_card("official.weather", "天气"),
            ],
            Instant::now(),
        );
        let aliases = InstanceAliasMap::new();
        let recent = RecentStore::default();
        let view = metrics_view(&snapshot, &aliases, &recent);
        let texts = render_preview_texts(&ctx, &view);
        assert!(texts.iter().any(|text| text == t("preview.footer_title")));
        assert!(texts
            .iter()
            .any(|text| text == t("preview.footer_subtitle")));
        assert!(texts.iter().any(|text| text == t("preview.manage_cards")));
        assert!(texts
            .iter()
            .any(|text| text.trim() == tone_label(StatusTone::Neutral)));
    }

    #[test]
    fn preview_content_height_grows_with_expanded_card() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let snapshot = snapshot(vec![card("performance", "性能", 4)], Instant::now());
        let aliases = InstanceAliasMap::new();
        let recent = RecentStore::default();
        let view = metrics_view(&snapshot, &aliases, &recent);
        let (collapsed, _) = render_preview_metrics(&ctx, &view);
        let mut state = PreviewCardState::default();
        state.expanded.insert("performance".to_owned());
        ctx.data_mut(|data| data.insert_temp(card_state_id(), state));
        let (expanded, _) = render_preview_metrics(&ctx, &view);
        assert!(
            expanded > collapsed,
            "展开卡片后内容高度应增加：collapsed={collapsed} expanded={expanded}"
        );
    }

    #[test]
    fn desired_panel_height_clamps_to_work_area() {
        let anchor = PreviewAnchor {
            icon: None,
            work: work(),
            scale: 1.0,
        };
        assert_eq!(desired_panel_height(100.0, anchor), 112.0, "内容为常规高度");
        assert_eq!(
            desired_panel_height(0.0, anchor),
            PANEL_FALLBACK_HEIGHT_PTS,
            "内容极少时落到兜底高度"
        );
        let small_work = WorkAreaPx {
            left: 0,
            top: 0,
            right: 800,
            bottom: 300,
            taskbar: 0,
        };
        let anchor = PreviewAnchor {
            icon: None,
            work: small_work,
            scale: 1.0,
        };
        assert_eq!(
            desired_panel_height(2000.0, anchor),
            300.0,
            "内容超出工作区时夹到工作区高度"
        );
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
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases: &aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent: &RecentStore::default(),
            jenkins: JenkinsQuickView::default(),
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
            expanded.iter().any(|text| text.trim() == "10.0.0.1"),
            "展开态应渲染实例行（只显示 IP）：{expanded:?}"
        );
        assert!(
            !expanded.iter().any(|text| text.trim() == "10.0.0.1:8080"),
            "实例行不应再显示端口：{expanded:?}"
        );
    }

    fn nacos_two_service_card() -> StatusCard {
        let service = |name: &str, online: bool, last_online: &str| ServiceCard {
            name: name.to_owned(),
            port: "8080".to_owned(),
            online: usize::from(online),
            total: 1,
            instances: vec![crate::core::sources::status_card::InstanceCard {
                name: format!("10.0.0.{}:8080", if online { 1 } else { 2 }),
                online,
                healthy: online,
                weight: "1".to_owned(),
                cluster: "ShenZhen".to_owned(),
                last_online: last_online.to_owned(),
            }],
        };
        StatusCard {
            services: vec![
                service("svc-a", true, "5 分钟前"),
                service("svc-b", false, ""),
            ],
            link: Some("http://127.0.0.1:8848/nacos".to_owned()),
            category: Some(PluginCategory::Middleware),
            ..plugin_card(NACOS_PLUGIN_ID, "Nacos 监控")
        }
    }

    #[test]
    fn preview_orders_pinned_services_and_hides_status_words() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![nacos_two_service_card()], at);
        let aliases = InstanceAliasMap::new();
        let pinned = vec!["svc-b".to_owned()];
        let view = PreviewView {
            snapshot: Some(&snapshot),
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases: &aliases,
            allow_write: false,
            action_finished: false,
            pinned: &pinned,
            recent: &RecentStore::default(),
            jenkins: JenkinsQuickView::default(),
        };
        seed_card_state(&ctx, true, NacosOperationState::default());
        let texts = render_preview_text_rects(&ctx, &view);

        let top = |name: &str| {
            texts
                .iter()
                .find(|(text, _)| text == name)
                .map(|(_, rect)| rect.top())
                .unwrap_or_else(|| panic!("缺少服务名 {name}：{texts:?}"))
        };
        assert!(top("svc-b") < top("svc-a"), "置顶服务应排在最前：{texts:?}");
        // 两个服务各渲染一个图钉：置顶项为取消置顶字形，未置顶项为置顶字形。
        let glyphs: Vec<&str> = texts.iter().map(|(text, _)| text.as_str()).collect();
        assert!(glyphs.contains(&"\u{E718}"), "应渲染置顶图标：{glyphs:?}");
        assert!(
            glyphs.contains(&"\u{E77A}"),
            "应渲染取消置顶图标：{glyphs:?}"
        );
        // 去掉在线/离线文字，只保留最近上线时间。
        assert!(
            !texts.iter().any(|(text, _)| text.trim() == "在线"),
            "实例行不应显示状态词：{texts:?}"
        );
        assert!(
            texts.iter().any(|(text, _)| text == "5 分钟前"),
            "应保留最近上线时间：{texts:?}"
        );
    }

    #[test]
    fn expand_icon_is_clickable() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let palette = theme::bubble_palette(false);
        let card = nacos_service_card(true);
        let aliases = InstanceAliasMap::new();
        let mut action = None;
        // 首帧布局并定位折叠图标字形。
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = card_widget(
                    ui,
                    &card,
                    &palette,
                    false,
                    false,
                    &RecentStore::default(),
                    &JenkinsQuickView::default(),
                    &mut NacosOperationState::default(),
                    &mut None,
                    &mut action,
                    &aliases,
                    &[],
                );
            });
        });
        let chevron = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == "\u{E70D}" => {
                    Some(text.galley.rect.translate(text.pos.to_vec2()))
                }
                _ => None,
            })
            .expect("折叠态应渲染折叠图标");

        let mut expand_clicked = false;
        let mut input = egui::RawInput::default();
        let pos = chevron.center();
        input.events.push(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let (_, _, clicked) = card_widget(
                    ui,
                    &card,
                    &palette,
                    false,
                    false,
                    &RecentStore::default(),
                    &JenkinsQuickView::default(),
                    &mut NacosOperationState::default(),
                    &mut None,
                    &mut action,
                    &aliases,
                    &[],
                );
                expand_clicked = clicked;
            });
        });
        assert!(expand_clicked, "点击折叠图标应触发展开/收起");
    }

    /// 渲染一帧单张卡片，返回（整卡高度, 折叠箭头旋转角）。
    fn card_anim_frame(
        ctx: &egui::Context,
        card: &StatusCard,
        palette: &theme::BubblePalette,
        expanded: bool,
    ) -> (f32, f32) {
        let aliases = InstanceAliasMap::new();
        let mut action = None;
        let mut operation = NacosOperationState::default();
        let mut confirm = None;
        let mut height = 0.0;
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let (response, _, _) = card_widget(
                    ui,
                    card,
                    palette,
                    false,
                    expanded,
                    &RecentStore::default(),
                    &JenkinsQuickView::default(),
                    &mut operation,
                    &mut confirm,
                    &mut action,
                    &aliases,
                    &[],
                );
                height = response.rect.height();
            });
        });
        let angle = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == "\u{E70D}" => {
                    Some(text.angle)
                }
                _ => None,
            })
            .unwrap_or(0.0);
        (height, angle)
    }

    /// 可展开卡片：高度以标准弹簧收敛到目标高度，折叠箭头角度同步弹簧旋转（无过冲）。
    #[test]
    fn expandable_card_height_and_chevron_angle_spring_converge() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let palette = theme::bubble_palette(false);
        let card = card("battery", "电量", 4);

        // 展开态基准：实测展开高度与箭头角度 π。
        for _ in 0..40 {
            let _ = card_anim_frame(&ctx, &card, &palette, true);
        }
        let (expanded_height, expanded_angle) = card_anim_frame(&ctx, &card, &palette, true);
        assert!(expanded_height > 0.0);
        assert!(
            (expanded_angle - std::f32::consts::PI).abs() < 0.02,
            "展开态箭头应转到 π：{expanded_angle}"
        );

        // 折叠：高度与角度随标准弹簧单调回落。
        let mut prev_height = expanded_height;
        let mut prev_angle = expanded_angle;
        let mut collapsed_height = expanded_height;
        for index in 0..180 {
            let (height, angle) = card_anim_frame(&ctx, &card, &palette, false);
            if index > 0 {
                assert!(
                    height <= prev_height + 0.01,
                    "收起高度应单调不增：{prev_height} → {height}"
                );
                assert!(
                    angle <= prev_angle + 1e-4,
                    "收起箭头角度应单调减小：{prev_angle} → {angle}"
                );
            }
            prev_height = height;
            prev_angle = angle;
            collapsed_height = height;
        }
        assert!(
            collapsed_height < expanded_height - 5.0,
            "折叠后高度应明显变小：{collapsed_height} vs {expanded_height}"
        );
        assert!(
            prev_angle.abs() < 0.02,
            "折叠态箭头角度应回到 0：{prev_angle}"
        );

        // 再展开：高度与角度随标准弹簧单调回升并收敛到展开态。
        let mut prev_height = collapsed_height;
        let mut prev_angle = 0.0_f32;
        let mut final_height = collapsed_height;
        let mut final_angle = 0.0_f32;
        for _ in 0..200 {
            let (height, angle) = card_anim_frame(&ctx, &card, &palette, true);
            assert!(
                height >= prev_height - 0.01,
                "展开高度应单调不减：{prev_height} → {height}"
            );
            assert!(
                height <= expanded_height + 0.5,
                "标准弹簧不应过冲超过展开高度：{height} vs {expanded_height}"
            );
            assert!(
                angle >= prev_angle - 1e-4,
                "展开箭头角度应单调增大：{prev_angle} → {angle}"
            );
            assert!(
                angle <= std::f32::consts::PI + 0.02,
                "箭头角度不应过冲超过 π：{angle}"
            );
            prev_height = height;
            prev_angle = angle;
            final_height = height;
            final_angle = angle;
        }
        assert!(
            (final_height - expanded_height).abs() < 1.0,
            "应收敛到展开高度：{final_height} vs {expanded_height}"
        );
        assert!(
            (final_angle - std::f32::consts::PI).abs() < 0.02,
            "应收敛到 π：{final_angle}"
        );
    }

    /// 减少动效：可展开卡片高度与箭头角度直接切换，无中间弹簧帧。
    #[test]
    fn reduced_motion_expandable_card_switches_instantly() {
        use crate::core::config::EffectiveMotion;
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        motion::set_effective(&ctx, EffectiveMotion::Reduced);
        let palette = theme::bubble_palette(false);
        let card = card("battery", "电量", 4);
        let (collapsed_height, collapsed_angle) = card_anim_frame(&ctx, &card, &palette, false);
        assert!(collapsed_angle.abs() < 0.02);
        let (expanded_height, expanded_angle) = card_anim_frame(&ctx, &card, &palette, true);
        assert!(
            expanded_height > collapsed_height + 5.0,
            "减少动效也直接切到展开高度"
        );
        assert!(
            (expanded_angle - std::f32::consts::PI).abs() < 0.02,
            "减少动效箭头直接到位：{expanded_angle}"
        );
        let (back_height, back_angle) = card_anim_frame(&ctx, &card, &palette, false);
        assert!(
            (back_height - collapsed_height).abs() < 0.6,
            "减少动效直接回到折叠高度：{back_height} vs {collapsed_height}"
        );
        assert!(back_angle.abs() < 0.02);
    }

    /// 无头渲染单张卡片并收集文本，用于验证折叠/展开的条目数量。
    fn render_card_texts(card: &StatusCard, expanded: bool) -> Vec<String> {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let palette = theme::bubble_palette(false);
        let aliases = InstanceAliasMap::new();
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut action = None;
                let _ = card_widget(
                    ui,
                    card,
                    &palette,
                    false,
                    expanded,
                    &RecentStore::default(),
                    &JenkinsQuickView::default(),
                    &mut NacosOperationState::default(),
                    &mut None,
                    &mut action,
                    &aliases,
                    &[],
                );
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
    fn builtin_card_collapses_to_two_items_and_expands_to_all() {
        let performance = card("performance", "性能", 4);
        let collapsed = render_card_texts(&performance, false);
        assert!(
            ["指标 0", "指标 1"]
                .iter()
                .all(|label| collapsed.iter().any(|text| text == label)),
            "折叠态应显示前两条指标：{collapsed:?}"
        );
        assert!(
            ["指标 2", "指标 3"]
                .iter()
                .all(|label| !collapsed.iter().any(|text| text == label)),
            "折叠态不应显示后两条指标：{collapsed:?}"
        );
        assert!(
            collapsed
                .iter()
                .any(|text| text == t("preview.card.expand_hint")),
            "折叠态应提示点击展开：{collapsed:?}"
        );

        let expanded = render_card_texts(&performance, true);
        assert!(
            (0..4)
                .map(|index| format!("指标 {index}"))
                .all(|label| expanded.iter().any(|text| text == &label)),
            "展开态应显示全部指标：{expanded:?}"
        );
        assert!(
            !expanded
                .iter()
                .any(|text| text == t("preview.card.expand_hint")),
            "展开态不应再显示展开提示：{expanded:?}"
        );
    }

    #[test]
    fn preview_honors_custom_card_order() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(
            vec![
                card("performance", "性能", 1),
                plugin_card("demo.plugin", "演示"),
                card("battery", "电量", 1),
            ],
            at,
        );
        let aliases = InstanceAliasMap::new();
        let order = vec!["battery".to_owned(), "demo.plugin".to_owned()];
        let view = PreviewView {
            snapshot: Some(&snapshot),
            paused: false,
            card_visibility: None,
            card_order: &order,
            aliases: &aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent: &RecentStore::default(),
            jenkins: JenkinsQuickView::default(),
        };

        let texts = render_preview_texts(&ctx, &view);
        let position = |label: &str| {
            texts
                .iter()
                .position(|text| text.trim() == label)
                .unwrap_or_else(|| panic!("缺少卡片 {label}：{texts:?}"))
        };
        let battery = position("电量");
        let demo = position("演示");
        let performance = position("性能");
        assert!(battery < demo, "自定义顺序应把电量放在演示之前：{texts:?}");
        assert!(
            demo < performance,
            "未登记卡片应按默认键追加末尾：{texts:?}"
        );
    }

    /// 点击预览面板中指定文案的控件，返回本帧产生的动作。
    fn click_preview_text(
        ctx: &egui::Context,
        view: &PreviewView<'_>,
        label: &str,
    ) -> Option<PreviewAction> {
        click_preview_text_nth(ctx, view, label, 0)
    }

    /// 点击第 `nth` 个匹配文案的控件；同名服务在测试/生产两组各出现一次时用序号区分。
    fn click_preview_text_nth(
        ctx: &egui::Context,
        view: &PreviewView<'_>,
        label: &str,
        nth: usize,
    ) -> Option<PreviewAction> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(420.0, 720.0),
            )),
            ..Default::default()
        };
        let output = ctx.run(input.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = preview_ui(ui, view);
            });
        });
        let rects: Vec<egui::Rect> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) if shape.galley.text().trim() == label => {
                    Some(shape.galley.rect.translate(shape.pos.to_vec2()))
                }
                _ => None,
            })
            .collect();
        let rect = rects
            .get(nth)
            .copied()
            .unwrap_or_else(|| panic!("未找到第 {nth} 个按钮 {label:?}：{rects:?}"));
        // 先移动指针让控件进入 hover，再按下/释放，模拟真实点击。
        let mut hover = input.clone();
        hover.events.push(egui::Event::PointerMoved(rect.center()));
        let _ = ctx.run(hover, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = preview_ui(ui, view);
            });
        });
        let mut action = None;
        for pressed in [true, false] {
            let mut click = input.clone();
            click.events.push(egui::Event::PointerMoved(rect.center()));
            click.events.push(egui::Event::PointerButton {
                pos: rect.center(),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
            let _ = ctx.run(click, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    action = preview_ui(ui, view).action;
                });
            });
        }
        action
    }

    #[test]
    fn nacos_console_button_opens_in_app_console_instead_of_browser() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![nacos_service_card(true)], at);
        let aliases = InstanceAliasMap::new();
        let view = PreviewView {
            snapshot: Some(&snapshot),
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases: &aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent: &RecentStore::default(),
            jenkins: JenkinsQuickView::default(),
        };
        assert_eq!(
            click_preview_text(&ctx, &view, t("preview.open_console")),
            Some(PreviewAction::OpenNacosConsole(
                "http://127.0.0.1:8848/nacos".to_owned()
            )),
            "Nacos 卡片的控制台按钮应打开应用内弹窗"
        );
    }

    #[test]
    fn jenkins_card_has_no_bottom_open_console_button() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let mut card = plugin_card(JENKINS_PLUGIN_ID, "Jenkins");
        card.link = Some("http://jenkins".to_owned());
        let snapshot = snapshot(vec![card], at);
        let aliases = InstanceAliasMap::new();
        let view = PreviewView {
            snapshot: Some(&snapshot),
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases: &aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent: &RecentStore::default(),
            jenkins: JenkinsQuickView::default(),
        };
        // 展开后才可能暴露底部链接行；带 link 的 Jenkins 卡片仍只应有标题行一个入口。
        let rects = render_preview_text_rects(&ctx, &view);
        let entries = rects
            .iter()
            .filter(|(text, _)| text.trim() == t("preview.open_console"))
            .count();
        assert_eq!(
            entries, 1,
            "Jenkins 卡片的打开控制台入口应只在标题行出现一次：{rects:?}"
        );
    }

    #[test]
    fn performance_card_button_opens_the_performance_console() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![card("performance", "性能", 4)], at);
        let aliases = InstanceAliasMap::new();
        let view = PreviewView {
            snapshot: Some(&snapshot),
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases: &aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent: &RecentStore::default(),
            jenkins: JenkinsQuickView::default(),
        };
        let texts = render_preview_texts(&ctx, &view);
        println!("performance card texts: {texts:?}");
        assert_eq!(
            click_preview_text(&ctx, &view, t("preview.open_console")),
            Some(PreviewAction::OpenPerformanceConsole),
            "性能卡片的控制台按钮应打开应用内性能控制台"
        );
    }

    #[test]
    fn allow_write_controls_instance_action_icons() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        seed_card_state(&ctx, true, NacosOperationState::default());
        let at = Instant::now();
        let snapshot = snapshot(vec![nacos_service_card(true)], at);
        let aliases = InstanceAliasMap::new();

        for (allow_write, expected) in [(false, false), (true, true)] {
            let view = PreviewView {
                snapshot: Some(&snapshot),
                paused: false,
                card_visibility: None,
                card_order: &[],
                aliases: &aliases,
                allow_write,
                action_finished: false,
                pinned: &[],
                recent: &RecentStore::default(),
                jenkins: JenkinsQuickView::default(),
            };
            let texts = render_preview_texts(&ctx, &view);
            // 在线实例展示「下线」图标（Pause）。
            let has_offline_icon = texts.iter().any(|text| text.trim() == "\u{E769}");
            assert_eq!(
                has_offline_icon, expected,
                "allow_write={allow_write} 时下线图标显示应匹配：{texts:?}"
            );
            assert!(
                !texts
                    .iter()
                    .any(|text| text.trim() == t("preview.instance_offline_action")),
                "上下线已图标化，不应再出现文字按钮：{texts:?}"
            );
        }
    }

    #[test]
    fn instance_action_icon_enters_confirmation_and_emits_write() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        seed_card_state(&ctx, true, NacosOperationState::default());
        let at = Instant::now();
        let snapshot = snapshot(vec![nacos_service_card(true)], at);
        let aliases = InstanceAliasMap::new();
        let view = PreviewView {
            snapshot: Some(&snapshot),
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases: &aliases,
            allow_write: true,
            action_finished: false,
            pinned: &[],
            recent: &RecentStore::default(),
            jenkins: JenkinsQuickView::default(),
        };

        // 点击下线图标只进入确认态，不直接产出写请求。
        let action = click_preview_text(&ctx, &view, "\u{E769}");
        assert!(action.is_none(), "点击图标应只进入确认态：{action:?}");
        let texts = render_preview_texts(&ctx, &view);
        assert!(
            texts
                .iter()
                .any(|text| text.trim() == t("preview.instance_confirm_offline")),
            "确认态应保留文字按钮：{texts:?}"
        );

        // 确认后产出下线写请求。
        let action = click_preview_text(&ctx, &view, t("preview.instance_confirm_offline"));
        match action {
            Some(PreviewAction::NacosInstanceWrite(write)) => {
                assert_eq!(write.service, "svc-a");
                assert_eq!(write.ip, "10.0.0.1");
                assert_eq!(write.port, 8080);
                assert!(!write.enable, "下线对应 enabled=false");
                assert_eq!(write.cluster, "ShenZhen");
            }
            other => panic!("确认下线应产出写请求：{other:?}"),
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

        operation.finish_running();
        assert!(
            !operation.is_running("svc-a", "10.0.0.1:8080"),
            "结果回传后结束「操作中…」"
        );
    }

    #[test]
    fn action_failure_is_not_rendered_inline_in_the_nacos_card() {
        // 写结果改为宿主气泡提示，卡片不再内联结果行，只保留「操作中…」。
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        seed_card_state(&ctx, true, NacosOperationState::default());
        let at = Instant::now();
        let snapshot = snapshot(vec![nacos_service_card(true)], at);
        let aliases = InstanceAliasMap::new();
        let view = PreviewView {
            snapshot: Some(&snapshot),
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases: &aliases,
            allow_write: true,
            action_finished: false,
            pinned: &[],
            recent: &RecentStore::default(),
            jenkins: JenkinsQuickView::default(),
        };
        let texts = render_preview_texts(&ctx, &view);
        assert!(
            !texts
                .iter()
                .any(|text| text.contains("操作失败") || text.contains("操作中")),
            "卡片不应再内联写结果：{texts:?}"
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
            category: Some(PluginCategory::Middleware),
            ..plugin_card(NACOS_PLUGIN_ID, "Nacos 监控")
        };
        let snapshot = StatusSnapshot {
            cards: vec![card],
            captured_at: Instant::now(),
        };
        let height = panel_height_pts(
            Some(&snapshot),
            None,
            &[],
            &BTreeSet::new(),
            &RecentStore::default(),
            &[],
            &[],
            PANEL_MAX_HEIGHT_PTS,
        );
        assert!(height > 120.0, "明细卡应显著增高：{height}");
        let palette = theme::bubble_palette(false);
        let mut action = None;
        let aliases = InstanceAliasMap::from([("10.0.0.1".to_owned(), "订单主节点".to_owned())]);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = card_widget(
                    ui,
                    &snapshot.cards[0],
                    &palette,
                    false,
                    true,
                    &RecentStore::default(),
                    &JenkinsQuickView::default(),
                    &mut NacosOperationState::default(),
                    &mut None,
                    &mut action,
                    &aliases,
                    &[],
                );
            });
        });
        assert!(action.is_none(), "无点击时不应产生动作");
    }

    #[test]
    fn alias_editor_commits_the_edited_instance_and_cancels() {
        let mut editor = AliasEditState::default();
        assert!(!editor.is_editing("10.0.0.1"));
        editor.begin("10.0.0.1", "旧备注");
        assert!(editor.is_editing("10.0.0.1"));
        assert!(!editor.is_editing("10.0.0.2"));

        editor.buffer = "  订单主节点  ".to_owned();
        let edit = editor.commit().expect("提交");
        assert_eq!(edit.plugin_id, NACOS_PLUGIN_ID);
        assert_eq!(edit.ip, "10.0.0.1");
        assert_eq!(edit.alias, "订单主节点", "备注名两端空白被裁剪");
        assert!(!editor.is_editing("10.0.0.1"), "提交后退出编辑");

        editor.begin("10.0.0.1", "旧备注");
        editor.cancel();
        assert!(!editor.is_editing("10.0.0.1"));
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
        let ids: Vec<&str> = ordered_cards(&cards, &[])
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
    fn manage_cards_button_targets_the_preview_cards_page() {
        assert_eq!(
            manage_cards_target(),
            SettingsTarget {
                page: SettingsPage::PreviewCards,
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
        let ids: Vec<&str> = visible_cards(&cards, Some(&visibility), &[])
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
        assert!(visible_cards(&cards.cards, Some(&all_off), &[]).is_empty());
        assert_eq!(
            panel_height_pts(
                Some(&cards),
                Some(&all_off),
                &[],
                &BTreeSet::new(),
                &RecentStore::default(),
                &[],
                &[],
                PANEL_MAX_HEIGHT_PTS
            ),
            PANEL_MIN_HEIGHT_PTS,
            "全部隐藏时按空态高度显示"
        );

        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let aliases = InstanceAliasMap::new();
        let view = PreviewView {
            snapshot: Some(&cards),
            paused: false,
            card_visibility: Some(&all_off),
            card_order: &[],
            aliases: &aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent: &RecentStore::default(),
            jenkins: JenkinsQuickView::default(),
        };
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let action = preview_ui(ui, &view).action;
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
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases: &aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent: &RecentStore::default(),
            jenkins: JenkinsQuickView::default(),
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
            paused: false,
            card_visibility: Some(&visibility),
            card_order: &[],
            aliases: &aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent: &RecentStore::default(),
            jenkins: JenkinsQuickView::default(),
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
        let visible = visible_cards(&snapshot.cards, Some(&all_off), &[]);
        assert!(visible.is_empty());
        assert_eq!(snapshot.cards.len(), 2, "隐藏只影响预览视图，不改共享快照");
        assert_eq!(
            ordered_cards(&snapshot.cards, &[]).len(),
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
            panel_height_pts(
                Some(&snapshot(vec![weather], at)),
                None,
                &[],
                &BTreeSet::new(),
                &RecentStore::default(),
                &[],
                &[],
                PANEL_MAX_HEIGHT_PTS
            ),
            panel_height_pts(
                Some(&snapshot(vec![compact], at)),
                None,
                &[],
                &BTreeSet::new(),
                &RecentStore::default(),
                &[],
                &[],
                PANEL_MAX_HEIGHT_PTS
            ),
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
            taskbar: 0,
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
            panel_height_pts(
                None,
                None,
                &[],
                &BTreeSet::new(),
                &RecentStore::default(),
                &[],
                &[],
                PANEL_MAX_HEIGHT_PTS
            ),
            PANEL_MIN_HEIGHT_PTS,
            "空态取最小高度"
        );
        let two_cards = snapshot(
            vec![card("performance", "性能", 4), card("battery", "电量", 2)],
            at,
        );
        let height = panel_height_pts(
            Some(&two_cards),
            None,
            &[],
            &BTreeSet::new(),
            &RecentStore::default(),
            &[],
            &[],
            PANEL_MAX_HEIGHT_PTS,
        );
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
            panel_height_pts(
                Some(&many),
                None,
                &[],
                &BTreeSet::new(),
                &RecentStore::default(),
                &[],
                &[],
                PANEL_MAX_HEIGHT_PTS
            ),
            PANEL_MAX_HEIGHT_PTS,
            "内容过多时封顶并由内部滚动"
        );
    }

    #[test]
    fn nacos_card_height_uses_collapsed_rows_until_expanded() {
        let nacos = nacos_service_card(true);
        assert!(
            card_height_pts(&nacos, false, 0, &[], &[])
                < card_height_pts(&nacos, true, 0, &[], &[]),
            "折叠态只预留摘要与展开提示，不应按服务明细估高"
        );

        let at = Instant::now();
        let cards = snapshot(
            vec![card("performance", "性能", 2), nacos_service_card(true)],
            at,
        );
        let collapsed = panel_height_pts(
            Some(&cards),
            None,
            &[],
            &BTreeSet::new(),
            &RecentStore::default(),
            &[],
            &[],
            PANEL_MAX_HEIGHT_PTS,
        );
        let expanded_set = BTreeSet::from([NACOS_PLUGIN_ID.to_owned()]);
        let expanded = panel_height_pts(
            Some(&cards),
            None,
            &[],
            &expanded_set,
            &RecentStore::default(),
            &[],
            &[],
            PANEL_MAX_HEIGHT_PTS,
        );
        assert!(
            collapsed < expanded,
            "展开后应收起空白预留：{collapsed} vs {expanded}"
        );
        assert!(collapsed >= PANEL_MIN_HEIGHT_PTS && expanded < PANEL_MAX_HEIGHT_PTS);
    }

    #[test]
    fn panel_height_clamps_to_the_work_area_max() {
        let at = Instant::now();
        let many = snapshot(
            (0..12)
                .map(|index| card("performance", "性能", 8 + index))
                .collect(),
            at,
        );
        assert_eq!(
            panel_height_pts(
                Some(&many),
                None,
                &[],
                &BTreeSet::new(),
                &RecentStore::default(),
                &[],
                &[],
                300.0
            ),
            300.0,
            "高度上限应取工作区高度（屏幕高减去任务栏）"
        );
    }

    #[test]
    fn ensure_card_state_seeds_configured_expansion_only_once() {
        let ctx = egui::Context::default();
        let defaults =
            BTreeSet::from([NACOS_PLUGIN_ID.to_owned(), "ai.deepseek-balance".to_owned()]);
        ensure_card_state(&ctx, &defaults);
        let expanded = expanded_cards(&ctx);
        assert!(expanded.contains(NACOS_PLUGIN_ID));
        assert!(expanded.contains("ai.deepseek-balance"));

        // 用户手动折叠后，再次初始化不应重新展开。
        ctx.data_mut(|data| {
            let mut state = data
                .get_temp::<PreviewCardState>(card_state_id())
                .unwrap_or_default();
            state.expanded.remove(NACOS_PLUGIN_ID);
            data.insert_temp(card_state_id(), state);
        });
        ensure_card_state(&ctx, &defaults);
        assert!(!expanded_cards(&ctx).contains(NACOS_PLUGIN_ID));
    }

    #[test]
    fn expanded_summary_card_lists_recent_notifications_of_its_source() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![plugin_card("demo.plugin", "演示")], at);
        let aliases = InstanceAliasMap::new();
        let recent = RecentStore::default();
        for (timestamp, source, title) in [
            (100, "demo.plugin", "旧告警"),
            (200, "demo.plugin", "新告警"),
            (300, "other.plugin", "无关来源"),
        ] {
            recent.record(history::HistoryEntry {
                timestamp,
                source: source.to_owned(),
                severity: Severity::Warning,
                title: title.to_owned(),
                body: String::new(),
                delivery: history::Delivery::Bubble,
                reason: None,
            });
        }
        ctx.data_mut(|data| {
            let mut state = PreviewCardState::default();
            state.expanded.insert("demo.plugin".to_owned());
            data.insert_temp(card_state_id(), state);
        });
        let view = PreviewView {
            snapshot: Some(&snapshot),
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases: &aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent: &recent,
            jenkins: JenkinsQuickView::default(),
        };
        let texts = render_preview_texts(&ctx, &view);
        assert!(
            texts
                .iter()
                .any(|text| text.trim() == t("preview.recent_notifications")),
            "展开态应显示「最近通知」：{texts:?}"
        );
        assert!(texts.iter().any(|text| text.trim() == "新告警"));
        assert!(texts.iter().any(|text| text.trim() == "旧告警"));
        assert!(
            !texts.iter().any(|text| text.trim() == "无关来源"),
            "只展示该来源的通知"
        );
    }

    #[test]
    fn expanded_summary_card_without_history_shows_an_empty_hint() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![plugin_card("demo.plugin", "演示")], at);
        let aliases = InstanceAliasMap::new();
        let recent = RecentStore::default();
        ctx.data_mut(|data| {
            let mut state = PreviewCardState::default();
            state.expanded.insert("demo.plugin".to_owned());
            data.insert_temp(card_state_id(), state);
        });
        let view = PreviewView {
            snapshot: Some(&snapshot),
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases: &aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent: &recent,
            jenkins: JenkinsQuickView::default(),
        };
        let texts = render_preview_texts(&ctx, &view);
        assert!(
            texts
                .iter()
                .any(|text| text.trim() == t("preview.no_notifications")),
            "无历史时应显示「暂无通知」：{texts:?}"
        );
    }

    #[test]
    fn relative_time_label_formats_elapsed_time() {
        assert_eq!(relative_time_label(100, 159), t("preview.recent.just_now"));
        assert_eq!(
            relative_time_label(100, 100 + 600),
            fill("preview.recent.minutes_ago", &[("n", "10")])
        );
        assert_eq!(
            relative_time_label(100, 100 + 7200),
            fill("preview.recent.hours_ago", &[("n", "2")])
        );
        assert_eq!(
            relative_time_label(100, 100 + 3 * 86400),
            fill("preview.recent.days_ago", &[("n", "3")])
        );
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
        assert_eq!(card_icon(&plugin), CategoryIcon::AiBalance.glyph());
        assert_eq!(card_icon(&performance), '●', "内置卡片保留状态点图标");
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

        // 1. 无插件时末尾多一行「暂无插件卡片」占位。
        // 2. 内建卡展开与插件卡折叠在同样 4 条指标下高度一致，差值即占位行高。
        let mut expanded = BTreeSet::new();
        expanded.insert("performance".to_owned());
        expanded.insert("battery".to_owned());
        let height_builtin_only = snapshot(
            vec![card("performance", "性能", 4), card("battery", "电量", 4)],
            at,
        );
        let height_with_plugin = snapshot(
            vec![
                card("official.weather", "天气 · 和风", 4),
                card("official.weather-backup", "天气 · 备用", 4),
            ],
            at,
        );
        assert_eq!(
            panel_height_pts(
                Some(&height_builtin_only),
                None,
                &[],
                &expanded,
                &RecentStore::default(),
                &[],
                &[],
                PANEL_MAX_HEIGHT_PTS
            ) - panel_height_pts(
                Some(&height_with_plugin),
                None,
                &[],
                &BTreeSet::new(),
                &RecentStore::default(),
                &[],
                &[],
                PANEL_MAX_HEIGHT_PTS
            ),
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
            crate::ui::theme::install_fonts(&ctx);
            let view = PreviewView {
                snapshot,
                paused,
                card_visibility: None,
                card_order: &[],
                aliases: &aliases,
                allow_write: false,
                action_finished: false,
                pinned: &[],
                recent: &RecentStore::default(),
                jenkins: JenkinsQuickView::default(),
            };
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let action = preview_ui(ui, &view).action;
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
        repo.save_for(&store, &manifest, ID, &values)
            .expect("保存配置");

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

        let ordered = ordered_cards(&snapshot.cards, &[]);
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
    fn refresh_label_formats_local_time_and_handles_missing() {
        assert_eq!(refresh_label(None), None, "无时间戳时卡片不显示该行");
        let label = refresh_label(Some(0)).expect("有时间戳应渲染");
        assert!(
            label.starts_with("上次刷新 "),
            "文案应为「上次刷新 <时间」：{label}"
        );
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
            crate::ui::theme::install_fonts(&ctx);
            let view = PreviewView {
                snapshot,
                paused,
                card_visibility: None,
                card_order: &[],
                aliases: &aliases,
                allow_write: false,
                action_finished: false,
                pinned: &[],
                recent: &RecentStore::default(),
                jenkins: JenkinsQuickView::default(),
            };
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let action = preview_ui(ui, &view).action;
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
        // 再点托盘先播 ≤140ms 退场动画：viewport 保留，播完才隐藏并清理。
        assert!(panel.viewport.is_some(), "退场动画期间应保留 viewport");
        let t_close = t0 + Duration::from_secs(1);
        {
            let mut state = panel.shared.lock().expect("面板状态");
            assert!(state.exit_started.is_some(), "应进入退场状态");
            let closing = panel_visual(&mut state, t_close, false, egui::vec2(0.0, 1.0));
            assert!(!closing.finished && !closing.accepts_input);
            let done = panel_visual(
                &mut state,
                t_close + Duration::from_millis(140),
                false,
                egui::vec2(0.0, 1.0),
            );
            assert!(done.finished, "≤140ms 退场动画应播完");
            assert!(state.close && state.closed_at.is_some(), "播完才记录关闭");
        }
        // 根窗口下一帧收口：清理 viewport。
        let aliases = InstanceAliasMap::new();
        let view = PreviewView {
            snapshot: None,
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases: &aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent: &RecentStore::default(),
            jenkins: JenkinsQuickView::default(),
        };
        assert!(panel.show(&ctx, &view).is_none());
        assert!(panel.viewport.is_none(), "退场播完后应清理 viewport");

        // 宽限期后再打开，viewport id 必须换新，避免复用已销毁的窗口。
        assert!(panel.toggle(
            &ctx,
            t0 + Duration::from_secs(1) + REOPEN_GRACE,
            anchor,
            320.0
        ));
        assert_ne!(panel.viewport, Some(first));
    }

    /// 进场：opacity 0→1、scale 0.96→1.0、8px 位移自托盘锚点侧滑入；
    /// 退场：先播 ≤140ms 反向动画，期间忽略点击，播完才 finished 并记录关闭（发 Visible(false)）。
    #[test]
    fn panel_enter_scales_fades_from_tray_side_and_exit_hides_within_140ms() {
        let t0 = Instant::now();
        let down = egui::vec2(0.0, 1.0);
        let mut state = PanelUiState::default();
        let start = panel_visual(&mut state, t0, false, down);
        assert_eq!(start.opacity, 0.0, "进场起点 opacity 应为 0");
        assert!(
            (start.scale - PANEL_OPEN_SCALE).abs() < 1e-6,
            "进场起点应为 0.96 缩放"
        );
        assert!(
            (start.shift - down * PANEL_OPEN_SHIFT_PTS).length() < 1e-4,
            "进场起点应自托盘锚点侧偏移 8px：{:?}",
            start.shift
        );
        assert!(start.accepts_input && start.animating && !start.finished);

        let mid = panel_visual(&mut state, t0 + Duration::from_millis(90), false, down);
        assert!(mid.opacity > 0.0 && mid.opacity < 1.0);
        assert!(mid.scale > PANEL_OPEN_SCALE && mid.scale < 1.0);
        assert!(mid.shift.y > 0.0 && mid.shift.y < PANEL_OPEN_SHIFT_PTS);

        let settled = panel_visual(&mut state, t0 + Duration::from_millis(180), false, down);
        assert_eq!(settled.opacity, 1.0, "进场应收敛到完全不透明");
        assert_eq!(settled.scale, 1.0, "进场应收敛到 1.0 缩放");
        assert_eq!(settled.shift, egui::Vec2::ZERO, "进场应收敛到位移 0");
        assert!(!settled.animating && settled.accepts_input && !settled.finished);

        // 关闭：先退场（同路径反向），期间忽略点击，≤140ms 才 finished。
        let close_at = t0 + Duration::from_millis(500);
        state.begin_exit(close_at);
        let exiting = panel_visual(
            &mut state,
            close_at + Duration::from_millis(40),
            false,
            down,
        );
        assert!(!exiting.finished && exiting.animating);
        assert!(!exiting.accepts_input, "退场期间不接受输入");
        assert!(exiting.opacity > 0.0 && exiting.opacity < 1.0);
        assert!(exiting.scale < 1.0, "退场应缩回 0.96");
        assert!(exiting.shift.y > 0.0, "退场应向托盘锚点侧缩回");
        assert_eq!(
            panel_gate_requested(&exiting, Some(PreviewAction::Close)),
            None,
            "退场期间点击关闭应被忽略"
        );
        assert_eq!(
            panel_gate_requested(&exiting, Some(PreviewAction::Refresh)),
            None,
            "退场期间点击刷新应被忽略"
        );
        let nearly = panel_visual(
            &mut state,
            close_at + Duration::from_millis(139),
            false,
            down,
        );
        assert!(!nearly.finished, "140ms 前不应提前收场");
        assert!(!state.close, "收场前不应发可见性隐藏");
        let done = panel_visual(
            &mut state,
            close_at + Duration::from_millis(140),
            false,
            down,
        );
        assert!(done.finished, "140ms 时退场必须结束（硬性上限）");
        assert!(done.opacity <= 0.001);
        assert!(state.close && state.closed_at.is_some(), "播完才记录关闭");
    }

    /// 减少动效：预览面板仅 ≤120ms 交叉淡化，无缩放无位移。
    #[test]
    fn reduced_motion_panel_only_cross_fades_within_120ms() {
        let t0 = Instant::now();
        let down = egui::vec2(0.0, 1.0);
        let mut state = PanelUiState::default();
        let start = panel_visual(&mut state, t0, true, down);
        assert_eq!(start.opacity, 0.0);
        assert_eq!(start.scale, 1.0, "减少动效不得缩放");
        assert_eq!(start.shift, egui::Vec2::ZERO, "减少动效不得位移");
        let mid = panel_visual(&mut state, t0 + Duration::from_millis(60), true, down);
        assert!(mid.opacity > 0.0 && mid.opacity < 1.0);
        assert_eq!(mid.scale, 1.0);
        assert_eq!(mid.shift, egui::Vec2::ZERO);
        let settled = panel_visual(&mut state, t0 + Duration::from_millis(120), true, down);
        assert_eq!(settled.opacity, 1.0, "减少动效应在 120ms 内淡入完成");
        assert_eq!(settled.scale, 1.0);
        assert_eq!(settled.shift, egui::Vec2::ZERO);

        let close_at = t0 + Duration::from_millis(300);
        state.begin_exit(close_at);
        let closing = panel_visual(&mut state, close_at + Duration::from_millis(60), true, down);
        assert!(!closing.finished && !closing.accepts_input);
        assert_eq!(closing.scale, 1.0, "减少动效退场不得缩放");
        assert_eq!(closing.shift, egui::Vec2::ZERO, "减少动效退场不得位移");
        let done = panel_visual(
            &mut state,
            close_at + Duration::from_millis(120),
            true,
            down,
        );
        assert!(done.finished, "减少动效退场应在 120ms 内结束");
    }

    /// 进场位移方向指向托盘锚点（底部任务栏 → 自下方进入）；无锚点回退正下方。
    #[test]
    fn panel_open_direction_points_toward_tray_anchor() {
        let anchor = PreviewAnchor {
            icon: Some(icon()),
            work: work(),
            scale: 1.0,
        };
        let direction = panel_open_direction(Some(&anchor));
        // 右下角托盘图标在面板右下方：应从右下方（托盘一侧）进入。
        assert!(
            direction.x > 0.5 && direction.y > 0.0,
            "右下托盘图标应指向右下方：{direction:?}"
        );
        assert!((direction.length() - 1.0).abs() < 1e-4, "方向应为单位向量");
        assert_eq!(panel_open_direction(None), egui::vec2(0.0, 1.0));
    }

    #[test]
    fn open_settings_wins_over_focus_close() {
        let ctx = egui::Context::default();
        let anchor = PreviewAnchor {
            icon: Some(icon()),
            work: work(),
            scale: 1.0,
        };
        let mut panel = PreviewPanel::new(PreviewRuntime::default());
        assert!(panel.toggle(&ctx, Instant::now(), anchor, 320.0));
        let target = SettingsTarget {
            page: SettingsPage::PreviewCards,
            plugin: None,
        };
        {
            let mut state = panel.shared.lock().expect("面板状态");
            // 跳转唤醒根窗口后面板失焦：退场与 open_settings 同时置位。
            state.begin_exit(Instant::now());
            state.open_settings = Some(target.clone());
        }
        let aliases = InstanceAliasMap::new();
        let view = PreviewView {
            snapshot: None,
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases: &aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent: &RecentStore::default(),
            jenkins: JenkinsQuickView::default(),
        };
        assert_eq!(
            panel.show(&ctx, &view),
            Some(PreviewAction::OpenSettings(target)),
            "待处理跳转不应被失焦关闭吞掉"
        );
        // 跳设置同样先播退场动画：viewport 保留到动画播完。
        assert!(panel.viewport.is_some(), "退场动画期间应保留 viewport");
        let viewport = panel.viewport.expect("viewport");
        {
            let mut state = panel.shared.lock().expect("面板状态");
            let done = panel_visual(
                &mut state,
                Instant::now() + Duration::from_millis(140),
                false,
                egui::vec2(0.0, 1.0),
            );
            assert!(done.finished, "退场动画应在 140ms 内播完");
        }
        assert!(panel.show(&ctx, &view).is_none());
        assert!(panel.viewport.is_none(), "退场播完后应收起面板");
        let _ = viewport;
    }

    fn jenkins_card(link: Option<&str>) -> StatusCard {
        let mut card = plugin_card(JENKINS_PLUGIN_ID, "Jenkins");
        card.link = link.map(str::to_owned);
        card
    }

    /// 构造带 Jenkins 快捷区的预览视图；前后端清单各自用于测试与生产两组。
    fn jenkins_view<'a>(
        snapshot: &'a StatusSnapshot,
        aliases: &'a InstanceAliasMap,
        recent: &'a RecentStore,
        allow_trigger: bool,
        services: &'a [String],
        web_services: &'a [String],
        inflight: &'a BTreeSet<String>,
    ) -> PreviewView<'a> {
        PreviewView {
            snapshot: Some(snapshot),
            paused: false,
            card_visibility: None,
            card_order: &[],
            aliases,
            allow_write: false,
            action_finished: false,
            pinned: &[],
            recent,
            jenkins: JenkinsQuickView {
                allow_trigger,
                services,
                web_services,
                inflight,
            },
        }
    }

    #[test]
    fn jenkins_card_shows_quick_services_when_collapsed() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![jenkins_card(Some("http://jenkins"))], at);
        let aliases = InstanceAliasMap::new();
        let services = vec!["om".to_owned(), "wm".to_owned()];
        let view = jenkins_view(
            &snapshot,
            &aliases,
            history::shared_recent(),
            true,
            &services,
            &[],
            &EMPTY_JENKINS_INFLIGHT,
        );

        let texts = render_preview_texts(&ctx, &view);
        for label in ["后端", "测试", "生产"] {
            assert!(
                texts.iter().any(|text| text.trim() == label),
                "折叠态应显示「{label}」：{texts:?}"
            );
        }
        for service in &services {
            assert_eq!(
                texts
                    .iter()
                    .filter(|text| text.trim() == service.as_str())
                    .count(),
                2,
                "{service} 应在测试与生产两组各出现一次：{texts:?}"
            );
        }
    }

    #[test]
    fn jenkins_quick_groups_stack_on_separate_rows() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![jenkins_card(Some("http://jenkins"))], at);
        let aliases = InstanceAliasMap::new();
        let services = vec!["om".to_owned()];
        let view = jenkins_view(
            &snapshot,
            &aliases,
            history::shared_recent(),
            true,
            &services,
            &[],
            &EMPTY_JENKINS_INFLIGHT,
        );

        let rects = render_preview_visual_rects(&ctx, &view);
        let find = |needle: &str| -> egui::Rect {
            rects
                .iter()
                .find(|(text, _)| text.trim() == needle)
                .map(|(_, rect)| *rect)
                .unwrap_or_else(|| panic!("缺少 {needle}：{rects:?}"))
        };
        let group = find("后端");
        let test = find("测试");
        let prod = find("生产");
        assert!(
            test.top() >= group.bottom(),
            "测试组应独占一行、排在「后端」标题之下：group={group:?} test={test:?}"
        );
        assert!(
            prod.top() >= test.bottom(),
            "生产组应独占一行、排在测试组之下：test={test:?} prod={prod:?}"
        );
    }

    #[test]
    fn clicking_test_service_emits_trigger_action() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![jenkins_card(Some("http://jenkins"))], at);
        let aliases = InstanceAliasMap::new();
        let services = vec!["om".to_owned()];
        let view = jenkins_view(
            &snapshot,
            &aliases,
            history::shared_recent(),
            true,
            &services,
            &[],
            &EMPTY_JENKINS_INFLIGHT,
        );

        assert_eq!(
            click_preview_text(&ctx, &view, "om"),
            Some(PreviewAction::JenkinsQuick {
                kind: JenkinsBuildKind::Backend,
                project: "om".to_owned(),
                branch: "test".to_owned(),
            }),
            "点击测试组服务名应产出触发动作"
        );
    }

    #[test]
    fn inflight_service_shows_building_and_emits_stop_candidate() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![jenkins_card(Some("http://jenkins"))], at);
        let aliases = InstanceAliasMap::new();
        let services = vec!["om".to_owned()];
        let inflight = BTreeSet::from(["backend:om:test".to_owned()]);
        let view = jenkins_view(
            &snapshot,
            &aliases,
            history::shared_recent(),
            true,
            &services,
            &[],
            &inflight,
        );

        let texts = render_preview_texts(&ctx, &view);
        assert!(
            texts.iter().any(|text| text.contains("om（构建中）")),
            "在途服务应显示构建中：{texts:?}"
        );
        // 在途按钮文案带停止图标；点击仍产出 JenkinsQuick，由 app 按在途判定走中止。
        let building_label = format!(
            "{} om（{}）",
            ConsoleIcon::Stop.glyph(),
            t("jenkins_console.building")
        );
        assert_eq!(
            click_preview_text(&ctx, &view, &building_label),
            Some(PreviewAction::JenkinsQuick {
                kind: JenkinsBuildKind::Backend,
                project: "om".to_owned(),
                branch: "test".to_owned(),
            }),
            "在途服务点击应产出动作，交由 app 判定中止"
        );
    }

    #[test]
    fn disabled_trigger_ignores_clicks() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![jenkins_card(Some("http://jenkins"))], at);
        let aliases = InstanceAliasMap::new();
        let services = vec!["om".to_owned()];
        let view = jenkins_view(
            &snapshot,
            &aliases,
            history::shared_recent(),
            false,
            &services,
            &[],
            &EMPTY_JENKINS_INFLIGHT,
        );

        assert_eq!(
            click_preview_text(&ctx, &view, "om"),
            None,
            "触发开关关闭时点击不应产出动作"
        );
        let texts = render_preview_texts(&ctx, &view);
        assert!(
            texts
                .iter()
                .any(|text| text.contains(t("jenkins_console.trigger_disabled"))),
            "应提示触发已禁用：{texts:?}"
        );
    }

    /// 渲染预览并返回（形状, 是否深色）。
    fn render_preview_shapes(
        ctx: &egui::Context,
        view: &PreviewView<'_>,
    ) -> (Vec<egui::epaint::ClippedShape>, bool) {
        let dark = ctx.style().visuals.dark_mode;
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = preview_ui(ui, view);
            });
        });
        (output.shapes, dark)
    }

    /// 断言指定文案的首个段落颜色等于期望值。
    fn text_color_is(shapes: &[egui::epaint::ClippedShape], text: &str, expected: Color32) -> bool {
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
    fn prod_inline_confirm_label_uses_danger_color() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![jenkins_card(Some("http://jenkins"))], at);
        let aliases = InstanceAliasMap::new();
        let services = vec!["om".to_owned()];
        let view = jenkins_view(
            &snapshot,
            &aliases,
            history::shared_recent(),
            true,
            &services,
            &[],
            &EMPTY_JENKINS_INFLIGHT,
        );
        // 预置生产行内确认态，模拟用户已点过「生产」组的 om。
        ctx.data_mut(|data| {
            let state = PreviewCardState {
                jenkins_confirm: Some(JenkinsQuickAction {
                    kind: JenkinsBuildKind::Backend,
                    project: "om".to_owned(),
                    branch: "main".to_owned(),
                }),
                ..Default::default()
            };
            data.insert_temp(card_state_id(), state);
        });

        let (shapes, dark) = render_preview_shapes(&ctx, &view);
        let danger = theme::danger_color(dark);
        let confirm_label = fill("jenkins_console.confirm_inline", &[("service", "om")]);
        assert!(
            text_color_is(&shapes, &confirm_label, danger),
            "生产行内确认按钮文字应为危险色：{confirm_label}"
        );
    }

    #[test]
    fn no_quick_services_renders_no_quick_area() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![jenkins_card(Some("http://jenkins"))], at);
        let aliases = InstanceAliasMap::new();
        let services: Vec<String> = Vec::new();
        let view = jenkins_view(
            &snapshot,
            &aliases,
            history::shared_recent(),
            true,
            &services,
            &[],
            &EMPTY_JENKINS_INFLIGHT,
        );

        let texts = render_preview_texts(&ctx, &view);
        assert!(
            !texts.iter().any(|text| text.trim() == "后端"),
            "未配置服务名时不应渲染快捷区：{texts:?}"
        );
    }

    #[test]
    fn many_quick_services_wrap_into_multiple_rows() {
        let services: Vec<String> = (0..12).map(|index| format!("service-{index}")).collect();
        assert!(
            jenkins_quick_rows(&services, &[]) > 1,
            "服务名过多时应估算为多行"
        );

        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![jenkins_card(Some("http://jenkins"))], at);
        let aliases = InstanceAliasMap::new();
        let view = jenkins_view(
            &snapshot,
            &aliases,
            history::shared_recent(),
            true,
            &services,
            &[],
            &EMPTY_JENKINS_INFLIGHT,
        );
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = preview_ui(ui, &view);
            });
        });
    }

    #[test]
    fn jenkins_card_height_includes_quick_rows_in_both_states() {
        let card = jenkins_card(Some("http://jenkins"));
        let services = vec!["om".to_owned(), "wm".to_owned()];
        let with = card_height_pts(&card, false, 0, &services, &[]);
        let without = card_height_pts(&card, false, 0, &[], &[]);
        assert!(with > without, "高度估算应计入快捷行：{with} vs {without}");
        assert_eq!(
            with - without,
            JENKINS_QUICK_ROW_PTS * jenkins_quick_rows(&services, &[]) as f32
        );

        let at = Instant::now();
        let snapshot = snapshot(vec![card], at);
        let collapsed = panel_height_pts(
            Some(&snapshot),
            None,
            &[],
            &BTreeSet::new(),
            &RecentStore::default(),
            &services,
            &[],
            PANEL_MAX_HEIGHT_PTS,
        );
        let expanded_set = BTreeSet::from([JENKINS_PLUGIN_ID.to_owned()]);
        let expanded = panel_height_pts(
            Some(&snapshot),
            None,
            &[],
            &expanded_set,
            &RecentStore::default(),
            &services,
            &[],
            PANEL_MAX_HEIGHT_PTS,
        );
        assert!(
            expanded >= collapsed,
            "展开后高度不应变小：{collapsed} vs {expanded}"
        );
    }

    #[test]
    fn main_service_requires_inline_confirmation() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![jenkins_card(Some("http://jenkins"))], at);
        let aliases = InstanceAliasMap::new();
        let services = vec!["om".to_owned()];
        let view = jenkins_view(
            &snapshot,
            &aliases,
            history::shared_recent(),
            true,
            &services,
            &[],
            &EMPTY_JENKINS_INFLIGHT,
        );

        // 首次点击生产组 om（第二个同名按钮）只进入确认态。
        let action = click_preview_text_nth(&ctx, &view, "om", 1);
        assert!(
            action.is_none(),
            "生产构建首次点击应只进入确认态：{action:?}"
        );
        let texts = render_preview_texts(&ctx, &view);
        assert!(
            texts.iter().any(|text| text.trim() == "确认生产 om"),
            "确认态应显示「确认生产 om」：{texts:?}"
        );

        // 再点确认按钮才产出触发动作。
        assert_eq!(
            click_preview_text(&ctx, &view, "确认生产 om"),
            Some(PreviewAction::JenkinsQuick {
                kind: JenkinsBuildKind::Backend,
                project: "om".to_owned(),
                branch: "main".to_owned(),
            }),
            "确认后才应产出生产触发动作"
        );
    }

    #[test]
    fn main_confirmation_can_be_cancelled() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![jenkins_card(Some("http://jenkins"))], at);
        let aliases = InstanceAliasMap::new();
        let services = vec!["om".to_owned()];
        let view = jenkins_view(
            &snapshot,
            &aliases,
            history::shared_recent(),
            true,
            &services,
            &[],
            &EMPTY_JENKINS_INFLIGHT,
        );

        assert!(click_preview_text_nth(&ctx, &view, "om", 1).is_none());
        assert_eq!(
            click_preview_text(&ctx, &view, t("jenkins_console.confirm_cancel")),
            None,
            "取消确认不应产出动作"
        );
        // 取消后回到初始按钮，可再次进入确认态。
        let texts = render_preview_texts(&ctx, &view);
        assert!(
            texts.iter().filter(|text| text.trim() == "om").count() == 2,
            "取消后应恢复测试与生产两个初始按钮：{texts:?}"
        );
    }

    #[test]
    fn prod_inline_confirm_hides_other_entries_in_the_same_row() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let at = Instant::now();
        let snapshot = snapshot(vec![jenkins_card(Some("http://jenkins"))], at);
        let aliases = InstanceAliasMap::new();
        let services = vec!["om".to_owned(), "wm".to_owned(), "cm".to_owned()];
        let view = jenkins_view(
            &snapshot,
            &aliases,
            history::shared_recent(),
            true,
            &services,
            &[],
            &EMPTY_JENKINS_INFLIGHT,
        );
        let count = |texts: &[String], needle: &str| {
            texts.iter().filter(|text| text.trim() == needle).count()
        };
        let confirm_label = fill("jenkins_console.confirm_inline", &[("service", "om")]);

        // 点击生产组 om 进入行内确认：生产行只保留确认入口，同组其余服务入口隐藏。
        assert!(click_preview_text_nth(&ctx, &view, "om", 1).is_none());
        let confirming = render_preview_texts(&ctx, &view);
        assert!(
            confirming.iter().any(|text| text.trim() == confirm_label),
            "生产行应显示确认按钮：{confirming:?}"
        );
        assert_eq!(
            count(&confirming, "om"),
            1,
            "生产行 om 应被确认按钮替换：{confirming:?}"
        );
        assert_eq!(
            count(&confirming, "wm"),
            1,
            "生产行 wm 应隐藏，仅测试行保留：{confirming:?}"
        );
        assert_eq!(
            count(&confirming, "cm"),
            1,
            "生产行 cm 应隐藏，仅测试行保留：{confirming:?}"
        );

        // 取消后整行恢复显示。
        assert!(click_preview_text(&ctx, &view, t("jenkins_console.confirm_cancel")).is_none());
        let restored = render_preview_texts(&ctx, &view);
        for service in ["om", "wm", "cm"] {
            assert_eq!(
                count(&restored, service),
                2,
                "取消后 {service} 应在测试与生产两组各出现一次：{restored:?}"
            );
        }

        // 再次进入确认并点击确认：产出触发动作，整行入口恢复显示。
        assert!(click_preview_text_nth(&ctx, &view, "om", 1).is_none());
        assert_eq!(
            click_preview_text(&ctx, &view, &confirm_label),
            Some(PreviewAction::JenkinsQuick {
                kind: JenkinsBuildKind::Backend,
                project: "om".to_owned(),
                branch: "main".to_owned(),
            })
        );
        let after_confirm = render_preview_texts(&ctx, &view);
        for service in ["om", "wm", "cm"] {
            assert_eq!(
                count(&after_confirm, service),
                2,
                "确认后 {service} 应恢复显示：{after_confirm:?}"
            );
        }
    }
}
