//! 设置窗口：左侧栏导航 + 卡片式页面（参考岛仔设计语言）。

pub mod pages;
pub mod widgets;

use std::collections::BTreeMap;

use eframe::egui::{
    self, vec2, Align, Align2, CornerRadius, Frame, Layout, Margin, RichText, Sense,
};
use serde_json::Value;

use crate::core::config::{
    AppPaths, KeyHintPreset, MiniBarSettings, PerformanceSettings, Settings, SoundChoice, ThemeMode,
};
use crate::core::dnd::{DndState, LocalClock};
use crate::core::history::HistoryStore;
use crate::core::marketplace::{InstallPermissionView, MarketplaceError, MarketplaceListing};
use crate::core::notify::channel::ChannelPreference;
use crate::core::notify::Severity;
use crate::core::plugins::runtime::PluginSummary;
use crate::core::todos::TodoStore;
use crate::core::updater::{UpdateChannel, UpdateStatus};
use crate::i18n::t;
use crate::ui::bubble::layout::Anchor;
use crate::ui::icons::NavIcon;
use crate::ui::minibar::EmbedFallback;
use crate::ui::plugin_form::FormDraft;

/// 设置窗口的页签。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SettingsPage {
    #[default]
    General,
    Appearance,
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
    SetTheme(ThemeMode),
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

/// 绘制设置窗口：左侧栏导航 + 页面标题 + 当前页内容 + 顶部状态提示条。
pub fn settings_page(ui: &mut egui::Ui, view: &mut SettingsView<'_>) -> Option<SettingsAction> {
    let palette = widgets::palette(ui);
    widgets::apply_style(ui, &palette);
    ui.painter()
        .rect_filled(ui.max_rect(), CornerRadius::ZERO, palette.body);

    let mut action = None;
    egui::SidePanel::left("settings-nav")
        .resizable(false)
        .exact_width(180.0)
        .frame(Frame::NONE.fill(palette.sidebar).inner_margin(Margin {
            left: 10,
            right: 10,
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
            ui.label(
                RichText::new(page_title(view.page))
                    .size(18.0)
                    .color(palette.text),
            );
            ui.add_space(12.0);
            let page_action = match view.page {
                SettingsPage::General => pages::general::body(ui, view),
                SettingsPage::Appearance => pages::appearance::body(ui, view),
                SettingsPage::Todos => pages::todos::body(ui, view),
                SettingsPage::Sound => pages::sound::body(ui, view),
                SettingsPage::MiniBar => pages::minibar::body(ui, view),
                SettingsPage::Plugins => pages::plugins::body(ui, view),
                SettingsPage::Marketplace => pages::marketplace::body(ui, view),
                SettingsPage::KeyHint => pages::keyhint::body(ui, view),
                SettingsPage::History => pages::history::body(ui, view),
                SettingsPage::About => pages::about::body(ui, view),
            };
            if page_action.is_some() {
                action = page_action;
            }
            // 成功/失败提示叠在内容顶部，由应用层计时自动消失。
            if let Some((text, is_error)) = view.status {
                widgets::paint_status_banner(ui, text, is_error);
            }
        });

    action
}

/// 侧栏导航：分组条目 + 底部固定的「关于与更新」。
fn nav_sidebar(
    ui: &mut egui::Ui,
    current: SettingsPage,
    palette: &crate::ui::theme::SettingsPalette,
) -> Option<SettingsPage> {
    type NavEntry = (SettingsPage, &'static str, NavIcon);
    const GROUPS: [(&str, &[NavEntry]); 4] = [
        (
            "settings.nav.group.general",
            &[
                (
                    SettingsPage::General,
                    "settings.tab.general",
                    NavIcon::General,
                ),
                (SettingsPage::Todos, "settings.tab.todos", NavIcon::Todos),
                (SettingsPage::Sound, "settings.tab.sound", NavIcon::Sound),
            ],
        ),
        (
            "settings.nav.group.interface",
            &[
                (
                    SettingsPage::Appearance,
                    "settings.tab.appearance",
                    NavIcon::Appearance,
                ),
                (
                    SettingsPage::MiniBar,
                    "settings.tab.minibar",
                    NavIcon::MiniBar,
                ),
                (
                    SettingsPage::KeyHint,
                    "settings.tab.keyhint",
                    NavIcon::KeyHint,
                ),
            ],
        ),
        (
            "settings.nav.group.extensions",
            &[
                (
                    SettingsPage::Plugins,
                    "settings.tab.plugins",
                    NavIcon::Plugins,
                ),
                (
                    SettingsPage::Marketplace,
                    "settings.tab.marketplace",
                    NavIcon::Marketplace,
                ),
            ],
        ),
        (
            "settings.nav.group.records",
            &[(SettingsPage::History, "history.title", NavIcon::History)],
        ),
    ];

    let mut picked = None;
    for (group_key, items) in GROUPS {
        ui.add_space(8.0);
        ui.label(RichText::new(t(group_key)).size(11.0).color(palette.hint));
        ui.add_space(2.0);
        for (page, label_key, icon) in items {
            if nav_row(ui, *icon, t(label_key), current == *page, palette).clicked() {
                picked = Some(*page);
            }
        }
    }
    ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
        if nav_row(
            ui,
            NavIcon::About,
            t("settings.tab.about"),
            current == SettingsPage::About,
            palette,
        )
        .clicked()
        {
            picked = Some(SettingsPage::About);
        }
    });
    picked
}

