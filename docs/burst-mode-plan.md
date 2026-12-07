# 鬼畜模式与气泡提醒目录 实施方案

> 状态：已在集成分支 `integration/burst-mode` 实现（#49–#53），`cargo test` 855 通过
> 基线：提交 `6488b07`（feat: 插件分类分组、多实例与窗口/Nacos 体验重构）+ `src/app.rs` 未提交改动
> 关联：`GLOSSARY.md`、`docs/plan.md` §2.2、`docs/plugin-protocol.md`
> 说明：`src/core/notify/` 下目前只有 `mod.rs`、`policy.rs`、`channel.rs`，无任何爆发/提醒目录代码，需从零新增。

## 1. 目标

1. **鬼畜模式（爆发 / Burst）**：实验性功能。开启后，命中的通知不再只弹 1 条气泡，而是在当前目标显示器的 9 个锚点上依次弹出 9 条气泡（顺序随机、间隔 125ms），全部弹出后再同步放大 3 次（每次 +10%），最后统一消失。
2. **气泡提醒目录**：与「通知历史」平级的设置页，列出应用可能产生的全部气泡提醒（来源、名称、触发场景、级别），每项可单独设置：
   - **参与鬼畜**（多选）
   - **提醒免打扰**（静音该提醒）

## 2. 术语（写入 `GLOSSARY.md`）

| 术语 | 定义 |
| --- | --- |
| 爆发 (Burst) | 一条通知在一次触发中展开为多条气泡的呈现方式。 |
| 提醒项 (Reminder Kind) | 某个通知源能产生的一类气泡提醒，具有稳定标识、名称、触发场景与级别。区别于「通知」（一次具体事件）和「通知源」（一组配置/一个插件实例）。 |
| 提醒免打扰 (Reminder Mute) | 按提醒项关闭气泡与系统通知、但仍记入通知历史的策略。 |

不新增 ADR：该功能为实验性、可移除，且未在难以逆转的架构取舍上做出选择。

## 3. 行为规格

### 3.1 匹配键

```
key(notification) = notification.kind.unwrap_or(notification.source)
```

- 内建源与声明式插件显式设置 `kind`，精确到提醒项。
- QuickJS 插件由脚本动态发通知，宿主无法静态枚举，不设置 `kind`，自动回退到 `source`（插件实例粒度）。

### 3.2 是否爆发

仅当以下条件全部满足：

- 鬼畜总开关开启；
- `key` 在「参与鬼畜」集合中（鬼畜测试通知固定 `key = "test"`）；
- 通知本应走气泡：`!notification.droppable`、`!notification.immediate`、`channel != System`；
- 未处于免打扰、锁屏、全屏抑制（这些静默边界**不可绕过**）；
- 该提醒项未被静音。

> `immediate`（`6488b07` 新增）表示「关键反馈，跳过同源合并与冷却」（如 Nacos 写成功）。这类一次性反馈不应被复制成 9 条，故排除在爆发之外。

爆发本身**绕过**：同屏 3 条上限、同源 60s 合并、`dedupKey` 30 分钟冷却、等待队列。

### 3.3 时间线（常量，硬编码）

| 阶段 | 时刻 | 行为 |
| --- | --- | --- |
| 依次弹出 | 0, 125, …, 1000ms | 9 个锚点各 1 条，顺序随机，卡片不缩放 |
| 同步放大 | 1125, 1250, 1375ms | 9 条同步放大至 1.1 → 1.21 → 1.331 倍（累乘），弹簧平滑 |
| 统一计时 | 1375ms 起 | 9 条统一开始自动消失计时（提醒 6s / 警告 10s / 紧急 10s） |
| 结束 | 全部回收 | 启动爆发队列中的下一条 |

常量：

```rust
pub const BURST_POSITIONS: usize = 9;
pub const BURST_POP_INTERVAL: Duration = Duration::from_millis(125);
pub const BURST_PULSE_COUNT: u32 = 3;
pub const BURST_PULSE_FACTOR: f32 = 1.10;
pub const BURST_QUEUE_MAX: usize = 10;
pub const BURST_URGENT_VISIBLE: Duration = Duration::from_secs(10);
```

