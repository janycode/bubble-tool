//! 设置窗口：通用/外观页与通知历史页。

use std::collections::BTreeMap;

use eframe::egui::{self, vec2, CornerRadius, RichText, Sense, Stroke, StrokeKind};
use serde_json::Value;

use crate::core::config::{
    AppPaths, KeyHintPreset, MiniBarItem, MiniBarSettings, PerformanceSettings, Settings,
    SoundChoice, BATTERY_URGENT_PERCENT_MAX, BATTERY_URGENT_PERCENT_MIN, BATTERY_WARN_PERCENT_MAX,
    BATTERY_WARN_PERCENT_MIN, DISK_FREE_PERCENT_MAX, DISK_FREE_PERCENT_MIN,
    KEYHINT_CUSTOM_RULES_MAX, OPACITY_PERCENT_MAX, OPACITY_PERCENT_MIN,
    PERFORMANCE_LOAD_PERCENT_MAX, PERFORMANCE_LOAD_PERCENT_MIN, PERFORMANCE_SUSTAIN_MINUTES_MAX,
    PERFORMANCE_SUSTAIN_MINUTES_MIN, VOLUME_PERCENT_MAX, VOLUME_PERCENT_MIN, WARNING_SECONDS_MAX,
    WARNING_SECONDS_MIN,
};
use crate::core::dnd::{self, DndState, LocalClock};
use crate::core::history::{self, HistoryEntry, HistoryLoadOutcome, HistoryStore};
use crate::core::keyhint::Chord;
use crate::core::marketplace::{
    InstallPermissionView, InstallState, MarketplaceError, MarketplaceListing,
};
use crate::core::notify::channel::ChannelPreference;
use crate::core::notify::Severity;
use crate::core::plugins::manifest::{ConfigField, ConfigFieldType};
use crate::core::plugins::runtime::PluginSummary;
use crate::core::todos::{self, TodoLoadOutcome, TodoStore};
use crate::core::updater::{UpdateChannel, UpdatePhase, UpdateStatus};
use crate::i18n::{fill, t};
use crate::ui::bubble::layout::Anchor;
use crate::ui::minibar::EmbedFallback;
use crate::ui::plugin_form::FormDraft;

/// 九宫格选择器的单格边长与格间距（逻辑点）。
const ANCHOR_CELL: f32 = 34.0;
const ANCHOR_GAP: f32 = 6.0;
/// 格内迷你气泡尺寸与内缩，用于预览真实停靠位置。
const ANCHOR_MINI: egui::Vec2 = vec2(12.0, 7.0);
const ANCHOR_MINI_INSET: f32 = 4.0;
/// 抑制记录的提示色（琥珀色）。
const SUPPRESSED_COLOR: egui::Color32 = egui::Color32::from_rgb(190, 120, 30);
/// 损坏提示的警告色（红色）。
const WARNING_COLOR: egui::Color32 = egui::Color32::from_rgb(200, 90, 60);

/// 设置窗口的页签。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SettingsPage {
    #[default]
    General,
    Todos,
    Sound,
    MiniBar,
    Plugins,
    Marketplace,
    KeyHint,
    History,
    About,
}

/// 设置页返回的操作，由 `BubbleApp` 执行副作用（写注册表、落盘、打开目录、发通知）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsAction {
    SetAutostart(bool),
    SetAnchor(Anchor),
    SetFollowCursorMonitor(bool),
    SetOpacity(u8),
    SetWarningSeconds(u8),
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
    SavePluginConfig {
        id: String,
        values: BTreeMap<String, Value>,
    },
    ReloadPlugins,
    RefreshMarketplace,
    SetMarketplaceAutoUpdate(bool),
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
    },
    SetTodoDone {
        id: u64,
        done: bool,
    },
    DeleteTodo(u64),
    OpenDataDir,
    OpenLogsDir,
    SendTestNotification,
    SendSystemTestNotification,
    SendMergeDemo,
    SendCooldownDemo,
    SendQueueDemo,
    ShowPage(SettingsPage),
    SetHistoryFilter(Option<Severity>),
    RequestClearHistory,
    CancelClearHistory,
    ConfirmClearHistory,
    SetUpdateChannel(UpdateChannel),
    SetUpdateAutoCheck(bool),
    SetUpdateAutoDownload(bool),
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

/// 插件页的视图状态。
pub struct PluginsView<'a> {
    pub summaries: &'a [PluginSummary],
    /// 每个插件的配置表单草稿，首次展开配置时创建。
    pub forms: &'a mut BTreeMap<String, FormDraft>,
    /// 从预览卡片跳转时要定位的插件 id；`None` 为普通进入插件页。
    pub selected: Option<&'a str>,
    /// 是否把选中插件滚动到可见区域（跳转后的首次绘制）。
    pub scroll_to_selected: bool,
}

/// 选中判断独立成函数：`forms` 可变借用期间无法再借用整个 [`PluginsView`]。
fn plugin_is_selected(selected: Option<&str>, id: &str) -> bool {
    selected == Some(id)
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
}

/// 集市错误码 → 文案；未知码回退通用失败文案。
fn marketplace_error_label(code: &str) -> &'static str {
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
    pub paths: &'a AppPaths,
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

/// 绘制设置窗口：顶部页签 + 当前页内容。
pub fn settings_page(ui: &mut egui::Ui, view: &mut SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        if ui
            .selectable_label(
                view.page == SettingsPage::General,
                t("settings.tab.general"),
            )
            .clicked()
        {
            action = Some(SettingsAction::ShowPage(SettingsPage::General));
        }
        if ui
            .selectable_label(view.page == SettingsPage::Todos, t("settings.tab.todos"))
            .clicked()
        {
            action = Some(SettingsAction::ShowPage(SettingsPage::Todos));
        }
        if ui
            .selectable_label(view.page == SettingsPage::Sound, t("settings.tab.sound"))
            .clicked()
        {
            action = Some(SettingsAction::ShowPage(SettingsPage::Sound));
        }
        if ui
            .selectable_label(
                view.page == SettingsPage::MiniBar,
                t("settings.tab.minibar"),
            )
            .clicked()
        {
            action = Some(SettingsAction::ShowPage(SettingsPage::MiniBar));
        }
        if ui
            .selectable_label(
                view.page == SettingsPage::Plugins,
                t("settings.tab.plugins"),
            )
            .clicked()
        {
            action = Some(SettingsAction::ShowPage(SettingsPage::Plugins));
        }
        if ui
            .selectable_label(
                view.page == SettingsPage::Marketplace,
                t("settings.tab.marketplace"),
            )
            .clicked()
        {
            action = Some(SettingsAction::ShowPage(SettingsPage::Marketplace));
        }
        if ui
            .selectable_label(
                view.page == SettingsPage::KeyHint,
                t("settings.tab.keyhint"),
            )
            .clicked()
        {
            action = Some(SettingsAction::ShowPage(SettingsPage::KeyHint));
        }
        if ui
            .selectable_label(view.page == SettingsPage::History, t("history.title"))
            .clicked()
        {
            action = Some(SettingsAction::ShowPage(SettingsPage::History));
        }
        if ui
            .selectable_label(view.page == SettingsPage::About, t("settings.tab.about"))
            .clicked()
        {
            action = Some(SettingsAction::ShowPage(SettingsPage::About));
        }
    });
    ui.separator();

    let page_action = match view.page {
        SettingsPage::General => {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| general_body(ui, &*view))
                .inner
        }
        SettingsPage::Todos => {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| todos_body(ui, view))
                .inner
        }
        SettingsPage::Sound => {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| sound_body(ui, &*view))
                .inner
        }
        SettingsPage::MiniBar => {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| minibar_body(ui, &*view))
                .inner
        }
        SettingsPage::Plugins => {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| plugins_body(ui, view))
                .inner
        }
        SettingsPage::Marketplace => {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| marketplace_body(ui, view))
                .inner
        }
        SettingsPage::KeyHint => {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| keyhint_body(ui, view))
                .inner
        }
        SettingsPage::History => history_body(ui, view),
        SettingsPage::About => {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| about_body(ui, &*view))
                .inner
        }
    };
    page_action.or(action)
}

