//! 设置窗口：左侧栏导航 + 卡片式页面（参考岛仔设计语言）。

pub mod pages;
pub mod reorder;
pub mod widgets;

use std::collections::BTreeMap;

use eframe::egui::{
    self, vec2, Align, Align2, Color32, CornerRadius, Frame, Layout, Margin, Sense,
};
use serde_json::Value;

use crate::core::config::{
    KeyHintPreset, MiniBarSettings, MotionPreference, PerformanceSettings, Settings, SoundChoice,
    ThemeMode,
};
use crate::core::dnd::{DndState, LocalClock};
use crate::core::history::HistoryStore;
use crate::core::marketplace::{InstallPermissionView, MarketplaceError, MarketplaceListing};
use crate::core::notify::channel::ChannelPreference;
use crate::core::notify::Severity;
use crate::core::plugins::manifest::PluginCategory;
use crate::core::plugins::probe::ProbeOutcome;
use crate::core::plugins::runtime::PluginSummary;
use crate::core::todos::{TodoAlert, TodoStore};
use crate::core::updater::UpdateStatus;
use crate::i18n::t;
use crate::ui::anim::{MotionPreset, Spring};
use crate::ui::bubble::layout::Anchor;
use crate::ui::icons::NavIcon;
use crate::ui::minibar::EmbedFallback;
use crate::ui::motion;
use crate::ui::plugin_form::FormDraft;
use crate::ui::theme::{self, TextRole};

/// 设置窗口的页签。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SettingsPage {
    #[default]
    General,
    Dnd,
    Appearance,
    Performance,
    PreviewCards,
    Todos,
    Sound,
    MiniBar,
    Plugins,
    Marketplace,
    KeyHint,
    History,
    Reminders,
    Experimental,
    About,
}

/// 设置页返回的操作，由 `BubbleApp` 执行副作用（写注册表、落盘、打开目录、发通知）。
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsAction {
    SetAutostart(bool),
    SetAnchor(Anchor),
    SetTheme(ThemeMode),
    /// 界面动效偏好：完整动效 / 跟随系统 / 减少动效。
    SetMotionPreference(MotionPreference),
    SetFollowCursorMonitor(bool),
    SetOpacity(u8),
    SetBubbleScale(u8),
    SetBubbleCapacity(u8),
    /// 选择气泡样式；未知 id 由渲染层回退 native，落盘保留原值。
    SetBubbleStyle(String),
    SetReminderSeconds(u8),
    SetWarningSeconds(u8),
    /// 气泡字体：字族名 + 基准字号（pt）。
    SetBubbleFont {
        family: String,
        size: u8,
    },
    SetPreviewCardVisibility(BTreeMap<String, bool>),
    /// 替换预览卡片顺序；空顺序表示恢复默认排序。
    SetPreviewCardOrder(Vec<String>),
    /// 插件实例的「托盘监控预览默认展开」开关：写入该实例配置的 `cardExpanded`。
    SetCardExpanded {
        id: String,
        expanded: bool,
    },
    SetPerformance(PerformanceSettings),
    SetMiniBar(MiniBarSettings),
    ResumeDnd,
    SetDndScheduleEnabled(bool),
    SetDndScheduleStart(u16),
    SetDndScheduleEnd(u16),
    SetTestChannel(ChannelPreference),
    SetToastSilent(bool),
    SetSoundChoice {
        severity: Severity,
        choice: SoundChoice,
    },
    SetSoundVolume(u8),
    PreviewSound(Severity),
    SetPluginEnabled {
        id: String,
        enabled: bool,
    },
    /// 展开/折叠插件配置：`Some(id)` 展开该插件，`None` 全部折叠。
    SelectPlugin(Option<String>),
    SavePluginConfig {
        id: String,
        values: BTreeMap<String, Value>,
    },
    /// 先做连通性验证，结果返回后无论成败都保存配置。
    ProbePluginConfig {
        id: String,
        values: BTreeMap<String, Value>,
    },
    /// 配置字段变更后清除该插件上一次的验证结果。
    ClearPluginProbe(String),
    ReloadPlugins,
    /// 为插件新增一个实例（多账号）。
    AddPluginInstance(String),
    /// 删除某个插件实例。
    DeletePluginInstance(String),
    /// 重命名某个插件实例。
    RenamePluginInstance {
        id: String,
        name: String,
    },
    RefreshMarketplace,
    SetMarketplaceAutoUpdate(bool),
    SetMarketplaceFilter(Option<PluginCategory>),
    InstallMarketplacePlugin(String),
    ConfirmMarketplaceInstall,
    CancelMarketplaceInstall,
    RequestMarketplaceUninstall(String),
    ConfirmMarketplaceUninstall,
    CancelMarketplaceUninstall,
    SetKeyHintEnabled(bool),
    SetKeyHintPresetEnabled {
        preset: KeyHintPreset,
        enabled: bool,
    },
    SetKeyHintPresetText {
        preset: KeyHintPreset,
        text: String,
    },
    AddKeyHintCustom,
    UpdateKeyHintCustom {
        index: usize,
        chord: String,
        text: String,
    },
    RemoveKeyHintCustom(usize),
    AddTodo {
        title: String,
        due: i64,
        alert: TodoAlert,
    },
    UpdateTodo {
        id: u64,
        title: String,
        due: i64,
        alert: TodoAlert,
    },
    SetTodoDone {
        id: u64,
        done: bool,
    },
    DeleteTodo(u64),
    SendTestNotification,
    SetBurstEnabled(bool),
    SendBurstTest,
    ToggleBurstKind(String),
    ToggleMutedKind(String),
    ShowPage(SettingsPage),
    SetHistoryFilter(Option<Severity>),
    RequestClearHistory,
    CancelClearHistory,
    ConfirmClearHistory,
    SetUpdateAutoCheck(bool),
    SetUpdateAutoDownload(bool),
    OpenMailto(String),
    CheckUpdate,
    DownloadUpdate,
    SkipUpdateVersion(String),
    ClearSkippedUpdateVersion,
    RestartAndInstall,
}

/// 历史页的只读视图状态。
pub struct HistoryView<'a> {
    pub store: &'a HistoryStore,
    /// `None` 为全部级别。
    pub filter: Option<Severity>,
    /// 已点过一次「清空历史」，等待二次确认。
    pub clear_confirm: bool,
}

/// 连通性验证的只读视图状态；任务句柄与结果由应用层持有。
#[derive(Debug, Clone, Copy, Default)]
pub struct PluginProbeView<'a> {
    /// 正在验证的插件 id。
    pub running: Option<&'a str>,
    /// 各插件最近一次验证结果；`None` 表示应用层未提供。
    pub results: Option<&'a BTreeMap<String, ProbeOutcome>>,
}

/// 插件页的视图状态。
pub struct PluginsView<'a> {
    pub summaries: &'a [PluginSummary],
    /// 每个插件的配置表单草稿，首次展开配置时创建。
    pub forms: &'a mut BTreeMap<String, FormDraft>,
    /// 从预览卡片跳转时要定位的插件 id；`None` 为普通进入插件页。
    pub selected: Option<&'a str>,
    /// 是否把选中插件滚动到可见区域（跳转后的首次绘制）。
    pub scroll_to_selected: bool,
    /// 连通性验证状态（验证中禁用按钮、结果展示在按钮右侧）。
    pub probe: PluginProbeView<'a>,
}

/// 集市页的只读视图状态。
pub struct MarketplaceView<'a> {
    pub listings: &'a [MarketplaceListing],
    pub auto_update: bool,
    /// 正在拉取索引/准备安装/确认操作。
    pub busy: bool,
    /// 最近一次集市操作错误。
    pub error: Option<&'a MarketplaceError>,
    /// 已下载并校验、等待权限确认的安装包。
    pub pending: Option<&'a InstallPermissionView>,
    /// 待确认卸载的插件 id。
    pub confirm_uninstall: Option<&'a str>,
    /// 分类筛选；`None` 为全部。
    pub filter: Option<PluginCategory>,
}

/// 集市错误码 → 文案；未知码回退通用失败文案。
pub(crate) fn marketplace_error_label(code: &str) -> &'static str {
    match code {
        "fetch" => t("settings.marketplace.error.fetch"),
        "public_key" => t("settings.marketplace.error.public_key"),
        "signature" => t("settings.marketplace.error.signature"),
        "index" => t("settings.marketplace.error.index"),
        "too_large" => t("settings.marketplace.error.too_large"),
        "download" => t("settings.marketplace.error.download"),
        "size" => t("settings.marketplace.error.size"),
        "checksum" => t("settings.marketplace.error.checksum"),
        "package" => t("settings.marketplace.error.package"),
        "install" => t("settings.marketplace.error.install"),
        "uninstall" => t("settings.marketplace.error.uninstall"),
        "not_installed" => t("settings.marketplace.error.not_installed"),
        "registry" => t("settings.marketplace.error.registry"),
        _ => t("settings.marketplace.error.unknown"),
    }
}