### 3.4 内容与交互

- 9 条为同一通知的克隆，标题不含序号。
- 保留关闭按钮与动作按钮；单独关闭某条只影响该条，不打断其余气泡的放大。
- 爆发期间禁用悬停暂停。
- 声音只响 1 次，历史只记 1 条（结果按 `Outcome::Shown` 处理）。
- 窗口 attach 失败的气泡直接回收，不回退系统通知（避免一次炸出 9 条 Toast）。
- 爆发进行中到达的新通知进入爆发队列（上限 10，超出淘汰最旧），串行处理。
- 爆发气泡不计入普通气泡堆叠与同源合并；但计入 `active_count`，使策略在爆发期间把新通知挡进队列。

### 3.5 静音

- 命中静音的提醒：不弹气泡、不走系统通知，**仍记历史**，原因新增「提醒已静音」。
- 与全局免打扰独立叠加：全局静默期照样静默。
- 例外：按键提示本身可丢弃、不入历史，静音后保持「不弹、不入历史」现状。
- 按键提示不参与爆发，目录中其「鬼畜」列为灰显且不可勾选。

## 4. 当前代码基线（已逐项核对）

| 关注点 | 现状（路径:行号） |
| --- | --- |
| `Notification` | `src/core/notify/mod.rs:78-96`，字段 `source/dedup_key/droppable/immediate/severity/title/body/channel/actions/title_tint`，**无 `kind`**；builder `with_actions:136`、`with_channel:142`、`with_source:148`、`with_dedup_key:154`、`with_droppable:163`、`with_title_tint:169`、`with_immediate:176`；`resolved_dedup_key():182`、`primary_action():195` |
| 策略 trait | `src/core/notify/policy.rs:26-41`，`BubbleHost` 仅 5 个方法：`active_count/capacity/has_source/bump/try_show` |
| 策略顺序 | `policy.rs:165-272`：免打扰(173) → 全屏系统通道标记(185) → 过期清理(188) → 同源合并(202-217) → 冷却(222-237) → 仅系统/全屏系统投递(241-254) → 队列/上屏(257-271) |
| 策略参数 | `policy.rs:54-62`：`merge_window=60s`、`cooldown=30min`、`queue_capacity=20` |
| `Outcome` | `policy.rs:66-82`：`Shown / Merged / CooldownSuppressed / SuppressedDnd{reason} / Queued{evicted} / DroppedOverflow / SystemDelivered(Delivery)` |
| 策略其它 | `PumpResult:86-93`、`pump:281-367`、`enqueue:372`、`evict_oldest_low_priority:411`、`queue_len:430` |
| 气泡上限 | `src/ui/bubble/mod.rs:43` `MAX_BUBBLES = 3` |
| `BubbleSettings` | `mod.rs:49-59`，`#[derive(Clone, Copy, Debug, PartialEq)]`，字段 `anchor/follow_cursor_monitor/opacity/scale/warning_visible` |
| 管理器 | `mod.rs:278-284` 字段 `next_serial/bubbles/metrics/settings`；`configure:298`、`show:310`、`try_show:315`、`active_count:362`、`has_source:367`、`bump:380`、`update:408`、`reflow:503` |
| `BubbleState` | `mod.rs:186-209`，含 `placement/stack/card_opacity/user_scale/merge_count`，另有 `notification/anim/life/window/last_tick/target/created_at/revealed/finished` |
| `auto_dismiss_for` | `mod.rs:254-260`：`Urgent => None`（常驻） |
| `impl BubbleHost for BubbleManager` | `mod.rs:538-558` |
| 布局 | `layout.rs:37-47` `Anchor::ALL` 为 9 个；`place_stack(work, anchor, scale, metrics, count, index):187-194`；`BubbleMetrics:131-142` 含 `user_scale`；单条卡片在 238 行夹回工作区 |
| 生命周期 | `life.rs:29-35` `auto_dismiss: Option<Duration>`；`set_hovered:77`、`restart:104` |
| 绘制 | `view.rs:143` 传 `title_tint`；`view.rs:212` `BubbleCardContent.title_tint`；`style.scale = state.user_scale`；`view.rs:189` `set_hovered` |
| 设置页 | `settings.rs:33-46` `SettingsPage`（含 `PreviewCards`）；`SettingsAction:50-141`；`SettingsView:217-229`；导航 4 分组 `GROUPS:301-330`；`settings_page:232`、`nav_sidebar:295`、`nav_row:368`、`page_from_name:417`、`page_label_key:435-449`、`page_title:451` |
| 设置数据 | `src/core/config.rs:183-205` `Settings`（`#[serde(default)]`），字段含 `schema_version/general/appearance/dnd/notification/sound/keyhint/performance/minibar/update/marketplace/window/preview_card_visibility/nacos`；**无 `experimental`**；`SCHEMA_VERSION:20 = 1` |
| 历史 | `src/core/history.rs:47-69` `SuppressReason` 现有 7 个变体：`Cooldown/Overflow/ManualPause/Schedule/LockScreen/Fullscreen/SystemFailed`；`entries_for_outcome:159-213` 为 Outcome→历史映射；`Delivery:37-44`；`6488b07` 新增 `RecentStore:390`、`shared_recent():422` |
| 插件清单 | `manifest.rs:569-573` `Pipeline{steps/entities/triggers}`；`Trigger:774-804` 字段 `id/trigger_type/value/op/threshold/for_seconds/event/severity/title/body/dedup_key/in/actions`；`TriggerType:705-711` = `Changed/Threshold/Edge/Failure/Recovered`；`PluginCategory:69-75`；`SeverityName:754-759` |
| 插件摘要 | `runtime.rs:436-450` `PluginSummary{id,instance_name,manifest,enabled,config,secret_present,last_error,last_poll_unix,config_warning,load_error}` + `name():454`、`plugin_id():467` |
| 内建去重键 | `sources/performance.rs:97-105`：`performance.cpu/memory/disk`、`battery.low/critical` |
| 待办 | `app.rs:319-326` `todo_reminder_notification`，`source = todos::TODO_SOURCE`（`src/core/todos.rs:21` = `"todo"`），`dedup_key = todo.remind.<id>` |
| 更新 | `app.rs:232` `UPDATE_SOURCE = "app-update"`；`update_notification:235-256`，`dedup_key = app-update.<kind>.<version>` |
| 测试通知 | `app.rs:278-292` `test_notification`，`source = dedup_key = test.<serial>` |
| 按键提示 | `app.rs:219-229` `source = KEYHINT_SOURCE`（`src/core/keyhint/mod.rs:17` = `"keyhint"`）、`dedup = keyhint:<rule_id>`、`droppable = true`；`rule_id` 为 `copy/save/caps-lock/insert/custom:<组合键>` |
| 配置下发 | `app.rs:2564-2570` `bubbles.configure(BubbleSettings{...})` |
| 测试替身 | `app.rs:2855-2881` `impl BubbleHost for StubBubbles`；`policy.rs` 内 `FakeBubbles` |
| QuickJS | `quickjs/host.rs:148-170` 从 JSON 反序列化脚本侧 DTO 后转核心通知，无法携带 `kind` |
| i18n | `src/i18n/mod.rs`：`ZH_CN:4` 扁平 key→文案；`fill:783`、`t:792`；key 唯一性/完整性测试 `:803` 起（`zh_cn_keys_are_unique_and_non_empty:808`、`lookup_returns_zh_cn_text_for_every_key:818`、各页 `*_keys_are_present`） |