fn general_body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;
    let dnd_state = view.dnd_state;
    let clock = view.clock;

    ui.horizontal(|ui| {
        ui.heading(t("app.name"));
        ui.add_space(8.0);
        ui.label(
            RichText::new(format!(
                "{} {}",
                t("settings.version"),
                env!("CARGO_PKG_VERSION")
            ))
            .weak(),
        );
    });
    ui.separator();
    ui.heading(t("settings.general"));
    ui.add_space(4.0);

    let mut autostart = settings.general.autostart;
    if ui
        .checkbox(&mut autostart, t("settings.general.autostart"))
        .changed()
    {
        action = Some(SettingsAction::SetAutostart(autostart));
    }
    ui.label(
        RichText::new(t("settings.general.autostart_hint"))
            .weak()
            .small(),
    );
    ui.add_space(12.0);

    ui.heading(t("settings.appearance"));
    ui.add_space(4.0);
    ui.label(t("settings.appearance.anchor"));
    if let Some(anchor) = anchor_picker(ui, settings.appearance.anchor) {
        action = Some(SettingsAction::SetAnchor(anchor));
    }
    ui.label(
        RichText::new(t("settings.appearance.anchor_hint"))
            .weak()
            .small(),
    );
    ui.add_space(8.0);

    let mut follow_cursor = settings.appearance.follow_cursor_monitor;
    if ui
        .checkbox(
            &mut follow_cursor,
            t("settings.appearance.follow_cursor_monitor"),
        )
        .changed()
    {
        action = Some(SettingsAction::SetFollowCursorMonitor(follow_cursor));
    }
    ui.label(
        RichText::new(t("settings.appearance.follow_cursor_hint"))
            .weak()
            .small(),
    );
    ui.add_space(8.0);

    ui.label(t("settings.appearance.opacity"));
    if let Some(opacity) = slider_u8(
        ui,
        "opacity",
        settings.appearance.opacity_percent,
        OPACITY_PERCENT_MIN..=OPACITY_PERCENT_MAX,
        t("unit.percent"),
    ) {
        action = Some(SettingsAction::SetOpacity(opacity));
    }
    ui.label(
        RichText::new(t("settings.appearance.opacity_hint"))
            .weak()
            .small(),
    );
    ui.add_space(8.0);

    ui.label(t("settings.appearance.warning_duration"));
    if let Some(seconds) = slider_u8(
        ui,
        "warning-seconds",
        settings.appearance.warning_seconds,
        WARNING_SECONDS_MIN..=WARNING_SECONDS_MAX,
        &format!(" {}", t("unit.seconds")),
    ) {
        action = Some(SettingsAction::SetWarningSeconds(seconds));
    }
    ui.label(
        RichText::new(t("settings.appearance.warning_duration_hint"))
            .weak()
            .small(),
    );
    ui.add_space(12.0);

    ui.heading(t("settings.performance"));
    ui.add_space(4.0);
    ui.label(RichText::new(t("settings.performance.hint")).weak().small());
    ui.add_space(8.0);

    let mut performance = settings.performance.clone();
    let mut performance_changed = false;
    ui.label(t("settings.performance.cpu_threshold"));
    if let Some(percent) = slider_u8(
        ui,
        "performance-cpu",
        performance.cpu_percent,
        PERFORMANCE_LOAD_PERCENT_MIN..=PERFORMANCE_LOAD_PERCENT_MAX,
        t("unit.percent"),
    ) {
        performance.cpu_percent = percent;
        performance_changed = true;
    }
    ui.label(t("settings.performance.memory_threshold"));
    if let Some(percent) = slider_u8(
        ui,
        "performance-memory",
        performance.memory_percent,
        PERFORMANCE_LOAD_PERCENT_MIN..=PERFORMANCE_LOAD_PERCENT_MAX,
        t("unit.percent"),
    ) {
        performance.memory_percent = percent;
        performance_changed = true;
    }
    ui.label(t("settings.performance.sustain"));
    if let Some(minutes) = slider_u8(
        ui,
        "performance-sustain",
        performance.sustain_minutes,
        PERFORMANCE_SUSTAIN_MINUTES_MIN..=PERFORMANCE_SUSTAIN_MINUTES_MAX,
        &format!(" {}", t("unit.minutes")),
    ) {
        performance.sustain_minutes = minutes;
        performance_changed = true;
    }
    ui.label(t("settings.performance.disk_free"));
    if let Some(percent) = slider_u8(
        ui,
        "performance-disk",
        performance.disk_free_percent,
        DISK_FREE_PERCENT_MIN..=DISK_FREE_PERCENT_MAX,
        t("unit.percent"),
    ) {
        performance.disk_free_percent = percent;
        performance_changed = true;
    }
    ui.label(t("settings.performance.battery_warn"));
    if let Some(percent) = slider_u8(
        ui,
        "performance-battery-warn",
        performance.battery_warn_percent,
        BATTERY_WARN_PERCENT_MIN..=BATTERY_WARN_PERCENT_MAX,
        t("unit.percent"),
    ) {
        performance.battery_warn_percent = percent;
        performance_changed = true;
    }
    ui.label(t("settings.performance.battery_urgent"));
    if let Some(percent) = slider_u8(
        ui,
        "performance-battery-urgent",
        performance.battery_urgent_percent,
        BATTERY_URGENT_PERCENT_MIN..=BATTERY_URGENT_PERCENT_MAX,
        t("unit.percent"),
    ) {
        performance.battery_urgent_percent = percent;
        performance_changed = true;
    }
    if performance_changed {
        action = Some(SettingsAction::SetPerformance(performance));
    }
    ui.add_space(12.0);

    ui.heading(t("settings.dnd"));
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(t("settings.dnd.status"));
        if dnd_state.paused_manual {
            let until = settings.dnd.manual_until.unwrap_or_default();
            let label = format!(
                "{} {}",
                t("settings.dnd.paused_until"),
                dnd::format_minutes(dnd::local_minute_of_epoch(clock, until))
            );
            ui.colored_label(egui::Color32::from_rgb(210, 140, 40), label);
            if ui.button(t("settings.dnd.resume")).clicked() {
                action = Some(SettingsAction::ResumeDnd);
            }
        } else {
            ui.label(t("settings.dnd.not_paused"));
        }
    });
    if dnd_state.in_schedule {
        ui.colored_label(
            egui::Color32::from_rgb(210, 140, 40),
            t("settings.dnd.in_schedule"),
        );
    }
    if dnd_state.locked {
        ui.colored_label(
            egui::Color32::from_rgb(210, 140, 40),
            t("settings.dnd.locked"),
        );
    }
    if dnd_state.fullscreen {
        ui.colored_label(
            egui::Color32::from_rgb(210, 140, 40),
            t("settings.dnd.fullscreen"),
        );
    }
    ui.add_space(8.0);

    let mut schedule_enabled = settings.dnd.schedule.enabled;
    if ui
        .checkbox(&mut schedule_enabled, t("settings.dnd.schedule_enabled"))
        .changed()
    {
        action = Some(SettingsAction::SetDndScheduleEnabled(schedule_enabled));
    }
    ui.horizontal(|ui| {
        ui.label(t("settings.dnd.schedule_start"));
        if let Some(minutes) =
            time_of_day_editor(ui, "dnd-start", settings.dnd.schedule.start_minutes)
        {
            action = Some(SettingsAction::SetDndScheduleStart(minutes));
        }
        ui.add_space(8.0);
        ui.label(t("settings.dnd.schedule_end"));
        if let Some(minutes) = time_of_day_editor(ui, "dnd-end", settings.dnd.schedule.end_minutes)
        {
            action = Some(SettingsAction::SetDndScheduleEnd(minutes));
        }
    });
    ui.label(
        RichText::new(t("settings.dnd.schedule_hint"))
            .weak()
            .small(),
    );
    ui.add_space(12.0);

    ui.heading(t("settings.notification"));
    ui.add_space(4.0);

    ui.label(t("settings.notification.channel"));
    let mut channel = settings.notification.test_channel;
    egui::ComboBox::from_id_salt("test-source-channel")
        .selected_text(t(channel.label_key()))
        .show_ui(ui, |ui| {
            for option in ChannelPreference::ALL {
                ui.selectable_value(&mut channel, option, t(option.label_key()));
            }
        });
    if channel != settings.notification.test_channel {
        action = Some(SettingsAction::SetTestChannel(channel));
    }
    ui.label(
        RichText::new(t("settings.notification.channel_hint"))
            .weak()
            .small(),
    );
    ui.add_space(8.0);

    let mut toast_silent = settings.notification.toast_silent;
    if ui
        .checkbox(&mut toast_silent, t("settings.notification.toast_silent"))
        .changed()
    {
        action = Some(SettingsAction::SetToastSilent(toast_silent));
    }
    ui.label(
        RichText::new(t("settings.notification.toast_silent_hint"))
            .weak()
            .small(),
    );
    ui.add_space(8.0);

    ui.horizontal_wrapped(|ui| {
        if ui.button(t("settings.notification.send_test")).clicked() {
            action = Some(SettingsAction::SendTestNotification);
        }
        if ui.button(t("settings.notification.system_test")).clicked() {
            action = Some(SettingsAction::SendSystemTestNotification);
        }
    });
    ui.label(
        RichText::new(t("settings.notification.test_hint"))
            .weak()
            .small(),
    );
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button(t("settings.notification.merge_demo")).clicked() {
            action = Some(SettingsAction::SendMergeDemo);
        }
        if ui
            .button(t("settings.notification.cooldown_demo"))
            .clicked()
        {
            action = Some(SettingsAction::SendCooldownDemo);
        }
        if ui.button(t("settings.notification.queue_demo")).clicked() {
            action = Some(SettingsAction::SendQueueDemo);
        }
    });
    ui.label(
        RichText::new(t("settings.notification.demo_hint"))
            .weak()
            .small(),
    );
    ui.add_space(12.0);

    egui::Grid::new("bubble-tool-settings-paths")
        .num_columns(3)
        .spacing([10.0, 8.0])
        .show(ui, |ui| {
            ui.label(t("settings.general.data_dir"));
            ui.add(
                egui::Label::new(
                    RichText::new(view.paths.data_dir.display().to_string()).monospace(),
                )
                .truncate(),
            );
            if ui.button(t("settings.open")).clicked() {
                action = Some(SettingsAction::OpenDataDir);
            }
            ui.end_row();

            ui.label(t("settings.general.logs_dir"));
            ui.add(
                egui::Label::new(
                    RichText::new(view.paths.logs_dir.display().to_string()).monospace(),
                )
                .truncate(),
            );
            if ui.button(t("settings.open")).clicked() {
                action = Some(SettingsAction::OpenLogsDir);
            }
            ui.end_row();
        });

    ui.add_space(12.0);
    status_label(ui, view.status);

    ui.add_space(16.0);
    ui.separator();
    ui.label(RichText::new(t("settings.close_hint")).weak().small());

    action
}