/// 单个导航条目：选中态填充、图标随选中着色。
fn nav_row(
    ui: &mut egui::Ui,
    icon: NavIcon,
    label: &str,
    selected: bool,
    palette: &crate::ui::theme::SettingsPalette,
) -> egui::Response {
    let height = 30.0;
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            palette.nav_selected
        } else if response.hovered() {
            palette.nav_hover
        } else {
            egui::Color32::TRANSPARENT
        };
        if fill != egui::Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, CornerRadius::same(7), fill);
        }
        let icon_color = if selected {
            palette.accent
        } else {
            palette.text_secondary
        };
        ui.painter().text(
            rect.left_center() + vec2(18.0, 0.0),
            Align2::CENTER_CENTER,
            icon.glyph().to_string(),
            crate::ui::theme::icon_font(15.0),
            icon_color,
        );
        ui.painter().text(
            rect.left_center() + vec2(34.0, 0.0),
            Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(13.0),
            if selected {
                palette.text
            } else {
                palette.text_secondary
            },
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 调试/QA 用：按名称解析初始设置页（`BUBBLETOOL_SETTINGS_PAGE`）。
pub fn page_from_name(name: &str) -> Option<SettingsPage> {
    match name {
        "general" => Some(SettingsPage::General),
        "appearance" => Some(SettingsPage::Appearance),
        "todos" => Some(SettingsPage::Todos),
        "sound" => Some(SettingsPage::Sound),
        "minibar" => Some(SettingsPage::MiniBar),
        "plugins" => Some(SettingsPage::Plugins),
        "marketplace" => Some(SettingsPage::Marketplace),
        "keyhint" => Some(SettingsPage::KeyHint),
        "history" => Some(SettingsPage::History),
        "about" => Some(SettingsPage::About),
        _ => None,
    }
}

/// 页面对应的标题文案 key。
fn page_title(page: SettingsPage) -> &'static str {
    match page {
        SettingsPage::General => t("settings.tab.general"),
        SettingsPage::Appearance => t("settings.tab.appearance"),
        SettingsPage::Todos => t("settings.tab.todos"),
        SettingsPage::Sound => t("settings.tab.sound"),
        SettingsPage::MiniBar => t("settings.tab.minibar"),
        SettingsPage::Plugins => t("settings.tab.plugins"),
        SettingsPage::Marketplace => t("settings.tab.marketplace"),
        SettingsPage::KeyHint => t("settings.tab.keyhint"),
        SettingsPage::History => t("history.title"),
        SettingsPage::About => t("settings.tab.about"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::Settings;
    use crate::core::updater::UpdatePhase;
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
            SettingsPage::Appearance,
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
                crate::ui::theme::install_fonts(&ctx);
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
            crate::ui::theme::install_fonts(&ctx);
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let action = settings_page(ui, &mut view);
                    assert!(action.is_none(), "集市页首帧不应产生操作");
                });
            });
        }
    }
}
