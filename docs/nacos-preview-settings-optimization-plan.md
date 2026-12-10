# Nacos 控制台 / 监控预览 / 设置菜单优化实施方案

> 状态：已实施完成（D1–D19 随多轮迭代落地；本文件保留作决策记录）
> 日期：2026-12-07
> 依据：三轮 grilling 已确认决策 + 本地最新代码（HEAD `5d7d76e`）
> 术语：见 `GLOSSARY.md`

## 0. 决策总表

| 编号 | 决策 |
| --- | --- |
| D1 | Nacos 控制台新增「设置」图标（刷新右侧），点击打开设置窗口并定位「插件 → Nacos 监控」配置，控制台不关闭 |
| D2 | 控制台「打开网页控制台 / 刷新 / 设置」全部图标化；F5 刷新保留，按钮不显示 F5，tooltip 显示「刷新 (F5)」 |
| D3 | 备注编辑只在**监控预览的 Nacos 卡片**移除；控制台备注编辑保留；备注名仍只读展示 |
| D4 | 「良好」后的折叠/展开图标改为独立可点图标按钮（带 hover 反馈）；标题行点击仍可切换 |
| D5 | 服务名右侧同一行显示「端口 · 在线/总数」，沿用原字体/颜色；实例行只显示 IP（不显示端口） |
| D6 | 实例行移除权重与集群名展示（模型字段保留，写操作仍用 cluster） |
| D7 | 备注名字号 = IP 字号（`theme::body_font()`），颜色不变 |
| D8 | 「管理卡片」跳转失效根因：预览面板失焦关闭竞态吞掉待处理跳转；修复见 §2.6 |
| D9 | 集市分组与插件页一致（同顺序、同组标题）；分类解析：索引值 → 已安装官方 manifest → 其他 |
| D10 | Jenkins / 天气分组：根因是已安装官方包 manifest 过旧缺 `category`，通过升级官方包版本触发播种刷新 |
| D11 | 迷你条透明度：文字整体不透明度 0–100%，10 刻度（0/10/…/100），默认 100% |
| D12 | 迷你条刷新频率可配置，默认 2s（1–10s），同时驱动系统采样与迷你条重绘；远端数据仍读快照 |
| D13 | CPU / 内存只显示百分比（仅迷你条取值层，不动预览卡片） |
| D14 | 外观气泡预览三条样例统一槽高、对齐一行、不溢出 |
| D15 | 待办通知类型四选一：提醒 / 警告 / 紧急 / 强烈（鬼畜），默认「提醒」；强烈 = 紧急 + 强制爆发，不受全局鬼畜开关限制 |
| D16 | 待办展示优化：行内编辑（标题、到期、类型）+ 图标化操作 |
| D17 | 任务栏 / 托盘 / exe 图标已统一为 `assets/icons/bubbletool.ico`，实测核对；如需换 logo 只改该文件 |
| D18 | 设置项竖排改横排：滑杆行与插件表单（文本/密码/数字/下拉/多选）改「左标题+说明、右控件」；textarea 保持整行 |
| D19 | 全局滚轮：悬停在滑杆/数字输入上时滚轮按步长增减，并阻止页面滚动 |

## 1. 影响文件总览

| 区域 | 文件 |
| --- | --- |
| 控制台 | `src/ui/nacos_console.rs`、`src/ui/icons.rs`、`src/app.rs`、`src/i18n/mod.rs` |
| 预览卡片 | `src/ui/preview.rs`、`src/app.rs`、`src/i18n/mod.rs` |
| 插件/集市 | `src/ui/settings/pages/plugins.rs`、`.../marketplace.rs`、`src/core/marketplace/mod.rs`、`src/app.rs`、`plugins/official/**/manifest.json`、`marketplace/index.json` |
| 迷你条 | `src/core/config.rs`、`src/ui/minibar.rs`、`src/ui/settings/pages/minibar.rs`、`src/platform/win/metrics.rs`、`src/app.rs` |
| 外观 | `src/ui/settings/pages/appearance.rs` |
| 待办 | `src/core/todos.rs`、`src/ui/settings/pages/todos.rs`、`src/core/notify/mod.rs`、`src/ui/bubble/mod.rs`、`src/app.rs`、`src/i18n/mod.rs` |
| 布局/滚轮 | `src/ui/settings/widgets.rs`、`src/ui/settings/pages/{appearance,sound,plugins}.rs`、`src/ui/settings/pages/{general,todos}.rs` |