/// 「关于与更新」页：版本、频道、检查节奏、状态与重启安装（plan.md §2.11、§5.15）。
fn about_body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;
    let status = view.update.status;

    ui.heading(t("settings.about"));
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(t("app.name"));
        ui.label(
            RichText::new(format!(
                "{} {}",
                t("settings.update.current_version"),
                view.update.current_version
            ))
            .weak(),
        );
    });
    ui.add_space(8.0);
    ui.separator();
    ui.add_space(4.0);

    ui.heading(t("settings.update"));
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(t("settings.update.channel"));
        let mut channel = settings.update.channel;
        egui::ComboBox::from_id_salt("update-channel")
            .selected_text(t(channel.label_key()))
            .show_ui(ui, |ui| {
                for option in UpdateChannel::ALL {
                    ui.selectable_value(&mut channel, option, t(option.label_key()));
                }
            });
        if channel != settings.update.channel {
            action = Some(SettingsAction::SetUpdateChannel(channel));
        }
    });
    ui.label(
        RichText::new(t("settings.update.channel_hint"))
            .weak()
            .small(),
    );
    ui.add_space(8.0);

    let mut auto_check = settings.update.auto_check;
    if ui
        .checkbox(&mut auto_check, t("settings.update.auto_check"))
        .changed()
    {
        action = Some(SettingsAction::SetUpdateAutoCheck(auto_check));
    }
    ui.label(
        RichText::new(t("settings.update.auto_check_hint"))
            .weak()
            .small(),
    );
    ui.add_space(4.0);

    let mut auto_download = settings.update.auto_download;
    if ui
        .checkbox(&mut auto_download, t("settings.update.auto_download"))
        .changed()
    {
        action = Some(SettingsAction::SetUpdateAutoDownload(auto_download));
    }
    ui.label(
        RichText::new(t("settings.update.auto_download_hint"))
            .weak()
            .small(),
    );
    ui.add_space(12.0);

    ui.separator();
    ui.add_space(4.0);
    let phase_key = match status.phase {
        UpdatePhase::Idle => "settings.update.phase.idle",
        UpdatePhase::Checking => "settings.update.phase.checking",
        UpdatePhase::UpToDate => "settings.update.phase.up_to_date",
        UpdatePhase::Available => "settings.update.phase.available",
        UpdatePhase::Downloading => "settings.update.phase.downloading",
        UpdatePhase::Ready => "settings.update.phase.ready",
        UpdatePhase::Skipped => "settings.update.phase.skipped",
        UpdatePhase::Failed => "settings.update.phase.failed",
    };
    let phase_color = match status.phase {
        UpdatePhase::Ready | UpdatePhase::UpToDate => egui::Color32::from_rgb(80, 150, 90),
        UpdatePhase::Failed => WARNING_COLOR,
        UpdatePhase::Available | UpdatePhase::Skipped => SUPPRESSED_COLOR,
        _ => ui.visuals().text_color(),
    };
    ui.horizontal(|ui| {
        ui.label(t("settings.update.status"));
        ui.colored_label(phase_color, t(phase_key));
    });
    ui.horizontal(|ui| {
        ui.label(t("settings.update.latest_version"));
        ui.monospace(status.latest_version.as_deref().unwrap_or("—"));
    });
    ui.horizontal(|ui| {
        ui.label(t("settings.update.last_checked"));
        match status.last_checked_unix {
            Some(timestamp) => ui.monospace(dnd::format_minutes(dnd::local_minute_of_epoch(
                view.clock, timestamp,
            ))),
            None => ui.weak(t("settings.update.never_checked")),
        };
    });

    if !status.notes.is_empty() {
        ui.add_space(4.0);
        ui.label(t("settings.update.notes"));
        ui.label(RichText::new(&status.notes).small());
    } else if matches!(status.phase, UpdatePhase::Available | UpdatePhase::Ready) {
        ui.add_space(4.0);
        ui.label(t("settings.update.notes"));
        ui.label(RichText::new(t("settings.update.no_notes")).weak().small());
    }

    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        let busy = matches!(
            status.phase,
            UpdatePhase::Checking | UpdatePhase::Downloading | UpdatePhase::Ready
        );
        if ui
            .add_enabled(!busy, egui::Button::new(t("settings.update.check_now")))
            .clicked()
        {
            action = Some(SettingsAction::CheckUpdate);
        }
        if status.phase == UpdatePhase::Available
            && ui.button(t("settings.update.download_now")).clicked()
        {
            action = Some(SettingsAction::DownloadUpdate);
        }
        if let Some(version) = status.latest_version.as_deref() {
            let already_skipped = settings.update.skipped_version.as_deref() == Some(version);
            if matches!(
                status.phase,
                UpdatePhase::Available | UpdatePhase::Ready | UpdatePhase::Skipped
            ) && !already_skipped
                && ui
                    .button(format!("{} {version}", t("settings.update.skip_version")))
                    .clicked()
            {
                action = Some(SettingsAction::SkipUpdateVersion(version.to_owned()));
            }
        }
        if status.ready.is_some()
            && ui
                .add_enabled(
                    !view.update.debug_blocked,
                    egui::Button::new(t("settings.update.restart_install")),
                )
                .clicked()
        {
            action = Some(SettingsAction::RestartAndInstall);
        }
    });
    ui.label(
        RichText::new(t("settings.update.restart_hint"))
            .weak()
            .small(),
    );

    if let Some(skipped) = settings.update.skipped_version.as_deref() {
        ui.horizontal(|ui| {
            ui.label(format!("{} {skipped}", t("settings.update.skipped_prefix")));
            if ui.button(t("settings.update.clear_skipped")).clicked() {
                action = Some(SettingsAction::ClearSkippedUpdateVersion);
            }
        });
    }

    if view.update.debug_blocked {
        ui.add_space(4.0);
        ui.colored_label(SUPPRESSED_COLOR, t("settings.update.debug_blocked"));
    }

    if let Some(error) = status.error.as_deref() {
        ui.add_space(4.0);
        ui.colored_label(
            WARNING_COLOR,
            format!("{}：{error}", t("settings.update.error")),
        );
    }

    ui.add_space(12.0);
    status_label(ui, view.status);

    ui.add_space(16.0);
    ui.separator();
    ui.label(RichText::new(t("settings.close_hint")).weak().small());

    action
}

/// 迷你条设置页：启用开关、任务栏嵌入开关、显示项多选与排序
/// （plan.md §2.7、§5.8、#25/#26）。
fn minibar_body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let minibar = &view.settings.minibar;
    let status = view.minibar_status;
    let mut action = None;
    ui.heading(t("settings.minibar"));
    ui.add_space(4.0);
    ui.label(RichText::new(t("settings.minibar.hint")).weak().small());
    ui.add_space(8.0);

    let mut enabled = minibar.enabled;
    if ui
        .checkbox(&mut enabled, t("settings.minibar.enabled"))
        .changed()
    {
        action = Some(minibar_action(
            enabled,
            minibar.embed_in_taskbar,
            minibar.items.clone(),
        ));
    }

    // 嵌入开关：仅 Win11 可勾选；Win10 明确提示只支持悬浮。
    let mut embed = minibar.embed_in_taskbar;
    if ui
        .add_enabled(
            status.embed_supported,
            egui::Checkbox::new(&mut embed, t("settings.minibar.embed")),
        )
        .changed()
    {
        action = Some(minibar_action(enabled, embed, minibar.items.clone()));
    }
    if !status.embed_supported {
        ui.label(
            RichText::new(t("settings.minibar.embed_unsupported"))
                .weak()
                .small(),
        );
    } else if minibar.enabled && minibar.embed_in_taskbar && status.fallback.is_some() {
        if let Some(reason) = status.fallback {
            ui.label(RichText::new(t(reason.message_key())).color(WARNING_COLOR));
        }
    } else {
        ui.label(
            RichText::new(t("settings.minibar.embed_hint"))
                .weak()
                .small(),
        );
    }
    ui.add_space(12.0);
    ui.label(t("settings.minibar.items"));
    ui.add_space(4.0);

    // 已选项：按配置顺序展示，可取消或与相邻项换位。
    for (index, item) in minibar.items.iter().enumerate() {
        ui.horizontal(|ui| {
            let mut checked = true;
            if ui.checkbox(&mut checked, t(item.label_key())).changed() && !checked {
                let items = minibar
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(position, _)| *position != index)
                    .map(|(_, item)| *item)
                    .collect();
                action = Some(minibar_action(enabled, minibar.embed_in_taskbar, items));
            }
            if ui
                .add_enabled(index > 0, egui::Button::new("↑").small())
                .on_hover_text(t("settings.minibar.move_up"))
                .clicked()
            {
                action = Some(minibar_action(
                    enabled,
                    minibar.embed_in_taskbar,
                    swapped_items(&minibar.items, index, index - 1),
                ));
            }
            if ui
                .add_enabled(
                    index + 1 < minibar.items.len(),
                    egui::Button::new("↓").small(),
                )
                .on_hover_text(t("settings.minibar.move_down"))
                .clicked()
            {
                action = Some(minibar_action(
                    enabled,
                    minibar.embed_in_taskbar,
                    swapped_items(&minibar.items, index, index + 1),
                ));
            }
        });
    }
    // 未选项：勾选后追加到末尾。
    for item in MiniBarItem::ALL {
        if minibar.items.contains(&item) {
            continue;
        }
        let mut checked = false;
        if ui.checkbox(&mut checked, t(item.label_key())).changed() && checked {
            let mut items = minibar.items.clone();
            items.push(item);
            action = Some(minibar_action(enabled, minibar.embed_in_taskbar, items));
        }
    }
    ui.add_space(4.0);
    ui.label(
        RichText::new(t("settings.minibar.items_hint"))
            .weak()
            .small(),
    );
    action
}