> `6488b07` 相对 `0df9da8` 与本方案相关的实质变化：`Notification` 新增 `immediate`/`title_tint`；`submit` 的合并与冷却条件各增加 `&& !notification.immediate`；`view.rs` 标题分段着色；`SettingsPage::PreviewCards`、`SettingsAction` 插件实例相关变体、`NacosSettings`、`RecentStore`、`PluginCategory`/`SeverityName`。气泡几何（`bubble/mod.rs`、`layout.rs`、`life.rs`）在该提交中**无改动**。

> 工作区当前的未提交改动集中在 Nacos 卡片/控制台刷新时序（`src/app.rs` +9/+5/+1 行及其它 Nacos 文件），与本方案无关。实施时只改第 10 节列出的文件，不格式化、不重构其他文件。

## 5. 数据模型改动

### 5.1 `src/core/notify/mod.rs`

```rust
pub struct Notification {
    // ...现有字段
    /// 提醒项稳定标识；`None` 时按 `source` 归类。
    pub kind: Option<String>,
}

impl Notification {
    pub fn with_kind(mut self, kind: impl Into<String>) -> Self { ... }
    /// 提醒项匹配键：kind 优先，回退 source。
    pub fn reminder_key(&self) -> &str { ... }
}
```

### 5.2 `src/core/config.rs`

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExperimentalSettings {
    /// 鬼畜模式总开关。
    pub burst: bool,
    /// 参与鬼畜的提醒项 id。
    pub burst_kinds: BTreeSet<String>,
    /// 已静音的提醒项 id。
    pub muted_kinds: BTreeSet<String>,
}
```

- `Settings` 新增 `pub experimental: ExperimentalSettings`（默认全关/空集合），沿用 `#[serde(default)]` 保证旧配置可读。
- `SettingsStore` 沿用现有更新落盘方法。