/// 迷你条任务栏嵌入的运行期状态（设置页提示）。
#[derive(Debug, Clone, Copy, Default)]
pub struct MiniBarStatusView {
    /// 系统是否支持任务栏嵌入（Win11）。
    pub embed_supported: bool,
    /// 请求嵌入但当前不可用/已回退的原因。
    pub fallback: Option<EmbedFallback>,
}

/// 「关于与更新」页的只读视图。
pub struct UpdateView<'a> {
    pub status: &'a UpdateStatus,
    pub current_version: &'a str,
    /// 调试构建且未放开替换开关。
    pub debug_blocked: bool,
}

/// 设置窗口的只读视图状态与可写草稿。
pub struct SettingsView<'a> {
    pub page: SettingsPage,
    pub settings: &'a Settings,
    pub status: Option<(&'a str, bool)>,
    pub dnd_state: DndState,
    pub clock: LocalClock,
    pub plugins: PluginsView<'a>,
    pub marketplace: MarketplaceView<'a>,
    pub history: HistoryView<'a>,
    pub todos: &'a TodoStore,
    pub minibar_status: MiniBarStatusView,
    pub update: UpdateView<'a>,
}

/// 绘制设置窗口：左侧栏导航 + 页面标题 + 当前页内容 + 顶部状态提示条。
pub fn settings_page(ui: &mut egui::Ui, view: &mut SettingsView<'_>) -> Option<SettingsAction> {
    let palette = widgets::palette(ui);
    widgets::apply_style(ui, &palette);
    ui.painter()
        .rect_filled(ui.max_rect(), CornerRadius::ZERO, palette.body);

    let mut action = None;
    egui::SidePanel::left("settings-nav")
        .resizable(false)
        .exact_width(232.0)
        .frame(Frame::NONE.fill(palette.sidebar).inner_margin(Margin {
            left: 12,
            right: 12,
            top: 14,
            bottom: 10,
        }))
        .show_inside(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if let Some(page) = nav_sidebar(ui, view.page, &palette) {
                action = Some(SettingsAction::ShowPage(page));
            }
        });

    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(palette.body).inner_margin(Margin {
            left: 22,
            right: 16,
            top: 16,
            bottom: 16,
        }))
        .show_inside(ui, |ui| {
            // 页面切换过渡：淡入 + 6px 方向性微位移（可打断）；减少动效仅淡入。
            let reduced = motion::reduced(ui.ctx());
            let (offset, opacity) = advance_page_transition(ui, view.page, reduced);
            let content_rect = ui.max_rect().translate(vec2(0.0, offset));
            ui.scope_builder(egui::UiBuilder::new().max_rect(content_rect), |ui| {
                ui.set_opacity(opacity);
                ui.label(
                    theme::rich(TextRole::PageTitle, page_title(view.page)).color(palette.text),
                );
                ui.add_space(12.0);
                let page_action = match view.page {
                    SettingsPage::General => pages::general::body(ui, view),
                    SettingsPage::Dnd => pages::dnd::body(ui, view),
                    SettingsPage::Appearance => pages::appearance::body(ui, view),
                    SettingsPage::Performance => pages::performance::body(ui, view),
                    SettingsPage::PreviewCards => pages::preview_cards::body(ui, view),
                    SettingsPage::Todos => pages::todos::body(ui, view),
                    SettingsPage::Sound => pages::sound::body(ui, view),
                    SettingsPage::MiniBar => pages::minibar::body(ui, view),
                    SettingsPage::Plugins => pages::plugins::body(ui, view),
                    SettingsPage::Marketplace => pages::marketplace::body(ui, view),
                    SettingsPage::KeyHint => pages::keyhint::body(ui, view),
                    SettingsPage::History => pages::history::body(ui, view),
                    SettingsPage::Reminders => pages::reminders::body(ui, view),
                    SettingsPage::Experimental => pages::experimental::body(ui, view),
                    SettingsPage::About => pages::about::body(ui, view),
                };
                if page_action.is_some() {
                    action = page_action;
                }
                // 成功/失败提示叠在内容区顶部中间，由应用层计时自动消失。
                if let Some((text, is_error)) = view.status {
                    widgets::paint_status_banner(ui, text, is_error);
                }
            });
        });

    action
}

/// 导航条目绘制素材：矩形、图标、文案与当帧交互态。
struct NavRowPaint {
    rect: egui::Rect,
    icon: NavIcon,
    label: &'static str,
    selected: bool,
    pressed: bool,
    hover_t: f32,
}

/// 设置页在导航中的顺序编号；用于页面切换的方向提示（数字越大越靠下）。
fn nav_rank(page: SettingsPage) -> u32 {
    match page {
        SettingsPage::General => 0,
        SettingsPage::Appearance => 1,
        SettingsPage::Sound => 2,
        SettingsPage::Dnd => 3,
        SettingsPage::KeyHint => 4,
        SettingsPage::Reminders => 5,
        SettingsPage::History => 6,
        SettingsPage::Todos => 7,
        SettingsPage::Performance => 8,
        SettingsPage::PreviewCards => 9,
        SettingsPage::MiniBar => 10,
        SettingsPage::Plugins => 11,
        SettingsPage::Marketplace => 12,
        SettingsPage::Experimental => 13,
        SettingsPage::About => 14,
    }
}

/// 导航选中指示块弹簧的上下文键（测试可直接读取）。
fn nav_indicator_spring_key() -> egui::Id {
    egui::Id::new("settings-nav-indicator")
}

/// 设置页切换过渡的上下文键。
fn page_transition_key() -> egui::Id {
    egui::Id::new("settings-page-transition")
}

/// 设置页切换过渡状态：淡入进度 0..1 + 从 `offset_start` 收敛到 0 的微位移。
#[derive(Clone, Copy, Debug)]
struct PageTransition {
    page: SettingsPage,
    offset_start: f32,
    progress: f32,
}

impl PageTransition {
    const FULL_SECONDS: f32 = 0.2;
    const REDUCED_SECONDS: f32 = 0.12;
    const SHIFT: f32 = 6.0;

    fn ease(progress: f32) -> f32 {
        let t = progress.clamp(0.0, 1.0);
        1.0 - (1.0 - t) * (1.0 - t)
    }

    fn offset(&self) -> f32 {
        self.offset_start * (1.0 - Self::ease(self.progress))
    }

    fn opacity(&self) -> f32 {
        Self::ease(self.progress)
    }
}

/// 推进设置页切换过渡并返回当帧的（纵向位移, 不透明度）。
///
/// 目标页在导航顺序中位于旧页下方时从 +6px 上移进入，位于上方时从 −6px 下移进入；
/// 过渡途中再次切换从当前呈现值继续（可打断）。减少动效只保留 ≤120ms 淡入。
fn advance_page_transition(ui: &egui::Ui, page: SettingsPage, reduced: bool) -> (f32, f32) {
    let ctx = ui.ctx().clone();
    let key = page_transition_key();
    let dt = ui.input(|input| input.stable_dt).clamp(0.0, 0.1);
    let mut state = ctx
        .data(|data| data.get_temp::<PageTransition>(key))
        .unwrap_or(PageTransition {
            page,
            offset_start: 0.0,
            progress: 1.0,
        });
    if state.page != page {
        let direction = if nav_rank(page) > nav_rank(state.page) {
            1.0
        } else {
            -1.0
        };
        let settled = state.progress >= 1.0;
        let offset_start = if reduced {
            0.0
        } else if settled {
            direction * PageTransition::SHIFT
        } else {
            // 途中再切换：从当前呈现位移继续，而不是跳到新方向起点。
            state.offset()
        };
        let progress = if settled { 0.0 } else { state.progress };
        state = PageTransition {
            page,
            offset_start,
            progress,
        };
    }
    let duration = if reduced {
        PageTransition::REDUCED_SECONDS
    } else {
        PageTransition::FULL_SECONDS
    };
    if state.progress < 1.0 {
        state.progress = (state.progress + dt / duration).min(1.0);
        ctx.request_repaint();
    }
    ctx.data_mut(|data| data.insert_temp(key, state));
    let offset = if reduced { 0.0 } else { state.offset() };
    (offset, state.opacity())
}

