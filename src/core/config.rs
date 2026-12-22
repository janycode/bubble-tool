//! 数据目录、设置模型与原子持久化。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::core::notify::channel::ChannelPreference;
use crate::core::notify::Severity;
use crate::core::updater::UpdateChannel;
use crate::ui::bubble::layout::Anchor;

/// 产品目录名与可执行文件名一致。
pub const APP_NAME: &str = "BubbleTool";
/// 覆盖数据目录的环境变量，供测试、便携运行与后续工单使用。
pub const DATA_DIR_ENV: &str = "BUBBLETOOL_DATA_DIR";
/// 当前设置文件结构版本。
pub const SCHEMA_VERSION: u32 = 1;

/// 气泡卡片背景不透明度范围（百分比）与默认值（plan.md §2.2）。
pub const OPACITY_PERCENT_MIN: u8 = 40;
pub const OPACITY_PERCENT_MAX: u8 = 100;
pub const OPACITY_PERCENT_DEFAULT: u8 = 96;
/// 提醒级气泡显示时长范围（秒）与默认值（plan.md §2.2）。
pub const REMINDER_SECONDS_MIN: u8 = 1;
pub const REMINDER_SECONDS_MAX: u8 = 10;
pub const REMINDER_SECONDS_DEFAULT: u8 = 6;
/// 警告级气泡显示时长范围（秒）与默认值（plan.md §2.2）。
pub const WARNING_SECONDS_MIN: u8 = 6;
pub const WARNING_SECONDS_MAX: u8 = 30;
pub const WARNING_SECONDS_DEFAULT: u8 = 12;
/// 气泡大小比例范围（百分比）与默认值（plan.md §2.2 增补：80%–150%）。
pub const BUBBLE_SCALE_PERCENT_MIN: u8 = 80;
pub const BUBBLE_SCALE_PERCENT_MAX: u8 = 150;
pub const BUBBLE_SCALE_PERCENT_DEFAULT: u8 = 100;
/// 同屏可叠加气泡数量范围与默认值；超出工作区高度时自动收敛到可容纳条数。
pub const BUBBLE_CAPACITY_MIN: u8 = 1;
pub const BUBBLE_CAPACITY_MAX: u8 = 10;
pub const BUBBLE_CAPACITY_DEFAULT: u8 = 3;
/// 设置窗口宽度（逻辑点）：固定不可手动拖宽，只能改高度或最大化。
pub const WINDOW_WIDTH_FIXED: i32 = 1080;
pub const WINDOW_WIDTH_DEFAULT: i32 = WINDOW_WIDTH_FIXED;
/// 设置窗口默认高度（逻辑点）；宽高均可自由拖动，不设自限。
pub const WINDOW_HEIGHT_DEFAULT: i32 = 682;
/// 计划免打扰默认时段 23:00–08:00（plan.md §2.4）。
pub const DND_START_DEFAULT: u16 = 23 * 60;
pub const DND_END_DEFAULT: u16 = 8 * 60;
/// 时间输入的分钟上限：23:59。
pub const DND_MINUTES_MAX: u16 = 23 * 60 + 59;
/// 全局音量范围（百分比）与默认值（plan.md §2.4、§5.5）。
pub const VOLUME_PERCENT_MIN: u8 = 0;
pub const VOLUME_PERCENT_MAX: u8 = 100;
pub const VOLUME_PERCENT_DEFAULT: u8 = 80;
/// 按键提示自定义规则上限（plan.md §2.8）。
pub const KEYHINT_CUSTOM_RULES_MAX: usize = 20;
/// 按键提示文案里的切换状态占位符（Caps Lock 开/关、Insert 插入/改写）。
pub const KEYHINT_STATE_PLACEHOLDER: &str = "{state}";
/// CPU/内存占用阈值范围与默认值（plan.md §2.9：≥90% 持续 5 分钟）。
pub const PERFORMANCE_LOAD_PERCENT_MIN: u8 = 50;
pub const PERFORMANCE_LOAD_PERCENT_MAX: u8 = 100;
pub const PERFORMANCE_LOAD_PERCENT_DEFAULT: u8 = 90;
/// 高负载持续时长范围（分钟）与默认值。
pub const PERFORMANCE_SUSTAIN_MINUTES_MIN: u8 = 1;
pub const PERFORMANCE_SUSTAIN_MINUTES_MAX: u8 = 60;
pub const PERFORMANCE_SUSTAIN_MINUTES_DEFAULT: u8 = 5;
/// 磁盘剩余阈值范围与默认值（plan.md §2.9：剩余 <10%）。
pub const DISK_FREE_PERCENT_MIN: u8 = 1;
pub const DISK_FREE_PERCENT_MAX: u8 = 50;
pub const DISK_FREE_PERCENT_DEFAULT: u8 = 10;
/// 电量警告阈值范围与默认值（plan.md §2.9：≤20% 警告）。
pub const BATTERY_WARN_PERCENT_MIN: u8 = 5;
pub const BATTERY_WARN_PERCENT_MAX: u8 = 50;
pub const BATTERY_WARN_PERCENT_DEFAULT: u8 = 20;
/// 电量紧急阈值范围与默认值（plan.md §2.9：≤10% 紧急）。
pub const BATTERY_URGENT_PERCENT_MIN: u8 = 1;
pub const BATTERY_URGENT_PERCENT_MAX: u8 = 49;
pub const BATTERY_URGENT_PERCENT_DEFAULT: u8 = 10;
/// 迷你条全局字号范围（pt）与默认值（沿用主题正文字号）。
pub const MINIBAR_FONT_SIZE_MIN: f32 = 9.0;
pub const MINIBAR_FONT_SIZE_MAX: f32 = 16.0;
pub const MINIBAR_FONT_SIZE_DEFAULT: f32 = 12.0;
/// 迷你条默认字体：等宽字体，数字与英文对齐更整齐。
pub const MINIBAR_FONT_FAMILY_DEFAULT: &str = "JetBrains Mono";
/// 气泡默认字体：与迷你条一致，等宽便于数字对齐。
pub const BUBBLE_FONT_FAMILY_DEFAULT: &str = "JetBrains Mono";
/// 气泡基准字号范围（pt）与默认值：标题 = 基准 + 1.5，正文 = 基准 - 1。
pub const BUBBLE_FONT_SIZE_MIN: f32 = 10.0;
pub const BUBBLE_FONT_SIZE_MAX: f32 = 20.0;
pub const BUBBLE_FONT_SIZE_DEFAULT: f32 = 14.0;
/// 迷你条文字整体不透明度范围与默认值（0–100%，10 刻度）。
pub const MINIBAR_OPACITY_PERCENT_MIN: u8 = 0;
pub const MINIBAR_OPACITY_PERCENT_MAX: u8 = 100;
pub const MINIBAR_OPACITY_PERCENT_DEFAULT: u8 = 100;
/// 迷你条刷新频率范围（秒）与默认值：同时驱动系统采样与迷你条重绘。
pub const MINIBAR_REFRESH_SECS_MIN: u8 = 1;
pub const MINIBAR_REFRESH_SECS_MAX: u8 = 10;
pub const MINIBAR_REFRESH_SECS_DEFAULT: u8 = 2;

/// 把 `#RRGGBB` 文字颜色规范化为小写；非法值返回 `None`。
pub fn normalize_minibar_color(value: &str) -> Option<String> {
    let hex = value.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", hex.to_ascii_lowercase()))
}

/// 解析 `#RRGGBB` 文字颜色为 RGB 分量；非法值返回 `None`。
pub fn parse_minibar_color(value: &str) -> Option<(u8, u8, u8)> {
    let hex = value.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    Some((
        u8::from_str_radix(&hex[0..2], 16).ok()?,
        u8::from_str_radix(&hex[2..4], 16).ok()?,
        u8::from_str_radix(&hex[4..6], 16).ok()?,
    ))
}

/// 把 RGB 分量格式化为 `#rrggbb`。
pub fn format_minibar_color(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

/// 解析数据目录：环境变量优先，其次 `%APPDATA%\BubbleTool`。
///
/// 参数显式传入而不是直接读环境，便于单元测试与后续便携模式复用。
pub fn resolve_data_dir(override_dir: Option<PathBuf>, appdata: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = override_dir.filter(|dir| !dir.as_os_str().is_empty()) {
        return dir;
    }
    match appdata.filter(|dir| !dir.as_os_str().is_empty()) {
        Some(root) => root.join(APP_NAME),
        None => PathBuf::from(".").join(APP_NAME),
    }
}

/// 当前进程的数据目录。
pub fn data_dir() -> PathBuf {
    resolve_data_dir(
        std::env::var_os(DATA_DIR_ENV).map(PathBuf::from),
        std::env::var_os("APPDATA").map(PathBuf::from),
    )
}

/// 应用运行期用到的固定路径集合。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub settings_file: PathBuf,
    /// 通知历史 JSONL（plan.md §6）。
    pub history_file: PathBuf,
    /// 插件根目录：`<data>/plugins`（plan.md §6）。
    pub plugins_dir: PathBuf,
    /// DPAPI 加密的敏感凭据。
    pub secrets_file: PathBuf,
    /// 本地待办清单（plan.md §6）。
    pub todos_file: PathBuf,
    /// 应用更新下载 staging（plan.md §5.14）。生产环境位于
    /// `%LOCALAPPDATA%\BubbleTool\update`，见 [`AppPaths::discover`]。
    pub update_dir: PathBuf,
    pub logs_dir: PathBuf,
}

impl AppPaths {
    pub fn discover() -> Self {
        let mut paths = Self::from_data_dir(data_dir());
        // 下载目录固定放在 LocalAppData，与 Roaming 设置/插件分离（plan.md §5.14）；
        // 便携或测试可用 BUBBLETOOL_UPDATE_DIR 覆盖。
        paths.update_dir = crate::core::updater::resolve_update_dir(
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        );
        paths
    }

    pub fn from_data_dir(data_dir: PathBuf) -> Self {
        Self {
            settings_file: data_dir.join("settings.json"),
            history_file: data_dir.join("history.jsonl"),
            plugins_dir: data_dir.join("plugins"),
            secrets_file: data_dir.join("secrets.bin"),
            todos_file: data_dir.join("todos.json"),
            update_dir: data_dir.join("update"),
            logs_dir: data_dir.join("logs"),
            data_dir,
        }
    }

    /// 创建数据目录与日志目录；已存在视为成功。
    pub fn ensure(&self) -> io::Result<()> {
        fs::create_dir_all(&self.data_dir)?;
        fs::create_dir_all(&self.logs_dir)
    }
}

/// 全局设置。新增字段时依赖 `#[serde(default)]` 保证旧文件仍可读取。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema_version: u32,
    pub general: GeneralSettings,
    pub appearance: AppearanceSettings,
    pub dnd: DndSettings,
    pub notification: NotificationSettings,
    pub sound: SoundSettings,
    pub keyhint: KeyHintSettings,
    pub performance: PerformanceSettings,
    pub minibar: MiniBarSettings,
    pub update: UpdateSettings,
    pub marketplace: MarketplaceSettings,
    pub window: WindowMemory,
    /// 预览卡片可见性：`None` 表示旧配置（全部可见），`Some` 为显式配置
    /// （未登记的卡片视为隐藏）。与采集、通知策略完全解耦。
    #[serde(default)]
    pub preview_card_visibility: Option<BTreeMap<String, bool>>,
    /// 预览卡片顺序：空表示未自定义，回退默认排序；非空按登记顺序展示，未登记卡片追加末尾。
    #[serde(default)]
    pub card_order: Vec<String>,
    /// 内建卡片（性能/电量）的默认展开状态：键为卡片 id，值为是否展开。
    /// 插件卡片的默认展开仍写在各实例配置的 `cardExpanded`。
    #[serde(default)]
    pub preview_card_expanded: BTreeMap<String, bool>,
    /// Nacos 控制台设置（置顶服务顺序等）。
    #[serde(default)]
    pub nacos: NacosSettings,
    /// 实验性功能设置（鬼畜模式、提醒免打扰）。
    #[serde(default)]
    pub experimental: ExperimentalSettings,
    /// 界面动效偏好：完整动效（默认）、跟随系统、减少动效（ADR-0041）。
    #[serde(default)]
    pub motion: MotionPreference,
}

/// 界面动效偏好：完整动效（默认）、跟随系统、减少动效。
///
/// 只影响界面过渡与反馈（含气泡进退场），不改变通知策略与显示时长。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MotionPreference {
    #[default]
    Full,
    System,
    Reduced,
}

impl MotionPreference {
    pub const ALL: [Self; 3] = [Self::Full, Self::System, Self::Reduced];

    /// 通用页「动效偏好」选项文案。
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Full => "settings.general.motion.full",
            Self::System => "settings.general.motion.system",
            Self::Reduced => "settings.general.motion.reduced",
        }
    }
}

/// 解析「跟随系统」后的生效动效档位。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EffectiveMotion {
    #[default]
    Full,
    Reduced,
}

/// 把动效偏好与系统「显示动画」开关解析为生效档位：完整 / 减少直通，
/// 跟随系统在系统关闭动画时降级为减少动效。
pub fn effective_motion(
    preference: MotionPreference,
    system_animations_enabled: bool,
) -> EffectiveMotion {
    match preference {
        MotionPreference::Full => EffectiveMotion::Full,
        MotionPreference::System => {
            if system_animations_enabled {
                EffectiveMotion::Full
            } else {
                EffectiveMotion::Reduced
            }
        }
        MotionPreference::Reduced => EffectiveMotion::Reduced,
    }
}

/// 实验性功能设置。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ExperimentalSettings {
    /// 鬼畜模式（爆发）总开关；关闭时按提醒项的勾选不生效。
    pub burst: bool,
    /// 参与鬼畜的提醒项 id 集合。
    pub burst_kinds: BTreeSet<String>,
    /// 已静音（提醒免打扰）的提醒项 id 集合。
    pub muted_kinds: BTreeSet<String>,
}

/// Nacos 控制台设置。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NacosSettings {
    /// 置顶的服务名，排在卡片最前；未登记的服务按快照顺序跟随其后。
    pub pinned_services: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            general: GeneralSettings::default(),
            appearance: AppearanceSettings::default(),
            dnd: DndSettings::default(),
            notification: NotificationSettings::default(),
            sound: SoundSettings::default(),
            keyhint: KeyHintSettings::default(),
            performance: PerformanceSettings::default(),
            minibar: MiniBarSettings::default(),
            update: UpdateSettings::default(),
            marketplace: MarketplaceSettings::default(),
            window: WindowMemory::default(),
            // 全新安装默认隐藏全部卡片；旧配置缺字段时 serde 得到 `None`。
            preview_card_visibility: Some(BTreeMap::new()),
            card_order: Vec::new(),
            preview_card_expanded: BTreeMap::new(),
            nacos: NacosSettings::default(),
            experimental: ExperimentalSettings::default(),
            motion: MotionPreference::default(),
        }
    }
}

/// 单张预览卡片是否可见：旧配置（`None`）全部可见，显式配置缺省视为隐藏。
pub fn preview_card_visible(visibility: Option<&BTreeMap<String, bool>>, card_id: &str) -> bool {
    match visibility {
        None => true,
        Some(cards) => cards.get(card_id).copied().unwrap_or(false),
    }
}

/// 设置窗口的尺寸/位置记忆（逻辑点）；`x`/`y` 为 `None` 时首次居中。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowMemory {
    pub width: i32,
    pub height: i32,
    pub x: Option<i32>,
    pub y: Option<i32>,
}

impl Default for WindowMemory {
    fn default() -> Self {
        Self {
            width: WINDOW_WIDTH_DEFAULT,
            height: WINDOW_HEIGHT_DEFAULT,
            x: None,
            y: None,
        }
    }
}

impl WindowMemory {
    /// 窗口宽高可自由拖动，这里只修复手工编辑/异常退出留下的非正值。
    pub fn clamp(&mut self) {
        if self.width <= 0 {
            self.width = WINDOW_WIDTH_DEFAULT;
        }
        if self.height <= 0 {
            self.height = WINDOW_HEIGHT_DEFAULT;
        }
    }
}