/// 迷你条页返回的动作：保留开关与嵌入状态，只更换显示项。
fn minibar_action(
    enabled: bool,
    embed_in_taskbar: bool,
    items: Vec<MiniBarItem>,
) -> SettingsAction {
    SettingsAction::SetMiniBar(MiniBarSettings {
        enabled,
        embed_in_taskbar,
        items,
    })
}

/// 交换两项位置；越界返回原顺序（按钮禁用时不应发生）。
fn swapped_items(items: &[MiniBarItem], from: usize, to: usize) -> Vec<MiniBarItem> {
    let mut next = items.to_vec();
    if from < next.len() && to < next.len() {
        next.swap(from, to);
    }
    next
}

/// 待办页：添加表单 + 清单（完成/删除），所有操作由调用方即时落盘。
fn todos_body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let store = view.todos;
    let now = view.clock.epoch_secs;

    ui.horizontal(|ui| {
        ui.heading(t("settings.todos"));
        ui.add_space(8.0);
        ui.label(
            RichText::new(format!(
                "{} {} {}",
                t("history.count_prefix"),
                store.len(),
                t("history.count_suffix")
            ))
            .weak(),
        );
    });
    ui.label(RichText::new(t("settings.todos.hint")).weak().small());
    ui.add_space(8.0);

    if let Some(notice) = todos_notice(store) {
        ui.label(RichText::new(notice).color(WARNING_COLOR));
        ui.add_space(8.0);
    }

    let title_id = ui.id().with("todo-new-title");
    let mut title = ui
        .data_mut(|data| data.get_temp::<String>(title_id))
        .unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label(t("settings.todos.title"));
        ui.add(
            egui::TextEdit::singleline(&mut title)
                .hint_text(t("settings.todos.title_hint"))
                .desired_width(240.0),
        );
    });
    ui.data_mut(|data| data.insert_temp(title_id, title.clone()));

    let due_id = ui.id().with("todo-new-due");
    let default_due = todos::default_due_components(now).unwrap_or((2026, 1, 1, 9, 0));
    let mut due = ui
        .data_mut(|data| data.get_temp::<(u16, u16, u16, u16, u16)>(due_id))
        .unwrap_or(default_due);
    ui.horizontal(|ui| {
        ui.label(t("settings.todos.due"));
        ui.add(
            egui::DragValue::new(&mut due.0)
                .range(2000..=2100)
                .suffix(format!(" {}", t("unit.year"))),
        );
        ui.add(
            egui::DragValue::new(&mut due.1)
                .range(1..=12)
                .suffix(format!(" {}", t("unit.month"))),
        );
        ui.add(
            egui::DragValue::new(&mut due.2)
                .range(1..=31)
                .suffix(format!(" {}", t("unit.day"))),
        );
        ui.add_space(6.0);
        ui.add(
            egui::DragValue::new(&mut due.3)
                .range(0..=23)
                .suffix(format!(" {}", t("unit.hour"))),
        );
        ui.add(
            egui::DragValue::new(&mut due.4)
                .range(0..=59)
                .suffix(format!(" {}", t("unit.minute"))),
        );
    });
    ui.data_mut(|data| data.insert_temp(due_id, due));

    let due_unix = todos::local_datetime_to_unix(due.0, due.1, due.2, due.3, due.4);
    let valid = !title.trim().is_empty() && due_unix.is_some();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(valid, egui::Button::new(t("settings.todos.add")))
            .clicked()
        {
            if let Some(due_unix) = due_unix {
                action = Some(SettingsAction::AddTodo {
                    title: title.trim().to_owned(),
                    due: due_unix,
                });
                ui.data_mut(|data| {
                    data.remove_temp::<String>(title_id);
                    data.remove_temp::<(u16, u16, u16, u16, u16)>(due_id);
                });
            }
        }
        if due_unix.is_none() {
            ui.label(
                RichText::new(t("settings.todos.invalid_due"))
                    .color(WARNING_COLOR)
                    .small(),
            );
        }
    });

    ui.add_space(12.0);
    ui.separator();

    if store.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(t("settings.todos.empty")).weak());
        });
        return action;
    }

    egui::Grid::new("bubble-tool-todo-list")
        .num_columns(4)
        .striped(true)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            header_cell(ui, t("settings.todos.column.done"));
            header_cell(ui, t("settings.todos.column.title"));
            header_cell(ui, t("settings.todos.column.due"));
            header_cell(ui, "");
            ui.end_row();

            for todo in store.todos() {
                let mut done = todo.done;
                if ui
                    .checkbox(&mut done, "")
                    .on_hover_text(t("settings.todos.column.done"))
                    .changed()
                {
                    action = Some(SettingsAction::SetTodoDone { id: todo.id, done });
                }
                let title = if todo.done {
                    RichText::new(&todo.title).weak().strikethrough()
                } else {
                    RichText::new(&todo.title)
                };
                ui.label(title);
                let due_text = todos::format_due(todo.due);
                if !todo.done && !todo.reminded && todo.due <= now {
                    ui.label(RichText::new(due_text).color(SUPPRESSED_COLOR));
                } else {
                    ui.label(due_text);
                }
                if ui.button(t("settings.todos.delete")).clicked() {
                    action = Some(SettingsAction::DeleteTodo(todo.id));
                }
                ui.end_row();
            }
        });

    action
}

/// 待办文件损坏/不可读时返回界面提示文案。
fn todos_notice(store: &TodoStore) -> Option<String> {
    match store.outcome() {
        TodoLoadOutcome::Rebuilt { .. } => Some(t("settings.todos.corrupt").to_owned()),
        TodoLoadOutcome::Unreadable(reason) => {
            Some(format!("{}：{reason}", t("settings.todos.unreadable")))
        }
        TodoLoadOutcome::Loaded | TodoLoadOutcome::Missing => None,
    }
}

/// 严重级别对应「提醒/警告/紧急提示音」文案 key。
fn sound_severity_label(severity: Severity) -> &'static str {
    match severity {
        Severity::Reminder => "settings.sound.reminder",
        Severity::Warning => "settings.sound.warning",
        Severity::Urgent => "settings.sound.urgent",
    }
}

/// 声音页：三档音效选择、自定义 wav 路径、全局音量与试听。
fn sound_body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let mut preview = None;
    let sound = &view.settings.sound;

    ui.heading(t("settings.sound"));
    ui.add_space(4.0);
    ui.label(RichText::new(t("settings.sound.hint")).weak().small());
    ui.add_space(12.0);

    for severity in [Severity::Reminder, Severity::Warning, Severity::Urgent] {
        let current = sound.choice(severity);
        ui.horizontal(|ui| {
            ui.label(RichText::new(t(sound_severity_label(severity))).strong());
            let mut selected = current.clone();
            egui::ComboBox::from_id_salt(format!("sound-choice-{severity:?}"))
                .selected_text(t(current.label_key()))
                .show_ui(ui, |ui| {
                    for option in SoundChoice::ALL {
                        let is_selected =
                            std::mem::discriminant(&selected) == std::mem::discriminant(&option);
                        if ui
                            .selectable_label(is_selected, t(option.label_key()))
                            .clicked()
                        {
                            // 从其他来源切到自定义时保留已填写的路径。
                            selected = match (&selected, option) {
                                (SoundChoice::Custom(path), SoundChoice::Custom(_)) => {
                                    SoundChoice::Custom(path.clone())
                                }
                                (_, option) => option,
                            };
                        }
                    }
                });
            if selected != *current {
                action = Some(SettingsAction::SetSoundChoice {
                    severity,
                    choice: selected,
                });
            }
            if ui.button(t("settings.sound.preview")).clicked() {
                preview = Some(severity);
            }
        });
        if let Some(path) = current.custom_path() {
            ui.horizontal(|ui| {
                ui.label(t("settings.sound.custom_path"));
                if let Some(updated) = path_editor(ui, &format!("sound-path-{severity:?}"), path) {
                    action = Some(SettingsAction::SetSoundChoice {
                        severity,
                        choice: SoundChoice::Custom(updated),
                    });
                }
            });
            if !path.trim().is_empty() && !std::path::Path::new(path).is_file() {
                ui.label(
                    RichText::new(t("settings.sound.custom_missing"))
                        .color(WARNING_COLOR)
                        .small(),
                );
            }
        }
        ui.add_space(8.0);
    }

    ui.label(t("settings.sound.volume"));
    if let Some(volume) = slider_u8(
        ui,
        "sound-volume",
        sound.volume_percent,
        VOLUME_PERCENT_MIN..=VOLUME_PERCENT_MAX,
        t("unit.percent"),
    ) {
        action = Some(SettingsAction::SetSoundVolume(volume));
    }
    ui.label(
        RichText::new(t("settings.sound.volume_hint"))
            .weak()
            .small(),
    );
    ui.label(
        RichText::new(t("settings.sound.custom_path_hint"))
            .weak()
            .small(),
    );
    ui.add_space(10.0);
    ui.label(
        RichText::new(t("settings.sound.preview_hint"))
            .weak()
            .small(),
    );

    ui.add_space(12.0);
    status_label(ui, view.status);
    ui.add_space(16.0);
    ui.separator();
    ui.label(RichText::new(t("settings.close_hint")).weak().small());

    // 同一帧里路径提交优先，避免刚输入完就点试听时丢掉修改。
    action.or(preview.map(SettingsAction::PreviewSound))
}