### 5.3 `src/core/history.rs`

- `SuppressReason` 新增 `ReminderMuted`，`label_key()` 返回 `history.reason.reminder_muted`。
- `entries_for_outcome` 增加 `Outcome::MutedReminder` → `HistoryEntry::suppressed(..., ReminderMuted, ...)` 分支。

### 5.4 气泡层过滤结构（不破坏 `BubbleSettings: Copy`）

```rust
/// 爆发与静音过滤；由 app 每帧下发。
#[derive(Clone, Debug, Default)]
pub struct ReminderFilter {
    pub burst_enabled: bool,
    pub burst_kinds: BTreeSet<String>,
    pub muted_kinds: BTreeSet<String>,
}

impl ReminderFilter {
    pub fn wants_burst(&self, n: &Notification) -> bool;
    pub fn is_muted(&self, n: &Notification) -> bool;
}
```

`BubbleManager` 新增 `filter: ReminderFilter` 与 `pub fn configure_filter(&mut self, filter: ReminderFilter)`。这样 `BubbleSettings` 保持 `Copy`，不触碰既有调用点。

## 6. 提醒项目录（新增 `src/core/notify/catalog.rs`）

```rust
pub enum Label {
    Key(&'static str),   // 内建文案走 i18n
    Text(String),        // 插件清单里的字面量
}

pub struct ReminderDef {
    pub id: String,            // 匹配键
    pub source: String,        // 分组键
    pub source_label: Label,   // 分组显示名
    pub name: Label,
    pub scenario: Label,
    pub severity: Option<Severity>, // None 表示多级/未知
    pub burst_supported: bool,      // 按键提示为 false
    pub records_history: bool,      // 按键提示为 false
}

pub fn builtin_reminders() -> Vec<ReminderDef>;
pub fn plugin_reminders(summaries: &[PluginSummary]) -> Vec<ReminderDef>;
```

### 6.1 内建清单