/// 通用页设置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSettings {
    /// 开机自启默认开启（plan.md §2.1）。
    pub autostart: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self { autostart: true }
    }
}

/// 界面主题模式：跟随系统、浅色、深色；作用于设置窗口与全部气泡/预览/迷你条。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// 外观页设置：锚点九宫格、目标显示器、卡片不透明度与警告时长（plan.md §2.2）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    /// 气泡停靠的锚点，默认右下（与 Windows 通知一致）。
    pub anchor: Anchor,
    /// 开启后气泡出现在鼠标所在显示器，关闭时固定在主屏。
    pub follow_cursor_monitor: bool,
    /// 卡片背景不透明度（百分比，40–100），默认 96。
    pub opacity_percent: u8,
    /// 提醒级气泡的可见时长（秒，1–10），默认 6。
    pub reminder_seconds: u8,
    /// 警告级气泡的可见时长（秒，6–30），默认 12。
    pub warning_seconds: u8,
    /// 深浅色主题，默认跟随系统。
    pub theme: ThemeMode,
    /// 气泡大小比例（百分比，80–150），默认 100。
    pub bubble_scale: u8,
    /// 同屏可叠加气泡数量（1–10），默认 3；超出工作区高度时自动收敛。
    pub bubble_capacity: u8,
    /// 气泡样式 id，缺省空串（渲染时回退 native）；未知值不改写用户文件。
    pub bubble_style: String,
    /// 气泡字体族名，来自系统已安装字体，默认 JetBrains Mono。
    pub bubble_font_family: String,
    /// 气泡基准字号（pt，10–20）：标题 = 基准 + 1.5，正文 = 基准 - 1。
    pub bubble_font_size: u8,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            anchor: Anchor::BottomRight,
            follow_cursor_monitor: false,
            opacity_percent: OPACITY_PERCENT_DEFAULT,
            reminder_seconds: REMINDER_SECONDS_DEFAULT,
            warning_seconds: WARNING_SECONDS_DEFAULT,
            theme: ThemeMode::System,
            bubble_scale: BUBBLE_SCALE_PERCENT_DEFAULT,
            bubble_capacity: BUBBLE_CAPACITY_DEFAULT,
            bubble_style: String::new(),
            bubble_font_family: BUBBLE_FONT_FAMILY_DEFAULT.to_owned(),
            bubble_font_size: BUBBLE_FONT_SIZE_DEFAULT as u8,
        }
    }
}

impl AppearanceSettings {
    /// 把手工编辑或旧版本文件里的越界值收敛到合法范围。
    pub fn clamp(&mut self) {
        self.opacity_percent = self
            .opacity_percent
            .clamp(OPACITY_PERCENT_MIN, OPACITY_PERCENT_MAX);
        self.reminder_seconds = self
            .reminder_seconds
            .clamp(REMINDER_SECONDS_MIN, REMINDER_SECONDS_MAX);
        self.warning_seconds = self
            .warning_seconds
            .clamp(WARNING_SECONDS_MIN, WARNING_SECONDS_MAX);
        self.bubble_scale = self
            .bubble_scale
            .clamp(BUBBLE_SCALE_PERCENT_MIN, BUBBLE_SCALE_PERCENT_MAX);
        self.bubble_capacity = self
            .bubble_capacity
            .clamp(BUBBLE_CAPACITY_MIN, BUBBLE_CAPACITY_MAX);
        self.bubble_font_size = self
            .bubble_font_size
            .clamp(BUBBLE_FONT_SIZE_MIN as u8, BUBBLE_FONT_SIZE_MAX as u8);
        if self.bubble_font_family.trim().is_empty() {
            self.bubble_font_family = BUBBLE_FONT_FAMILY_DEFAULT.to_owned();
        } else {
            self.bubble_font_family = self.bubble_font_family.trim().to_owned();
        }
    }
}

/// 免打扰设置（plan.md §2.4）：手动暂停截止时间与每日计划时段。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DndSettings {
    /// 手动暂停的截止时间（Unix 秒）；`None` 表示未暂停。
    ///
    /// 持久化后重启仍生效：当前时间早于该值即视为暂停中。
    pub manual_until: Option<i64>,
    pub schedule: DndSchedule,
}

impl DndSettings {
    /// 把手工编辑文件里的越界分钟收敛到 0–1439。
    pub fn clamp(&mut self) {
        self.schedule.clamp();
    }
}

/// 每日计划免打扰时段；起止均为当日分钟（`hour * 60 + minute`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DndSchedule {
    pub enabled: bool,
    pub start_minutes: u16,
    pub end_minutes: u16,
}

impl Default for DndSchedule {
    fn default() -> Self {
        Self {
            enabled: false,
            start_minutes: DND_START_DEFAULT,
            end_minutes: DND_END_DEFAULT,
        }
    }
}

/// 通知页设置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    /// 测试源（设置页测试按钮与 `--test-toast`）的通道偏好，默认自动。
    pub test_channel: ChannelPreference,
    /// 系统通知（Toast）是否静音，默认保留系统提示音。
    #[serde(default)]
    pub toast_silent: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            test_channel: ChannelPreference::Auto,
            toast_silent: false,
        }
    }
}

/// 单一严重级别的提示音来源（plan.md §2.4）。
///
/// 序列化形式固定为：`"builtin"` / `"system-event"` / `"silent"` /
/// `{"custom":"<wav 路径>"}`。读到未知值时退化为默认的 [`SoundChoice::Builtin`]，
/// 不因为手工编辑出错而让整份设置失效。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SoundChoice {
    /// 程序合成的内置短音，受应用内音量控制。
    #[default]
    Builtin,
    /// Windows 系统事件音（winmm），跟随系统提示音音量。
    SystemEvent,
    /// 用户提供的 wav 文件，受应用内音量控制。
    Custom(String),
    /// 不播放。
    Silent,
}

/// 反序列化的中间形态：字符串名称或 `{"custom": "路径"}` 对象。
#[derive(Deserialize)]
#[serde(untagged)]
enum RawSoundChoice {
    Name(String),
    Custom { custom: String },
}

impl SoundChoice {
    /// 设置界面下拉框与文案的 i18n key。
    pub fn label_key(&self) -> &'static str {
        match self {
            Self::Builtin => "settings.sound.choice.builtin",
            Self::SystemEvent => "settings.sound.choice.system",
            Self::Custom(_) => "settings.sound.choice.custom",
            Self::Silent => "settings.sound.choice.silent",
        }
    }

    /// 下拉框展示顺序。
    pub const ALL: [Self; 4] = [
        Self::Builtin,
        Self::SystemEvent,
        Self::Custom(String::new()),
        Self::Silent,
    ];

    /// 自定义 wav 路径；内置/系统/静音返回 `None`。
    pub fn custom_path(&self) -> Option<&str> {
        match self {
            Self::Custom(path) => Some(path),
            _ => None,
        }
    }
}

impl Serialize for SoundChoice {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        match self {
            Self::Builtin => serializer.serialize_str("builtin"),
            Self::SystemEvent => serializer.serialize_str("system-event"),
            Self::Silent => serializer.serialize_str("silent"),
            Self::Custom(path) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("custom", path)?;
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for SoundChoice {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // 未知值退化为内置音效：这里吞掉解析错误，返回默认值而不是让上层失败。
        let Ok(raw) = RawSoundChoice::deserialize(deserializer) else {
            return Ok(Self::Builtin);
        };
        Ok(match raw {
            RawSoundChoice::Name(name) => match name.as_str() {
                "system-event" => Self::SystemEvent,
                "silent" => Self::Silent,
                _ => Self::Builtin,
            },
            RawSoundChoice::Custom { custom } => Self::Custom(custom),
        })
    }
}

/// 声音页设置（plan.md §2.4、§5.5）：三档音效与全局音量。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundSettings {
    pub reminder: SoundChoice,
    pub warning: SoundChoice,
    pub urgent: SoundChoice,
    /// 应用内音量（百分比，0–100），只影响内置音效与自定义 wav。
    pub volume_percent: u8,
}

impl Default for SoundSettings {
    fn default() -> Self {
        Self {
            reminder: SoundChoice::Builtin,
            warning: SoundChoice::Builtin,
            urgent: SoundChoice::Builtin,
            volume_percent: VOLUME_PERCENT_DEFAULT,
        }
    }
}

impl SoundSettings {
    /// 指定级别的音效选择。
    pub fn choice(&self, severity: Severity) -> &SoundChoice {
        match severity {
            Severity::Reminder => &self.reminder,
            Severity::Warning => &self.warning,
            Severity::Urgent => &self.urgent,
        }
    }

    /// 指定级别的音效选择（可变）。
    pub fn choice_mut(&mut self, severity: Severity) -> &mut SoundChoice {
        match severity {
            Severity::Reminder => &mut self.reminder,
            Severity::Warning => &mut self.warning,
            Severity::Urgent => &mut self.urgent,
        }
    }

    /// 把手工编辑文件里的越界音量收敛到 0–100。
    pub fn clamp(&mut self) {
        self.volume_percent = self
            .volume_percent
            .clamp(VOLUME_PERCENT_MIN, VOLUME_PERCENT_MAX);
    }
}

/// 性能与电量提醒设置（plan.md §2.9）：阈值与高负载持续时长。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PerformanceSettings {
    /// CPU 占用阈值（百分比，50–100），默认 90。
    pub cpu_percent: u8,
    /// 内存占用阈值（百分比，50–100），默认 90。
    pub memory_percent: u8,
    /// 高负载需要持续的分钟数（1–60），默认 5。
    pub sustain_minutes: u8,
    /// 磁盘剩余空间阈值（百分比，1–50），默认 10。
    pub disk_free_percent: u8,
    /// 低电量警告阈值（百分比，5–50），默认 20。
    pub battery_warn_percent: u8,
    /// 低电量紧急阈值（百分比，1–49），默认 10，且不高于警告阈值。
    pub battery_urgent_percent: u8,
    /// CPU 温度监测开关（性能控制台用），默认开启。
    pub temperature_monitoring: bool,
    /// 进程排行开关（性能控制台用），默认开启，仅在控制台打开时采集。
    pub process_ranking: bool,
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self {
            cpu_percent: PERFORMANCE_LOAD_PERCENT_DEFAULT,
            memory_percent: PERFORMANCE_LOAD_PERCENT_DEFAULT,
            sustain_minutes: PERFORMANCE_SUSTAIN_MINUTES_DEFAULT,
            disk_free_percent: DISK_FREE_PERCENT_DEFAULT,
            battery_warn_percent: BATTERY_WARN_PERCENT_DEFAULT,
            battery_urgent_percent: BATTERY_URGENT_PERCENT_DEFAULT,
            temperature_monitoring: true,
            process_ranking: true,
        }
    }
}

impl PerformanceSettings {
    /// 把手工编辑或旧版本文件里的越界值收敛到合法范围。
    pub fn clamp(&mut self) {
        self.cpu_percent = self
            .cpu_percent
            .clamp(PERFORMANCE_LOAD_PERCENT_MIN, PERFORMANCE_LOAD_PERCENT_MAX);
        self.memory_percent = self
            .memory_percent
            .clamp(PERFORMANCE_LOAD_PERCENT_MIN, PERFORMANCE_LOAD_PERCENT_MAX);
        self.sustain_minutes = self.sustain_minutes.clamp(
            PERFORMANCE_SUSTAIN_MINUTES_MIN,
            PERFORMANCE_SUSTAIN_MINUTES_MAX,
        );
        self.disk_free_percent = self
            .disk_free_percent
            .clamp(DISK_FREE_PERCENT_MIN, DISK_FREE_PERCENT_MAX);
        self.battery_warn_percent = self
            .battery_warn_percent
            .clamp(BATTERY_WARN_PERCENT_MIN, BATTERY_WARN_PERCENT_MAX);
        self.battery_urgent_percent = self
            .battery_urgent_percent
            .clamp(BATTERY_URGENT_PERCENT_MIN, BATTERY_URGENT_PERCENT_MAX)
            .min(self.battery_warn_percent);
    }
}

impl DndSchedule {
    pub fn clamp(&mut self) {
        self.start_minutes = self.start_minutes.min(DND_MINUTES_MAX);
        self.end_minutes = self.end_minutes.min(DND_MINUTES_MAX);
    }
}

/// 按键提示预设项（plan.md §2.8）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyHintPreset {
    Copy,
    Save,
    CapsLock,
    Insert,
}

impl KeyHintPreset {
    /// 设置页展示顺序。
    pub const ALL: [Self; 4] = [Self::Copy, Self::Save, Self::CapsLock, Self::Insert];

    /// 预设项名称的 i18n key。
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Copy => "settings.keyhint.preset.copy",
            Self::Save => "settings.keyhint.preset.save",
            Self::CapsLock => "settings.keyhint.preset.caps_lock",
            Self::Insert => "settings.keyhint.preset.insert",
        }
    }

    /// 默认文案；切换类按键用 `{state}` 占位符表示切换后的状态。
    pub fn default_text(self) -> &'static str {
        match self {
            Self::Copy => "复制成功",
            Self::Save => "保存成功",
            Self::CapsLock => "大写锁定：{state}",
            Self::Insert => "输入模式：{state}",
        }
    }

    /// Caps Lock / Insert 需要读取切换后的状态生成文案。
    pub fn has_toggle_state(self) -> bool {
        matches!(self, Self::CapsLock | Self::Insert)
    }
}

/// 单个预设项的开关与文案。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyHintPresetSettings {
    pub enabled: bool,
    pub text: String,
}

impl KeyHintPresetSettings {
    pub fn new(preset: KeyHintPreset) -> Self {
        Self {
            enabled: true,
            text: preset.default_text().to_owned(),
        }
    }
}

impl Default for KeyHintPresetSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            text: String::new(),
        }
    }
}

/// 自定义「组合键 → 文案」规则；`chord` 保存用户输入原文，由按键提示引擎解析。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyHintCustomRule {
    pub chord: String,
    pub text: String,
}

/// 按键提示设置（plan.md §2.8、§5.9）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyHintSettings {
    /// 全局开关；关闭时不安装键盘钩子，默认为关。
    pub enabled: bool,
    #[serde(default = "default_copy_preset")]
    pub copy: KeyHintPresetSettings,
    #[serde(default = "default_save_preset")]
    pub save: KeyHintPresetSettings,
    #[serde(default = "default_caps_lock_preset")]
    pub caps_lock: KeyHintPresetSettings,
    #[serde(default = "default_insert_preset")]
    pub insert: KeyHintPresetSettings,
    /// 自定义规则，最多 [`KEYHINT_CUSTOM_RULES_MAX`] 条。
    pub custom: Vec<KeyHintCustomRule>,
}

fn default_copy_preset() -> KeyHintPresetSettings {
    KeyHintPresetSettings::new(KeyHintPreset::Copy)
}

fn default_save_preset() -> KeyHintPresetSettings {
    KeyHintPresetSettings::new(KeyHintPreset::Save)
}

fn default_caps_lock_preset() -> KeyHintPresetSettings {
    KeyHintPresetSettings::new(KeyHintPreset::CapsLock)
}

fn default_insert_preset() -> KeyHintPresetSettings {
    KeyHintPresetSettings::new(KeyHintPreset::Insert)
}

impl Default for KeyHintSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            copy: default_copy_preset(),
            save: default_save_preset(),
            caps_lock: default_caps_lock_preset(),
            insert: default_insert_preset(),
            custom: Vec::new(),
        }
    }
}

impl KeyHintSettings {
    pub fn preset(&self, preset: KeyHintPreset) -> &KeyHintPresetSettings {
        match preset {
            KeyHintPreset::Copy => &self.copy,
            KeyHintPreset::Save => &self.save,
            KeyHintPreset::CapsLock => &self.caps_lock,
            KeyHintPreset::Insert => &self.insert,
        }
    }