/// 按键提示页：全局开关、四项预设与自定义组合键规则。
fn keyhint_body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let mut remove = None;
    let keyhint = &view.settings.keyhint;

    ui.heading(t("settings.keyhint"));
    ui.add_space(4.0);
    ui.label(RichText::new(t("settings.keyhint.hint")).weak().small());
    ui.add_space(8.0);

    let mut enabled = keyhint.enabled;
    if ui
        .checkbox(&mut enabled, t("settings.keyhint.enabled"))
        .changed()
    {
        action = Some(SettingsAction::SetKeyHintEnabled(enabled));
    }
    ui.label(
        RichText::new(t("settings.keyhint.global_hint"))
            .weak()
            .small(),
    );
    ui.add_space(12.0);

    ui.label(RichText::new(t("settings.keyhint.presets")).strong());
    egui::Grid::new("bubble-tool-keyhint-presets")
        .num_columns(3)
        .spacing([10.0, 8.0])
        .show(ui, |ui| {
            for preset in KeyHintPreset::ALL {
                let preset_settings = keyhint.preset(preset);
                let mut checked = preset_settings.enabled;
                if ui.checkbox(&mut checked, t(preset.label_key())).changed() {
                    action = Some(SettingsAction::SetKeyHintPresetEnabled {
                        preset,
                        enabled: checked,
                    });
                }
                if let Some(text) = text_editor(
                    ui,
                    &format!("keyhint-preset-{preset:?}"),
                    &preset_settings.text,
                    t("settings.keyhint.text_hint"),
                    200.0,
                ) {
                    action = Some(SettingsAction::SetKeyHintPresetText { preset, text });
                }
                if preset.has_toggle_state() {
                    ui.label(
                        RichText::new(t("settings.keyhint.state_hint"))
                            .weak()
                            .small(),
                    );
                } else {
                    ui.label("");
                }
                ui.end_row();
            }
        });
    ui.add_space(12.0);

    ui.horizontal(|ui| {
        ui.label(RichText::new(t("settings.keyhint.custom")).strong());
        ui.label(
            RichText::new(format!(
                "{}/{}",
                keyhint.custom.len(),
                KEYHINT_CUSTOM_RULES_MAX
            ))
            .weak(),
        );
    });
    ui.label(
        RichText::new(t("settings.keyhint.custom_hint"))
            .weak()
            .small(),
    );
    ui.add_space(4.0);

    if !keyhint.custom.is_empty() {
        egui::Grid::new("bubble-tool-keyhint-custom")
            .num_columns(3)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                for (index, rule) in keyhint.custom.iter().enumerate() {
                    if let Some(chord) = text_editor(
                        ui,
                        &format!("keyhint-chord-{index}"),
                        &rule.chord,
                        t("settings.keyhint.custom_chord_hint"),
                        170.0,
                    ) {
                        action = Some(SettingsAction::UpdateKeyHintCustom {
                            index,
                            chord,
                            text: rule.text.clone(),
                        });
                    }
                    if let Some(text) = text_editor(
                        ui,
                        &format!("keyhint-custom-text-{index}"),
                        &rule.text,
                        t("settings.keyhint.text_hint"),
                        180.0,
                    ) {
                        action = Some(SettingsAction::UpdateKeyHintCustom {
                            index,
                            chord: rule.chord.clone(),
                            text,
                        });
                    }
                    if ui.button(t("settings.keyhint.custom_remove")).clicked() {
                        remove = Some(index);
                    }
                    ui.end_row();

                    if Chord::parse(&rule.chord).is_none() || rule.text.trim().is_empty() {
                        ui.label("");
                        ui.label(
                            RichText::new(t("settings.keyhint.custom_invalid"))
                                .color(WARNING_COLOR)
                                .small(),
                        );
                        ui.label("");
                        ui.end_row();
                    }
                }
            });
    }

    ui.add_space(4.0);
    if keyhint.custom.len() >= KEYHINT_CUSTOM_RULES_MAX {
        ui.label(
            RichText::new(t("settings.keyhint.custom_full"))
                .weak()
                .small(),
        );
    } else if ui.button(t("settings.keyhint.custom_add")).clicked() {
        action = Some(SettingsAction::AddKeyHintCustom);
    }

    ui.add_space(10.0);
    ui.label(
        RichText::new(t("settings.keyhint.throttle_hint"))
            .weak()
            .small(),
    );
    ui.label(
        RichText::new(t("settings.keyhint.admin_hint"))
            .color(WARNING_COLOR)
            .small(),
    );

    ui.add_space(12.0);
    status_label(ui, view.status);
    ui.add_space(16.0);
    ui.separator();
    ui.label(RichText::new(t("settings.close_hint")).weak().small());

    // 删除优先：同帧里其他行的编辑不应覆盖删除动作。
    remove.map(SettingsAction::RemoveKeyHintCustom).or(action)
}

/// 文本编辑器：输入时只保留草稿，失焦/回车后才返回新值。
fn text_editor(
    ui: &mut egui::Ui,
    id_salt: &str,
    value: &str,
    hint: &str,
    width: f32,
) -> Option<String> {
    let id = ui.id().with(id_salt);
    let mut draft = ui
        .data_mut(|data| data.get_temp::<String>(id))
        .unwrap_or_else(|| value.to_owned());
    let response = ui.add(
        egui::TextEdit::singleline(&mut draft)
            .hint_text(hint)
            .desired_width(width),
    );
    if response.lost_focus() {
        ui.data_mut(|data| data.remove_temp::<String>(id));
        (draft != value).then_some(draft)
    } else {
        if response.changed() {
            ui.data_mut(|data| data.insert_temp(id, draft));
        }
        None
    }
}