| id | 名称 | 触发场景 | 级别 | 鬼畜 |
| --- | --- | --- | --- | --- |
| `performance.cpu` | CPU 占用过高 | 阈值持续超限 | 警告 | 支持 |
| `performance.memory` | 内存占用过高 | 阈值持续超限 | 警告 | 支持 |
| `performance.disk` | 磁盘剩余不足 | 低于阈值 | 警告 | 支持 |
| `battery.low` | 电量不足 | 低于阈值 | 警告 | 支持 |
| `battery.critical` | 电量严重不足 | 低于阈值 | 紧急 | 支持 |
| `todo` | 待办到期 | 到达截止时间 | 警告 | 支持 |
| `app-update` | 新版本提醒 | 发现新版本 / 下载就绪 | 提醒 | 支持 |
| `keyhint.copy` / `.save` / `.caps-lock` / `.insert` | 按键提示四项 | 按下对应组合键 | 提醒 | 不支持 |
| `keyhint.custom` | 自定义按键提示 | 按下自定义组合键 | 提醒 | 不支持 |

「发送测试通知」不收录；鬼畜测试使用独立按钮与 `kind = "test"`。

### 6.2 插件

- **声明式**：每个 `Pipeline.triggers[]` 一项。
  - `id = "<实例 id>#<trigger.id>"`
  - 分组 = 实例显示名（`summary.name()`）
  - 名称 = `trigger.title`（字面量）
  - 场景 = 由 `TriggerType` 生成（阈值/边沿/变化/失败/恢复），可附带关键条件
  - 级别 = `trigger.severity`
- **QuickJS**：每个插件实例一项，`id = 实例 id`（与通知回退键一致），名称 = 实例名，场景 = 「插件自定义通知」，级别未知（多级），鬼畜支持。

## 7. 爆发实现

### 7.1 `src/ui/bubble/layout.rs`

```rust
/// 以卡片中心为基准放大，并夹回工作区；窗口阴影同步放大。
pub fn scale_placement_centered(
    base: Placement,
    work: WorkAreaPx,
    factor: f32,
) -> Placement;
```

- `factor` 非法（NaN/≤0）按 1.0 处理。
- 卡片中心不变，宽高乘以 `factor`；卡片左/上坐标按中心反推后夹回 `work`；窗口由卡片外扩 `shadow_padding * scale * factor`。

### 7.2 `src/ui/bubble/life.rs`

```rust
/// 常驻气泡转为限时：爆发放大结束后统一开始计时。
pub fn arm(&mut self, auto_dismiss: Duration) {
    self.auto_dismiss = Some(auto_dismiss);
    self.remaining = auto_dismiss;
    self.hovered = false;
    self.phase = Phase::Shown;
}
```

### 7.3 `src/ui/bubble/burst.rs`（新增）

纯逻辑，不依赖 egui，便于单测。

```rust
pub struct BurstPlan {
    pub pops_due: usize,      // 本帧应已弹出的条数（0..=9）
    pub pulse_target: u32,    // 0..=3
    pub armed: bool,          // 是否进入统一计时阶段
}

pub fn plan(elapsed: Duration) -> BurstPlan;

/// xorshift32 + Fisher-Yates；不引入 rand 依赖。
pub fn shuffle_order(seed: u64) -> [Anchor; 9];
```

- `pops_due = min(9, elapsed / 125ms + 1)`（t=0 即有第 1 条）。
- `pulse_target`：`elapsed < 1125ms` 为 0；否则 `min(3, (elapsed - 1125ms) / 125ms + 1)`。
- `armed = elapsed >= 1375ms`。
- 随机种子：`burst_serial` 与系统纳秒混合；测试直接传固定种子。

### 7.4 `src/ui/bubble/mod.rs`

```rust
struct ActiveBurst {
    notification: Notification,
    started: Instant,
    order: [Anchor; 9],
    target: screen::TargetDisplay,
    bubbles: Vec<ActiveBubble>,
    next_pop: usize,
    pulse_target: u32,
    pulses_applied: u32,
    scale: f32,
    armed: bool,
}

pub struct BubbleManager {
    // ...现有字段
    filter: ReminderFilter,
    burst: Option<ActiveBurst>,
    burst_queue: VecDeque<Notification>,
    burst_serial: u64,
}
```

关键行为：