/// 侧栏导航：分组条目 + 底部固定的「关于与更新」。
fn nav_sidebar(
    ui: &mut egui::Ui,
    current: SettingsPage,
    palette: &crate::ui::theme::SettingsPalette,
) -> Option<SettingsPage> {
    type NavEntry = (SettingsPage, NavIcon);
    const GROUPS: [(&str, &[NavEntry]); 5] = [
        (
            "settings.nav.group.general",
            &[(SettingsPage::General, NavIcon::General)],
        ),
        (
            "settings.nav.group.notifications",
            &[
                (SettingsPage::Appearance, NavIcon::Appearance),
                (SettingsPage::Sound, NavIcon::Sound),
                (SettingsPage::Dnd, NavIcon::Dnd),
                (SettingsPage::KeyHint, NavIcon::KeyHint),
                (SettingsPage::Reminders, NavIcon::Reminders),
                (SettingsPage::History, NavIcon::History),
            ],
        ),
        (
            "settings.nav.group.monitoring",
            &[
                (SettingsPage::Todos, NavIcon::Todos),
                (SettingsPage::Performance, NavIcon::Performance),
                (SettingsPage::PreviewCards, NavIcon::PreviewCards),
                (SettingsPage::MiniBar, NavIcon::MiniBar),
            ],
        ),
        (
            "settings.nav.group.extensions",
            &[
                (SettingsPage::Plugins, NavIcon::Plugins),
                (SettingsPage::Marketplace, NavIcon::Marketplace),
            ],
        ),
        (
            "settings.nav.group.experimental",
            &[(SettingsPage::Experimental, NavIcon::Experimental)],
        ),
    ];

    let mut rows: Vec<NavRowPaint> = Vec::with_capacity(16);
    let mut picked = None;
    brand_header(ui, palette);
    for (group_key, items) in GROUPS {
        ui.add_space(8.0);
        ui.label(theme::rich(TextRole::Caption, t(group_key)).color(palette.hint));
        ui.add_space(2.0);
        for (page, icon) in items {
            let (response, paint) = nav_row(ui, *icon, t(page_label_key(*page)), current == *page);
            if response.clicked() {
                picked = Some(*page);
            }
            rows.push(paint);
        }
    }
    ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
        let (response, paint) = nav_row(
            ui,
            NavIcon::About,
            t("settings.tab.about"),
            current == SettingsPage::About,
        );
        if response.clicked() {
            picked = Some(SettingsPage::About);
        }
        rows.push(paint);
    });

    // 选中指示块：标准弹簧从旧选中行滑到新选中行（跨分组、跨「关于」同样滑动）。
    if let Some(target) = rows.iter().find(|row| row.selected).map(|row| row.rect) {
        let reduced = motion::reduced(ui.ctx());
        let key = nav_indicator_spring_key();
        let mut spring = ui
            .data(|data| data.get_temp::<Spring>(key))
            .unwrap_or_else(|| Spring::preset(target.top(), MotionPreset::Standard));
        spring.target = target.top();
        if reduced {
            spring.pos = spring.target;
            spring.vel = 0.0;
        } else {
            spring.step(ui.input(|input| input.stable_dt).clamp(0.0, 0.1));
            if !spring.settled(1.0) {
                ui.ctx().request_repaint();
            }
        }
        ui.data_mut(|data| data.insert_temp(key, spring));
        let y = if reduced { target.top() } else { spring.pos };
        let indicator = egui::Rect::from_min_size(egui::pos2(target.left(), y), target.size());
        ui.painter().rect_filled(
            indicator,
            CornerRadius::same(8),
            widgets::tint(palette.accent, 46),
        );
        ui.painter().rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(indicator.left(), indicator.top() + 7.0),
                egui::vec2(3.0, (indicator.height() - 14.0).max(1.0)),
            ),
            CornerRadius::same(2),
            palette.accent,
        );
    }
    // 指示块之上再画各行：悬停 / 按压底色、图标与文字。
    for row in &rows {
        paint_nav_row(ui, row, palette);
    }
    picked
}

/// 单个导航条目的交互区域与当帧状态（绘制延后到指示块之后）。
fn nav_row(
    ui: &mut egui::Ui,
    icon: NavIcon,
    label: &'static str,
    selected: bool,
) -> (egui::Response, NavRowPaint) {
    let height = 30.0;
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let pressed = widgets::press_down(&response);
    let hover_t = widgets::feedback_t(
        ui,
        response.id.with("nav-hover"),
        response.hovered() && !selected,
    );
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    (
        response,
        NavRowPaint {
            rect,
            icon,
            label,
            selected,
            pressed,
            hover_t,
        },
    )
}

/// 画一行导航：未选中行先画悬停 / 按压底色，再画图标与文字。
fn paint_nav_row(ui: &egui::Ui, row: &NavRowPaint, palette: &crate::ui::theme::SettingsPalette) {
    let rect = row.rect;
    if !ui.is_rect_visible(rect) {
        return;
    }
    if !row.selected {
        // 悬停底色用 110ms 短淡化渐显；按下当帧加深（不等松开）。
        let hover_bg = if row.pressed {
            widgets::darken(palette.nav_hover, 0.88)
        } else {
            palette.nav_hover
        };
        let t = if row.pressed { 1.0 } else { row.hover_t };
        let fill = widgets::fade_in_color(hover_bg, t);
        if fill.a() > 0 {
            ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
        }
    }
    let icon_color = if row.selected {
        palette.accent
    } else {
        palette.text_secondary
    };
    let paint_rect = if row.pressed {
        widgets::scaled_rect(rect, 0.98)
    } else {
        rect
    };
    let press_scale = if row.pressed { 0.98 } else { 1.0 };
    ui.painter().text(
        paint_rect.left_center() + vec2(20.0, 0.0),
        Align2::CENTER_CENTER,
        row.icon.glyph().to_string(),
        crate::ui::theme::icon_font(16.0 * press_scale),
        icon_color,
    );
    ui.painter().text(
        paint_rect.left_center() + vec2(38.0, 0.0),
        Align2::LEFT_CENTER,
        row.label,
        egui::FontId::proportional(13.0 * press_scale),
        if row.selected {
            palette.accent
        } else {
            palette.text_secondary
        },
    );
}

/// 侧栏顶部品牌区：蓝色水滴标识 + 产品名。
fn brand_header(ui: &mut egui::Ui, palette: &crate::ui::theme::SettingsPalette) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
        let center = rect.center();
        let radius = 12.0;
        ui.painter().circle_filled(center, radius, palette.accent);
        ui.painter().circle_filled(
            center + vec2(-3.5, -4.0),
            radius * 0.32,
            Color32::from_rgba_unmultiplied(255, 255, 255, 165),
        );
        ui.painter().circle_filled(
            center + vec2(1.5, radius * 0.55),
            radius * 0.42,
            palette.accent,
        );
        ui.add_space(2.0);
        ui.label(
            theme::rich(TextRole::CardTitle, t("settings.brand"))
                .strong()
                .color(palette.text),
        );
    });
    ui.add_space(10.0);
}

/// 调试/QA 用：按名称解析初始设置页（`BUBBLETOOL_SETTINGS_PAGE`）。
pub fn page_from_name(name: &str) -> Option<SettingsPage> {
    match name {
        "general" => Some(SettingsPage::General),
        "dnd" => Some(SettingsPage::Dnd),
        "appearance" => Some(SettingsPage::Appearance),
        "performance" => Some(SettingsPage::Performance),
        "preview-cards" => Some(SettingsPage::PreviewCards),
        "todos" => Some(SettingsPage::Todos),
        "sound" => Some(SettingsPage::Sound),
        "minibar" => Some(SettingsPage::MiniBar),
        "plugins" => Some(SettingsPage::Plugins),
        "marketplace" => Some(SettingsPage::Marketplace),
        "keyhint" => Some(SettingsPage::KeyHint),
        "history" => Some(SettingsPage::History),
        "reminders" => Some(SettingsPage::Reminders),
        "experimental" => Some(SettingsPage::Experimental),
        "about" => Some(SettingsPage::About),
        _ => None,
    }
}

/// 页面对应的标题/导航文案 key。
fn page_label_key(page: SettingsPage) -> &'static str {
    match page {
        SettingsPage::General => "settings.tab.general",
        SettingsPage::Dnd => "settings.tab.dnd",
        SettingsPage::Appearance => "settings.tab.appearance",
        SettingsPage::Performance => "settings.tab.performance",
        SettingsPage::PreviewCards => "settings.tab.preview_cards",
        SettingsPage::Todos => "settings.tab.todos",
        SettingsPage::Sound => "settings.tab.sound",
        SettingsPage::MiniBar => "settings.tab.minibar",
        SettingsPage::Plugins => "settings.tab.plugins",
        SettingsPage::Marketplace => "settings.tab.marketplace",
        SettingsPage::KeyHint => "settings.tab.keyhint",
        SettingsPage::History => "history.title",
        SettingsPage::Reminders => "settings.page.reminders",
        SettingsPage::Experimental => "settings.tab.experimental",
        SettingsPage::About => "settings.tab.about",
    }
}