/// 插件页：已安装列表、启停、按 configSchema 渲染配置表单与最近错误。
fn plugins_body(ui: &mut egui::Ui, view: &mut SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.heading(t("settings.plugins.title"));
        ui.add_space(8.0);
        if ui.button(t("settings.plugins.reload")).clicked() {
            action = Some(SettingsAction::ReloadPlugins);
        }
    });
    ui.label(RichText::new(t("settings.plugins.hint")).weak().small());
    ui.add_space(8.0);

    let summaries = view.plugins.summaries;
    let selected = view.plugins.selected;
    let scroll_to_selected = view.plugins.scroll_to_selected;
    let forms = &mut *view.plugins.forms;
    if summaries.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(t("settings.plugins.empty")).weak());
        });
        return action;
    }

    for summary in summaries {
        let is_selected = plugin_is_selected(selected, &summary.id);
        ui.separator();
        let entry = ui.scope(|ui| {
            if is_selected {
                ui.label(
                    RichText::new(t("settings.plugins.selected_hint"))
                        .color(ui.visuals().hyperlink_color)
                        .small(),
                );
            }
            ui.horizontal(|ui| {
                let mut enabled = summary.enabled;
                if ui
                    .checkbox(&mut enabled, t("settings.plugins.enabled"))
                    .changed()
                {
                    action = Some(SettingsAction::SetPluginEnabled {
                        id: summary.id.clone(),
                        enabled,
                    });
                }
                let name = RichText::new(summary.name()).strong();
                ui.label(if is_selected {
                    name.color(ui.visuals().hyperlink_color)
                } else {
                    name
                });
                let version = summary
                    .manifest
                    .as_ref()
                    .map(|manifest| manifest.version.as_str())
                    .unwrap_or("-");
                ui.label(
                    RichText::new(format!("{} {version}", t("settings.plugins.version")))
                        .weak()
                        .small(),
                );
                if let Some(manifest) = &summary.manifest {
                    ui.label(RichText::new(t(manifest.kind.label_key())).weak().small());
                    ui.label(
                        RichText::new(format!(
                            "{} {} {}",
                            t("settings.plugins.interval"),
                            manifest.effective_interval(),
                            t("unit.seconds")
                        ))
                        .weak()
                        .small(),
                    );
                }
            });
            if let Some(error) = &summary.load_error {
                ui.label(
                    RichText::new(format!("{}：{error}", t("settings.plugins.load_failed")))
                        .color(WARNING_COLOR)
                        .small(),
                );
            }
            if let Some(warning) = &summary.config_warning {
                ui.label(RichText::new(warning).color(SUPPRESSED_COLOR).small());
            }
            match &summary.last_error {
                Some(error) => {
                    ui.label(
                        RichText::new(format!("{}：{error}", t("settings.plugins.last_error")))
                            .color(WARNING_COLOR)
                            .small(),
                    );
                }
                None => match summary.last_poll_unix {
                    Some(timestamp) => {
                        ui.label(
                            RichText::new(format!(
                                "{} {}",
                                t("settings.plugins.last_poll"),
                                history::format_timestamp(timestamp)
                            ))
                            .weak()
                            .small(),
                        );
                    }
                    None => {
                        ui.label(
                            RichText::new(t("settings.plugins.never_polled"))
                                .weak()
                                .small(),
                        );
                    }
                },
            }

            let Some(manifest) = &summary.manifest else {
                return;
            };
            if manifest.config.fields.is_empty() {
                return;
            }
            let form = forms.entry(summary.id.clone()).or_insert_with(|| {
                FormDraft::from_loaded(&manifest.config, &summary.config, &summary.secret_present)
            });
            let error_id = ui.id().with(("plugin-save-errors", summary.id.as_str()));
            let mut changed = false;
            egui::CollapsingHeader::new(t("settings.plugins.config"))
                .id_salt(format!("plugin-config-{}", summary.id))
                .default_open(true)
                .show(ui, |ui| {
                    for field in &manifest.config.fields {
                        changed |= plugin_field(ui, &summary.id, field, form);
                    }
                    if ui.button(t("settings.plugins.save")).clicked() {
                        match form.validate(&manifest.config) {
                            Ok(()) => {
                                ui.data_mut(|data| data.remove_temp::<Vec<String>>(error_id));
                                action = Some(SettingsAction::SavePluginConfig {
                                    id: summary.id.clone(),
                                    values: form.save_values(&manifest.config),
                                });
                            }
                            Err(errors) => {
                                ui.data_mut(|data| data.insert_temp(error_id, errors));
                            }
                        }
                    }
                });
            if changed {
                ui.data_mut(|data| data.remove_temp::<Vec<String>>(error_id));
            }
            if let Some(errors) = ui.data_mut(|data| data.get_temp::<Vec<String>>(error_id)) {
                for error in errors {
                    ui.label(RichText::new(error).color(WARNING_COLOR).small());
                }
            }
        });
        if is_selected {
            // 在已绘制内容外描一圈强调边框，不改变布局。
            ui.painter().rect_stroke(
                entry.response.rect.expand(2.0),
                6.0,
                ui.visuals().selection.stroke,
                StrokeKind::Outside,
            );
            if scroll_to_selected {
                ui.scroll_to_rect(entry.response.rect, Some(egui::Align::Min));
            }
        }
    }

    ui.add_space(12.0);
    status_label(ui, view.status);
    ui.add_space(16.0);
    ui.separator();
    ui.label(RichText::new(t("settings.close_hint")).weak().small());
    action
}

/// 集市页：列表、安装/更新/卸载、自动更新开关与权限确认。
fn marketplace_body(ui: &mut egui::Ui, view: &mut SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let marketplace = &view.marketplace;

    ui.horizontal(|ui| {
        ui.heading(t("settings.marketplace.title"));
        ui.add_space(8.0);
        if ui.button(t("settings.marketplace.refresh")).clicked() {
            action = Some(SettingsAction::RefreshMarketplace);
        }
        if marketplace.busy {
            ui.spinner();
            ui.label(
                RichText::new(t("settings.marketplace.loading"))
                    .weak()
                    .small(),
            );
        }
    });
    ui.label(RichText::new(t("settings.marketplace.hint")).weak().small());
    ui.add_space(4.0);

    let mut auto_update = marketplace.auto_update;
    if ui
        .checkbox(&mut auto_update, t("settings.marketplace.auto_update"))
        .changed()
    {
        action = Some(SettingsAction::SetMarketplaceAutoUpdate(auto_update));
    }
    ui.label(
        RichText::new(t("settings.marketplace.auto_update_hint"))
            .weak()
            .small(),
    );

    if let Some(error) = marketplace.error {
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!(
                "{}：{}",
                marketplace_error_label(error.code()),
                error.message()
            ))
            .color(WARNING_COLOR)
            .small(),
        );
    }

    if let Some(pending) = marketplace.pending {
        ui.add_space(8.0);
        ui.group(|ui| {
            ui.heading(fill(
                "settings.marketplace.confirm_title",
                &[
                    ("name", pending.name.as_str()),
                    ("version", pending.version.as_str()),
                ],
            ));
            ui.label(
                RichText::new(t("settings.marketplace.prepared_hint"))
                    .weak()
                    .small(),
            );
            ui.add_space(4.0);
            ui.label(RichText::new(t("settings.marketplace.permissions")).strong());
            ui.label(format!(
                "{}：{}",
                t("settings.marketplace.hosts"),
                join_or_none(&pending.hosts, t("settings.marketplace.no_hosts"))
            ));
            if !pending.dynamic_hosts.is_empty() {
                ui.label(format!(
                    "{}：{}",
                    t("settings.marketplace.dynamic_hosts"),
                    pending.dynamic_hosts.join(", ")
                ));
            }
            ui.label(format!(
                "{}：{}",
                t("settings.marketplace.methods"),
                pending.methods.join(", ")
            ));
            ui.label(format!(
                "{}：{}",
                t("settings.marketplace.password_fields"),
                join_or_none(
                    &pending.password_fields,
                    t("settings.marketplace.no_password_fields")
                )
            ));
            ui.horizontal(|ui| {
                if ui
                    .button(t("settings.marketplace.confirm_install"))
                    .clicked()
                {
                    action = Some(SettingsAction::ConfirmMarketplaceInstall);
                }
                if ui.button(t("settings.marketplace.cancel")).clicked() {
                    action = Some(SettingsAction::CancelMarketplaceInstall);
                }
            });
        });
    }

    if let Some(uninstall_id) = marketplace.confirm_uninstall {
        let name = marketplace
            .listings
            .iter()
            .find(|listing| listing.entry.id == uninstall_id)
            .map(|listing| listing.entry.name.as_str())
            .unwrap_or(uninstall_id);
        ui.add_space(8.0);
        ui.group(|ui| {
            ui.label(
                RichText::new(fill(
                    "settings.marketplace.uninstall_confirm",
                    &[("name", name)],
                ))
                .color(SUPPRESSED_COLOR),
            );
            ui.horizontal(|ui| {
                if ui.button(t("settings.marketplace.uninstall_yes")).clicked() {
                    action = Some(SettingsAction::ConfirmMarketplaceUninstall);
                }
                if ui.button(t("settings.marketplace.cancel")).clicked() {
                    action = Some(SettingsAction::CancelMarketplaceUninstall);
                }
            });
        });
    }

    if marketplace.listings.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(t("settings.marketplace.empty")).weak());
        });
    } else {
        ui.add_space(8.0);
        for listing in marketplace.listings {
            let entry = &listing.entry;
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new(&entry.name).strong());
                ui.label(
                    RichText::new(format!(
                        "{} {}",
                        t("settings.plugins.version"),
                        entry.version
                    ))
                    .weak()
                    .small(),
                );
                ui.label(RichText::new(t(entry.kind.label_key())).weak().small());
                let state = match &listing.state {
                    InstallState::NotInstalled => {
                        t("settings.marketplace.state.not_installed").to_owned()
                    }
                    InstallState::Installed => t("settings.marketplace.state.installed").to_owned(),
                    InstallState::UpdateAvailable { installed_version } => fill(
                        "settings.marketplace.state.update",
                        &[("version", installed_version.as_str())],
                    ),
                };
                ui.label(RichText::new(state).weak().small());
            });
            if !entry.summary.is_empty() {
                ui.label(RichText::new(&entry.summary).weak().small());
            }
            let permissions = entry.permission_summary();
            let mut parts = Vec::new();
            if !permissions.hosts.is_empty() {
                parts.push(format!(
                    "{}：{}",
                    t("settings.marketplace.hosts"),
                    permissions.hosts.join(", ")
                ));
            }
            if !permissions.dynamic_hosts.is_empty() {
                parts.push(format!(
                    "{}：{}",
                    t("settings.marketplace.dynamic_hosts"),
                    permissions.dynamic_hosts.join(", ")
                ));
            }
            parts.push(format!(
                "{}：{}",
                t("settings.marketplace.methods"),
                permissions.methods.join(", ")
            ));
            ui.label(RichText::new(parts.join("；")).weak().small());
            ui.horizontal(|ui| {
                if listing.can_install() {
                    if ui.button(t("settings.marketplace.install")).clicked() {
                        action = Some(SettingsAction::InstallMarketplacePlugin(entry.id.clone()));
                    }
                } else if listing.can_update()
                    && ui.button(t("settings.marketplace.update")).clicked()
                {
                    action = Some(SettingsAction::InstallMarketplacePlugin(entry.id.clone()));
                }
                if listing.can_uninstall()
                    && ui.button(t("settings.marketplace.uninstall")).clicked()
                {
                    action = Some(SettingsAction::RequestMarketplaceUninstall(
                        entry.id.clone(),
                    ));
                }
            });
        }
    }

    ui.add_space(12.0);
    status_label(ui, view.status);
    ui.add_space(16.0);
    ui.separator();
    ui.label(RichText::new(t("settings.close_hint")).weak().small());
    action
}