1. `try_burst(&mut self, notification)`：`burst_queue` 满 10 时淘汰最旧；若当前无爆发则立即开始。
2. `start_burst`：选定 `screen::target_display(...)`，`shuffle_order` 生成 9 个锚点，`bubbles` 为空。
3. `drive_burst(now)`（不依赖 egui，可单测）：
   - 按 `plan(elapsed)` 逐个创建气泡，锚点取 `order[i]`，`placement = place_stack(target.work, anchor, target.scale, &metrics, 1, 0)`；
   - 推进 `scale`（弹簧，目标 `BURST_PULSE_FACTOR^pulse_target`）；对每条气泡 `placement = scale_placement_centered(base, work, scale)`；
   - `armed` 后对每条 `life.arm(auto_dismiss_for(...))`，紧急固定 `BURST_URGENT_VISIBLE`；
   - 回收 `finished` 气泡；全部回收后清 `burst` 并从队列取下一波；
   - `attach` 超时的爆发气泡直接标记 `finished`，不回退系统通知。
4. `impl BubbleHost for BubbleManager`（`mod.rs:538`）：
   - `active_count()` 计入 `burst.bubbles` 中存活者；
   - `capacity()` 在爆发进行中返回 `0`，让策略把新通知挡进队列；
   - `has_source/bump` 只看普通气泡，不匹配爆发气泡。
5. `update(ctx)` 增加爆发气泡的 viewport 注册循环（复用与普通气泡相同的 builder 逻辑，抽成一个私有方法避免复制粘贴）。
6. `reflow()` 只处理普通气泡；爆发气泡位置由 `drive_burst` 每帧写入。

### 7.5 `src/ui/bubble/view.rs`

- 卡片缩放：`scale: state.user_scale * state.burst_scale`。
- `BubbleState` 新增 `burst_scale: f32`（默认 1.0）、`pause_on_hover: bool`（默认 true）。
- `view.rs:189`：`if state.pause_on_hover { state.life.set_hovered(hovered_card); }`，爆发气泡直接 `set_hovered(false)`。

## 8. 策略与接线

### 8.1 `src/core/notify/policy.rs`

`BubbleHost` 新增：

```rust
fn wants_burst(&self, notification: &Notification) -> bool;
fn is_muted(&self, notification: &Notification) -> bool;
fn burst(&mut self, notification: Notification);
```

`Outcome` 新增 `MutedReminder`。

`submit` 判定顺序调整为：

```
1. 全局免打扰（不变）
2. 计算 fullscreen_system（不变）
3. 提醒免打扰：host.is_muted(&notification) → Outcome::MutedReminder（不合并、不入队、不写冷却）
4. 计算 source/droppable、刷新 last_arrival
5. 爆发：!droppable && !immediate && !fullscreen_system && channel != System && host.wants_burst(&notification)
        → host.burst(notification) → Outcome::Shown
6. 同源合并（不变）
7. 冷却（不变）
8. 仅系统通道（不变）
9. 队列/上屏（不变）
```

- 爆发分支返回 `Outcome::Shown`：应用层记 1 条历史、响 1 次声音；不写冷却、不占普通气泡槽位。
- 静音分支不写冷却，恢复后同一事件可立即正常送达。
- `host.burst(...)` 无返回值，内部入爆发队列（队列满时由管理器淘汰最旧）。

### 8.2 `src/app.rs`

- 每帧在 `bubbles.configure(...)`（`app.rs:2564`）后调用 `bubbles.configure_filter(...)`，数据来自 `settings.experimental`。
- 内建通知补 `kind`：
  - `Alert::notification`（`sources/performance.rs:130` 起）：`kind = self.kind.dedup_key()`。
  - `todo_reminder_notification`（`app.rs:319`）：`kind = "todo"`。
  - `update_notification`（`app.rs:235`）：`kind = "app-update"`。
  - `keyhint_notification`（`app.rs:219`）：`custom:` 前缀 → `"keyhint.custom"`，否则 `format!("keyhint.{rule_id}")`。
  - 测试通知保持不设 `kind`（不参与爆发）；新增鬼畜测试专用通知 `kind = "test"`。