## 2. 逐项实施方案

### 2.1 Nacos 控制台（D1、D2）

- `src/ui/icons.rs`：`ConsoleIcon` 新增 `Refresh`、`Settings`、`ExternalLink`，码位按 Fluent/MDL2 字体实测选定（候选 `E72C` / `E713` / `E77B`），并扩展 `console_icons_use_unique_private_use_glyphs` 测试。
- `src/ui/nacos_console.rs`：
  - 顶栏（约 L103-121）三个 `ui.button` 改为复用私有 `icon_button`（L447-469）；顺序左→右：打开网页控制台、刷新、设置（设置在最右）。
  - `NacosConsoleAction`（L34-44）新增 `OpenSettings`；`ConsoleUiState`（L536-555）新增 `open_settings: bool`；`show()` 取出（L698-719）与 `console_window` 写回（L869-903）补齐。
  - F5 逻辑（L98-101）不变。
- `src/app.rs`：`NacosConsole::show` 分发（L2691-2715）新增 `OpenSettings` 分支，构造 `SettingsTarget { page: SettingsPage::Plugins, plugin: Some("nacos.monitor") }` 并复用 `handle_preview_action`（或抽 `open_settings_target`）。
- `src/i18n/mod.rs`：`nacos_console.refresh` 改为「刷新」；新增 `nacos_console.refresh_hint` = 「刷新 (F5)」、`nacos_console.open_settings_hint` = 「Nacos 监控设置」。
- 测试：`console_lists_services_and_instances`、`clicking_refresh_button_requests_a_refresh` 改为按 glyph 定位（参考 `clicking_pin_toggles_service_pin`）。

### 2.2 监控预览 Nacos 卡片（D3–D7）

- `src/ui/preview.rs`：
  - 移除预览侧编辑：删 `AliasEditState` / `AliasEditor` 的编辑交互（`begin/commit/cancel`、行点击 `begin`、编辑态 `TextEdit` 分支、`PreviewAction::SetInstanceAlias`）；`card_widget` / `services_ui` 改传只读 `aliases: &InstanceAliasMap`，备注名继续只读展示。
  - 折叠图标：把 chevron `ui.label`（L1251-1256）改为独立 `icon_button`（hover 高亮 + 手型），点击置 `row_clicked` 并触发与标题行相同的切换（在调用处统一处理）。
  - 服务名行（L1442-1464）：改为 `horizontal`，左侧服务名（`body_font + strong + title`），右侧 `right_to_left` 放「端口 · 在线/总数」（`small + body`）；端口为空时只显示数量。
  - 实例行（L1555-1568）：显示 `ip`（`instance_ip(endpoint)`）而非 `endpoint`；删除 `instance_meta` 调用与权重/集群名；备注名 `.small()` → `.font(theme::body_font())`。
  - 确认态 / 操作中分支里的 `endpoint` 展示一并改为 `ip`（写操作 key 仍用 `endpoint`）。
- `src/app.rs`：删除 `PreviewAction::SetInstanceAlias` 处理分支（L1924）与 `set_instance_alias` 仅保留控制台调用（保留函数，因控制台仍用）。
- 测试：更新 `nacos_card_shows_services_only_after_expansion`、`service_cards_render_headlessly_and_measure_height`；删除 `alias_editor_commits_the_edited_instance_and_cancels`；新增折叠图标点击切换测试。

### 2.3 「管理卡片」跳转修复（D8）