/// 列表为空时展示「无」，否则用逗号连接。
fn join_or_none(items: &[String], empty: &str) -> String {
    if items.is_empty() {
        empty.to_owned()
    } else {
        items.join(", ")
    }
}

/// 渲染单个配置字段；返回是否修改了草稿。
fn plugin_field(
    ui: &mut egui::Ui,
    plugin_id: &str,
    field: &ConfigField,
    form: &mut FormDraft,
) -> bool {
    let mut changed = false;
    let label = if field.required {
        format!("{} *", field.display_label())
    } else {
        field.display_label().to_owned()
    };
    ui.push_id((plugin_id, field.key.as_str()), |ui| {
        match field.field_type {
            ConfigFieldType::Text => {
                ui.label(&label);
                let mut text = form.text(&field.key);
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut text)
                            .hint_text(field.placeholder.as_deref().unwrap_or(""))
                            .desired_width(320.0),
                    )
                    .changed()
                {
                    form.set_value(&field.key, Value::String(text));
                    changed = true;
                }
            }
            ConfigFieldType::Textarea => {
                ui.label(&label);
                let mut text = form.text(&field.key);
                if ui
                    .add(
                        egui::TextEdit::multiline(&mut text)
                            .hint_text(field.placeholder.as_deref().unwrap_or(""))
                            .desired_rows(3)
                            .desired_width(320.0),
                    )
                    .changed()
                {
                    form.set_value(&field.key, Value::String(text));
                    changed = true;
                }
            }
            ConfigFieldType::Password => {
                ui.label(&label);
                let mut text = form.text(&field.key);
                let hint = if form.secret_is_set(&field.key) {
                    t("settings.plugins.secret_saved")
                } else {
                    field.placeholder.as_deref().unwrap_or("")
                };
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut text)
                            .password(true)
                            .hint_text(hint)
                            .desired_width(320.0),
                    )
                    .changed()
                {
                    form.set_secret(&field.key, &text);
                    changed = true;
                }
                if form.secret_is_set(&field.key) {
                    ui.horizontal(|ui| {
                        if ui.button(t("settings.plugins.clear_secret")).clicked() {
                            form.clear_secret(&field.key);
                            changed = true;
                        }
                    });
                }
            }
            ConfigFieldType::Number => {
                ui.label(&label);
                let mut number = form
                    .value(&field.key)
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let mut drag = egui::DragValue::new(&mut number).speed(0.1);
                match (field.min, field.max) {
                    (Some(min), Some(max)) => drag = drag.range(min..=max),
                    (Some(min), None) => drag = drag.range(min..=f64::MAX),
                    (None, Some(max)) => drag = drag.range(f64::MIN..=max),
                    (None, None) => {}
                }
                if ui.add(drag).changed() {
                    form.set_value(&field.key, Value::from(number));
                    changed = true;
                }
            }
            ConfigFieldType::Switch => {
                let mut value = form
                    .value(&field.key)
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if ui.checkbox(&mut value, &label).changed() {
                    form.set_value(&field.key, Value::Bool(value));
                    changed = true;
                }
            }
            ConfigFieldType::Select => {
                ui.label(&label);
                let current = form.value(&field.key).cloned().unwrap_or(Value::Null);
                let selected = field
                    .options
                    .iter()
                    .find(|option| option.value == current)
                    .map(|option| option.label.clone())
                    .unwrap_or_else(|| t("settings.plugins.select_placeholder").to_owned());
                egui::ComboBox::from_id_salt(("plugin-select", plugin_id, field.key.as_str()))
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        for option in &field.options {
                            if ui
                                .selectable_label(option.value == current, option.label.as_str())
                                .clicked()
                            {
                                form.set_value(&field.key, option.value.clone());
                                changed = true;
                            }
                        }
                    });
            }
        }
        if let Some(help) = &field.help {
            ui.label(RichText::new(help).weak().small());
        }
    });
    changed
}
/// 自定义 wav 路径编辑器：输入时只保留草稿，失焦/回车后才返回新值。
fn path_editor(ui: &mut egui::Ui, id_salt: &str, path: &str) -> Option<String> {
    text_editor(ui, id_salt, path, r"C:\sounds\ping.wav", 280.0)
}

/// 通知历史页：级别筛选、清空（二次确认）、损坏提示与倒序列表。
fn history_body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let history = &view.history;
    let store = history.store;

    ui.horizontal(|ui| {
        ui.heading(t("history.title"));
        ui.add_space(8.0);
        ui.label(
            RichText::new(format!(
                "{} {} {}",
                t("history.count_prefix"),
                store.len(),
                t("history.count_suffix")
            ))
            .weak(),
        );
    });
    ui.label(RichText::new(t("history.limit_hint")).weak().small());
    ui.add_space(8.0);

    if let Some(notice) = history_notice(store) {
        ui.label(RichText::new(notice).color(WARNING_COLOR));
        ui.add_space(8.0);
    }

    ui.horizontal(|ui| {
        ui.label(t("history.filter"));
        let selected = history.filter.map_or_else(
            || t("history.filter.all"),
            |severity| t(severity.label_key()),
        );
        egui::ComboBox::from_id_salt("history-filter")
            .selected_text(selected)
            .show_ui(ui, |ui| {
                for option in [
                    None,
                    Some(Severity::Reminder),
                    Some(Severity::Warning),
                    Some(Severity::Urgent),
                ] {
                    let label = option.map_or_else(
                        || t("history.filter.all"),
                        |severity| t(severity.label_key()),
                    );
                    if ui
                        .selectable_label(history.filter == option, label)
                        .clicked()
                    {
                        action = Some(SettingsAction::SetHistoryFilter(option));
                    }
                }
            });
    });
    ui.add_space(4.0);

    if history.clear_confirm {
        ui.horizontal_wrapped(|ui| {
            ui.label(t("history.clear_confirm"));
            if ui.button(t("history.clear_yes")).clicked() {
                action = Some(SettingsAction::ConfirmClearHistory);
            }
            if ui.button(t("history.clear_no")).clicked() {
                action = Some(SettingsAction::CancelClearHistory);
            }
        });
    } else if ui
        .add_enabled(!store.is_empty(), egui::Button::new(t("history.clear")))
        .clicked()
    {
        action = Some(SettingsAction::RequestClearHistory);
    }

    status_label(ui, view.status);
    ui.add_space(4.0);
    ui.separator();

    let entries = store.filtered(history.filter);
    if entries.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(t("history.empty")).weak());
        });
        return action;
    }

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("bubble-tool-history-entries")
                .num_columns(4)
                .striped(true)
                .spacing([8.0, 6.0])
                .show(ui, |ui| {
                    header_cell(ui, t("history.column.time"));
                    header_cell(ui, t("history.column.severity"));
                    header_cell(ui, t("history.column.title_source"));
                    header_cell(ui, t("history.column.status"));
                    ui.end_row();

                    for entry in entries {
                        history_row(ui, entry);
                    }
                });
        });
    action
}

fn history_row(ui: &mut egui::Ui, entry: &HistoryEntry) {
    ui.label(
        RichText::new(history::format_timestamp(entry.timestamp))
            .monospace()
            .small()
            .weak(),
    );
    ui.label(t(entry.severity.label_key()));
    ui.vertical(|ui| {
        // 让标题列占据剩余宽度，来源作为次要信息放在下一行。
        ui.set_min_width(200.0);
        let title = ui.add(egui::Label::new(&entry.title).truncate());
        if !entry.body.is_empty() {
            title.on_hover_text(&entry.body);
        }
        ui.label(RichText::new(&entry.source).weak().small());
    });
    let status = history_status_text(entry);
    if entry.is_suppressed() {
        ui.label(RichText::new(status).color(SUPPRESSED_COLOR));
    } else {
        ui.label(RichText::new(status).weak());
    }
    ui.end_row();
}

/// 抑制记录显示原因，送达记录显示通道。
fn history_status_text(entry: &HistoryEntry) -> String {
    match entry.reason {
        Some(reason) => t(reason.label_key()).to_owned(),
        None => t(entry.delivery.label_key()).to_owned(),
    }
}

/// 历史文件损坏/不可读时返回界面提示文案。
fn history_notice(store: &HistoryStore) -> Option<String> {
    match store.outcome() {
        HistoryLoadOutcome::Repaired { skipped } => Some(format!(
            "{}（{} {}）",
            t("history.corrupt"),
            skipped,
            t("history.skipped_lines")
        )),
        HistoryLoadOutcome::Unreadable(reason) => {
            Some(format!("{}：{reason}", t("history.unreadable")))
        }
        HistoryLoadOutcome::Loaded | HistoryLoadOutcome::Missing => None,
    }
}

fn header_cell(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).weak().small().strong());
}

/// 设置页底部的操作结果提示。
fn status_label(ui: &mut egui::Ui, status: Option<(&str, bool)>) {
    if let Some((text, is_error)) = status {
        let color = if is_error {
            egui::Color32::from_rgb(220, 70, 70)
        } else {
            egui::Color32::from_rgb(60, 160, 90)
        };
        ui.colored_label(color, text);
    }
}