- `SettingsAction` 处理：
  - `SetBurstEnabled(bool)` → 写 `experimental.burst`。
  - `ToggleBurstKind(String)` / `ToggleMutedKind(String)` → 增删集合项。
  - `SendBurstTest` → 构造 `Notification::reminder(...).with_source("burst-test").with_kind("test")` 走真实管线。
- `SettingsView` 新增 `reminders: RemindersView<'_>`（目录项 + 设置引用）。

### 8.3 声明式插件补 `kind`

`src/core/plugins/engine.rs` 的 `notification_for` 在 `with_source(...)` 后追加：

```rust
.with_kind(format!("{}#{}", self.source, trigger.id))
```

### 8.4 QuickJS

不改脚本协议：脚本侧 DTO 无 `kind`，核心通知回退到 `source`，即插件实例粒度。

## 9. UI

### 9.1 新增页面 `src/ui/settings/pages/reminders.rs`

- `SettingsPage::Reminders`，导航归入「记录」分组（`GROUPS` 第 4 组），排在「通知历史」前。
- 页面结构：
  - 顶部说明卡片。
  - 按来源分组（`source_label`）的列表；每行：名称、触发场景、级别徽标、鬼畜勾选、免打扰开关。
  - 鬼畜列：总开关关闭时灰显；按键提示行禁用并提示不支持。
  - 全部改动即时落盘，无「保存」按钮。
- `catalog` 数据由 app 在构建 `SettingsView` 时计算（含插件摘要），页面只读渲染。

### 9.2 独立的「实验性功能」页

新增 `SettingsPage::Experimental`，导航中与「常规」「界面」同级（独立分组「实验性功能」，入口「鬼畜模式」，图标 💥）：

- 鬼畜模式总开关 + 说明文案（实验性、较打扰）。
- 「发送鬼畜测试」按钮（仅总开关开启时显示）。

### 9.3 i18n

新增 key（写入 `ZH_CN` 并补进对应 `*_keys_are_present` 测试）：

```
settings.page.reminders
settings.reminders.hint
settings.reminders.column.burst
settings.reminders.column.mute
settings.reminders.burst_unsupported
settings.reminders.severity.multi
settings.experimental.title
settings.experimental.burst
settings.experimental.burst_hint
settings.experimental.send_burst_test
settings.experimental.send_burst_hint
history.reason.reminder_muted
reminder.builtin.*（各内建提醒项名称与场景）
```

## 10. 文件改动清单

**新增**

- `src/core/notify/catalog.rs`
- `src/ui/bubble/burst.rs`
- `src/ui/settings/pages/reminders.rs`

**修改**

- `GLOSSARY.md`
- `src/core/notify/mod.rs`
- `src/core/notify/policy.rs`
- `src/core/history.rs`
- `src/core/config.rs`
- `src/core/sources/performance.rs`
- `src/core/plugins/engine.rs`
- `src/app.rs`
- `src/ui/bubble/mod.rs`
- `src/ui/bubble/layout.rs`
- `src/ui/bubble/life.rs`
- `src/ui/bubble/view.rs`
- `src/ui/settings.rs`
- `src/ui/settings/pages/mod.rs`
- `src/ui/settings/pages/general.rs`
- `src/i18n/mod.rs`

**不改**

- `src/core/quickjs/*`、插件协议、`MAX_BUBBLES`、现有普通气泡堆叠/合并逻辑、Nacos 相关未提交改动。

## 11. 实施阶段