- 根因：`OpenSettings` 会 `Visible(true)` 唤醒 ROOT，always-on-top 预览面板随即失焦；`preview_window` 的 `panel_should_close` 置 `state.close`，而 `PreviewPanel::show`（`src/ui/preview.rs` L916-923）先 `take_closed()` 再 `take_open_settings()`，导致跳转被丢弃。日志证据：`打开应用内 Nacos 控制台` 有记录，`预览卡片打开对应设置页` 从未出现。
- 修复：`PreviewPanel::show` 调整为**先 `take_open_settings()`，再 `take_closed()`**；并在 `preview_window` 处理 `OpenSettings` 时置一个 `navigating` 标志，`panel_should_close` 在导航帧忽略失焦（双保险）。
- 测试：新增无头回归，模拟 `close` 与 `open_settings` 同时置位，断言 `show()` 返回 `OpenSettings` 且设置页被打开。

### 2.4 插件与集市分组（D9、D10）

- 版本刷新（D10）：把已安装旧包且缺 `category` 的官方 manifest 版本升到 `1.0.1`：`jenkins.monitor`、`weather/open-meteo`、`weather/qweather`、`ai.{deepseek-balance,openrouter-usage,glm-quota,codex-usage,doubao-quota,workbuddy-quota}`（`nacos.monitor` 已是 1.1.1 不动）。播种器（`src/core/plugins/seed.rs` L52-64）会在版本更高时覆盖包内容（保留配置/状态/启停），已安装实例随之获得正确 `category`/`icon`。
- 集市分组（D9）：
  - `src/ui/settings/pages/marketplace.rs`：筛选 chips 顺序改为按 `PluginCategory::rank()`（天气→AI 余量→中间件→其他），替换硬编码数组（L58-63）；列表循环（L185-189）按分类分组并插入组标题（把 `plugins.rs` 的 `plugin_group_header` 提取为共享 helper，或复制）。
  - 分类兜底：`src/app.rs` 收到 `MarketplaceEvent::Listings` 后（L1708-1709），对 `category == Other` 的条目按已安装 `plugin_summaries`（同 plugin id 的 manifest category）兜底；未安装且索引缺字段才归「其他」。
  - `marketplace/index.json` 模板补 `category` 字段（nacos/jenkins=`middleware`，deepseek=`ai-balance`）；远程仓库 `janycode/bubble-tool-marketplace` 的 `index.json` 一并补字段并重新签名发布（需签名私钥，属发布步骤）。

### 2.5 迷你条（D11、D12、D13）

- 配置（`src/core/config.rs`，`MiniBarSettings` L894-928、`RawMiniBarSettings` L967-976、`clamp` L930-961）：
  - 新增 `opacity_percent: u8`，默认 100，clamp `0..=100`。
  - 新增 `refresh_interval_secs: u8`，默认 2，clamp `1..=10`。
- 设置页（`src/ui/settings/pages/minibar.rs`）：新增「不透明度」滑杆（`0..=100`，`step_by(10)`）与「刷新频率」滑杆（`1..=10`，单位秒）；都通过 `SettingsAction::SetMiniBar` 落盘。
- 渲染（`src/ui/minibar.rs`）：`minibar_ui` 开头 `ui.set_opacity(opacity_percent / 100.0)`；`MiniBarView` 增加 `opacity_percent`；`minibar_window` 的 `request_repaint_after(1s)`（L936）改用配置间隔。
- 采样（`src/platform/win/metrics.rs`）：`MetricsService` 增加 `sample_interval: Arc<Mutex<Duration>>` 与 `set_sample_interval`；`run` 的 `default(SAMPLE_INTERVAL)` 改为 `default(interval)`。`src/app.rs` 启动与 `set_minibar`（L2206-2217）时同步。
- CPU/内存取值（D13）：`metric_value`（`src/ui/minibar.rs` L376-391）对内存从复合文本提取百分比（如 `8.0 GB / 16.0 GB（50%）` → `50%`）；CPU 已是百分比。预览卡片不变。

### 2.6 外观气泡预览对齐（D14）