    pub fn preset_mut(&mut self, preset: KeyHintPreset) -> &mut KeyHintPresetSettings {
        match preset {
            KeyHintPreset::Copy => &mut self.copy,
            KeyHintPreset::Save => &mut self.save,
            KeyHintPreset::CapsLock => &mut self.caps_lock,
            KeyHintPreset::Insert => &mut self.insert,
        }
    }

    /// 收敛手工编辑的越界值：自定义规则截断到上限，空预设文案回退为默认。
    pub fn clamp(&mut self) {
        self.custom.truncate(KEYHINT_CUSTOM_RULES_MAX);
        for preset in KeyHintPreset::ALL {
            let text = std::mem::take(&mut self.preset_mut(preset).text);
            self.preset_mut(preset).text = normalized_preset_text(preset, text);
        }
    }
}

/// 空白文案回退为默认文案，避免保存后气泡显示为空。
fn normalized_preset_text(preset: KeyHintPreset, text: String) -> String {
    if text.trim().is_empty() {
        preset.default_text().to_owned()
    } else {
        text
    }
}

/// 迷你条显示项（plan.md §2.7）：默认 CPU/内存/网络/电量，可多选并排序。
///
/// 插件/远端摘要项（天气、AI 余额、待办数、Nacos、Jenkins）默认不选；
/// 数据来自共享状态快照与共享待办计数，不新增轮询。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MiniBarItem {
    Cpu,
    Memory,
    Network,
    Battery,
    Weather,
    AiBalance,
    Todos,
    Nacos,
    Jenkins,
}

impl MiniBarItem {
    /// 候选项全集与设置页未选项的展示顺序。
    pub const ALL: [Self; 9] = [
        Self::Cpu,
        Self::Memory,
        Self::Network,
        Self::Battery,
        Self::Weather,
        Self::AiBalance,
        Self::Todos,
        Self::Nacos,
        Self::Jenkins,
    ];

    /// 默认显示项（plan.md §2.7）：CPU / 内存 / 网络 / 电量。
    pub const DEFAULT: [Self; 4] = [Self::Cpu, Self::Memory, Self::Network, Self::Battery];

    /// 序列化名（稳定不变，供 #27 扩展插件/远端指标时沿用）。
    pub fn key(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::Network => "network",
            Self::Battery => "battery",
            Self::Weather => "weather",
            Self::AiBalance => "ai-balance",
            Self::Todos => "todos",
            Self::Nacos => "nacos",
            Self::Jenkins => "jenkins",
        }
    }

    /// 设置页与迷你条共用的指标名（内置项复用状态卡片的文案）。
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Cpu => "status.card.cpu",
            Self::Memory => "status.card.memory",
            Self::Network => "status.card.network",
            Self::Battery => "status.card.battery.level",
            Self::Weather => "minibar.item.weather",
            Self::AiBalance => "minibar.item.ai_balance",
            Self::Todos => "minibar.item.todos",
            Self::Nacos => "minibar.item.nacos",
            Self::Jenkins => "minibar.item.jenkins",
        }
    }

    /// 反序列化：未知名称返回 `None`，由 [`MiniBarSettings`] 决定回退策略。
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == key)
    }
}

impl Serialize for MiniBarItem {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

/// 迷你条嵌入任务栏时的停靠侧：左侧（小组件右侧）或右侧（开始按钮左侧）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TaskbarPosition {
    Left,
    /// 默认右侧：避开常见驻留任务栏左侧的第三方工具（如 TrafficMonitor）。
    #[default]
    Right,
}

impl TaskbarPosition {
    pub fn key(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            _ => None,
        }
    }
}

impl Serialize for TaskbarPosition {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

/// 迷你条设置：全局开关、显示项顺序与嵌入模式（plan.md §2.7、§5.8、§5.15）。
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MiniBarSettings {
    /// 启用迷你条，默认关闭。
    pub enabled: bool,
    /// Win11 任务栏嵌入（best-effort），默认关闭：关闭或失败时悬浮。
    pub embed_in_taskbar: bool,
    /// 嵌入时的停靠侧，默认右侧。
    pub taskbar_position: TaskbarPosition,
    /// 显示项按此顺序排布；空列表表示用户取消了全部显示项。
    pub items: Vec<MiniBarItem>,
    /// 是否按背景明暗自动反色（白/黑文字），默认开启。
    pub minibar_auto_color: bool,
    /// 全局字体名，来自系统已安装字体，默认 Segoe UI。
    pub minibar_font_family: String,
    /// 全局字号（pt，9–16，整数步进），默认 12。
    pub minibar_font_size: f32,
    /// 逐显示项手动文字颜色（显示项 key → `#rrggbb`），优先于自动反色。
    pub minibar_item_colors: BTreeMap<String, String>,
    /// 文字整体不透明度（0–100%），默认 100%。
    pub minibar_opacity_percent: u8,
    /// 刷新频率（秒，1–10），同时驱动系统采样与迷你条重绘。
    pub minibar_refresh_secs: u8,
}

impl Default for MiniBarSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            embed_in_taskbar: false,
            taskbar_position: TaskbarPosition::default(),
            items: MiniBarItem::DEFAULT.to_vec(),
            minibar_auto_color: true,
            minibar_font_family: MINIBAR_FONT_FAMILY_DEFAULT.to_owned(),
            minibar_font_size: MINIBAR_FONT_SIZE_DEFAULT,
            minibar_item_colors: BTreeMap::new(),
            minibar_opacity_percent: MINIBAR_OPACITY_PERCENT_DEFAULT,
            minibar_refresh_secs: MINIBAR_REFRESH_SECS_DEFAULT,
        }
    }
}

impl MiniBarSettings {
    /// 去重并保留首次出现的顺序；空列表保持为空。越界字号、非法颜色与空字体名收敛到默认值。
    pub fn clamp(&mut self) {
        let mut seen: Vec<MiniBarItem> = Vec::with_capacity(self.items.len());
        self.items.retain(|item| {
            if seen.contains(item) {
                false
            } else {
                seen.push(*item);
                true
            }
        });
        if self.minibar_font_family.trim().is_empty() {
            self.minibar_font_family = MINIBAR_FONT_FAMILY_DEFAULT.to_owned();
        } else {
            self.minibar_font_family = self.minibar_font_family.trim().to_owned();
        }
        self.minibar_font_size = if self.minibar_font_size.is_finite() {
            // 字号为整数步进：迁移旧配置里的小数（如 12.5）到最近整数。
            self.minibar_font_size
                .round()
                .clamp(MINIBAR_FONT_SIZE_MIN, MINIBAR_FONT_SIZE_MAX)
        } else {
            MINIBAR_FONT_SIZE_DEFAULT
        };
        self.minibar_item_colors.retain(|key, value| {
            MiniBarItem::from_key(key).is_some() && normalize_minibar_color(value).is_some()
        });
        for value in self.minibar_item_colors.values_mut() {
            if let Some(normalized) = normalize_minibar_color(value) {
                *value = normalized;
            }
        }
        self.minibar_opacity_percent = self
            .minibar_opacity_percent
            .clamp(MINIBAR_OPACITY_PERCENT_MIN, MINIBAR_OPACITY_PERCENT_MAX);
        self.minibar_refresh_secs = self
            .minibar_refresh_secs
            .clamp(MINIBAR_REFRESH_SECS_MIN, MINIBAR_REFRESH_SECS_MAX);
    }

    /// 采样与重绘间隔（`clamp` 已保证不小于 1 秒）。
    pub fn refresh_interval(&self) -> Duration {
        Duration::from_secs(u64::from(self.minibar_refresh_secs))
    }
}

/// 反序列化的中间形态：`items` 缺失（`None`）与显式空列表语义不同。
#[derive(Deserialize, Default)]
#[serde(default)]
struct RawMiniBarSettings {
    enabled: bool,
    embed_in_taskbar: bool,
    taskbar_position: Option<String>,
    items: Option<Vec<serde_json::Value>>,
    minibar_auto_color: Option<bool>,
    minibar_font_family: Option<String>,
    minibar_font_size: Option<f32>,
    minibar_item_colors: Option<BTreeMap<String, String>>,
    minibar_opacity_percent: Option<u8>,
    minibar_refresh_secs: Option<u8>,
}

impl<'de> Deserialize<'de> for MiniBarSettings {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawMiniBarSettings::deserialize(deserializer)?;
        let mut items = match raw.items {
            Some(values) => {
                let filtered: Vec<MiniBarItem> = values
                    .iter()
                    .filter_map(|value| value.as_str().and_then(MiniBarItem::from_key))
                    .collect();
                // 全部是未知名称时回退到默认项，避免手工改坏后迷你条空白；
                // 显式空列表则尊重用户「全部取消」。
                if filtered.is_empty() && !values.is_empty() {
                    MiniBarItem::DEFAULT.to_vec()
                } else {
                    filtered
                }
            }
            None => MiniBarItem::DEFAULT.to_vec(),
        };
        items.truncate(MiniBarItem::ALL.len());
        let mut settings = Self {
            enabled: raw.enabled,
            embed_in_taskbar: raw.embed_in_taskbar,
            taskbar_position: raw
                .taskbar_position
                .as_deref()
                .and_then(TaskbarPosition::from_key)
                .unwrap_or_default(),
            items,
            minibar_auto_color: raw.minibar_auto_color.unwrap_or(true),
            minibar_font_family: raw
                .minibar_font_family
                .unwrap_or_else(|| MINIBAR_FONT_FAMILY_DEFAULT.to_owned()),
            minibar_font_size: raw.minibar_font_size.unwrap_or(MINIBAR_FONT_SIZE_DEFAULT),
            minibar_item_colors: raw.minibar_item_colors.unwrap_or_default(),
            minibar_opacity_percent: raw
                .minibar_opacity_percent
                .unwrap_or(MINIBAR_OPACITY_PERCENT_DEFAULT),
            minibar_refresh_secs: raw
                .minibar_refresh_secs
                .unwrap_or(MINIBAR_REFRESH_SECS_DEFAULT),
        };
        settings.clamp();
        Ok(settings)
    }
}

/// 应用更新设置（plan.md §2.11、§5.14）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// 用户选择跳过的版本（规范化为不带 `v` 的 semver 文本）。
    pub skipped_version: Option<String>,
    /// 更新频道：产品仅提供稳定通道，字段保留以兼容既有清单与配置。
    pub channel: UpdateChannel,
    /// 启动 5 分钟后自动检查、此后每 6 小时；默认开启。
    pub auto_check: bool,
    /// 发现新版本后后台静默下载；默认开启。
    pub auto_download: bool,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            skipped_version: None,
            channel: UpdateChannel::Stable,
            auto_check: true,
            auto_download: true,
        }
    }
}

impl UpdateSettings {
    /// 跳过版本统一为规范 semver；空白或无效值视为未跳过。
    pub fn clamp(&mut self) {
        self.skipped_version = self
            .skipped_version
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(crate::core::updater::parse_version)
            .and_then(Result::ok)
            .map(|version| version.to_string());
    }
}

/// 集市设置（plan.md §2.10、§5.13）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarketplaceSettings {
    /// 安装后自动更新集市插件，默认关闭。
    pub auto_update: bool,
}

/// 设置文件的读取结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadOutcome {
    Loaded,
    Missing,
    /// 文件不可读或不是合法 JSON，调用方应记录原因并继续使用默认值。
    Invalid(String),
}

/// 设置仓库：持有文件路径与内存中的设置，所有修改立即原子落盘。
#[derive(Debug)]
pub struct SettingsStore {
    path: PathBuf,
    settings: Settings,
}