| 阶段 | 内容 | 验证 |
| --- | --- | --- |
| P1 模型 | `Notification.kind` + `reminder_key`；`ExperimentalSettings`；`SuppressReason::ReminderMuted` + `Outcome::MutedReminder`；`ReminderFilter` | `cargo test` 全绿；配置序列化向后兼容测试 |
| P2 目录 | `catalog.rs` + 内建清单 + 插件清单 | 单测：内建数量与 id 唯一；声明式 trigger → id 拼接；QuickJS 实例粒度 |
| P3 爆发核心 | `burst.rs`（`plan`/`shuffle_order`）、`layout::scale_placement_centered`、`life::arm` | 单测：时间线边界、9 锚点全排列、放大夹回工作区、常驻转限时 |
| P4 管理器 | `ActiveBurst`、`try_burst`、`drive_burst`、viewport 注册、`BubbleHost` 扩展 | 单测：25 帧推进出 9 条、3 次放大、统一计时、爆发期 `capacity()==0`、回收后取下一条 |
| P5 策略 | `submit` 顺序、静音/爆发分支、历史映射、`app` 补 `kind` | 单测：静音仍记历史；爆发绕过合并/冷却/队列；免打扰/全屏/系统通道/`droppable`/`immediate` 不爆发 |
| P6 UI | 提醒页、独立实验性页、导航、action、i18n | `cargo test`；手动走查开关与列表一致性 |
| P7 实测 | 见第 12 节 | — |

## 12. 测试矩阵

**单元测试**

1. `reminder_key`：有 `kind` 用 `kind`；无 `kind` 回退 `source`。
2. `plan(Duration)`：0/124/125/1000/1124/1125/1250/1375/5000ms 各阶段的 `pops_due`、`pulse_target`、`armed`。
3. `shuffle_order`：固定种子结果稳定；输出为 `Anchor::ALL` 的一个排列（9 个、无重复）。
4. `scale_placement_centered`：1.0 不变；1.331 卡片按中心放大；越界时夹回工作区；窗口阴影同步。
5. `BubbleLife::arm`：常驻转限时后按新时长倒计时。
6. `BubbleManager::drive_burst`：注入假时钟，断言依次弹出 9 条、放大 3 次、`armed` 后统一计时、全部回收后队列下一条开始。
7. 策略：`ReminderMuted` 不入队不冷却且映射历史；爆发 `Outcome::Shown`；DND/全屏/系统通道/`droppable`/`immediate` 不触发爆发。
8. `catalog`：内建 id 唯一；声明式 id 与 `engine` 生成规则一致。

**手动验证**

1. 总开关关 → 行为与当前完全一致（回归）。
2. 总开关开 + 勾选「CPU 占用过高」→ 触发该提醒 → 9 条随机锚点依次弹出 → 3 次放大 → 同时消失；声音 1 次、历史 1 条。
3. 未勾选的提醒 → 只弹 1 条。
4. 静音「待办到期」→ 到点不弹、历史出现「提醒已静音」。
5. 全局免打扰期间触发 → 不爆发；按键提示始终不爆发；Nacos 写成功（`immediate`）不爆发。
6. 爆发期间连续触发两条通知 → 第二波在第一波结束后开始，不叠加。
7. 拖动鼠标移出卡片 → 爆发气泡不暂停。
8. 关闭单条爆发气泡 → 其余继续放大、按时消失。
9. 「气泡提醒」页与插件清单（Nacos/Jenkins/天气）实际提醒项一致。

## 13. 风险与约束

- `BubbleHost` 新增 3 个方法，需同步更新测试替身：`policy.rs` 的 `FakeBubbles`、`app.rs:2855` 的 `StubBubbles`。
- 爆发气泡与普通气泡共用 viewport 注册逻辑，实施时应抽私有方法，避免两套创建代码漂移。
- 9 条窗口同时存在，窗口数量短时从 3 增至 9；不改变 `MAX_BUBBLES`，普通通道容量语义保持不变。
- 爆发中 `capacity()==0` 会让已排队通知延后送达，这是预期串行行为。
- `Notification` 新增字段后，`policy.rs`、`app.rs`、`history.rs`、`channel.rs` 及测试中所有结构体字面量构造点都要补 `kind: None`，注意别漏。
- 工作区存在 Nacos 相关未提交改动，提交前需确认 diff 仅包含第 10 节列出的文件。