- `src/ui/settings/pages/appearance.rs` `preview_samples`（L236-276）：统一槽位高度（label 高 + 间距 + 卡片高），用 `allocate_ui_with_layout(vec2(slot_width, slot_height), Layout::top_down(Align::Center), …)`；`ui.horizontal` 用 `Align::Top`；`slot_width` 不再用 `PREVIEW_MIN_SLOT` 放大（改为按需缩小 gap 或允许槽宽为 0 时隐藏），保证三槽总宽 ≤ 可用宽。
- 测试：新增 headless 断言三个卡片 rect 的 `y`/高度一致、右缘不超出可用宽。

### 2.7 待办（D15、D16）

- 模型（`src/core/todos.rs`）：
  - 新增 `TodoAlert { Reminder, Warning, Urgent, Intense }`（serde lowercase，`#[default] Reminder`）；`Todo` 增加 `alert: TodoAlert`（`#[serde(default)]`，旧文件自动补「提醒」）。
  - `TodoStore::add(title, due, alert)`；新增 `update(&mut self, id, title, due, alert)` 支持行内编辑；保留 `set_done` / `remove` / `claim_due`。
- 通知（`src/core/notify/mod.rs`、`src/ui/bubble/mod.rs`、`src/app.rs`）：
  - `Notification` 增加 `burst: bool`（默认 false）与 `with_burst(bool)`。
  - `ReminderFilter::wants_burst` 改为 `notification.burst || (burst_enabled && key 命中)`，即「强烈」强制爆发、不受总开关限制。
  - `todo_reminder_notification`（`src/app.rs` L338-346）按 `todo.alert` 映射：Reminder/Warning/Urgent → 对应 `Severity`；Intense → `Severity::Urgent` + `with_burst(true)`。
- UI（`src/ui/settings/pages/todos.rs`）：
  - 添加表单增加类型选择（segmented 或 ComboBox）。
  - 清单行：完成 checkbox + 标题 + 类型 + 到期 + 删除图标；每行提供「编辑」图标，点击进入编辑态（标题 `TextEdit` + 5 个 `DragValue` 到期 + 类型选择 + 保存/取消）；操作按钮图标化。
  - `SettingsAction` 增加 `UpdateTodo { id, title, due, alert }` 与 `SetTodoAlert { id, alert }`；`AddTodo` 增加 `alert`。
- i18n：新增 `settings.todos.alert.{reminder,warning,urgent,intense}`、`settings.todos.edit` / `edit_save` / `edit_cancel` 等。
- 测试：`TodoAlert` 持久化与默认迁移、`todo_reminder_notification` 级别/爆发映射、UI 无头渲染。

### 2.8 竖排改横排（D18）

- `src/ui/settings/widgets.rs`：新增 `slider_row(ui, title, description, id_salt, value, range, suffix, control_width)`，内部 `row_control` + `slider_u8`，说明作为左侧 description。
- `src/ui/settings/pages/appearance.rs`：10 处 `slider_block`（含 `perf_slider` 包装）改用 `slider_row`。
- `src/ui/settings/pages/sound.rs`：全局音量滑杆改用 `slider_row`。
- `src/ui/settings/pages/plugins.rs` `plugin_field`（L406-586）：Text / Password / Number / Select / MultiSelect 改 `row_control`（控件宽：文本/密码 320、下拉 240、多选 320、数字 120）；`help` 作为 description；Textarea 保持整行（label + multiline）；Switch 已用 `row`。

### 2.9 全局滚轮（D19）

- `src/ui/settings/widgets.rs`：新增滚轮消费 helper（悬停时读取 `input.smooth_scroll_delta.y` / `raw_scroll_delta.y`，按步长增减后把 `smooth_scroll_delta.y` 清零，避免 `ScrollArea` 在内容渲染后读到并滚动页面）。
- `slider_u8`：悬停滚轮按 `step`（默认 1，透明度 10）调整草稿并立即返回提交；`minibar.rs` 字号 Slider（L156-163）同样处理。
- 数字输入：新增 `drag_value` 包装，用于 `general.rs` 时间（L190/195）、`todos.rs` 日期（L41-61）、`plugins.rs` 数字字段（L487-494）；悬停滚轮按 `speed`（整数步长）增减。
- 测试：headless 注入 `Event::MouseWheel`，断言控件值变化且 `ScrollArea` offset 不变。