/// 数值滑杆：拖动时用临时草稿保持移动，松手（或键盘/点击改值）后才返回新值。
///
/// 返回 `Some` 表示调用方应落盘并应用；拖动过程中的每一帧不写文件，避免
/// 高频原子写拖慢界面。
fn slider_u8(
    ui: &mut egui::Ui,
    id_salt: &str,
    value: u8,
    range: std::ops::RangeInclusive<u8>,
    suffix: &str,
) -> Option<u8> {
    let id = ui.id().with(id_salt);
    let mut draft = ui.data_mut(|data| data.get_temp::<u8>(id)).unwrap_or(value);
    let response = ui.add(egui::Slider::new(&mut draft, range).suffix(suffix));
    if response.drag_stopped() || (response.changed() && !response.dragged()) {
        ui.data_mut(|data| data.remove_temp::<u8>(id));
        Some(draft)
    } else {
        if response.changed() {
            ui.data_mut(|data| data.insert_temp(id, draft));
        }
        None
    }
}

/// 小时:分钟编辑器：拖动中用临时草稿，松手后才返回新值（避免每帧落盘）。
fn time_of_day_editor(ui: &mut egui::Ui, id_salt: &str, minutes: u16) -> Option<u16> {
    let id = ui.id().with(id_salt);
    let draft = ui
        .data_mut(|data| data.get_temp::<u16>(id))
        .unwrap_or(minutes);
    let mut hour = draft / 60;
    let mut minute = draft % 60;
    let hour_response = ui.add(
        egui::DragValue::new(&mut hour)
            .range(0..=23)
            .suffix(format!(" {}", t("unit.hour"))),
    );
    let minute_response = ui.add(
        egui::DragValue::new(&mut minute)
            .range(0..=59)
            .suffix(format!(" {}", t("unit.minute"))),
    );
    let value = hour * 60 + minute;
    let changed = hour_response.changed() || minute_response.changed();
    let released = hour_response.drag_stopped()
        || minute_response.drag_stopped()
        || (changed && !hour_response.dragged() && !minute_response.dragged());
    if released {
        ui.data_mut(|data| data.remove_temp::<u16>(id));
        (value != minutes).then_some(value)
    } else {
        if changed {
            ui.data_mut(|data| data.insert_temp(id, value));
        }
        None
    }
}

/// 3×3 锚点选择器：每格里的迷你气泡贴住对应边/角，预览位置与真实气泡一致。
fn anchor_picker(ui: &mut egui::Ui, selected: Anchor) -> Option<Anchor> {
    let mut picked = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(ANCHOR_GAP, ANCHOR_GAP);
        for row in 0..3 {
            ui.horizontal(|ui| {
                for col in 0..3 {
                    let anchor = Anchor::ALL[row * 3 + col];
                    if anchor_cell(ui, anchor, anchor == selected).clicked() {
                        picked = Some(anchor);
                    }
                }
            });
        }
    });
    picked
}

/// 单个锚点格子：选中态用主题选中色填充，未选中态随 hover 提亮。
fn anchor_cell(ui: &mut egui::Ui, anchor: Anchor, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ANCHOR_CELL, ANCHOR_CELL), Sense::click());
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let (bg, border, bubble_color) = if selected {
            (
                visuals.selection.bg_fill,
                visuals.selection.stroke.color,
                visuals.selection.stroke.color,
            )
        } else if response.hovered() {
            (
                visuals.widgets.hovered.bg_fill,
                visuals.widgets.hovered.bg_stroke.color,
                visuals.widgets.hovered.fg_stroke.color,
            )
        } else {
            (
                visuals.widgets.inactive.bg_fill,
                visuals.widgets.inactive.bg_stroke.color,
                visuals.widgets.inactive.fg_stroke.color,
            )
        };

        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(6),
            bg,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
        let (row, col) = anchor.grid_position();
        let bubble_min = egui::pos2(
            match col {
                0 => rect.left() + ANCHOR_MINI_INSET,
                1 => rect.center().x - ANCHOR_MINI.x / 2.0,
                _ => rect.right() - ANCHOR_MINI_INSET - ANCHOR_MINI.x,
            },
            match row {
                0 => rect.top() + ANCHOR_MINI_INSET,
                1 => rect.center().y - ANCHOR_MINI.y / 2.0,
                _ => rect.bottom() - ANCHOR_MINI_INSET - ANCHOR_MINI.y,
            },
        );
        painter.rect_filled(
            egui::Rect::from_min_size(bubble_min, ANCHOR_MINI),
            CornerRadius::same(2),
            bubble_color,
        );
    }

    let label = t(anchor.label_key());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, label)
    });
    response
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::Settings;
    use crate::test_support::TempDir;
    use std::path::PathBuf;

    #[test]
    fn minibar_reorder_swaps_adjacent_items_and_ignores_invalid_indices() {
        use crate::core::config::MiniBarItem;
        let items = [MiniBarItem::Cpu, MiniBarItem::Memory, MiniBarItem::Network];
        assert_eq!(
            swapped_items(&items, 0, 1),
            vec![MiniBarItem::Memory, MiniBarItem::Cpu, MiniBarItem::Network]
        );
        assert_eq!(
            swapped_items(&items, 2, 1),
            vec![MiniBarItem::Cpu, MiniBarItem::Network, MiniBarItem::Memory]
        );
        assert_eq!(swapped_items(&items, 2, 3), items.to_vec(), "越界保持原样");
        match minibar_action(true, true, vec![MiniBarItem::Battery, MiniBarItem::Cpu]) {
            SettingsAction::SetMiniBar(minibar) => {
                assert!(minibar.enabled, "排序/勾选不应改变启用开关");
                assert!(minibar.embed_in_taskbar, "排序/勾选不应改变嵌入开关");
                assert_eq!(minibar.items, vec![MiniBarItem::Battery, MiniBarItem::Cpu]);
            }
            other => panic!("应返回 SetMiniBar：{other:?}"),
        }
    }

    #[test]
    fn minibar_action_keeps_each_toggle_independent() {
        match minibar_action(false, true, vec![MiniBarItem::Cpu]) {
            SettingsAction::SetMiniBar(minibar) => {
                assert!(!minibar.enabled);
                assert!(minibar.embed_in_taskbar);
            }
            other => panic!("应返回 SetMiniBar：{other:?}"),
        }
    }

    #[test]
    fn plugin_selection_matches_only_the_target_id() {
        assert!(plugin_is_selected(Some("demo.ui"), "demo.ui"));
        assert!(!plugin_is_selected(Some("demo.ui"), "demo.other"));
        assert!(!plugin_is_selected(None, "demo.ui"));
    }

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
        todos.add("写周报", 1_767_000_000).expect("添加待办");
        todos
            .add("交房租", 1_767_000_000 + 3_600)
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
        };

        for page in [
            SettingsPage::General,
            SettingsPage::Todos,
            SettingsPage::Sound,
            SettingsPage::MiniBar,
            SettingsPage::Plugins,
            SettingsPage::Marketplace,
            SettingsPage::KeyHint,
            SettingsPage::History,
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
                let mut forms = BTreeMap::new();
                let view = SettingsView {
                    page,
                    settings: &settings,
                    paths: &paths,
                    status: Some(("测试状态", false)),
                    dnd_state: DndState::OFF,
                    clock: LocalClock::new(1_000_000, 18 * 60, 0),
                    plugins: PluginsView {
                        summaries: &plugins,
                        forms: &mut forms,
                        selected: Some("demo.ui"),
                        scroll_to_selected: true,
                    },
                    marketplace: MarketplaceView {
                        listings: &[],
                        auto_update: false,
                        busy: false,
                        error: None,
                        pending: None,
                        confirm_uninstall: None,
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
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let action = settings_page(ui, &mut view);
                        assert!(action.is_none(), "{page:?} 首帧不应产生操作");
                    });
                });
            }
        }
    }

    /// 集市页的列表、权限确认、卸载确认与错误状态都要能无 panic 渲染。
    #[test]
    fn marketplace_page_renders_all_states_headlessly() {
        use crate::core::marketplace::{
            InstallPermissionView, InstallState, MarketplaceEntry, MarketplaceError,
            MarketplaceListing,
        };
        use crate::core::plugins::manifest::{HttpPermissions, Permissions, PluginKind};

        let dir = TempDir::new("settings-marketplace-render");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let settings = Settings::default();
        let entry = MarketplaceEntry {
            id: "demo.market".to_owned(),
            kind: PluginKind::Declarative,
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
                paths: &paths,
                status: Some(("测试状态", false)),
                dnd_state: DndState::OFF,
                clock: LocalClock::new(1_000_000, 18 * 60, 0),
                plugins: PluginsView {
                    summaries: &[],
                    forms: &mut forms,
                    selected: None,
                    scroll_to_selected: false,
                },
                marketplace: MarketplaceView {
                    listings: &listings,
                    auto_update: true,
                    busy: true,
                    error,
                    pending,
                    confirm_uninstall,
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
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let action = settings_page(ui, &mut view);
                    assert!(action.is_none(), "集市页首帧不应产生操作");
                });
            });
        }
    }
}