impl SettingsStore {
    /// 读取设置；文件缺失或损坏时返回默认值，不在这里写盘。
    pub fn load(path: &Path) -> (Self, LoadOutcome) {
        let fallback = |outcome| {
            (
                Self {
                    path: path.to_path_buf(),
                    settings: Settings::default(),
                },
                outcome,
            )
        };
        match fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<Settings>(&bytes) {
                Ok(mut settings) => {
                    // 旧文件或手工编辑可能带越界值，读入时收敛到合法范围。
                    settings.appearance.clamp();
                    settings.dnd.clamp();
                    settings.sound.clamp();
                    settings.keyhint.clamp();
                    settings.performance.clamp();
                    settings.minibar.clamp();
                    settings.update.clamp();
                    settings.window.clamp();
                    (
                        Self {
                            path: path.to_path_buf(),
                            settings,
                        },
                        LoadOutcome::Loaded,
                    )
                }
                Err(error) => fallback(LoadOutcome::Invalid(error.to_string())),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => fallback(LoadOutcome::Missing),
            Err(error) => fallback(LoadOutcome::Invalid(error.to_string())),
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// 修改开机自启并立即落盘；落盘失败时回滚内存值，保证界面与磁盘一致。
    pub fn set_autostart(&mut self, enabled: bool) -> io::Result<()> {
        self.update_and_save(|settings| settings.general.autostart = enabled)
    }

    /// 修改气泡锚点并立即落盘，失败回滚。
    pub fn set_anchor(&mut self, anchor: Anchor) -> io::Result<()> {
        self.update_and_save(|settings| settings.appearance.anchor = anchor)
    }

    /// 修改「跟随鼠标所在屏」并立即落盘，失败回滚。
    pub fn set_follow_cursor_monitor(&mut self, enabled: bool) -> io::Result<()> {
        self.update_and_save(|settings| settings.appearance.follow_cursor_monitor = enabled)
    }

    /// 修改气泡不透明度（百分比，越界输入被裁剪）并立即落盘，失败回滚。
    pub fn set_opacity_percent(&mut self, percent: u8) -> io::Result<()> {
        self.update_and_save(|settings| {
            settings.appearance.opacity_percent =
                percent.clamp(OPACITY_PERCENT_MIN, OPACITY_PERCENT_MAX)
        })
    }

    /// 修改气泡大小比例（百分比，越界裁剪）并立即落盘，失败回滚。
    pub fn set_bubble_scale(&mut self, percent: u8) -> io::Result<()> {
        self.update_and_save(|settings| {
            settings.appearance.bubble_scale =
                percent.clamp(BUBBLE_SCALE_PERCENT_MIN, BUBBLE_SCALE_PERCENT_MAX)
        })
    }

    /// 修改同屏可叠加气泡数量（1–10，越界裁剪）并立即落盘，失败回滚。
    pub fn set_bubble_capacity(&mut self, capacity: u8) -> io::Result<()> {
        self.update_and_save(|settings| {
            settings.appearance.bubble_capacity =
                capacity.clamp(BUBBLE_CAPACITY_MIN, BUBBLE_CAPACITY_MAX)
        })
    }

    /// 选择气泡样式并立即落盘，失败回滚。原样保存 id，未知值由渲染层回退 native。
    pub fn set_bubble_style(&mut self, id: &str) -> io::Result<()> {
        self.update_and_save(|settings| settings.appearance.bubble_style = id.to_owned())
    }

    /// 修改提醒级气泡时长（秒，1–10，越界输入被裁剪）并立即落盘，失败回滚。
    pub fn set_reminder_seconds(&mut self, seconds: u8) -> io::Result<()> {
        self.update_and_save(|settings| {
            settings.appearance.reminder_seconds =
                seconds.clamp(REMINDER_SECONDS_MIN, REMINDER_SECONDS_MAX)
        })
    }

    /// 修改警告级气泡时长（秒，6–30，越界输入被裁剪）并立即落盘，失败回滚。
    pub fn set_warning_seconds(&mut self, seconds: u8) -> io::Result<()> {
        self.update_and_save(|settings| {
            settings.appearance.warning_seconds =
                seconds.clamp(WARNING_SECONDS_MIN, WARNING_SECONDS_MAX)
        })
    }

    /// 修改气泡字体族与基准字号并立即落盘，失败回滚。
    pub fn set_bubble_font(&mut self, family: &str, size: u8) -> io::Result<()> {
        self.update_and_save(|settings| {
            settings.appearance.bubble_font_family = family.trim().to_owned();
            settings.appearance.bubble_font_size =
                size.clamp(BUBBLE_FONT_SIZE_MIN as u8, BUBBLE_FONT_SIZE_MAX as u8);
        })
    }

    /// 修改界面主题并立即落盘，失败回滚。
    pub fn set_theme(&mut self, theme: ThemeMode) -> io::Result<()> {
        self.update_and_save(|settings| settings.appearance.theme = theme)
    }

    /// 修改界面动效偏好并立即落盘，失败回滚（ADR-0041）。
    pub fn set_motion(&mut self, motion: MotionPreference) -> io::Result<()> {
        self.update_and_save(|settings| settings.motion = motion)
    }

    /// 记住设置窗口尺寸/位置（越界值先裁剪）并立即落盘，失败回滚。
    pub fn set_window_memory(&mut self, memory: WindowMemory) -> io::Result<()> {
        self.update_and_save(|settings| {
            let mut memory = memory;
            memory.clamp();
            settings.window = memory;
        })
    }

    /// 修改手动暂停截止时间（Unix 秒；`None` 表示恢复通知）并立即落盘，失败回滚。
    pub fn set_dnd_manual_until(&mut self, until: Option<i64>) -> io::Result<()> {
        self.update_and_save(|settings| settings.dnd.manual_until = until)
    }

    /// 修改计划免打扰开关并立即落盘，失败回滚。
    pub fn set_dnd_schedule_enabled(&mut self, enabled: bool) -> io::Result<()> {
        self.update_and_save(|settings| settings.dnd.schedule.enabled = enabled)
    }

    /// 修改计划免打扰开始时间（当日分钟，越界裁剪）并立即落盘，失败回滚。
    pub fn set_dnd_schedule_start(&mut self, minutes: u16) -> io::Result<()> {
        self.update_and_save(|settings| {
            settings.dnd.schedule.start_minutes = minutes.min(DND_MINUTES_MAX)
        })
    }

    /// 修改计划免打扰结束时间（当日分钟，越界裁剪）并立即落盘，失败回滚。
    pub fn set_dnd_schedule_end(&mut self, minutes: u16) -> io::Result<()> {
        self.update_and_save(|settings| {
            settings.dnd.schedule.end_minutes = minutes.min(DND_MINUTES_MAX)
        })
    }

    /// 修改测试源的通道偏好并立即落盘，失败回滚。
    pub fn set_test_channel(&mut self, channel: ChannelPreference) -> io::Result<()> {
        self.update_and_save(|settings| settings.notification.test_channel = channel)
    }

    /// 修改系统通知静音并立即落盘，失败回滚。
    pub fn set_toast_silent(&mut self, silent: bool) -> io::Result<()> {
        self.update_and_save(|settings| settings.notification.toast_silent = silent)
    }

    /// 修改某一严重级别的提示音来源并立即落盘，失败回滚。
    pub fn set_sound_choice(&mut self, severity: Severity, choice: SoundChoice) -> io::Result<()> {
        self.update_and_save(|settings| *settings.sound.choice_mut(severity) = choice)
    }

    /// 修改全局音量（百分比，越界裁剪）并立即落盘，失败回滚。
    pub fn set_sound_volume_percent(&mut self, percent: u8) -> io::Result<()> {
        self.update_and_save(|settings| {
            settings.sound.volume_percent = percent.clamp(VOLUME_PERCENT_MIN, VOLUME_PERCENT_MAX)
        })
    }

    /// 修改按键提示全局开关并立即落盘，失败回滚。
    pub fn set_key_hint_enabled(&mut self, enabled: bool) -> io::Result<()> {
        self.update_and_save(|settings| settings.keyhint.enabled = enabled)
    }

    /// 修改单个预设项的开关并立即落盘，失败回滚。
    pub fn set_key_hint_preset_enabled(
        &mut self,
        preset: KeyHintPreset,
        enabled: bool,
    ) -> io::Result<()> {
        self.update_and_save(|settings| settings.keyhint.preset_mut(preset).enabled = enabled)
    }

    /// 修改单个预设项的文案并立即落盘；空文案回退为默认文案，失败回滚。
    pub fn set_key_hint_preset_text(
        &mut self,
        preset: KeyHintPreset,
        text: String,
    ) -> io::Result<()> {
        self.update_and_save(|settings| {
            settings.keyhint.preset_mut(preset).text = normalized_preset_text(preset, text)
        })
    }

    /// 追加一条自定义规则并立即落盘；已达上限时返回 `Ok(false)` 且不写盘。
    pub fn add_key_hint_custom(&mut self, chord: String, text: String) -> io::Result<bool> {
        if self.settings.keyhint.custom.len() >= KEYHINT_CUSTOM_RULES_MAX {
            return Ok(false);
        }
        self.update_and_save(|settings| {
            settings
                .keyhint
                .custom
                .push(KeyHintCustomRule { chord, text })
        })?;
        Ok(true)
    }

    /// 修改指定自定义规则并立即落盘；索引越界时返回 `Ok(false)` 且不写盘。
    pub fn update_key_hint_custom(
        &mut self,
        index: usize,
        chord: String,
        text: String,
    ) -> io::Result<bool> {
        if index >= self.settings.keyhint.custom.len() {
            return Ok(false);
        }
        self.update_and_save(|settings| {
            if let Some(rule) = settings.keyhint.custom.get_mut(index) {
                rule.chord = chord;
                rule.text = text;
            }
        })?;
        Ok(true)
    }

    /// 删除指定自定义规则并立即落盘；索引越界时返回 `Ok(false)` 且不写盘。
    pub fn remove_key_hint_custom(&mut self, index: usize) -> io::Result<bool> {
        if index >= self.settings.keyhint.custom.len() {
            return Ok(false);
        }
        self.update_and_save(|settings| {
            settings.keyhint.custom.remove(index);
        })?;
        Ok(true)
    }

    /// 替换性能与电量阈值（越界值先裁剪）并立即落盘，失败回滚。
    pub fn set_performance(&mut self, performance: PerformanceSettings) -> io::Result<()> {
        self.update_and_save(|settings| {
            let mut performance = performance;
            performance.clamp();
            settings.performance = performance;
        })
    }

    /// 替换迷你条开关与显示项（去重后立即落盘），失败回滚。
    pub fn set_minibar(&mut self, minibar: MiniBarSettings) -> io::Result<()> {
        self.update_and_save(|settings| {
            let mut minibar = minibar;
            minibar.clamp();
            settings.minibar = minibar;
        })
    }

    /// 替换更新设置（跳过的版本规范化）并立即落盘，失败回滚。
    pub fn set_update(&mut self, update: UpdateSettings) -> io::Result<()> {
        self.update_and_save(|settings| {
            let mut update = update;
            update.clamp();
            settings.update = update;
        })
    }

    /// 记录用户跳过的版本并立即落盘，失败回滚。
    pub fn skip_update_version(&mut self, version: String) -> io::Result<()> {
        self.update_and_save(|settings| {
            settings.update.skipped_version = Some(version);
            settings.update.clamp();
        })
    }

    /// 清除跳过版本并立即落盘，失败回滚。
    pub fn clear_skipped_update_version(&mut self) -> io::Result<()> {
        self.update_and_save(|settings| settings.update.skipped_version = None)
    }

    /// 修改集市插件自动更新开关并立即落盘，失败回滚。
    pub fn set_marketplace_auto_update(&mut self, enabled: bool) -> io::Result<()> {
        self.update_and_save(|settings| settings.marketplace.auto_update = enabled)
    }

    /// 替换预览卡片可见性（显式配置）并立即落盘，失败回滚。
    pub fn set_preview_card_visibility(&mut self, cards: BTreeMap<String, bool>) -> io::Result<()> {
        self.update_and_save(|settings| settings.preview_card_visibility = Some(cards))
    }

    /// 替换预览卡片顺序并立即落盘，失败回滚；空顺序表示恢复默认排序。
    pub fn set_card_order(&mut self, order: Vec<String>) -> io::Result<()> {
        self.update_and_save(|settings| settings.card_order = order)
    }

    /// 替换内建卡片默认展开状态并立即落盘，失败回滚。
    pub fn set_preview_card_expanded(
        &mut self,
        expanded: BTreeMap<String, bool>,
    ) -> io::Result<()> {
        self.update_and_save(|settings| settings.preview_card_expanded = expanded)
    }

    /// 替换 Nacos 控制台置顶服务列表并立即落盘，失败回滚。
    pub fn set_nacos_pinned_services(&mut self, pinned: Vec<String>) -> io::Result<()> {
        self.update_and_save(|settings| settings.nacos.pinned_services = pinned)
    }

    /// 修改鬼畜模式总开关并立即落盘，失败回滚。
    pub fn set_burst_enabled(&mut self, enabled: bool) -> io::Result<()> {
        self.update_and_save(|settings| settings.experimental.burst = enabled)
    }

    /// 替换参与鬼畜的提醒项集合并立即落盘，失败回滚。
    pub fn set_burst_kinds(&mut self, kinds: BTreeSet<String>) -> io::Result<()> {
        self.update_and_save(|settings| settings.experimental.burst_kinds = kinds)
    }

    /// 替换已静音的提醒项集合并立即落盘，失败回滚。
    pub fn set_muted_kinds(&mut self, kinds: BTreeSet<String>) -> io::Result<()> {
        self.update_and_save(|settings| settings.experimental.muted_kinds = kinds)
    }

    /// 改内存 → 落盘；任一步失败都恢复原值，避免界面显示未保存的状态。
    fn update_and_save(&mut self, update: impl FnOnce(&mut Settings)) -> io::Result<()> {
        let previous = self.settings.clone();
        update(&mut self.settings);
        match self.save() {
            Ok(()) => Ok(()),
            Err(error) => {
                self.settings = previous;
                Err(error)
            }
        }
    }

    pub fn save(&self) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut body = serde_json::to_vec_pretty(&self.settings).map_err(io::Error::other)?;
        body.push(b'\n');
        atomic_write(&self.path, &body)
    }
}

/// 先写同目录唯一临时文件并 `sync_all`，再原子替换目标文件。
///
/// 临时文件名带 pid 与进程内自增序号，`create_new` 防止踩到别人的临时文件。
pub fn atomic_write(path: &Path, body: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::other("atomic_write 需要带文件名的路径"))?;
    let (tmp, mut file) = loop {
        let mut name = file_name.to_os_string();
        name.push(format!(
            ".{}-{}.tmp",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let tmp = path.with_file_name(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
        {
            Ok(file) => break (tmp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = file.write_all(body).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| replace_file(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn replace_file(tmp: &Path, path: &Path) -> io::Result<()> {
    let result = fs::rename(tmp, path);
    #[cfg(windows)]
    if result
        .as_ref()
        .is_err_and(|error| error.kind() == io::ErrorKind::CrossesDevices)
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_COPY_ALLOWED, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        // Windows 目录映射可能把同目录替换报告为跨卷，交给系统复制并替换。
        let source: Vec<u16> = tmp.as_os_str().encode_wide().chain(Some(0)).collect();
        let target: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        return unsafe {
            MoveFileExW(
                PCWSTR(source.as_ptr()),
                PCWSTR(target.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_COPY_ALLOWED | MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(io::Error::other);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::fs;
    use std::path::{Path, PathBuf};

    #[test]
    fn defaults_enable_autostart_and_schema_version_one() {
        let settings = Settings::default();
        assert_eq!(settings.schema_version, 1);
        assert!(settings.general.autostart);
    }

    #[test]
    fn fresh_install_hides_all_preview_cards_by_default() {
        // 1. 新安装没有设置文件，走 Settings::default，必须显式配置为空。
        // 2. 空映射表示用户已确认全关，与旧配置的 None 语义不同。
        assert_eq!(
            Settings::default().preview_card_visibility,
            Some(std::collections::BTreeMap::new())
        );
    }

    #[test]
    fn legacy_settings_without_visibility_keep_cards_visible() {
        let legacy = r#"{"schema_version":1,"general":{"autostart":false}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert_eq!(
            parsed.preview_card_visibility, None,
            "旧配置缺字段时不覆盖既有可见状态"
        );

        let explicit: Settings = serde_json::from_str(
            r#"{"preview_card_visibility":{"performance":true,"official.nacos":false}}"#,
        )
        .expect("显式配置应能反序列化");
        let expected = std::collections::BTreeMap::from([
            ("performance".to_owned(), true),
            ("official.nacos".to_owned(), false),
        ]);
        assert_eq!(explicit.preview_card_visibility, Some(expected));
    }

    #[test]
    fn preview_card_visibility_setter_persists_explicit_configuration() {
        let dir = TempDir::new("preview-visibility-settings");
        let path = dir.path().join("settings.json");
        let (mut store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Missing);
        assert_eq!(
            store.settings().preview_card_visibility,
            Some(std::collections::BTreeMap::new())
        );

        let cards = std::collections::BTreeMap::from([("performance".to_owned(), true)]);
        store
            .set_preview_card_visibility(cards.clone())
            .expect("写入可见性配置");
        let (reloaded, _) = SettingsStore::load(&path);
        assert_eq!(reloaded.settings().preview_card_visibility, Some(cards));
    }

    #[test]
    fn legacy_settings_default_card_order_to_empty_vec() {
        let legacy = r#"{"schema_version":1,"general":{"autostart":false}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert!(
            parsed.card_order.is_empty(),
            "旧配置缺字段等价于未自定义排序"
        );

        let explicit: Settings =
            serde_json::from_str(r#"{"card_order":["battery","performance"]}"#)
                .expect("显式顺序应能反序列化");
        assert_eq!(explicit.card_order, vec!["battery", "performance"]);
    }

    #[test]
    fn card_order_setter_persists_and_empty_vec_restores_default() {
        let dir = TempDir::new("card-order-settings");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        assert!(store.settings().card_order.is_empty());

        let order = vec!["battery".to_owned(), "performance".to_owned()];
        store.set_card_order(order.clone()).expect("写入卡片顺序");
        let (reloaded, _) = SettingsStore::load(&path);
        assert_eq!(reloaded.settings().card_order, order);

        store.set_card_order(Vec::new()).expect("恢复默认排序");
        let (reloaded, _) = SettingsStore::load(&path);
        assert!(reloaded.settings().card_order.is_empty());
    }

    #[test]
    fn builtin_card_expanded_persists_and_reloads() {
        let dir = TempDir::new("builtin-card-expanded");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        assert!(store.settings().preview_card_expanded.is_empty());

        let expanded = BTreeMap::from([("performance".to_owned(), true)]);
        store
            .set_preview_card_expanded(expanded.clone())
            .expect("写入内建卡展开状态");
        let (reloaded, _) = SettingsStore::load(&path);
        assert_eq!(reloaded.settings().preview_card_expanded, expanded);
    }

    #[test]
    fn legacy_settings_default_builtin_card_expanded_to_empty() {
        let legacy = r#"{"schema_version":1,"general":{"autostart":false}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert!(
            parsed.preview_card_expanded.is_empty(),
            "旧配置缺字段时内建卡默认折叠"
        );
    }

    #[test]
    fn legacy_settings_default_experimental_to_off_and_empty() {
        let legacy = r#"{"schema_version":1,"general":{"autostart":false}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert!(!parsed.experimental.burst);
        assert!(parsed.experimental.burst_kinds.is_empty());
        assert!(parsed.experimental.muted_kinds.is_empty());
    }

    #[test]
    fn experimental_setters_persist_and_reload() {
        let dir = TempDir::new("experimental-settings");
        let path = dir.path().join("settings.json");
        let (mut store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Missing);

        store.set_burst_enabled(true).expect("写入鬼畜开关");
        store
            .set_burst_kinds(std::collections::BTreeSet::from([
                "performance.cpu".to_owned(),
                "todo".to_owned(),
            ]))
            .expect("写入参与鬼畜集合");
        store
            .set_muted_kinds(std::collections::BTreeSet::from(["battery.low".to_owned()]))
            .expect("写入静音集合");

        let (reloaded, _) = SettingsStore::load(&path);
        assert!(reloaded.settings().experimental.burst);
        assert_eq!(
            reloaded.settings().experimental.burst_kinds,
            std::collections::BTreeSet::from(["performance.cpu".to_owned(), "todo".to_owned()])
        );
        assert_eq!(
            reloaded.settings().experimental.muted_kinds,
            std::collections::BTreeSet::from(["battery.low".to_owned()])
        );
    }

    #[test]
    fn nacos_pinned_services_setter_persists_and_defaults_empty() {
        let dir = TempDir::new("nacos-pinned-settings");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        assert!(store.settings().nacos.pinned_services.is_empty());

        store
            .set_nacos_pinned_services(vec!["order-service".to_owned(), "user-service".to_owned()])
            .expect("写入置顶列表");
        let (reloaded, _) = SettingsStore::load(&path);
        assert_eq!(
            reloaded.settings().nacos.pinned_services,
            vec!["order-service".to_owned(), "user-service".to_owned()]
        );
    }

    #[test]
    fn visibility_none_means_all_cards_while_explicit_missing_means_hidden() {
        assert!(
            preview_card_visible(None, "performance"),
            "旧配置缺字段时全部可见，升级后不能全部消失"
        );
        let explicit = BTreeMap::from([("performance".to_owned(), true)]);
        assert!(preview_card_visible(Some(&explicit), "performance"));
        assert!(
            !preview_card_visible(Some(&explicit), "official.nacos"),
            "显式配置中未登记的卡片视为隐藏"
        );
        let all_off = BTreeMap::new();
        assert!(!preview_card_visible(Some(&all_off), "performance"));
    }

    #[test]
    fn defaults_place_bubbles_at_bottom_right_of_primary_monitor() {
        let appearance = AppearanceSettings::default();
        assert_eq!(appearance.anchor, Anchor::BottomRight);
        assert!(!appearance.follow_cursor_monitor);
        assert_eq!(appearance.opacity_percent, 96);
        assert_eq!(appearance.reminder_seconds, 6);
        assert_eq!(appearance.warning_seconds, 12);
    }

    #[test]
    fn motion_preference_defaults_to_full_for_legacy_settings() {
        assert_eq!(Settings::default().motion, MotionPreference::Full);
        let legacy = r#"{"schema_version":1,"general":{"autostart":false}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert_eq!(parsed.motion, MotionPreference::Full, "缺省按完整动效读取");
        let json = serde_json::to_value(Settings::default()).expect("序列化设置");
        assert_eq!(json["motion"], "full");
    }

    #[test]
    fn motion_preference_roundtrips_as_lowercase_names() {
        for (name, expected) in [
            ("full", MotionPreference::Full),
            ("system", MotionPreference::System),
            ("reduced", MotionPreference::Reduced),
        ] {
            let parsed: Settings = serde_json::from_str(&format!(r#"{{"motion":"{name}"}}"#))
                .expect("合法取值应能反序列化");
            assert_eq!(parsed.motion, expected);
            let serialized = serde_json::to_value(Settings {
                motion: expected,
                ..Settings::default()
            })
            .expect("序列化设置");
            assert_eq!(serialized["motion"], name);
        }
        assert!(
            serde_json::from_str::<Settings>(r#"{"motion":"turbo"}"#).is_err(),
            "未知取值应报错回退"
        );
    }

    #[test]
    fn motion_preference_setter_persists_to_disk() {
        let dir = TempDir::new("motion-preference-settings");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        assert_eq!(store.settings().motion, MotionPreference::Full);

        store
            .set_motion(MotionPreference::Reduced)
            .expect("写入动效偏好");
        let (reloaded, _) = SettingsStore::load(&path);
        assert_eq!(reloaded.settings().motion, MotionPreference::Reduced);
    }

    #[test]
    fn effective_motion_resolves_system_switch() {
        assert_eq!(
            effective_motion(MotionPreference::Full, false),
            EffectiveMotion::Full,
            "完整动效不受系统开关影响"
        );
        assert_eq!(
            effective_motion(MotionPreference::Reduced, true),
            EffectiveMotion::Reduced,
            "减少动效不受系统开关影响"
        );
        assert_eq!(
            effective_motion(MotionPreference::System, true),
            EffectiveMotion::Full
        );
        assert_eq!(
            effective_motion(MotionPreference::System, false),
            EffectiveMotion::Reduced,
            "跟随系统且系统关闭动画时降级"
        );
    }

    #[test]
    fn settings_json_roundtrip_preserves_values() {
        let settings = Settings {
            general: GeneralSettings { autostart: false },
            appearance: AppearanceSettings {
                anchor: Anchor::TopLeft,
                follow_cursor_monitor: true,
                opacity_percent: 70,
                reminder_seconds: 8,
                warning_seconds: 20,
                theme: ThemeMode::Dark,
                bubble_scale: 120,
                bubble_capacity: 5,
                bubble_style: "ink".to_owned(),
                bubble_font_family: "JetBrains Mono".to_owned(),
                bubble_font_size: 14,
            },
            ..Settings::default()
        };
        let json = serde_json::to_string(&settings).expect("序列化设置");
        let parsed: Settings = serde_json::from_str(&json).expect("反序列化设置");
        assert_eq!(parsed, settings);
    }

    #[test]
    fn serialized_settings_embed_schema_version() {
        let json = serde_json::to_value(Settings::default()).expect("序列化设置");
        assert_eq!(json["schema_version"], 1);
        assert_eq!(json["general"]["autostart"], true);
        assert_eq!(json["appearance"]["anchor"], "bottom-right");
        assert_eq!(json["appearance"]["follow_cursor_monitor"], false);
        assert_eq!(json["appearance"]["opacity_percent"], 96);
        assert_eq!(json["appearance"]["reminder_seconds"], 6);
        assert_eq!(json["appearance"]["warning_seconds"], 12);
    }

    #[test]
    fn visual_settings_default_to_system_theme_right_position_and_default_window() {
        let settings = Settings::default();
        assert_eq!(settings.appearance.theme, ThemeMode::System);
        assert_eq!(settings.minibar.taskbar_position, TaskbarPosition::Right);
        assert_eq!(
            settings.window,
            WindowMemory {
                width: WINDOW_WIDTH_FIXED,
                height: WINDOW_HEIGHT_DEFAULT,
                x: None,
                y: None
            }
        );
    }

    #[test]
    fn theme_position_and_window_serialize_as_stable_names() {
        let json = serde_json::to_value(Settings::default()).expect("序列化设置");
        assert_eq!(json["appearance"]["theme"], "system");
        assert_eq!(json["minibar"]["taskbar_position"], "right");
        assert_eq!(json["window"]["width"], WINDOW_WIDTH_FIXED);
        assert_eq!(json["window"]["height"], WINDOW_HEIGHT_DEFAULT);

        let parsed: Settings = serde_json::from_str(
            r#"{
                "appearance": {"theme": "dark"},
                "minibar": {"taskbar_position": "left"},
                "window": {"width": 900, "height": 700, "x": 10, "y": 20}
            }"#,
        )
        .expect("新字段应能反序列化");
        assert_eq!(parsed.appearance.theme, ThemeMode::Dark);
        assert_eq!(parsed.minibar.taskbar_position, TaskbarPosition::Left);
        assert_eq!(
            parsed.window,
            WindowMemory {
                width: 900,
                height: 700,
                x: Some(10),
                y: Some(20)
            }
        );
    }

    #[test]
    fn unknown_taskbar_position_falls_back_to_right() {
        let parsed: Settings = serde_json::from_str(r#"{"minibar":{"taskbar_position":"middle"}}"#)
            .expect("未知停靠侧不应让整份设置失败");
        assert_eq!(parsed.minibar.taskbar_position, TaskbarPosition::Right);
    }

    #[test]
    fn window_memory_keeps_user_size_and_repairs_non_positive() {
        let mut memory = WindowMemory {
            width: 640,
            height: 900,
            x: None,
            y: None,
        };
        memory.clamp();
        assert_eq!(
            (memory.width, memory.height),
            (640, 900),
            "用户尺寸不被裁剪"
        );

        memory.width = 0;
        memory.height = -5;
        memory.clamp();
        assert_eq!(memory.width, WINDOW_WIDTH_DEFAULT);
        assert_eq!(memory.height, WINDOW_HEIGHT_DEFAULT);

        let dir = TempDir::new("window-memory");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        store
            .set_window_memory(WindowMemory {
                width: 640,
                height: 900,
                x: Some(-5),
                y: Some(42),
            })
            .expect("保存窗口记忆");
        let (reloaded, _) = SettingsStore::load(&path);
        assert_eq!(
            reloaded.settings().window,
            WindowMemory {
                width: 640,
                height: 900,
                x: Some(-5),
                y: Some(42)
            }
        );
    }

    #[test]
    fn theme_and_minibar_position_persist_through_store() {
        let dir = TempDir::new("theme-position");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        store.set_theme(ThemeMode::Light).expect("保存主题");
        let mut minibar = store.settings().minibar.clone();
        minibar.taskbar_position = TaskbarPosition::Left;
        store.set_minibar(minibar).expect("保存迷你条位置");

        let (reloaded, _) = SettingsStore::load(&path);
        assert_eq!(reloaded.settings().appearance.theme, ThemeMode::Light);
        assert_eq!(
            reloaded.settings().minibar.taskbar_position,
            TaskbarPosition::Left
        );
    }

    #[test]
    fn appearance_anchor_names_are_stable_kebab_case() {
        let expected = [
            (Anchor::TopLeft, "top-left"),
            (Anchor::TopCenter, "top-center"),
            (Anchor::TopRight, "top-right"),
            (Anchor::LeftCenter, "left-center"),
            (Anchor::Center, "center"),
            (Anchor::RightCenter, "right-center"),
            (Anchor::BottomLeft, "bottom-left"),
            (Anchor::BottomCenter, "bottom-center"),
            (Anchor::BottomRight, "bottom-right"),
        ];
        for (anchor, name) in expected {
            assert_eq!(
                serde_json::to_value(anchor).expect("序列化锚点"),
                serde_json::Value::String(name.to_owned()),
                "{anchor:?}"
            );
            assert_eq!(
                serde_json::from_value::<Anchor>(serde_json::Value::String(name.to_owned()))
                    .expect("反序列化锚点"),
                anchor
            );
        }
    }

    #[test]
    fn partial_json_falls_back_to_defaults() {
        let parsed: Settings = serde_json::from_str(r#"{"general":{"autostart":false}}"#)
            .expect("部分字段应能反序列化");
        assert_eq!(parsed.schema_version, 1);
        assert!(!parsed.general.autostart);
        assert_eq!(parsed.appearance, AppearanceSettings::default());

        let empty: Settings = serde_json::from_str("{}").expect("空对象应能反序列化");
        // 缺字段视为旧配置（全部可见），与全新安装的显式全关区分。
        let expected = Settings {
            preview_card_visibility: None,
            ..Settings::default()
        };
        assert_eq!(empty, expected);
    }

    #[test]
    fn legacy_settings_without_appearance_keep_schema_version() {
        // #1/#2 写出的文件：只有 schema_version 与 general。
        let legacy = r#"{"schema_version":1,"general":{"autostart":false}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert_eq!(parsed.schema_version, 1);
        assert!(!parsed.general.autostart);
        assert_eq!(parsed.appearance.anchor, Anchor::BottomRight);
        assert!(!parsed.appearance.follow_cursor_monitor);
        assert_eq!(parsed.appearance.opacity_percent, 96);
        assert_eq!(parsed.appearance.reminder_seconds, 6);
        assert_eq!(parsed.appearance.warning_seconds, 12);
    }

    #[test]
    fn legacy_appearance_without_new_fields_uses_defaults() {
        // #3 写出的外观：有锚点与跟随开关，但没有透明度/警告时长。
        let legacy = r#"{"schema_version":1,"general":{"autostart":false},
            "appearance":{"anchor":"top-left","follow_cursor_monitor":true}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧外观应能反序列化");
        assert_eq!(parsed.appearance.anchor, Anchor::TopLeft);
        assert!(parsed.appearance.follow_cursor_monitor);
        assert_eq!(parsed.appearance.opacity_percent, 96);
        assert_eq!(parsed.appearance.reminder_seconds, 6);
        assert_eq!(parsed.appearance.warning_seconds, 12);
    }

    #[test]
    fn legacy_warning_seconds_value_is_preserved_not_reset_to_default() {
        let legacy = r#"{"appearance":{"warning_seconds":8}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧警告时长应能反序列化");
        assert_eq!(parsed.appearance.warning_seconds, 8, "旧值应保留");
        assert_eq!(
            parsed.appearance.reminder_seconds, 6,
            "旧文件缺提醒时长时用新默认"
        );
    }

    #[test]
    fn bubble_style_defaults_empty_and_renders_native_without_migration() {
        let parsed: Settings = serde_json::from_str(r#"{"appearance":{}}"#).expect("解析空外观");
        assert_eq!(parsed.appearance.bubble_style, "");
        assert_eq!(
            crate::ui::bubble::skin::BubbleSkin::by_id(&parsed.appearance.bubble_style).id,
            "native",
            "缺字段应表现为 native"
        );
        assert_eq!(parsed.schema_version, SCHEMA_VERSION, "不应升 schema 版本");
    }

    #[test]
    fn bubble_style_setter_persists_and_reloads() {
        let dir = TempDir::new("bubble-style-persist");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        store.set_bubble_style("ink").expect("落盘");
        let text = fs::read_to_string(&path).expect("读回设置文件");
        assert!(text.contains("\"bubble_style\": \"ink\""), "{text}");
        let (reloaded, _) = SettingsStore::load(&path);
        assert_eq!(reloaded.settings().appearance.bubble_style, "ink");
    }

    #[test]
    fn out_of_range_appearance_values_are_clamped_on_load() {
        let dir = TempDir::new("appearance-clamp-load");
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            br#"{"appearance":{"opacity_percent":5,"warning_seconds":99}}"#,
        )
        .expect("写入越界设置");
        let (store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(store.settings().appearance.opacity_percent, 40);
        assert_eq!(store.settings().appearance.warning_seconds, 30);

        fs::write(
            &path,
            br#"{"appearance":{"opacity_percent":255,"warning_seconds":0}}"#,
        )
        .expect("写入越界设置");
        let (store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(store.settings().appearance.opacity_percent, 100);
        assert_eq!(store.settings().appearance.warning_seconds, 6);
    }

    #[test]
    fn missing_settings_file_loads_defaults() {
        let dir = TempDir::new("missing-settings");
        let path = dir.path().join("settings.json");
        let (store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Missing);
        assert_eq!(store.settings(), &Settings::default());
    }

    #[test]
    fn invalid_settings_file_loads_defaults() {
        let dir = TempDir::new("invalid-settings");
        let path = dir.path().join("settings.json");
        fs::write(&path, b"{ not json").expect("写入损坏的设置");
        let (store, outcome) = SettingsStore::load(&path);
        assert!(matches!(outcome, LoadOutcome::Invalid(_)));
        assert_eq!(store.settings(), &Settings::default());
    }

    #[test]
    fn save_then_load_roundtrip() {
        let dir = TempDir::new("save-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Missing);
        store.set_autostart(false).expect("保存关闭自启的设置");
        assert!(path.is_file(), "保存后应生成 settings.json");

        let (reloaded, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert!(!reloaded.settings().general.autostart);
        assert_eq!(reloaded.settings().schema_version, 1);
    }

    #[test]
    fn failed_save_rolls_back_autostart_value() {
        let dir = TempDir::new("autostart-rollback");
        let blocker = dir.path().join("blocked");
        fs::write(&blocker, b"file").expect("放置占位文件");
        let path = blocker.join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        assert!(store.settings().general.autostart);
        assert!(
            store.set_autostart(false).is_err(),
            "父路径是文件时应保存失败"
        );
        assert!(store.settings().general.autostart, "保存失败后内存值应回滚");
    }

    #[test]
    fn appearance_changes_persist_and_reload() {
        let dir = TempDir::new("appearance-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Missing);
        store.set_anchor(Anchor::TopLeft).expect("保存锚点");
        store
            .set_follow_cursor_monitor(true)
            .expect("保存跟随鼠标开关");
        store.set_opacity_percent(70).expect("保存不透明度");
        store.set_reminder_seconds(8).expect("保存提醒时长");
        store.set_warning_seconds(20).expect("保存警告时长");

        let (reloaded, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(reloaded.settings().appearance.anchor, Anchor::TopLeft);
        assert!(reloaded.settings().appearance.follow_cursor_monitor);
        assert_eq!(reloaded.settings().appearance.opacity_percent, 70);
        assert_eq!(reloaded.settings().appearance.reminder_seconds, 8);
        assert_eq!(reloaded.settings().appearance.warning_seconds, 20);
        assert_eq!(reloaded.settings().schema_version, 1);
    }

    #[test]
    fn appearance_setters_clamp_out_of_range_values() {
        let dir = TempDir::new("appearance-clamp-set");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        store.set_opacity_percent(1).expect("保存不透明度");
        assert_eq!(store.settings().appearance.opacity_percent, 40);
        store.set_opacity_percent(250).expect("保存不透明度");
        assert_eq!(store.settings().appearance.opacity_percent, 100);
        store.set_reminder_seconds(0).expect("保存提醒时长");
        assert_eq!(store.settings().appearance.reminder_seconds, 1);
        store.set_reminder_seconds(99).expect("保存提醒时长");
        assert_eq!(store.settings().appearance.reminder_seconds, 10);
        store.set_warning_seconds(1).expect("保存警告时长");
        assert_eq!(store.settings().appearance.warning_seconds, 6);
        store.set_warning_seconds(99).expect("保存警告时长");
        assert_eq!(store.settings().appearance.warning_seconds, 30);
    }

    #[test]
    fn failed_save_rolls_back_appearance_values() {
        let dir = TempDir::new("appearance-rollback");
        let blocker = dir.path().join("blocked");
        fs::write(&blocker, b"file").expect("放置占位文件");
        let path = blocker.join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        assert!(
            store.set_anchor(Anchor::Center).is_err(),
            "父路径是文件应失败"
        );
        assert_eq!(
            store.settings().appearance.anchor,
            Anchor::BottomRight,
            "保存失败后内存值应回滚"
        );
        assert!(store.set_follow_cursor_monitor(true).is_err());
        assert!(!store.settings().appearance.follow_cursor_monitor);
        assert!(store.set_opacity_percent(60).is_err());
        assert_eq!(store.settings().appearance.opacity_percent, 96);
        assert!(store.set_reminder_seconds(9).is_err());
        assert_eq!(store.settings().appearance.reminder_seconds, 6);
        assert!(store.set_warning_seconds(25).is_err());
        assert_eq!(store.settings().appearance.warning_seconds, 12);
    }

    #[test]
    fn notification_settings_default_to_auto_channel() {
        assert_eq!(
            Settings::default().notification.test_channel,
            crate::core::notify::channel::ChannelPreference::Auto
        );
    }

    #[test]
    fn serialized_settings_embed_notification_test_channel() {
        let json = serde_json::to_value(Settings::default()).expect("序列化设置");
        assert_eq!(json["notification"]["test_channel"], "auto");
    }

    #[test]
    fn legacy_settings_without_notification_section_default_to_auto() {
        let legacy = r#"{"schema_version":1,"general":{"autostart":false}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert_eq!(
            parsed.notification.test_channel,
            crate::core::notify::channel::ChannelPreference::Auto
        );
    }

    #[test]
    fn test_channel_persists_and_reloads() {
        use crate::core::notify::channel::ChannelPreference;
        let dir = TempDir::new("test-channel-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        store
            .set_test_channel(ChannelPreference::System)
            .expect("保存测试源通道");
        let (reloaded, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(
            reloaded.settings().notification.test_channel,
            ChannelPreference::System
        );
    }

    #[test]
    fn failed_save_rolls_back_test_channel() {
        use crate::core::notify::channel::ChannelPreference;
        let dir = TempDir::new("test-channel-rollback");
        let blocker = dir.path().join("blocked");
        fs::write(&blocker, b"file").expect("放置占位文件");
        let path = blocker.join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        assert!(store.set_test_channel(ChannelPreference::System).is_err());
        assert_eq!(
            store.settings().notification.test_channel,
            ChannelPreference::Auto,
            "保存失败后内存值应回滚"
        );
    }

    #[test]
    fn atomic_write_replaces_existing_file() {
        let dir = TempDir::new("atomic-replace");
        let path = dir.path().join("settings.json");
        fs::write(&path, b"old contents").expect("写入旧内容");
        atomic_write(&path, b"new contents").expect("原子写替换");
        assert_eq!(fs::read(&path).expect("读取替换后内容"), b"new contents");
    }

    #[test]
    fn atomic_write_leaves_no_temporary_files() {
        let dir = TempDir::new("atomic-clean");
        let path = dir.path().join("settings.json");
        atomic_write(&path, b"payload").expect("原子写");
        let names: Vec<String> = fs::read_dir(dir.path())
            .expect("列目录")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["settings.json".to_string()]);
    }

    #[test]
    fn atomic_write_fails_without_parent_directory() {
        let dir = TempDir::new("atomic-missing-parent");
        let path = dir.path().join("nested").join("settings.json");
        assert!(atomic_write(&path, b"payload").is_err());
        assert!(!path.exists());
    }

    #[test]
    fn data_dir_override_wins_over_appdata() {
        let resolved = resolve_data_dir(
            Some(PathBuf::from(r"D:\tmp\bubble")),
            Some(PathBuf::from(r"C:\Users\me\AppData\Roaming")),
        );
        assert_eq!(resolved, Path::new(r"D:\tmp\bubble"));
    }

    #[test]
    fn data_dir_uses_appdata_subdirectory() {
        let resolved = resolve_data_dir(None, Some(PathBuf::from(r"C:\Users\me\AppData\Roaming")));
        assert_eq!(
            resolved,
            Path::new(r"C:\Users\me\AppData\Roaming").join("BubbleTool")
        );
    }

    #[test]
    fn data_dir_falls_back_without_appdata() {
        let resolved = resolve_data_dir(None, None);
        assert_eq!(resolved, Path::new(".").join("BubbleTool"));
    }

    #[test]
    fn app_paths_place_settings_and_logs_under_data_dir() {
        let paths = AppPaths::from_data_dir(PathBuf::from(r"D:\data\BubbleTool"));
        assert_eq!(paths.data_dir, Path::new(r"D:\data\BubbleTool"));
        assert_eq!(
            paths.settings_file,
            Path::new(r"D:\data\BubbleTool").join("settings.json")
        );
        assert_eq!(
            paths.history_file,
            Path::new(r"D:\data\BubbleTool").join("history.jsonl")
        );
        assert_eq!(
            paths.plugins_dir,
            Path::new(r"D:\data\BubbleTool").join("plugins")
        );
        assert_eq!(
            paths.secrets_file,
            Path::new(r"D:\data\BubbleTool").join("secrets.bin")
        );
        assert_eq!(
            paths.todos_file,
            Path::new(r"D:\data\BubbleTool").join("todos.json")
        );
        assert_eq!(
            paths.logs_dir,
            Path::new(r"D:\data\BubbleTool").join("logs")
        );
    }

    #[test]
    fn dnd_defaults_disable_schedule_and_use_23_to_8() {
        let settings = Settings::default();
        assert_eq!(settings.dnd.manual_until, None);
        assert!(!settings.dnd.schedule.enabled);
        assert_eq!(settings.dnd.schedule.start_minutes, 23 * 60);
        assert_eq!(settings.dnd.schedule.end_minutes, 8 * 60);
    }

    #[test]
    fn serialized_settings_embed_dnd_defaults() {
        let json = serde_json::to_value(Settings::default()).expect("序列化设置");
        assert_eq!(json["dnd"]["manual_until"], serde_json::Value::Null);
        assert_eq!(json["dnd"]["schedule"]["enabled"], false);
        assert_eq!(json["dnd"]["schedule"]["start_minutes"], 1380);
        assert_eq!(json["dnd"]["schedule"]["end_minutes"], 480);
    }

    #[test]
    fn legacy_settings_without_dnd_get_defaults() {
        // #1–#5 写出的文件：没有 dnd 字段。
        let legacy = r#"{"schema_version":1,"general":{"autostart":false},
            "appearance":{"anchor":"top-left","follow_cursor_monitor":true,
            "opacity_percent":70,"warning_seconds":20}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert_eq!(parsed.dnd, DndSettings::default());
    }

    #[test]
    fn dnd_manual_pause_persists_across_restart() {
        let dir = TempDir::new("dnd-pause-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        store
            .set_dnd_manual_until(Some(1_900_000_000))
            .expect("保存手动暂停截止时间");

        let (reloaded, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(reloaded.settings().dnd.manual_until, Some(1_900_000_000));

        store.set_dnd_manual_until(None).expect("清除手动暂停");
        let (reloaded, _) = SettingsStore::load(&path);
        assert_eq!(reloaded.settings().dnd.manual_until, None);
    }

    #[test]
    fn dnd_schedule_persists_and_reloads() {
        let dir = TempDir::new("dnd-schedule-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        store
            .set_dnd_schedule_enabled(true)
            .expect("保存计划免打扰开关");
        store.set_dnd_schedule_start(60).expect("保存开始时间");
        store.set_dnd_schedule_end(120).expect("保存结束时间");

        let (reloaded, _) = SettingsStore::load(&path);
        let schedule = &reloaded.settings().dnd.schedule;
        assert!(schedule.enabled);
        assert_eq!(schedule.start_minutes, 60);
        assert_eq!(schedule.end_minutes, 120);
    }

    #[test]
    fn dnd_out_of_range_minutes_are_clamped_on_load_and_set() {
        let dir = TempDir::new("dnd-clamp");
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            br#"{"dnd":{"schedule":{"enabled":true,"start_minutes":9999,"end_minutes":1440}}}"#,
        )
        .expect("写入越界设置");
        let (mut store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(store.settings().dnd.schedule.start_minutes, 1439);
        assert_eq!(store.settings().dnd.schedule.end_minutes, 1439);

        store
            .set_dnd_schedule_start(5000)
            .expect("保存越界开始时间");
        assert_eq!(store.settings().dnd.schedule.start_minutes, 1439);
        store.set_dnd_schedule_end(0).expect("保存结束时间");
        assert_eq!(store.settings().dnd.schedule.end_minutes, 0);
    }

    #[test]
    fn failed_save_rolls_back_dnd_values() {
        let dir = TempDir::new("dnd-rollback");
        let blocker = dir.path().join("blocked");
        fs::write(&blocker, b"file").expect("放置占位文件");
        let path = blocker.join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);

        assert!(store.set_dnd_manual_until(Some(42)).is_err());
        assert_eq!(store.settings().dnd.manual_until, None, "失败后应回滚");
        assert!(store.set_dnd_schedule_enabled(true).is_err());
        assert!(!store.settings().dnd.schedule.enabled);
        assert!(store.set_dnd_schedule_start(60).is_err());
        assert_eq!(store.settings().dnd.schedule.start_minutes, 23 * 60);
        assert!(store.set_dnd_schedule_end(120).is_err());
        assert_eq!(store.settings().dnd.schedule.end_minutes, 8 * 60);
    }

    #[test]
    fn sound_defaults_use_builtin_and_80_percent() {
        let sound = SoundSettings::default();
        assert_eq!(sound.reminder, SoundChoice::Builtin);
        assert_eq!(sound.warning, SoundChoice::Builtin);
        assert_eq!(sound.urgent, SoundChoice::Builtin);
        assert_eq!(sound.volume_percent, 80);
        assert_eq!(Settings::default().sound, sound);
    }

    #[test]
    fn serialized_settings_embed_sound_defaults() {
        let json = serde_json::to_value(Settings::default()).expect("序列化设置");
        assert_eq!(json["sound"]["reminder"], "builtin");
        assert_eq!(json["sound"]["warning"], "builtin");
        assert_eq!(json["sound"]["urgent"], "builtin");
        assert_eq!(json["sound"]["volume_percent"], 80);
    }

    #[test]
    fn sound_choice_serde_forms_are_stable() {
        let cases = [
            (SoundChoice::Builtin, serde_json::json!("builtin")),
            (SoundChoice::SystemEvent, serde_json::json!("system-event")),
            (SoundChoice::Silent, serde_json::json!("silent")),
            (
                SoundChoice::Custom(r"C:\sounds\ping.wav".to_owned()),
                serde_json::json!({ "custom": r"C:\sounds\ping.wav" }),
            ),
        ];
        for (choice, value) in cases {
            assert_eq!(
                serde_json::to_value(&choice).expect("序列化音效选择"),
                value,
                "{choice:?}"
            );
            assert_eq!(
                serde_json::from_value::<SoundChoice>(value.clone()).expect("反序列化音效选择"),
                choice,
                "{value}"
            );
        }
    }

    #[test]
    fn unknown_sound_choice_values_degrade_to_builtin() {
        let parsed: Settings = serde_json::from_str(
            r#"{"sound":{"reminder":"loud","warning":42,"urgent":{"custom":5},"volume_percent":80}}"#,
        )
        .expect("未知音效值不应让整份设置失效");
        assert_eq!(parsed.sound.reminder, SoundChoice::Builtin);
        assert_eq!(parsed.sound.warning, SoundChoice::Builtin);
        assert_eq!(parsed.sound.urgent, SoundChoice::Builtin);

        let parsed: Settings = serde_json::from_str(r#"{"sound":{"reminder":{"custom":""}}}"#)
            .expect("空自定义路径应能反序列化");
        assert_eq!(parsed.sound.reminder, SoundChoice::Custom(String::new()));
    }

    #[test]
    fn legacy_settings_without_sound_get_defaults() {
        // #1–#7 写出的文件：没有 sound 字段。
        let legacy = r#"{"schema_version":1,"general":{"autostart":false},
            "appearance":{"anchor":"top-left","follow_cursor_monitor":true,
            "opacity_percent":70,"warning_seconds":20},
            "dnd":{"manual_until":null,"schedule":{"enabled":true,
            "start_minutes":1380,"end_minutes":480}}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert_eq!(parsed.sound, SoundSettings::default());
    }

    #[test]
    fn sound_changes_persist_and_reload() {
        use crate::core::notify::Severity;
        let dir = TempDir::new("sound-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        store
            .set_sound_choice(Severity::Reminder, SoundChoice::SystemEvent)
            .expect("保存提醒音效");
        store
            .set_sound_choice(
                Severity::Warning,
                SoundChoice::Custom(r"D:\sounds\warn.wav".to_owned()),
            )
            .expect("保存警告音效");
        store
            .set_sound_choice(Severity::Urgent, SoundChoice::Silent)
            .expect("保存紧急音效");
        store.set_sound_volume_percent(35).expect("保存音量");

        let (reloaded, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        let sound = &reloaded.settings().sound;
        assert_eq!(sound.reminder, SoundChoice::SystemEvent);
        assert_eq!(
            sound.warning,
            SoundChoice::Custom(r"D:\sounds\warn.wav".to_owned())
        );
        assert_eq!(sound.urgent, SoundChoice::Silent);
        assert_eq!(sound.volume_percent, 35);
    }

    #[test]
    fn sound_volume_is_clamped_on_load_and_set() {
        let dir = TempDir::new("sound-clamp");
        let path = dir.path().join("settings.json");
        fs::write(&path, br#"{"sound":{"volume_percent":250}}"#).expect("写入越界音量");
        let (mut store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(store.settings().sound.volume_percent, 100);

        store.set_sound_volume_percent(0).expect("保存 0 音量");
        assert_eq!(store.settings().sound.volume_percent, 0);
        store.set_sound_volume_percent(101).expect("保存越界音量");
        assert_eq!(store.settings().sound.volume_percent, 100);
    }

    #[test]
    fn failed_save_rolls_back_sound_values() {
        use crate::core::notify::Severity;
        let dir = TempDir::new("sound-rollback");
        let blocker = dir.path().join("blocked");
        fs::write(&blocker, b"file").expect("放置占位文件");
        let path = blocker.join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);

        assert!(store
            .set_sound_choice(Severity::Urgent, SoundChoice::Silent)
            .is_err());
        assert_eq!(store.settings().sound.urgent, SoundChoice::Builtin);
        assert!(store.set_sound_volume_percent(30).is_err());
        assert_eq!(store.settings().sound.volume_percent, 80);
    }

    #[test]
    fn keyhint_defaults_are_globally_off_with_all_presets_enabled() {
        let keyhint = Settings::default().keyhint;
        assert!(!keyhint.enabled, "全局开关默认关闭");
        for preset in KeyHintPreset::ALL {
            let settings = keyhint.preset(preset);
            assert!(settings.enabled, "{preset:?} 默认开启");
            assert_eq!(settings.text, preset.default_text(), "{preset:?}");
        }
        assert_eq!(keyhint.copy.text, "复制成功");
        assert_eq!(keyhint.save.text, "保存成功");
        assert!(keyhint.caps_lock.text.contains(KEYHINT_STATE_PLACEHOLDER));
        assert!(keyhint.insert.text.contains(KEYHINT_STATE_PLACEHOLDER));
        assert!(keyhint.custom.is_empty());
    }

    #[test]
    fn serialized_settings_embed_keyhint_defaults() {
        let json = serde_json::to_value(Settings::default()).expect("序列化设置");
        assert_eq!(json["keyhint"]["enabled"], false);
        assert_eq!(json["keyhint"]["copy"]["enabled"], true);
        assert_eq!(json["keyhint"]["copy"]["text"], "复制成功");
        assert_eq!(json["keyhint"]["caps_lock"]["text"], "大写锁定：{state}");
        assert_eq!(json["keyhint"]["insert"]["text"], "输入模式：{state}");
        assert_eq!(json["keyhint"]["custom"], serde_json::json!([]));
    }

    #[test]
    fn legacy_settings_without_keyhint_get_defaults() {
        let legacy = r#"{"schema_version":1,"general":{"autostart":false},
            "appearance":{"anchor":"top-left","follow_cursor_monitor":true,
            "opacity_percent":70,"warning_seconds":20}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert_eq!(parsed.keyhint, KeyHintSettings::default());
    }

    #[test]
    fn keyhint_partial_presets_fall_back_to_default_texts() {
        // 手工编辑只写了开关时，文案回退到默认值而不是空串。
        let parsed: Settings = serde_json::from_str(
            r#"{"keyhint":{"enabled":true,"copy":{"enabled":false},
                "caps_lock":{"text":""}}}"#,
        )
        .expect("部分字段应能反序列化");
        assert!(parsed.keyhint.enabled);
        assert!(!parsed.keyhint.copy.enabled);
        assert_eq!(parsed.keyhint.copy.text, "", "解析阶段保留原值");
        let dir = TempDir::new("keyhint-partial");
        let path = dir.path().join("settings.json");
        fs::write(&path, br#"{"keyhint":{"copy":{"enabled":false}}}"#).expect("写入部分设置");
        let (store, _) = SettingsStore::load(&path);
        let keyhint = &store.settings().keyhint;
        assert!(!keyhint.copy.enabled);
        assert_eq!(keyhint.copy.text, "复制成功", "加载时回退到默认文案");
        assert_eq!(keyhint.caps_lock.text, "大写锁定：{state}");
    }

    #[test]
    fn keyhint_changes_persist_and_reload() {
        let dir = TempDir::new("keyhint-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        store.set_key_hint_enabled(true).expect("保存全局开关");
        store
            .set_key_hint_preset_enabled(KeyHintPreset::CapsLock, false)
            .expect("保存预设开关");
        store
            .set_key_hint_preset_text(KeyHintPreset::Copy, "已复制".to_owned())
            .expect("保存预设文案");
        assert!(store
            .add_key_hint_custom("Ctrl+Alt+P".to_owned(), "面板".to_owned())
            .expect("添加自定义规则"));
        assert!(store
            .add_key_hint_custom("Shift+F1".to_owned(), "帮助".to_owned())
            .expect("添加自定义规则"));
        assert!(store
            .update_key_hint_custom(1, "Shift+F2".to_owned(), "帮助 2".to_owned())
            .expect("修改自定义规则"));
        assert!(store.remove_key_hint_custom(0).expect("删除自定义规则"));

        let (reloaded, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        let keyhint = &reloaded.settings().keyhint;
        assert!(keyhint.enabled);
        assert!(!keyhint.caps_lock.enabled);
        assert_eq!(keyhint.copy.text, "已复制");
        assert_eq!(
            keyhint.custom,
            vec![KeyHintCustomRule {
                chord: "Shift+F2".to_owned(),
                text: "帮助 2".to_owned(),
            }]
        );
    }

    #[test]
    fn keyhint_custom_rules_are_capped_at_twenty() {
        let dir = TempDir::new("keyhint-cap");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        for index in 0..KEYHINT_CUSTOM_RULES_MAX {
            assert!(store
                .add_key_hint_custom(format!("Ctrl+Alt+{index}"), format!("规则 {index}"))
                .expect("添加规则"));
        }
        assert!(
            !store
                .add_key_hint_custom("Ctrl+Alt+X".to_owned(), "超出".to_owned())
                .expect("已达上限不应报错"),
            "第 21 条应被拒绝"
        );
        assert_eq!(
            store.settings().keyhint.custom.len(),
            KEYHINT_CUSTOM_RULES_MAX
        );

        // 手工编辑的文件同样在加载时截断。
        let customs: Vec<String> = (0..25)
            .map(|index| format!(r#"{{"chord":"Ctrl+Alt+F{index}","text":"t{index}"}}"#))
            .collect();
        fs::write(
            &path,
            format!(r#"{{"keyhint":{{"custom":[{}]}}}}"#, customs.join(",")),
        )
        .expect("写入超限规则");
        let (reloaded, _) = SettingsStore::load(&path);
        assert_eq!(
            reloaded.settings().keyhint.custom.len(),
            KEYHINT_CUSTOM_RULES_MAX
        );
    }

    #[test]
    fn performance_defaults_match_the_plan() {
        let performance = PerformanceSettings::default();
        assert_eq!(performance.cpu_percent, 90);
        assert_eq!(performance.memory_percent, 90);
        assert_eq!(performance.sustain_minutes, 5);
        assert_eq!(performance.disk_free_percent, 10);
        assert_eq!(performance.battery_warn_percent, 20);
        assert_eq!(performance.battery_urgent_percent, 10);
        assert!(performance.temperature_monitoring);
        assert!(performance.process_ranking);
        assert_eq!(Settings::default().performance, performance);
    }

    #[test]
    fn serialized_settings_embed_performance_defaults() {
        let json = serde_json::to_value(Settings::default()).expect("序列化设置");
        assert_eq!(json["performance"]["cpu_percent"], 90);
        assert_eq!(json["performance"]["memory_percent"], 90);
        assert_eq!(json["performance"]["sustain_minutes"], 5);
        assert_eq!(json["performance"]["disk_free_percent"], 10);
        assert_eq!(json["performance"]["battery_warn_percent"], 20);
        assert_eq!(json["performance"]["battery_urgent_percent"], 10);
        assert_eq!(json["performance"]["temperature_monitoring"], true);
        assert_eq!(json["performance"]["process_ranking"], true);
    }

    #[test]
    fn legacy_settings_without_performance_get_defaults() {
        // #1–#8 写出的文件：没有 performance 字段。
        let legacy = r#"{"schema_version":1,"general":{"autostart":false},
            "appearance":{"anchor":"top-left","follow_cursor_monitor":true,
            "opacity_percent":70,"warning_seconds":20},
            "dnd":{"manual_until":null,"schedule":{"enabled":true,
            "start_minutes":1380,"end_minutes":480}},
            "notification":{"test_channel":"auto","toast_silent":true},
            "sound":{"reminder":"builtin","warning":"builtin","urgent":"builtin",
            "volume_percent":80}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert_eq!(parsed.performance, PerformanceSettings::default());
    }

    #[test]
    fn performance_settings_persist_and_reload() {
        let dir = TempDir::new("performance-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        let custom = PerformanceSettings {
            cpu_percent: 80,
            memory_percent: 85,
            sustain_minutes: 3,
            disk_free_percent: 15,
            battery_warn_percent: 25,
            battery_urgent_percent: 12,
            temperature_monitoring: false,
            process_ranking: false,
        };
        store.set_performance(custom.clone()).expect("保存性能设置");

        let (reloaded, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(reloaded.settings().performance, custom);
    }

    #[test]
    fn performance_values_are_clamped_on_load_and_set() {
        let dir = TempDir::new("performance-clamp");
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            br#"{"performance":{"cpu_percent":5,"memory_percent":250,
                "sustain_minutes":0,"disk_free_percent":99,
                "battery_warn_percent":200,"battery_urgent_percent":0}}"#,
        )
        .expect("写入越界设置");
        let (mut store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        let performance = &store.settings().performance;
        assert_eq!(performance.cpu_percent, 50);
        assert_eq!(performance.memory_percent, 100);
        assert_eq!(performance.sustain_minutes, 1);
        assert_eq!(performance.disk_free_percent, 50);
        assert_eq!(performance.battery_warn_percent, 50);
        assert_eq!(performance.battery_urgent_percent, 1);

        store
            .set_performance(PerformanceSettings {
                cpu_percent: 1,
                memory_percent: 101,
                sustain_minutes: 240,
                disk_free_percent: 0,
                battery_warn_percent: 1,
                battery_urgent_percent: 99,
                temperature_monitoring: true,
                process_ranking: true,
            })
            .expect("保存越界性能设置");
        let performance = &store.settings().performance;
        assert_eq!(performance.cpu_percent, 50);
        assert_eq!(performance.memory_percent, 100);
        assert_eq!(performance.sustain_minutes, 60);
        assert_eq!(performance.disk_free_percent, 1);
        assert_eq!(performance.battery_warn_percent, 5);
        assert_eq!(
            performance.battery_urgent_percent, 5,
            "紧急阈值不得超过警告阈值"
        );
    }

    #[test]
    fn keyhint_empty_preset_text_falls_back_to_default_on_set() {
        let dir = TempDir::new("keyhint-empty-text");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        store
            .set_key_hint_preset_text(KeyHintPreset::Save, "   ".to_owned())
            .expect("保存空白文案");
        assert_eq!(
            store.settings().keyhint.save.text,
            KeyHintPreset::Save.default_text()
        );
        store
            .set_key_hint_preset_text(KeyHintPreset::Save, "已保存！".to_owned())
            .expect("保存自定义文案");
        assert_eq!(store.settings().keyhint.save.text, "已保存！");
    }

    #[test]
    fn keyhint_out_of_range_indices_are_rejected_without_saving() {
        let dir = TempDir::new("keyhint-indices");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        assert!(!store
            .update_key_hint_custom(0, "Ctrl+K".to_owned(), "x".to_owned())
            .expect("越界修改不报错"));
        assert!(!store.remove_key_hint_custom(3).expect("越界删除不报错"));
        assert!(!path.exists(), "被拒绝的操作不应写盘");
    }

    #[test]
    fn failed_save_rolls_back_keyhint_values() {
        let dir = TempDir::new("keyhint-rollback");
        let blocker = dir.path().join("blocked");
        fs::write(&blocker, b"file").expect("放置占位文件");
        let path = blocker.join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);

        assert!(store.set_key_hint_enabled(true).is_err());
        assert!(!store.settings().keyhint.enabled);
        assert!(store
            .set_key_hint_preset_enabled(KeyHintPreset::Insert, false)
            .is_err());
        assert!(store.settings().keyhint.insert.enabled);
        assert!(store
            .set_key_hint_preset_text(KeyHintPreset::Copy, "x".to_owned())
            .is_err());
        assert_eq!(store.settings().keyhint.copy.text, "复制成功");
        assert!(store
            .add_key_hint_custom("Ctrl+K".to_owned(), "x".to_owned())
            .is_err());
        assert!(store.settings().keyhint.custom.is_empty());
    }

    #[test]
    fn minibar_defaults_are_disabled_with_all_four_metrics() {
        let minibar = MiniBarSettings::default();
        assert!(!minibar.enabled, "迷你条默认关闭");
        assert!(!minibar.embed_in_taskbar, "嵌入任务栏默认关闭");
        assert_eq!(
            minibar.items,
            vec![
                MiniBarItem::Cpu,
                MiniBarItem::Memory,
                MiniBarItem::Network,
                MiniBarItem::Battery
            ],
            "默认显示 CPU/内存/网络/电量"
        );
        assert_eq!(Settings::default().minibar, minibar);
    }

    #[test]
    fn minibar_text_style_defaults_match_the_spec() {
        let minibar = MiniBarSettings::default();
        assert!(minibar.minibar_auto_color, "自动反色默认开启");
        assert_eq!(minibar.minibar_font_family, "JetBrains Mono");
        assert_eq!(minibar.minibar_font_size, 12.0);
        assert!(minibar.minibar_item_colors.is_empty());
    }

    #[test]
    fn minibar_opacity_and_refresh_clamp_and_default() {
        let minibar = MiniBarSettings::default();
        assert_eq!(minibar.minibar_opacity_percent, 100, "默认不透明");
        assert_eq!(minibar.minibar_refresh_secs, 2, "默认 2 秒");
        assert_eq!(
            minibar.refresh_interval(),
            std::time::Duration::from_secs(2)
        );

        let mut settings = MiniBarSettings {
            minibar_opacity_percent: 255,
            minibar_refresh_secs: 0,
            ..MiniBarSettings::default()
        };
        settings.clamp();
        assert_eq!(settings.minibar_opacity_percent, 100);
        assert_eq!(settings.minibar_refresh_secs, 1);
        assert_eq!(
            settings.refresh_interval(),
            std::time::Duration::from_secs(1)
        );
    }

    #[test]
    fn minibar_font_size_rounds_to_integer_on_clamp() {
        let mut settings = MiniBarSettings {
            minibar_font_size: 12.5,
            ..MiniBarSettings::default()
        };
        settings.clamp();
        assert_eq!(settings.minibar_font_size, 13.0, "小数字号迁移到最近整数");
    }

    #[test]
    fn minibar_text_style_roundtrips_and_legacy_files_use_defaults() {
        let parsed: Settings = serde_json::from_str(
            r##"{"minibar":{"enabled":true,"minibar_auto_color":false,
                "minibar_font_family":"Consolas","minibar_font_size":15,
                "minibar_item_colors":{"cpu":"#FF8800","nacos":"#00ff00"}}}"##,
        )
        .expect("文字样式应能反序列化");
        assert!(!parsed.minibar.minibar_auto_color);
        assert_eq!(parsed.minibar.minibar_font_family, "Consolas");
        assert_eq!(parsed.minibar.minibar_font_size, 15.0);
        assert_eq!(
            parsed
                .minibar
                .minibar_item_colors
                .get("cpu")
                .map(String::as_str),
            Some("#ff8800"),
            "颜色统一为小写"
        );

        let json = serde_json::to_value(&parsed).expect("序列化设置");
        assert_eq!(json["minibar"]["minibar_font_size"], 15.0);
        assert_eq!(json["minibar"]["minibar_item_colors"]["cpu"], "#ff8800");

        // 旧文件没有这些字段时按默认值处理。
        let legacy: Settings =
            serde_json::from_str(r#"{"minibar":{"enabled":true}}"#).expect("旧设置应能反序列化");
        assert_eq!(
            legacy.minibar,
            MiniBarSettings {
                enabled: true,
                ..MiniBarSettings::default()
            }
        );
    }

    #[test]
    fn minibar_text_style_values_are_clamped_on_load_and_set() {
        let dir = TempDir::new("minibar-text-style-clamp");
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            br##"{"minibar":{"minibar_font_size":40,"minibar_font_family":"  ",
                "minibar_item_colors":{"cpu":"#12345","memory":"#112233","gpu":"#ffffff"}}}"##,
        )
        .expect("写入越界文字样式");
        let (mut store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        let minibar = &store.settings().minibar;
        assert_eq!(minibar.minibar_font_size, MINIBAR_FONT_SIZE_MAX);
        assert_eq!(minibar.minibar_font_family, MINIBAR_FONT_FAMILY_DEFAULT);
        assert_eq!(
            minibar
                .minibar_item_colors
                .get("memory")
                .map(String::as_str),
            Some("#112233"),
            "合法颜色保留"
        );
        assert!(
            !minibar.minibar_item_colors.contains_key("cpu"),
            "非法颜色丢弃"
        );
        assert!(
            !minibar.minibar_item_colors.contains_key("gpu"),
            "未知显示项丢弃"
        );

        let mut next = minibar.clone();
        next.minibar_font_size = 1.0;
        next.minibar_item_colors
            .insert("battery".to_owned(), "#ABCDEF".to_owned());
        store.set_minibar(next).expect("保存文字样式");
        let minibar = &store.settings().minibar;
        assert_eq!(minibar.minibar_font_size, MINIBAR_FONT_SIZE_MIN);
        assert_eq!(
            minibar
                .minibar_item_colors
                .get("battery")
                .map(String::as_str),
            Some("#abcdef")
        );
    }

    #[test]
    fn minibar_color_parsing_accepts_only_rrggbb() {
        assert_eq!(
            normalize_minibar_color("#A1b2C3"),
            Some("#a1b2c3".to_owned())
        );
        assert_eq!(parse_minibar_color("#ff8800"), Some((255, 136, 0)));
        assert_eq!(format_minibar_color([255, 136, 0]), "#ff8800");
        for invalid in ["fff", "#12345", "#gggggg", "red", ""] {
            assert_eq!(normalize_minibar_color(invalid), None, "{invalid}");
            assert_eq!(parse_minibar_color(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn minibar_text_style_persists_through_store() {
        let dir = TempDir::new("minibar-text-style-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        let mut configured = MiniBarSettings {
            minibar_auto_color: false,
            minibar_font_family: "Consolas".to_owned(),
            minibar_font_size: 14.0,
            ..MiniBarSettings::default()
        };
        configured
            .minibar_item_colors
            .insert("cpu".to_owned(), "#ff8800".to_owned());
        store.set_minibar(configured.clone()).expect("保存文字样式");

        let (reloaded, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(reloaded.settings().minibar, configured);
    }

    #[test]
    fn minibar_validates_font_family_like_color() {
        let dir = TempDir::new("minibar-text-style-empty-font");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        store
            .set_minibar(MiniBarSettings {
                minibar_font_family: "   ".to_owned(),
                ..MiniBarSettings::default()
            })
            .expect("保存空字体名");
        assert_eq!(
            store.settings().minibar.minibar_font_family,
            MINIBAR_FONT_FAMILY_DEFAULT
        );
    }

    #[test]
    fn minibar_embed_setting_defaults_off_and_roundtrips() {
        // 旧文件没有该字段时按默认（关闭）处理。
        let legacy: Settings =
            serde_json::from_str(r#"{"minibar":{"enabled":true}}"#).expect("旧设置应能反序列化");
        assert!(!legacy.minibar.embed_in_taskbar);

        let parsed: Settings = serde_json::from_str(
            r#"{"minibar":{"enabled":true,"embed_in_taskbar":true,"items":["cpu"]}}"#,
        )
        .expect("嵌入开关应能反序列化");
        assert!(parsed.minibar.embed_in_taskbar);
        let json = serde_json::to_value(&parsed).expect("序列化设置");
        assert_eq!(json["minibar"]["embed_in_taskbar"], true);

        let dir = TempDir::new("minibar-embed-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        store
            .set_minibar(MiniBarSettings {
                enabled: true,
                embed_in_taskbar: true,
                taskbar_position: TaskbarPosition::Left,
                items: vec![MiniBarItem::Battery],
                ..MiniBarSettings::default()
            })
            .expect("保存嵌入开关");
        let (reloaded, _) = SettingsStore::load(&path);
        assert!(
            reloaded.settings().minibar.embed_in_taskbar,
            "嵌入开关必须持久化"
        );
    }

    #[test]
    fn minibar_item_keys_are_stable_and_roundtrip() {
        let expected = [
            (MiniBarItem::Cpu, "cpu"),
            (MiniBarItem::Memory, "memory"),
            (MiniBarItem::Network, "network"),
            (MiniBarItem::Battery, "battery"),
            (MiniBarItem::Weather, "weather"),
            (MiniBarItem::AiBalance, "ai-balance"),
            (MiniBarItem::Todos, "todos"),
            (MiniBarItem::Nacos, "nacos"),
            (MiniBarItem::Jenkins, "jenkins"),
        ];
        assert_eq!(
            expected.len(),
            MiniBarItem::ALL.len(),
            "候选项全集应全部覆盖"
        );
        for (item, key) in expected {
            assert_eq!(item.key(), key);
            assert_eq!(MiniBarItem::from_key(key), Some(item));
            assert_eq!(
                serde_json::to_value(item).expect("序列化显示项"),
                serde_json::Value::String(key.to_owned())
            );
            assert!(
                !crate::i18n::t(item.label_key()).is_empty(),
                "{item:?} 缺少设置页文案"
            );
        }
        assert_eq!(MiniBarItem::from_key("gpu"), None);
    }

    #[test]
    fn minibar_plugin_items_are_optional_and_default_off() {
        let defaults = MiniBarSettings::default();
        assert_eq!(
            defaults.items,
            MiniBarItem::DEFAULT.to_vec(),
            "新增插件/远端项默认不选"
        );
        assert_eq!(
            defaults.items,
            vec![
                MiniBarItem::Cpu,
                MiniBarItem::Memory,
                MiniBarItem::Network,
                MiniBarItem::Battery
            ]
        );
        for item in [
            MiniBarItem::Weather,
            MiniBarItem::AiBalance,
            MiniBarItem::Todos,
            MiniBarItem::Nacos,
            MiniBarItem::Jenkins,
        ] {
            assert!(!defaults.items.contains(&item), "{item:?} 默认不应勾选");
        }

        // 手工编辑的旧文件新增插件项后可按顺序读取。
        let parsed: Settings = serde_json::from_str(
            r#"{"minibar":{"enabled":true,
                "items":["weather","ai-balance","todos","nacos","jenkins","cpu"]}}"#,
        )
        .expect("新显示项应能反序列化");
        assert_eq!(
            parsed.minibar.items,
            vec![
                MiniBarItem::Weather,
                MiniBarItem::AiBalance,
                MiniBarItem::Todos,
                MiniBarItem::Nacos,
                MiniBarItem::Jenkins,
                MiniBarItem::Cpu
            ]
        );
    }

    #[test]
    fn serialized_settings_embed_minibar_defaults() {
        let json = serde_json::to_value(Settings::default()).expect("序列化设置");
        assert_eq!(json["minibar"]["enabled"], false);
        assert_eq!(json["minibar"]["embed_in_taskbar"], false);
        assert_eq!(
            json["minibar"]["items"],
            serde_json::json!(["cpu", "memory", "network", "battery"])
        );
    }

    #[test]
    fn legacy_settings_without_minibar_get_defaults() {
        let legacy = r#"{"schema_version":1,"general":{"autostart":false},
            "appearance":{"anchor":"top-left","follow_cursor_monitor":true,
            "opacity_percent":70,"warning_seconds":20}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert_eq!(parsed.minibar, MiniBarSettings::default());
    }

    #[test]
    fn minibar_selection_persists_order_and_reloads() {
        let dir = TempDir::new("minibar-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Missing);
        let configured = MiniBarSettings {
            enabled: true,
            embed_in_taskbar: true,
            taskbar_position: TaskbarPosition::Left,
            items: vec![MiniBarItem::Battery, MiniBarItem::Cpu, MiniBarItem::Network],
            ..MiniBarSettings::default()
        };
        store
            .set_minibar(configured.clone())
            .expect("保存迷你条设置");

        let (reloaded, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(reloaded.settings().minibar, configured, "顺序必须保留");

        // 写入时也要去重，避免界面重复操作产生重复项。
        store
            .set_minibar(MiniBarSettings {
                enabled: true,
                embed_in_taskbar: false,
                taskbar_position: TaskbarPosition::Left,
                items: vec![MiniBarItem::Battery, MiniBarItem::Battery],
                ..MiniBarSettings::default()
            })
            .expect("保存含重复项的设置");
        assert_eq!(store.settings().minibar.items, vec![MiniBarItem::Battery]);
    }

    #[test]
    fn minibar_plugin_item_selection_persists_in_order() {
        let dir = TempDir::new("minibar-plugin-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        let configured = MiniBarSettings {
            enabled: true,
            embed_in_taskbar: false,
            taskbar_position: TaskbarPosition::Left,
            items: vec![
                MiniBarItem::Nacos,
                MiniBarItem::Cpu,
                MiniBarItem::Weather,
                MiniBarItem::Todos,
                MiniBarItem::AiBalance,
                MiniBarItem::Jenkins,
            ],
            ..MiniBarSettings::default()
        };
        store
            .set_minibar(configured.clone())
            .expect("保存含插件项的迷你条设置");

        let (reloaded, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(reloaded.settings().minibar, configured);
        let json = fs::read_to_string(&path).expect("读取设置文件");
        assert!(
            json.contains("\"ai-balance\""),
            "稳定 key 应写入文件：{json}"
        );
    }

    #[test]
    fn minibar_unknown_items_are_ignored_and_duplicates_removed() {
        let parsed: Settings = serde_json::from_str(
            r#"{"minibar":{"enabled":true,"items":["battery","gpu","battery","cpu"]}}"#,
        )
        .expect("未知显示项不应让整份设置失效");
        assert!(parsed.minibar.enabled);
        assert_eq!(
            parsed.minibar.items,
            vec![MiniBarItem::Battery, MiniBarItem::Cpu],
            "未知项忽略、重复项保留首次出现"
        );

        // 全部是未知名称时回退到默认项，避免手工改坏后迷你条空白。
        let parsed: Settings =
            serde_json::from_str(r#"{"minibar":{"items":["gpu","temperature"]}}"#)
                .expect("未知显示项应回退到默认");
        assert_eq!(parsed.minibar.items, MiniBarSettings::default().items);

        // 显式空列表表示用户取消了全部显示项，必须保留。
        let parsed: Settings =
            serde_json::from_str(r#"{"minibar":{"items":[]}}"#).expect("空列表应能反序列化");
        assert!(parsed.minibar.items.is_empty());
    }

    #[test]
    fn minibar_partial_json_keeps_default_items() {
        let parsed: Settings =
            serde_json::from_str(r#"{"minibar":{"enabled":true}}"#).expect("部分字段应能反序列化");
        assert!(parsed.minibar.enabled);
        assert_eq!(parsed.minibar.items, MiniBarSettings::default().items);
    }

    #[test]
    fn failed_save_rolls_back_minibar_values() {
        let dir = TempDir::new("minibar-rollback");
        let blocker = dir.path().join("blocked");
        fs::write(&blocker, b"file").expect("放置占位文件");
        let path = blocker.join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);

        assert!(store
            .set_minibar(MiniBarSettings {
                enabled: true,
                embed_in_taskbar: true,
                taskbar_position: TaskbarPosition::Left,
                items: vec![MiniBarItem::Battery],
                ..MiniBarSettings::default()
            })
            .is_err());
        assert_eq!(
            store.settings().minibar,
            MiniBarSettings::default(),
            "保存失败后内存值应回滚"
        );
    }

    #[test]
    fn failed_save_rolls_back_performance_values() {
        let dir = TempDir::new("performance-rollback");
        let blocker = dir.path().join("blocked");
        fs::write(&blocker, b"file").expect("放置占位文件");
        let path = blocker.join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);

        assert!(store
            .set_performance(PerformanceSettings {
                cpu_percent: 70,
                ..PerformanceSettings::default()
            })
            .is_err());
        assert_eq!(
            store.settings().performance,
            PerformanceSettings::default(),
            "保存失败后内存值应回滚"
        );
    }

    #[test]
    fn update_settings_default_to_stable_with_automatic_checks_and_downloads() {
        let update = UpdateSettings::default();
        assert_eq!(update.channel, UpdateChannel::Stable);
        assert!(update.auto_check);
        assert!(update.auto_download);
        assert_eq!(update.skipped_version, None);

        let json = serde_json::to_value(Settings::default()).expect("序列化设置");
        assert_eq!(json["update"]["channel"], "stable");
        assert_eq!(json["update"]["auto_check"], true);
        assert_eq!(json["update"]["auto_download"], true);
        assert_eq!(json["update"]["skipped_version"], serde_json::Value::Null);
    }

    #[test]
    fn legacy_settings_without_update_get_defaults() {
        let legacy = r#"{"schema_version":1,"general":{"autostart":false}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert_eq!(parsed.update, UpdateSettings::default());
    }

    #[test]
    fn update_settings_round_trip_and_normalize_skipped_version() {
        let dir = TempDir::new("update-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        store
            .set_update(UpdateSettings {
                skipped_version: Some(" v1.2.3 ".to_owned()),
                channel: UpdateChannel::Stable,
                auto_check: false,
                auto_download: false,
            })
            .expect("保存更新设置");

        let (reloaded, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        let update = &reloaded.settings().update;
        assert_eq!(update.channel, UpdateChannel::Stable);
        assert!(!update.auto_check);
        assert!(!update.auto_download);
        assert_eq!(update.skipped_version.as_deref(), Some("1.2.3"));

        store.clear_skipped_update_version().expect("清除跳过版本");
        let (reloaded, _) = SettingsStore::load(&path);
        assert_eq!(reloaded.settings().update.skipped_version, None);
        assert_eq!(reloaded.settings().update.channel, UpdateChannel::Stable);
    }

    #[test]
    fn invalid_skipped_version_is_cleared_on_load() {
        let dir = TempDir::new("update-invalid-skip");
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            r#"{"update":{"skipped_version":"not-a-version","channel":"beta"}}"#,
        )
        .expect("写入设置");
        let (store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(store.settings().update.skipped_version, None);
        assert_eq!(store.settings().update.channel, UpdateChannel::Stable);
    }

    #[test]
    fn legacy_beta_update_channel_migrates_to_stable_on_load() {
        let dir = TempDir::new("update-beta-migration");
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            r#"{"update":{"channel":"beta","auto_check":false,"auto_download":false}}"#,
        )
        .expect("写入旧设置");
        let (store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(store.settings().update.channel, UpdateChannel::Stable);
        assert!(
            !store.settings().update.auto_check,
            "迁移通道不应丢失其他更新设置"
        );

        let json = serde_json::to_value(store.settings()).expect("序列化设置");
        assert_eq!(json["update"]["channel"], "stable");
    }

    #[test]
    fn marketplace_auto_update_defaults_off_and_roundtrips() {
        let json = serde_json::to_value(Settings::default()).expect("序列化设置");
        assert_eq!(
            json["marketplace"]["auto_update"], false,
            "默认关闭自动更新"
        );

        let legacy = r#"{"schema_version":1,"general":{"autostart":false}}"#;
        let parsed: Settings = serde_json::from_str(legacy).expect("旧设置应能反序列化");
        assert!(!parsed.marketplace.auto_update, "旧设置默认关闭自动更新");

        let dir = TempDir::new("marketplace-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        assert!(!store.settings().marketplace.auto_update);
        store
            .set_marketplace_auto_update(true)
            .expect("开启自动更新");
        assert!(store.settings().marketplace.auto_update);

        let (reloaded, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert!(reloaded.settings().marketplace.auto_update, "开关应持久化");
    }

    #[test]
    fn failed_save_rolls_back_update_settings() {
        let dir = TempDir::new("update-rollback");
        let blocker = dir.path().join("blocked");
        fs::write(&blocker, b"file").expect("放置占位文件");
        let path = blocker.join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);

        assert!(store.skip_update_version("1.0.1".to_owned()).is_err());
        assert_eq!(
            store.settings().update,
            UpdateSettings::default(),
            "保存失败后内存值应回滚"
        );
    }

    #[test]
    fn app_paths_include_a_staging_directory_for_updates() {
        let paths = AppPaths::from_data_dir(PathBuf::from(r"D:\data\BubbleTool"));
        assert_eq!(
            paths.update_dir,
            Path::new(r"D:\data\BubbleTool").join("update")
        );
    }
}