fn page_title(page: SettingsPage) -> &'static str {
    t(page_label_key(page))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::{AppPaths, Settings};
    use crate::core::updater::{UpdateChannel, UpdatePhase};
    use crate::test_support::TempDir;
    use std::path::PathBuf;

    /// 所有页签都能无 panic 渲染：同时覆盖 i18n 缺失断言、声音/按键提示/待办与插件表单布局。
    #[test]
    fn every_settings_page_renders_headlessly() {
        use crate::core::plugins::manifest::Manifest;
        use crate::core::plugins::runtime::PluginSummary;
        use std::collections::{BTreeMap, BTreeSet};

        let dir = TempDir::new("settings-render");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (mut todos, _) = TodoStore::load(&paths.todos_file);
        todos
            .add("写周报", 1_767_000_000, TodoAlert::Reminder)
            .expect("添加待办");
        todos
            .add("交房租", 1_767_000_000 + 3_600, TodoAlert::Reminder)
            .expect("添加待办");
        let mut settings = Settings::default();
        settings.minibar.enabled = true;
        settings.minibar.embed_in_taskbar = true;
        settings.sound.reminder = SoundChoice::Custom(r"D:\missing\reminder.wav".to_owned());
        settings.sound.warning = SoundChoice::SystemEvent;
        settings.sound.urgent = SoundChoice::Silent;
        settings.keyhint.enabled = true;
        settings.keyhint.custom = vec![
            crate::core::config::KeyHintCustomRule {
                chord: "Ctrl+Alt+P".to_owned(),
                text: "命令面板".to_owned(),
            },
            crate::core::config::KeyHintCustomRule {
                chord: "NotAKey".to_owned(),
                text: "无效规则".to_owned(),
            },
        ];

        let manifest = Manifest::from_json(
            r#"{
              "id":"demo.ui","kind":"declarative","apiVersion":1,
              "name":"UI 演示","version":"1.0.0","interval":60,
              "permissions":{"http":{"hosts":["api.example.com"]}},
              "config":{"fields":[
                {"key":"endpoint","label":"服务器","type":"text","placeholder":"https://api.example.com"},
                {"key":"apiKey","label":"API Key","type":"password","required":true},
                {"key":"threshold","label":"阈值","type":"number","default":10,"min":0,"max":100},
                {"key":"enabled","label":"启用","type":"switch","default":true},
                {"key":"mode","label":"模式","type":"select","options":[
                  {"label":"A","value":"a"},{"label":"B","value":"b"}]},
                {"key":"note","label":"备注","type":"textarea"}
              ]},
              "pipeline":{"steps":[]}}"#
                .as_bytes(),
        )
        .expect("manifest");
        let mut secret_present = BTreeSet::new();
        secret_present.insert("apiKey".to_owned());
        let plugins = vec![
            PluginSummary {
                id: "demo.ui".to_owned(),
                instance_name: None,
                manifest: Some(manifest),
                enabled: true,
                config: BTreeMap::new(),
                secret_present,
                last_error: Some("上一次采集失败".to_owned()),
                last_poll_unix: Some(1_000_000),
                config_warning: None,
                load_error: None,
            },
            PluginSummary {
                id: "demo.broken".to_owned(),
                instance_name: None,
                manifest: None,
                enabled: false,
                config: BTreeMap::new(),
                secret_present: BTreeSet::new(),
                last_error: None,
                last_poll_unix: None,
                config_warning: None,
                load_error: Some("manifest.json 无法解析".to_owned()),
            },
            PluginSummary {
                id: "demo.script".to_owned(),
                instance_name: None,
                manifest: Some(
                    Manifest::from_json(
                        r#"{
                          "id":"demo.script","kind":"quickjs","apiVersion":1,
                          "name":"QuickJS 插件","version":"1.0.0","interval":30,
                          "config":{"fields":[
                            {"key":"server","label":"服务器","type":"text",
                             "placeholder":"https://api.example.com"}
                          ]}}"#
                            .as_bytes(),
                    )
                    .expect("quickjs manifest"),
                ),
                enabled: false,
                config: BTreeMap::new(),
                secret_present: BTreeSet::new(),
                last_error: None,
                last_poll_unix: None,
                config_warning: None,
                load_error: None,
            },
        ];

        let update_status = UpdateStatus {
            phase: UpdatePhase::Ready,
            channel: UpdateChannel::Stable,
            latest_version: Some("1.0.1".to_owned()),
            notes: "修复若干问题".to_owned(),
            last_checked_unix: Some(1_000_000),
            error: None,
            ready: Some(crate::core::updater::ReadyUpdate {
                version: "1.0.1".to_owned(),
                notes: "修复若干问题".to_owned(),
                staged_exe: PathBuf::from(r"D:\staging\BubbleTool-1.0.1.exe"),
            }),
            download: None,
        };

        for page in [
            SettingsPage::General,
            SettingsPage::Dnd,
            SettingsPage::Appearance,
            SettingsPage::Performance,
            SettingsPage::PreviewCards,
            SettingsPage::Todos,
            SettingsPage::Sound,
            SettingsPage::MiniBar,
            SettingsPage::Plugins,
            SettingsPage::Marketplace,
            SettingsPage::KeyHint,
            SettingsPage::History,
            SettingsPage::Reminders,
            SettingsPage::Experimental,
            SettingsPage::About,
        ] {
            // 迷你条页额外覆盖「支持但已回退」「系统不支持」两种提示分支。
            let statuses: &[MiniBarStatusView] = if page == SettingsPage::MiniBar {
                &[
                    MiniBarStatusView {
                        embed_supported: true,
                        fallback: None,
                    },
                    MiniBarStatusView {
                        embed_supported: true,
                        fallback: Some(EmbedFallback::AttachFailed),
                    },
                    MiniBarStatusView {
                        embed_supported: false,
                        fallback: None,
                    },
                ]
            } else {
                &[MiniBarStatusView::default()]
            };
            for status in statuses {
                let ctx = egui::Context::default();
                crate::ui::theme::install_fonts(&ctx);
                // 本测试只关心裁切：egui 的 widget ID 撞车警告是调试层绘制，
                // 与布局无关，关掉以免其长文本触发横向越界断言。
                ctx.memory_mut(|mem| mem.options.warn_on_id_clash = false);
                let mut forms = BTreeMap::new();
                let view = SettingsView {
                    page,
                    settings: &settings,
                    status: None,
                    dnd_state: DndState::OFF,
                    clock: LocalClock::new(1_000_000, 18 * 60, 0),
                    plugins: PluginsView {
                        summaries: &plugins,
                        forms: &mut forms,
                        selected: Some("demo.ui"),
                        scroll_to_selected: true,
                        probe: PluginProbeView::default(),
                    },
                    marketplace: MarketplaceView {
                        listings: &[],
                        auto_update: false,
                        busy: false,
                        error: None,
                        pending: None,
                        confirm_uninstall: None,
                        filter: None,
                    },
                    history: HistoryView {
                        store: &history,
                        filter: None,
                        clear_confirm: false,
                    },
                    todos: &todos,
                    minibar_status: *status,
                    update: UpdateView {
                        status: &update_status,
                        current_version: "0.1.0",
                        debug_blocked: page == SettingsPage::About,
                    },
                };
                let mut view = view;
                // 窗口可自由缩放：在内容最小宽度以上（1080+）不能横向裁切任何形状；
                // 更窄时由 ScrollArea 横向滚动，不在此断言范围。
                for (width, height) in [(1080.0, 480.0), (1080.0, 720.0), (1440.0, 900.0)] {
                    let output = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, height),
                            )),
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| {
                                let action = settings_page(ui, &mut view);
                                assert!(action.is_none(), "{page:?} 首帧不应产生操作");
                            });
                        },
                    );
                    // 横向不得越出窗口：这是「设置项被遮挡/裁切」的通用回归。
                    // 纵向不约束——各页内容在 ScrollArea 内，超出版面可滚动到达。
                    for clipped in &output.shapes {
                        let rect = clipped.shape.visual_bounding_rect();
                        // 空文本的 mesh_bounds 是 inf/-inf，不是真实越界。
                        if !rect.left().is_finite() || !rect.right().is_finite() {
                            continue;
                        }
                        assert!(
                            rect.left() >= -1.0 && rect.right() <= width + 1.0,
                            "{page:?} {width}×{height} 形状横向越界：{rect:?} clip={:?} shape={:?}",
                            clipped.clip_rect,
                            clipped.shape
                        );
                    }
                    // 开关（34×20 胶囊）不得越出窗口内容右缘（宽度 - 8 边距）：
                    // 这是「最右侧开关被遮挡」的精确回归，其它控件不在本断言范围。
                    let content_right = width - 8.0;
                    for clipped in &output.shapes {
                        let egui::epaint::Shape::Rect(rect) = &clipped.shape else {
                            continue;
                        };
                        let size = rect.rect.size();
                        if !(33.0..=35.0).contains(&size.x) || !(19.0..=21.0).contains(&size.y) {
                            continue;
                        }
                        assert!(
                            rect.rect.right() <= content_right + 0.5,
                            "{page:?} 开关右缘 {} 超出窗口内容右缘 {content_right}",
                            rect.rect.right()
                        );
                    }
                }
            }
        }
    }

    /// 拆页后的新页面要能按名称解析，并有非空的导航/标题文案。
    #[test]
    fn split_pages_resolve_by_name_and_have_labels() {
        assert_eq!(page_from_name("dnd"), Some(SettingsPage::Dnd));
        assert_eq!(
            page_from_name("performance"),
            Some(SettingsPage::Performance)
        );
        assert_eq!(page_from_name("dnd "), None, "名称不得模糊匹配");
        for page in [SettingsPage::Dnd, SettingsPage::Performance] {
            let key = page_label_key(page);
            assert!(!t(key).is_empty(), "{key}");
            assert_ne!(t(key), key, "文案应命中中文表：{key}");
        }
    }

    /// 集市页的列表、权限确认、卸载确认与错误状态都要能无 panic 渲染。
    #[test]
    fn marketplace_page_renders_all_states_headlessly() {
        use crate::core::marketplace::{
            InstallPermissionView, InstallState, MarketplaceEntry, MarketplaceError,
            MarketplaceListing,
        };
        use crate::core::plugins::manifest::{
            HttpPermissions, Permissions, PluginCategory, PluginKind,
        };

        let dir = TempDir::new("settings-marketplace-render");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let settings = Settings::default();
        let entry = MarketplaceEntry {
            id: "demo.market".to_owned(),
            kind: PluginKind::Declarative,
            category: PluginCategory::Other,
            name: "集市演示".to_owned(),
            summary: "服务健康提醒".to_owned(),
            version: "1.2.0".to_owned(),
            api_version: 1,
            min_app_version: None,
            zip: "https://market.example/demo.zip".to_owned(),
            sha256: "a".repeat(64),
            size: None,
            permissions: Permissions {
                http: HttpPermissions {
                    hosts: vec!["api.example.com".to_owned()],
                    methods: vec!["GET".to_owned(), "POST".to_owned()],
                },
            },
        };
        let not_installed = MarketplaceListing {
            entry: entry.clone(),
            state: InstallState::NotInstalled,
        };
        let installed = MarketplaceListing {
            entry: entry.clone(),
            state: InstallState::Installed,
        };
        let update = MarketplaceListing {
            entry: entry.clone(),
            state: InstallState::UpdateAvailable {
                installed_version: "1.0.0".to_owned(),
            },
        };
        let pending = InstallPermissionView {
            id: entry.id.clone(),
            name: entry.name.clone(),
            version: entry.version.clone(),
            hosts: vec!["api.example.com".to_owned()],
            dynamic_hosts: vec!["{{config.server}}".to_owned()],
            methods: vec!["GET".to_owned(), "POST".to_owned()],
            password_fields: vec!["API Key".to_owned()],
        };
        let error = MarketplaceError::Fetch("网络不可达".to_owned());

        struct MarketplaceCase<'a> {
            listings: Vec<MarketplaceListing>,
            pending: Option<&'a InstallPermissionView>,
            error: Option<&'a MarketplaceError>,
            confirm_uninstall: Option<&'a str>,
        }

        let cases = vec![
            MarketplaceCase {
                listings: vec![],
                pending: None,
                error: None,
                confirm_uninstall: None,
            },
            MarketplaceCase {
                listings: vec![not_installed.clone()],
                pending: None,
                error: None,
                confirm_uninstall: None,
            },
            MarketplaceCase {
                listings: vec![update],
                pending: None,
                error: None,
                confirm_uninstall: None,
            },
            MarketplaceCase {
                listings: vec![installed],
                pending: Some(&pending),
                error: Some(&error),
                confirm_uninstall: Some("demo.market"),
            },
            MarketplaceCase {
                listings: vec![not_installed],
                pending: Some(&pending),
                error: None,
                confirm_uninstall: None,
            },
        ];
        for MarketplaceCase {
            listings,
            pending,
            error,
            confirm_uninstall,
        } in cases
        {
            let mut forms = BTreeMap::new();
            let mut view = SettingsView {
                page: SettingsPage::Marketplace,
                settings: &settings,
                status: Some(("测试状态", false)),
                dnd_state: DndState::OFF,
                clock: LocalClock::new(1_000_000, 18 * 60, 0),
                plugins: PluginsView {
                    summaries: &[],
                    forms: &mut forms,
                    selected: None,
                    scroll_to_selected: false,
                    probe: PluginProbeView::default(),
                },
                marketplace: MarketplaceView {
                    listings: &listings,
                    auto_update: true,
                    busy: true,
                    error,
                    pending,
                    confirm_uninstall,
                    filter: None,
                },
                history: HistoryView {
                    store: &history,
                    filter: None,
                    clear_confirm: false,
                },
                todos: &todos,
                minibar_status: MiniBarStatusView::default(),
                update: UpdateView {
                    status: &UpdateStatus::default(),
                    current_version: env!("CARGO_PKG_VERSION"),
                    debug_blocked: false,
                },
            };
            let ctx = egui::Context::default();
            crate::ui::theme::install_fonts(&ctx);
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let action = settings_page(ui, &mut view);
                    assert!(action.is_none(), "集市页首帧不应产生操作");
                });
            });
        }
    }

    /// 回归：集市页已安装条目的「卸载」按钮点击后必须返回确认操作，
    /// 而不是像当前实现这样没有任何反应。
    #[test]
    fn marketplace_uninstall_click_requests_confirmation() {
        use crate::core::marketplace::{InstallState, MarketplaceEntry, MarketplaceListing};
        use crate::core::plugins::manifest::{HttpPermissions, Permissions, PluginKind};

        let dir = TempDir::new("marketplace-uninstall-click");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let settings = Settings::default();
        let make_entry = |id: &str| MarketplaceEntry {
            id: id.to_owned(),
            kind: PluginKind::Declarative,
            category: PluginCategory::Other,
            name: format!("集市演示 {id}"),
            summary: "服务健康提醒".to_owned(),
            version: "1.2.0".to_owned(),
            api_version: 1,
            min_app_version: None,
            zip: "https://market.example/demo.zip".to_owned(),
            sha256: "a".repeat(64),
            size: None,
            permissions: Permissions {
                http: HttpPermissions {
                    hosts: vec!["api.example.com".to_owned()],
                    methods: vec!["GET".to_owned()],
                },
            },
        };
        // 15 条已安装条目：模拟真实集市长度，确认卡必须仍然立即可见。
        let listings: Vec<MarketplaceListing> = (0..15)
            .map(|index| MarketplaceListing {
                entry: make_entry(&format!("demo.{index}")),
                state: InstallState::Installed,
            })
            .collect();

        let mut forms = BTreeMap::new();
        let mut view = SettingsView {
            page: SettingsPage::Marketplace,
            settings: &settings,
            status: None,
            dnd_state: DndState::OFF,
            clock: LocalClock::new(1_000_000, 18 * 60, 0),
            plugins: PluginsView {
                summaries: &[],
                forms: &mut forms,
                selected: None,
                scroll_to_selected: false,
                probe: PluginProbeView::default(),
            },
            marketplace: MarketplaceView {
                listings: &listings,
                auto_update: true,
                busy: false,
                error: None,
                pending: None,
                confirm_uninstall: None,
                filter: None,
            },
            history: HistoryView {
                store: &history,
                filter: None,
                clear_confirm: false,
            },
            todos: &todos,
            minibar_status: MiniBarStatusView::default(),
            update: UpdateView {
                status: &UpdateStatus::default(),
                current_version: env!("CARGO_PKG_VERSION"),
                debug_blocked: false,
            },
        };

        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1080.0, 720.0));
        let uninstall = t("settings.marketplace.uninstall");

        // 首帧定位「卸载」按钮文字的屏幕坐标。
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = settings_page(ui, &mut view);
                });
            },
        );
        // 取最靠上的「卸载」按钮，保证命中的是列表里第一条插件。
        let mut target = None;
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(text) = &clipped.shape {
                if text.galley.text() == uninstall {
                    let center = text.pos + text.galley.size() / 2.0;
                    if target.is_none_or(|current: egui::Pos2| center.y < current.y) {
                        target = Some(center);
                    }
                }
            }
        }
        let uninstall_pos = target.expect("应渲染卸载按钮");
        assert!(
            screen.contains(uninstall_pos),
            "卸载按钮应在可视区域内：{uninstall_pos:?}"
        );

        // 按下再松开，驱动真实点击路径。
        let mut action = None;
        for pressed in [true, false] {
            let events = vec![
                egui::Event::PointerMoved(uninstall_pos),
                egui::Event::PointerButton {
                    pos: uninstall_pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ];
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        action = settings_page(ui, &mut view);
                    });
                },
            );
        }
        let clicked_id = match action {
            Some(SettingsAction::RequestMarketplaceUninstall(id)) => id,
            other => panic!("点击卸载应请求确认，实际：{other:?}"),
        };
        assert_eq!(clicked_id, "demo.0", "应点击列表首条的卸载按钮");

        // 确认弹窗首帧是 egui sizing pass，先空跑一帧再断言渲染帧。
        view.marketplace.confirm_uninstall = Some(clicked_id.as_str());
        let confirm_input = || egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let _ = ctx.run(confirm_input(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = settings_page(ui, &mut view);
            });
        });
        let output = ctx.run(confirm_input(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = settings_page(ui, &mut view);
            });
        });
        let confirm_label = t("settings.marketplace.uninstall_yes");
        let mut found = false;
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(text) = &clipped.shape {
                if text.galley.text() == confirm_label {
                    // 确认弹窗居中覆盖，位置与列表无关，只需在当前屏幕内可见。
                    assert!(
                        screen.contains(text.pos),
                        "卸载确认应在当前屏幕内可见：{:?}",
                        text.pos
                    );
                    found = true;
                }
            }
        }
        assert!(found, "应渲染卸载确认按钮");
    }

    /// 集市卡片网格每行最多 3 张：同类条目前三个应同行。
    #[test]
    fn marketplace_cards_use_three_columns() {
        use crate::core::marketplace::{InstallState, MarketplaceEntry, MarketplaceListing};
        use crate::core::plugins::manifest::{
            HttpPermissions, Permissions, PluginCategory, PluginKind,
        };

        let dir = TempDir::new("marketplace-columns");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let settings = Settings::default();
        let entry = |name: &str| MarketplaceEntry {
            id: name.to_owned(),
            kind: PluginKind::Declarative,
            category: PluginCategory::Other,
            name: name.to_owned(),
            summary: String::new(),
            version: "1.0.0".to_owned(),
            api_version: 1,
            min_app_version: None,
            zip: "https://market.example/x.zip".to_owned(),
            sha256: "a".repeat(64),
            size: None,
            permissions: Permissions {
                http: HttpPermissions {
                    hosts: vec![],
                    methods: vec![],
                },
            },
        };
        let listings: Vec<MarketplaceListing> = ["集市一", "集市二", "集市三"]
            .iter()
            .map(|name| MarketplaceListing {
                entry: entry(name),
                state: InstallState::NotInstalled,
            })
            .collect();
        let mut forms = BTreeMap::new();
        let mut view = SettingsView {
            page: SettingsPage::Marketplace,
            settings: &settings,
            status: None,
            dnd_state: DndState::OFF,
            clock: LocalClock::new(1_000_000, 18 * 60, 0),
            plugins: PluginsView {
                summaries: &[],
                forms: &mut forms,
                selected: None,
                scroll_to_selected: false,
                probe: PluginProbeView::default(),
            },
            marketplace: MarketplaceView {
                listings: &listings,
                auto_update: false,
                busy: false,
                error: None,
                pending: None,
                confirm_uninstall: None,
                filter: None,
            },
            history: HistoryView {
                store: &history,
                filter: None,
                clear_confirm: false,
            },
            todos: &todos,
            minibar_status: MiniBarStatusView::default(),
            update: UpdateView {
                status: &UpdateStatus::default(),
                current_version: env!("CARGO_PKG_VERSION"),
                debug_blocked: false,
            },
        };
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1080.0, 720.0));
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = settings_page(ui, &mut view);
                });
            },
        );
        let texts: Vec<(String, egui::Rect)> = output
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
        let y_of = |name: &str| {
            texts
                .iter()
                .find(|(text, _)| text.trim() == name)
                .map(|(_, rect)| rect.center().y)
                .unwrap_or_else(|| panic!("缺少条目名 {name}：{texts:?}"))
        };
        assert!(
            (y_of("集市一") - y_of("集市二")).abs() < 1.0,
            "前两张卡片应同行：{texts:?}"
        );
        assert!(
            (y_of("集市一") - y_of("集市三")).abs() < 1.0,
            "三张卡片应同行：{texts:?}"
        );
    }

    #[test]
    fn marketplace_filter_hides_other_categories() {
        use crate::core::marketplace::{InstallState, MarketplaceEntry, MarketplaceListing};
        use crate::core::plugins::manifest::{HttpPermissions, Permissions, PluginKind};
        let dir = TempDir::new("marketplace-filter");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let settings = Settings::default();
        let entry = |name: &str, category: PluginCategory| MarketplaceEntry {
            id: name.to_owned(),
            kind: PluginKind::Declarative,
            category,
            name: name.to_owned(),
            summary: String::new(),
            version: "1.0.0".to_owned(),
            api_version: 1,
            min_app_version: None,
            zip: "https://market.example/x.zip".to_owned(),
            sha256: "a".repeat(64),
            size: None,
            permissions: Permissions {
                http: HttpPermissions {
                    hosts: vec![],
                    methods: vec![],
                },
            },
        };
        let listings = vec![
            MarketplaceListing {
                entry: entry("ai.plugin", PluginCategory::AiBalance),
                state: InstallState::NotInstalled,
            },
            MarketplaceListing {
                entry: entry("comp.plugin", PluginCategory::Middleware),
                state: InstallState::NotInstalled,
            },
        ];
        let mut forms = BTreeMap::new();
        let mut view = SettingsView {
            page: SettingsPage::Marketplace,
            settings: &settings,
            status: None,
            dnd_state: DndState::OFF,
            clock: LocalClock::new(1_000_000, 18 * 60, 0),
            plugins: PluginsView {
                summaries: &[],
                forms: &mut forms,
                selected: None,
                scroll_to_selected: false,
                probe: PluginProbeView::default(),
            },
            marketplace: MarketplaceView {
                listings: &listings,
                auto_update: false,
                busy: false,
                error: None,
                pending: None,
                confirm_uninstall: None,
                filter: Some(PluginCategory::AiBalance),
            },
            history: HistoryView {
                store: &history,
                filter: None,
                clear_confirm: false,
            },
            todos: &todos,
            minibar_status: MiniBarStatusView::default(),
            update: UpdateView {
                status: &UpdateStatus::default(),
                current_version: env!("CARGO_PKG_VERSION"),
                debug_blocked: false,
            },
        };
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = settings_page(ui, &mut view);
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
        assert!(
            texts.iter().any(|text| text.trim() == "ai.plugin"),
            "选中分类应显示：{texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text.trim() == "comp.plugin"),
            "未选中分类应隐藏：{texts:?}"
        );
    }

    #[test]
    fn marketplace_groups_listings_by_category_rank() {
        use crate::core::marketplace::{InstallState, MarketplaceEntry, MarketplaceListing};
        use crate::core::plugins::manifest::{HttpPermissions, Permissions, PluginKind};
        let dir = TempDir::new("marketplace-groups");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let settings = Settings::default();
        let entry = |name: &str, category: PluginCategory| MarketplaceEntry {
            id: name.to_owned(),
            kind: PluginKind::Declarative,
            category,
            name: name.to_owned(),
            summary: String::new(),
            version: "1.0.0".to_owned(),
            api_version: 1,
            min_app_version: None,
            zip: "https://market.example/x.zip".to_owned(),
            sha256: "a".repeat(64),
            size: None,
            permissions: Permissions {
                http: HttpPermissions {
                    hosts: vec![],
                    methods: vec![],
                },
            },
        };
        // 故意乱序，验证按 rank 分组而非索引顺序。
        let listings = vec![
            MarketplaceListing {
                entry: entry("mw.plugin", PluginCategory::Middleware),
                state: InstallState::NotInstalled,
            },
            MarketplaceListing {
                entry: entry("weather.plugin", PluginCategory::Weather),
                state: InstallState::NotInstalled,
            },
            MarketplaceListing {
                entry: entry("ai.plugin", PluginCategory::AiBalance),
                state: InstallState::NotInstalled,
            },
            MarketplaceListing {
                entry: entry("other.plugin", PluginCategory::Other),
                state: InstallState::NotInstalled,
            },
        ];
        let mut forms = BTreeMap::new();
        let mut view = SettingsView {
            page: SettingsPage::Marketplace,
            settings: &settings,
            status: None,
            dnd_state: DndState::OFF,
            clock: LocalClock::new(1_000_000, 18 * 60, 0),
            plugins: PluginsView {
                summaries: &[],
                forms: &mut forms,
                selected: None,
                scroll_to_selected: false,
                probe: PluginProbeView::default(),
            },
            marketplace: MarketplaceView {
                listings: &listings,
                auto_update: false,
                busy: false,
                error: None,
                pending: None,
                confirm_uninstall: None,
                filter: None,
            },
            history: HistoryView {
                store: &history,
                filter: None,
                clear_confirm: false,
            },
            todos: &todos,
            minibar_status: MiniBarStatusView::default(),
            update: UpdateView {
                status: &UpdateStatus::default(),
                current_version: env!("CARGO_PKG_VERSION"),
                debug_blocked: false,
            },
        };
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = settings_page(ui, &mut view);
            });
        });
        let positioned: Vec<(String, f32)> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) => {
                    Some((shape.galley.text().to_owned(), shape.pos.y))
                }
                _ => None,
            })
            .collect();
        let header_y = |key: &'static str| {
            positioned
                .iter()
                .find(|(text, _)| text.trim() == t(key))
                .map(|(_, y)| *y)
                .unwrap_or_else(|| panic!("缺少分类说明 {key}：{positioned:?}"))
        };
        let weather = header_y("plugins.category.desc.weather");
        let ai = header_y("plugins.category.desc.ai_balance");
        let middleware = header_y("plugins.category.desc.middleware");
        let other = header_y("plugins.category.desc.other");
        assert!(
            weather < ai && ai < middleware && middleware < other,
            "集市分组应按 rank 顺序（天气→AI 余量→中间件→其他）：{weather} {ai} {middleware} {other}"
        );
    }

    #[test]
    fn nav_group_keys_have_expected_copy() {
        assert_eq!(t("settings.nav.group.general"), "常规");
        assert_eq!(t("settings.nav.group.notifications"), "通知与提醒");
        assert_eq!(t("settings.nav.group.monitoring"), "监控");
        assert_eq!(t("settings.nav.group.extensions"), "扩展");
        assert_eq!(t("settings.nav.group.experimental"), "实验性功能");
    }

    /// 左侧导航按新分类重排：常规 / 通知与提醒 / 监控 / 扩展 / 实验性，
    /// 关于与更新保持底部固定；免打扰 / 性能与电量两个新页接入导航。
    #[test]
    fn nav_groups_follow_new_classification() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1080.0, 720.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::SidePanel::left("settings-nav")
                    .resizable(false)
                    .exact_width(180.0)
                    .show(ctx, |ui| {
                        let palette = widgets::palette(ui);
                        let _ = nav_sidebar(ui, SettingsPage::General, &palette);
                    });
            },
        );
        let positioned: Vec<(String, f32)> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) => {
                    Some((shape.galley.text().to_owned(), shape.pos.y))
                }
                _ => None,
            })
            .collect();
        let y_of = |text: &str| {
            positioned
                .iter()
                .find(|(candidate, _)| candidate == text)
                .map(|(_, y)| *y)
                .unwrap_or_else(|| panic!("导航缺少文案 {text}：{positioned:?}"))
        };

        let groups: [(&str, &[SettingsPage]); 5] = [
            ("常规", &[SettingsPage::General]),
            (
                "通知与提醒",
                &[
                    SettingsPage::Appearance,
                    SettingsPage::Sound,
                    SettingsPage::Dnd,
                    SettingsPage::KeyHint,
                    SettingsPage::Reminders,
                    SettingsPage::History,
                ],
            ),
            (
                "监控",
                &[
                    SettingsPage::Todos,
                    SettingsPage::Performance,
                    SettingsPage::PreviewCards,
                    SettingsPage::MiniBar,
                ],
            ),
            ("扩展", &[SettingsPage::Plugins, SettingsPage::Marketplace]),
            ("实验性功能", &[SettingsPage::Experimental]),
        ];

        let about_y = y_of("关于与更新");
        let mut previous_header_y = f32::MIN;
        for (index, (group_label, members)) in groups.iter().enumerate() {
            let header_y = y_of(group_label);
            assert!(
                header_y > previous_header_y,
                "分组顺序错误：{group_label} 应在前一组之后"
            );
            let next_header_y = if index + 1 < groups.len() {
                y_of(groups[index + 1].0)
            } else {
                about_y
            };
            for page in *members {
                let member_y = y_of(t(page_label_key(*page)));
                assert!(
                    member_y > header_y && member_y < next_header_y,
                    "{group_label} 分组成员 {} 位置越界：{member_y} 不在 ({header_y}, {next_header_y})",
                    t(page_label_key(*page))
                );
            }
            previous_header_y = header_y;
        }
        assert!(about_y > previous_header_y, "关于与更新应固定在导航底部");

        let glyphs: Vec<char> = positioned
            .iter()
            .filter(|(text, _)| text.chars().count() == 1)
            .map(|(text, _)| text.chars().next().expect("单字符"))
            .collect();
        for glyph in [NavIcon::Dnd.glyph(), NavIcon::Performance.glyph()] {
            assert!(
                glyphs.contains(&glyph),
                "导航缺少图标码位 {glyph:?}：{glyphs:?}"
            );
        }
    }

    /// 驱动设置窗口的测试台：复用同一 ctx 与夹具，逐帧渲染并收集文字位置。
    struct SettingsNavHarness {
        _dir: TempDir,
        settings: Settings,
        history: HistoryStore,
        todos: TodoStore,
        update: UpdateStatus,
        forms: BTreeMap<String, FormDraft>,
        marketplace_confirm_uninstall: Option<String>,
    }

    impl SettingsNavHarness {
        fn new() -> Self {
            let dir = TempDir::new("settings-nav-harness");
            let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
            let (history, _) = HistoryStore::load(&paths.history_file);
            let (todos, _) = TodoStore::load(&paths.todos_file);
            Self {
                _dir: dir,
                settings: Settings::default(),
                history,
                todos,
                update: UpdateStatus::default(),
                forms: BTreeMap::new(),
                marketplace_confirm_uninstall: None,
            }
        }

        fn frame(
            &mut self,
            ctx: &egui::Context,
            page: SettingsPage,
            events: Vec<egui::Event>,
        ) -> (Option<SettingsAction>, Vec<(String, egui::Rect)>) {
            let settings = &self.settings;
            let history = &self.history;
            let todos = &self.todos;
            let update = &self.update;
            let forms = &mut self.forms;
            let confirm_uninstall = self.marketplace_confirm_uninstall.as_deref();
            let mut action = None;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1080.0, 720.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut view = SettingsView {
                            page,
                            settings,
                            status: None,
                            dnd_state: DndState::OFF,
                            clock: LocalClock::new(1_000_000, 18 * 60, 0),
                            plugins: PluginsView {
                                summaries: &[],
                                forms,
                                selected: None,
                                scroll_to_selected: false,
                                probe: PluginProbeView::default(),
                            },
                            marketplace: MarketplaceView {
                                listings: &[],
                                auto_update: false,
                                busy: false,
                                error: None,
                                pending: None,
                                confirm_uninstall,
                                filter: None,
                            },
                            history: HistoryView {
                                store: history,
                                filter: None,
                                clear_confirm: false,
                            },
                            todos,
                            minibar_status: MiniBarStatusView::default(),
                            update: UpdateView {
                                status: update,
                                current_version: "0.1.0",
                                debug_blocked: false,
                            },
                        };
                        action = settings_page(ui, &mut view);
                    });
                },
            );
            let mut texts = Vec::new();
            for clipped in &output.shapes {
                if let egui::epaint::Shape::Text(shape) = &clipped.shape {
                    texts.push((
                        shape.galley.text().to_owned(),
                        shape.galley.rect.translate(shape.pos.to_vec2()),
                    ));
                }
            }
            (action, texts)
        }
    }

    fn pointer_click(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            },
        ]
    }

    /// 取内容区页标题的顶部 y：导航条目与页标题可能同名，页标题始终位于最上方。
    fn page_title_y(texts: &[(String, egui::Rect)], page: SettingsPage) -> f32 {
        texts
            .iter()
            .filter(|(text, _)| text == page_title(page))
            .map(|(_, rect)| rect.top())
            .min_by(f32::total_cmp)
            .unwrap_or_else(|| panic!("缺少页标题：{}", page_title(page)))
    }

    /// 导航选中指示块是跨分组滑动的弹簧：首帧在选中行、切页后从旧行单调滑向新行不过冲，
    /// 跨分组到「关于与更新」同样滑到底部。
    #[test]
    fn nav_indicator_springs_across_groups_and_about() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let mut harness = SettingsNavHarness::new();
        let mut page = SettingsPage::General;
        let (_, texts) = harness.frame(&ctx, page, vec![]);
        let key = nav_indicator_spring_key();
        let initial = ctx
            .data(|data| data.get_temp::<Spring>(key))
            .expect("导航应写入指示块弹簧");
        assert!(
            (initial.pos - initial.target).abs() < 1e-4,
            "首帧指示块应已在选中行（终态）：{initial:?}"
        );

        let appearance_center = texts
            .iter()
            .find(|(text, _)| text == t(page_label_key(SettingsPage::Appearance)))
            .map(|(_, rect)| rect.center())
            .expect("应绘制外观导航项");
        let (action, _) = harness.frame(&ctx, page, pointer_click(appearance_center));
        assert_eq!(
            action,
            Some(SettingsAction::ShowPage(SettingsPage::Appearance))
        );
        page = SettingsPage::Appearance;
        harness.frame(&ctx, page, vec![]);
        let first = ctx.data(|data| data.get_temp::<Spring>(key)).unwrap();
        assert!(
            first.target > initial.target + 20.0,
            "目标应移到下方的新选中行：{first:?}"
        );
        assert!(
            first.pos < first.target - 5.0,
            "指示块应从旧位置起步而不是跳变：{first:?}"
        );

        let mut prev = first;
        for _ in 0..180 {
            harness.frame(&ctx, page, vec![]);
            let now = ctx.data(|data| data.get_temp::<Spring>(key)).unwrap();
            assert!(now.pos >= prev.pos - 1e-5, "指示块应向下单调滑动：{now:?}");
            assert!(now.pos <= now.target + 0.01, "标准弹簧不得过冲：{now:?}");
            prev = now;
        }
        assert!(
            (prev.pos - prev.target).abs() < 0.1,
            "指示块应收敛到新选中行：{prev:?}"
        );

        page = SettingsPage::About;
        harness.frame(&ctx, page, vec![]);
        let about_first = ctx.data(|data| data.get_temp::<Spring>(key)).unwrap();
        assert!(
            about_first.target > prev.target + 50.0,
            "目标应移到最底部的关于行：{about_first:?}"
        );
        for _ in 0..260 {
            harness.frame(&ctx, page, vec![]);
        }
        let settled = ctx.data(|data| data.get_temp::<Spring>(key)).unwrap();
        assert!(
            (settled.pos - settled.target).abs() < 0.1,
            "跨分组到底部应滑到并停在关于行：{settled:?}"
        );
    }

    /// 设置页切换：按导航方向带 6px 微位移淡入；途中再切从当前位移继续；减少动效无位移且指示块直接到位。
    #[test]
    fn page_switch_fades_in_with_direction_and_reduced_motion() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let mut harness = SettingsNavHarness::new();

        let (_, texts) = harness.frame(&ctx, SettingsPage::General, vec![]);
        let general_y = page_title_y(&texts, SettingsPage::General);

        // 切到导航下方（外观）：内容从 +6px 上移进入。
        let (_, first) = harness.frame(&ctx, SettingsPage::Appearance, vec![]);
        let enter_y = page_title_y(&first, SettingsPage::Appearance);
        for _ in 0..30 {
            harness.frame(&ctx, SettingsPage::Appearance, vec![]);
        }
        let (_, settled) = harness.frame(&ctx, SettingsPage::Appearance, vec![]);
        let settled_y = page_title_y(&settled, SettingsPage::Appearance);
        assert!(
            enter_y > settled_y + 1.0,
            "下方页应从下往上进入：首帧 {enter_y} 应大于终态 {settled_y}"
        );

        // 切回导航上方（通用）：内容从 −6px 下移进入。
        let (_, first_up) = harness.frame(&ctx, SettingsPage::General, vec![]);
        let enter_up_y = page_title_y(&first_up, SettingsPage::General);
        for _ in 0..30 {
            harness.frame(&ctx, SettingsPage::General, vec![]);
        }
        let (_, settled_up) = harness.frame(&ctx, SettingsPage::General, vec![]);
        let settled_up_y = page_title_y(&settled_up, SettingsPage::General);
        assert!(
            enter_up_y < settled_up_y - 1.0,
            "上方页应从上往下进入：首帧 {enter_up_y} 应小于终态 {settled_up_y}"
        );
        assert!(
            (settled_up_y - general_y).abs() < 0.01,
            "终态标题位置应回到原处：{settled_up_y} vs {general_y}"
        );

        // 可打断：切到外观后立刻改切通用，位移从当前值继续，不跳到 −6px 起点。
        harness.frame(&ctx, SettingsPage::Appearance, vec![]);
        let (_, interrupted) = harness.frame(&ctx, SettingsPage::General, vec![]);
        let interrupted_y = page_title_y(&interrupted, SettingsPage::General);
        assert!(
            interrupted_y > settled_up_y - 1.0,
            "中途改目标应从当前位移继续：{interrupted_y} vs 终态 {settled_up_y}"
        );
        for _ in 0..30 {
            harness.frame(&ctx, SettingsPage::General, vec![]);
        }

        // 减少动效：只淡入不位移，指示块直接到位。
        use crate::core::config::EffectiveMotion;
        let reduced_ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&reduced_ctx);
        motion::set_effective(&reduced_ctx, EffectiveMotion::Reduced);
        let mut reduced = SettingsNavHarness::new();
        reduced.frame(&reduced_ctx, SettingsPage::General, vec![]);
        let (_, first_reduced) = reduced.frame(&reduced_ctx, SettingsPage::Appearance, vec![]);
        let reduced_enter_y = page_title_y(&first_reduced, SettingsPage::Appearance);
        for _ in 0..20 {
            reduced.frame(&reduced_ctx, SettingsPage::Appearance, vec![]);
        }
        let (_, reduced_settled) = reduced.frame(&reduced_ctx, SettingsPage::Appearance, vec![]);
        let reduced_settled_y = page_title_y(&reduced_settled, SettingsPage::Appearance);
        assert!(
            (reduced_enter_y - reduced_settled_y).abs() < 0.01,
            "减少动效下切换只淡入、不位移：{reduced_enter_y} vs {reduced_settled_y}"
        );
        let key = nav_indicator_spring_key();
        reduced.frame(&reduced_ctx, SettingsPage::About, vec![]);
        let spring = reduced_ctx
            .data(|data| data.get_temp::<Spring>(key))
            .unwrap();
        assert!(
            (spring.pos - spring.target).abs() < 1e-4,
            "减少动效下指示块应直接到位：{spring:?}"
        );
    }

    /// 集市卸载确认框：点遮罩不关闭；Esc 先播退场动画，结束后取消卸载。
    #[test]
    fn marketplace_uninstall_confirm_escape_cancels_after_exit() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let mut harness = SettingsNavHarness::new();
        harness.marketplace_confirm_uninstall = Some("demo.market".to_owned());
        let cancel_label = t("settings.marketplace.cancel");

        // 首帧 sizing pass + 稳定帧。
        harness.frame(&ctx, SettingsPage::Marketplace, vec![]);
        let (_, texts) = harness.frame(&ctx, SettingsPage::Marketplace, vec![]);
        assert!(
            texts.iter().any(|(text, _)| text == cancel_label),
            "应渲染卸载确认弹窗：{texts:?}"
        );

        // 点遮罩角落：不关闭、无动作。
        let (action, _) = harness.frame(
            &ctx,
            SettingsPage::Marketplace,
            pointer_click(egui::pos2(4.0, 4.0)),
        );
        assert_eq!(action, None, "点遮罩不应产生动作");
        let (_, texts) = harness.frame(&ctx, SettingsPage::Marketplace, vec![]);
        assert!(
            texts.iter().any(|(text, _)| text == cancel_label),
            "点遮罩不应关闭确认弹窗"
        );

        // Esc：先退场，动画结束后才发取消动作。
        let escape = vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }];
        let (action, texts) = harness.frame(&ctx, SettingsPage::Marketplace, escape);
        assert_eq!(action, None, "Esc 帧只发起退场，不立刻发动作");
        assert!(
            texts.iter().any(|(text, _)| text == cancel_label),
            "退场动画期间确认弹窗仍应可见"
        );
        let mut finished = None;
        for _ in 0..16 {
            let (action, texts) = harness.frame(&ctx, SettingsPage::Marketplace, vec![]);
            if action.is_some() {
                finished = Some((action, texts));
                break;
            }
            assert!(
                texts.iter().any(|(text, _)| text == cancel_label),
                "退场动画未结束前确认弹窗应继续呈现"
            );
        }
        let (action, texts) = finished.expect("Esc 退场结束后应发出取消动作");
        assert_eq!(action, Some(SettingsAction::CancelMarketplaceUninstall));
        assert!(
            !texts.iter().any(|(text, _)| text == cancel_label),
            "退场结束后确认弹窗内容应移除"
        );
    }
}