### 2.10 任务栏图标（D17）

- 现状：托盘（`tray.rs` L583-593，exe 资源 id 1）、窗口（`main.rs` L242-244，`decode_icon(APP_ICON_ICO)`）、exe（`winres.rc`）均指向 `assets/icons/bubbletool.ico`，已一致。
- 本次仅实测核对；若需更换 logo，替换该 ico 即可（`assets/bubbletool.ico` 为无用副本，可清理，属额外动作需你确认）。

## 3. 配置字段变更

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `minibar.opacity_percent` | u8 | 100 | 文字整体不透明度，0–100 |
| `minibar.refresh_interval_secs` | u8 | 2 | 采样/重绘间隔，1–10 |
| `todos[].alert` | string enum | `reminder` | 提醒/警告/紧急/强烈 |
| `Notification.burst` | bool | false | 内存字段，不落盘；强制爆发 |

均使用 serde default 兼容旧配置。

## 4. 测试计划

- 回归：`cargo test` 全量；更新受影响的既有测试（控制台按文字定位、预览备注编辑、外观预览、i18n key 列表）。
- 新增：
  - 管理卡片跳转竞态回归（close + open_settings 同时置位）。
  - 集市分组顺序与组标题、分类兜底。
  - 官方包版本升级后播种刷新（已有 `newer_bundled_version_updates_an_installed_official_package` 扩展）。
  - `MiniBarSettings` 透明度/刷新间隔 clamp 与反序列化默认。
  - `metric_value` 内存提取百分比。
  - 外观三样例 rect 对齐/不溢出。
  - `TodoAlert` 迁移、通知级别与爆发映射、UI 编辑。
  - 滚轮调值与页面不滚动。
- 手动冒烟：控制台图标与设置跳转、F5、卡片布局、备注只读、管理卡片、集市分组、迷你条透明度/刷新、外观预览、待办类型与编辑、横排与滚轮。

## 5. 实施批次

1. 基础设施：滚轮 helper、`slider_row`、迷你条配置字段与动态采样间隔。
2. Nacos 控制台：图标化 + 设置入口 + F5 文案。
3. 监控预览：卡片布局/备注/折叠 + 管理卡片修复。
4. 插件与集市：官方包版本刷新 + 集市分组 + 索引模板。
5. 待办：模型/通知/UI。
6. 外观预览对齐 + 竖排改横排收尾。
7. 文档（ADR/GLOSSARY/plan）+ 全量测试 + 手动冒烟 + 构建便携包。

## 6. 文档更新

- 新增 ADR-0015：待办通知类型与鬼畜合并（强烈 = 紧急 + 强制爆发，per-todo，覆盖全局开关）。
- GLOSSARY：更新「严重级别」说明；新增「待办通知类型」「迷你条透明度」术语（如无必要可只更新「严重级别」）。
- `docs/plan.md`：同步迷你条透明度/刷新频率、待办类型、控制台设置入口等口径。
- `marketplace/README.md`：索引 `category` 字段说明。

## 7. 发布步骤（远程索引）

- 更新 `janycode/bubble-tool-marketplace` 的 `index.json`（补 `category`）并用 `scripts/sign-marketplace-index.ps1` + `bubble-sign.exe` 重新签名，提交 `index.json` 与 `index.json.sig`。需要签名私钥（GitHub Secret `MARKETPLACE_SIGNING_KEY`）。

## 8. 待确认

- 方案整体是否通过？
- 是否需要本次一并清理 `assets/bubbletool.ico` 无用副本（D17）？
- ADR-0015 是否按「强烈 = 紧急 + 强制爆发」记录？
