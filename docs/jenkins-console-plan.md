# Jenkins 控制台与快捷构建实施方案

状态：已实施（B1–B4 完成并发布，B5 待真机预演）

## 1. 背景与目标

监控预览目前只有 Nacos 具备应用内控制台：预览面板卡片标题行提供「打开控制台」入口，独立窗口内按服务卡片展示实例明细，右上角提供设置、刷新、打开网页三个按钮。Jenkins 插件当前只发布摘要卡（Job 数、构建中、失败、最近结果），没有明细，也没有写操作。

本次目标：

1. 为 Jenkins 增加与 Nacos 同构的控制台窗口，卡片展示内容与排序对齐开源项目 nacos-tray 的 Jenkins 卡片规则。
2. 控制台右上角提供同构三按钮（设置、刷新、打开网页），并在三按钮左侧提供快捷构建触发按钮，覆盖 test 与 main 两个环境。
3. 快捷触发走 Jenkins 既有参数化构建任务，支持构建中置灰、再次点击中止。

## 2. 已核实的外部事实

### 2.1 nacos-tray 的 Jenkins 卡片规则

依据 `janycode/nacos-tray` 的 `main.py`、`jenkins_monitor.py`、`config.py`、`docs/adr/0011-jenkins-card-view.md`：

| 维度 | 规则 |
| --- | --- |
| 结构 | 一个 Job 一张卡；状态点 + 名称 + 父文件夹路径副标题 + `#构建号 · 分支` + `开始 · 结束 · 用时` |
| 排序 | 按最近构建时间倒序；从未构建（时间戳 0）排最后；时间相同按名称升序 |
| 状态色 | 构建中橙、成功绿、失败红、未构建灰 |
| 分组 | 不分组、不置顶、无悬浮详情 |
| commit | 卡片不展示 commit |

### 2.2 bubble-tool 现状

1. 卡片协议是「服务 → 实例」（`services` / `instances`），无法表达构建列表；HTTP 层已支持 POST 与表单体。
2. Nacos 控制台是独立 deferred viewport 窗口，从预览面板卡片进入；生命周期方法齐全（`open` / `show` / `close` / `is_open` / `request_repaint` / `finish_action` / `finish_refresh`）。
3. QuickJS 的 `onAction` 链路已存在，Nacos 上下线即通过该链路完成写操作；`invoke_action` 目前把 `actionId` 作为字符串透传。
4. 插件调度 tick 为 100ms，`poll_now` 可让下一 tick 立即轮询。

## 3. 设计决策总表

| 编号 | 决策 | 结论 |
| --- | --- | --- |
| D1 | 控制台形态 | 独立窗口，与 Nacos 同构；预览面板仅提供入口与摘要卡，不内嵌明细 |
| D2 | 数据模型 | 卡片协议新增结构化字段 `builds`，与 `services` 并列 |
| D3 | 卡片维度 | 按 Job 展示（nacos-tray 口径）；名称取 Job 路径末段，副标题为父文件夹路径 |
| D4 | 服务名清单 | 单一清单（多行文本，一行一个服务名），test 与 main 共用 |
| D5 | 快捷按钮位置 | 标题栏三按钮左侧，按「测试」「生产」两段并排 |
| D6 | 触发确认 | test 直接触发；main 二次确认 |
| D7 | 在途反馈 | 触发后置灰；每 5 秒加速轮询；构建结束后恢复；置灰期间再次点击为中止 |
| D8 | 中止边界 | 已有构建号则调用 stop；仍在队列未开始则提示无法中止并保持置灰 |
| D9 | 触发开关 | 插件配置新增 `allowTrigger`，默认开启；关闭时快捷区整体禁用 |
| D10 | 多实例 | 仅主实例 `jenkins.monitor` 具备控制台与快捷触发；附加实例仅有摘要卡 |
| D11 | 外链 | 打开插件配置的 `server` 根地址；为空则不渲染外链按钮 |
| D12 | 版本与发布 | 插件版本提升至 `1.1.0`，按项目规则随版本提升执行集市发布 |

## 4. 详细设计

### 4.1 卡片模型扩展

`src/core/plugins/card.rs` 新增：

```rust
/// 构建明细（Jenkins 等构建类插件的结构化明细）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardBuild {
    /// Job 完整路径，用于唯一标识与排序兜底。
    pub job: String,
    /// 展示名，取 Job 路径末段。
    pub name: String,
    /// 父文件夹路径，作卡片副标题；顶层 Job 为空串。
    pub folder: String,
    #[serde(default)]
    pub number: u32,
    #[serde(default)]
    pub building: bool,
    /// 构建结果原始值：SUCCESS / FAILURE / ABORTED / UNSTABLE 等。
    #[serde(default)]
    pub result: String,
    #[serde(default)]
    pub branch: String,
    /// 触发参数中的项目名，用于快捷构建匹配。
    #[serde(default)]
    pub project: String,
    /// 构建开始时间（Unix 毫秒）。
    #[serde(default)]
    pub timestamp: i64,
    /// 构建耗时（毫秒）。
    #[serde(default)]
    pub duration: i64,
    #[serde(default)]
    pub url: String,
}
```

`StatusCard` 增加 `#[serde(default)] pub builds: Vec<CardBuild>`；`CardUpdate`（QuickJS 侧）同步增加 `builds`，`host.rs` 的 `set_card` 校验保持现状（`builds` 内部字段信任插件）。

共享模型 `SharedStatusCard` 增加 `builds: Vec<BuildCard>`，由 `runtime.rs::to_shared_card` 映射，字段与协议一一对应。

排序函数（`core/sources/status_card.rs`）：

```rust
/// 构建卡片排序：最近构建时间倒序；未构建（timestamp<=0）排最后；同时间按 job 升序。
pub fn order_builds_by_recency(builds: &mut [BuildCard])
```

### 4.2 Jenkins 插件改造

`plugins/official/jenkins.monitor/`：

1. `manifest.json`
   - `version`：`1.0.2` → `1.1.0`
   - `permissions.http.methods`：`["GET"]` → `["GET", "POST"]`
   - `config.fields` 追加两项：
     - `allowTrigger`（switch，默认 `true`，「允许快捷触发构建」，说明：关闭后控制台快捷按钮不可用；main 环境仍需二次确认）
     - `quickServices`（textarea，「快捷服务名」，一行一个，两个环境共用；留空则不显示快捷区）
2. `main.js`
   - 解析 `quickServices` 为去重有序数组（供宿主使用，实际列表由宿主读取配置后传入）。
   - `ctx.setCard` 增加 `builds`：对过滤后的每个 Job 输出一条，字段取 `parseBuild` 结果与 Job 路径拆分；按 `timestamp` 倒序、未构建最后排序，截断至 `MAX_CARD_BUILDS = 100` 条。
   - 新增导出 `onAction(ctx, actionId, config)`：
     - `actionId` 为 JSON 字符串，结构 `{ "op": "trigger", "project": "om", "branch": "test" }` 或 `{ "op": "stop", ... }`。
     - `trigger`：校验 `config.allowTrigger === true`；校验 `project` 非空、`branch ∈ {test, main}`；构造参数并 `POST {server}/job/server-builder-image/buildWithParameters`，表单字段：
       - `PROJECT` = 服务名
       - `BRANCH_NAME` = `test` / `main`
       - `TAG` = `main` 时 `yes`，否则 `no`
       - `DEPLOY_TEST` = `test` 时 `yes`，否则 `no`
       - `SERVER_HOST` = `10.10.0.215`
       - `CONTEXT_PATH` 不传
       - 请求头复用现有 Basic Auth。
       - 成功后写插件 KV：`pending[project:branch] = { at: Date.now(), number: 0 }`，供中止与恢复判定使用；发 `actionResult({ok:true})`，并可发一条 info 通知。
     - `stop`：读取 `pending[project:branch]`；`number > 0` 时 `POST {server}/job/server-builder-image/{number}/stop`，成功后清除记录并 `actionResult({ok:true})`；`number === 0` 时 `actionResult({ok:false, message:"构建尚未开始，无法中止"})`；无记录时同样回传失败。
     - 任何异常按 `actionResult({ok:false, message})` 回传，消息不得回显凭据。
3. `README.md`：更新权限说明（新增 POST）、新增两个配置项、补充触发与中止的行为基线。
4. 行为约束：触发与中止均属写操作，不在 `onPoll` 内自动执行；失败不自动重试。

### 4.3 Jenkins 控制台

新增 `src/ui/jenkins_console.rs`，结构对齐 `nacos_console.rs`：

- `pub enum JenkinsConsoleAction { Close, OpenUrl(String), Refresh, OpenSettings, Trigger(JenkinsQuickAction), Stop(JenkinsQuickAction) }`
- `pub struct JenkinsQuickAction { pub project: String, pub branch: String }`
- `pub struct JenkinsConsoleView<'a>`：快照、服务名列表、`allow_trigger`、`link`、`refreshing`、在途集合、当前动作执行态。
- `JenkinsConsole`：`open` / `show` / `close` / `is_open` / `request_repaint` / `finish_action` / `finish_refresh`；窗口标题「Jenkins 控制台」，最小宽度沿用设置窗口宽度、下限 560。
- 界面：
  - 标题行右侧自右向左依次：设置、刷新、外链（有 `link` 才渲染）、分隔线、快捷区。
  - 快捷区分两段：「测试」标签 + 服务按钮序列、「生产」标签 + 服务按钮序列；按钮文案为服务名。
  - 按钮状态：不在途为正常色；在途为置灰并显示「构建中」提示；在途再点击派发 `Stop`。
  - 主体：构建卡片网格（两列），单卡为 状态点 + 名称 + 父路径副标题 + `#构建号 · 分支` + `开始 · 结束 · 用时`；构建中为橙色且时间行显示「构建中」。
  - 空态：无 `builds` 时显示「暂无构建数据」。
  - F5 与刷新按钮派发 `Refresh`；Esc 关闭。
- 时间格式：开始时间用 `history::format_timestamp`（本地化），耗时沿用插件侧格式化或在宿主统一格式化。

图标：`ConsoleIcon` 新增 `Stop`（`\u{E71A}`）；触发按钮不加图标，仅文字，避免与状态语义混淆。

### 4.4 预览面板入口

`src/ui/preview.rs`：

- `PreviewAction` 增加 `OpenJenkinsConsole(String)`。
- 标题行「打开控制台」按钮的渲染条件由「仅 Nacos」改为「卡片 `link` 存在且 id 属于 Nacos 或 Jenkins」，按 id 派发对应动作。
- 面板高度估算无需变更（摘要卡结构不变）。

### 4.5 宿主接入

`src/app.rs`：

1. 新增字段 `jenkins_console: JenkinsConsole`。
2. `handle_preview_action` 处理 `OpenJenkinsConsole`：收起预览面板，按光标所在屏居中打开，参数与 Nacos 一致。
3. `update()` 中追加 Jenkins 控制台的 `show` 循环，处理六类动作：
   - `Refresh` → `quickjs.poll_now("jenkins.monitor")` + 重绘。
   - `OpenSettings` → 跳转「插件 → Jenkins 监控」。
   - `Trigger` → 记录在途基线、投递 `onAction`、置灰、启动 5 秒加速轮询；`main` 分支先弹二次确认。
   - `Stop` → 投递 `onAction(op=stop)`；成功回传后立即恢复按钮。
   - `OpenUrl` / `Close` 同 Nacos 语义。
4. 在途状态 `jenkins_inflight: BTreeMap<String, JenkinsInflight>`，键为 `project:branch`，值含 `baseline`（触发时该构建的最新号数）。
   - 触发时从当前快照读取该 `project:branch` 的 `number` 作为基线（无则为 0）。
   - 收到 `RuntimeEvent::Card`（Jenkins）时调和：若匹配构建 `number > baseline` 且 `building=false`，说明新构建已完成，移除在途；`building=true` 保留。
   - `ActionResult`（`ok=true` 且为中止）立即移除在途；失败则保留并提示。
5. 5 秒加速：仅在控制台打开且在途集合非空时，距上次加速轮询满 5 秒即 `poll_now` 并重绘；在途清空后停止加速，回到常规节奏。
6. 快捷区数据：从 `plugin_config("jenkins.monitor")` 读取 `quickServices` 与 `allowTrigger`，解析后传入视图。
7. `RuntimeEvent::Card` 命中 Jenkins 时唤醒控制台重绘（同 Nacos 分支）。

配置读取辅助（`core/plugins/config.rs`）：

```rust
pub const ALLOW_TRIGGER_FIELD: &str = "allowTrigger";
pub const QUICK_SERVICES_FIELD: &str = "quickServices";

/// 快捷触发开关；缺省与非布尔值都按开启处理。
pub fn allow_trigger(values: &BTreeMap<String, Value>) -> bool;

/// 解析快捷服务名：逐行 trim、去空、保序去重。
pub fn quick_services(text: &str) -> Vec<String>;
```

### 4.6 协议与领域文档

- `docs/plugin-protocol.md` §7 卡片模型增加 `builds`；§11 Jenkins 基线补充构建明细、触发与中止接口、并发与权限。
- `GLOSSARY.md` 新增术语：Jenkins 控制台、构建明细卡、快捷构建、在途构建、快捷服务清单。
- 新增 ADR `docs/adr/0027-jenkins-console-and-quick-trigger.md`，记录「独立窗口而非预览内嵌」「新增 `builds` 字段而非复用 `services`」「默认开启触发开关 + main 二次确认」「加速轮询按需启用」四项取舍。

## 5. 实施批次

| 批次 | 范围 | 交付物 | 验收 | 状态 |
| --- | --- | --- | --- | --- |
| B1 应用·数据模型 | `card.rs`、`status_card.rs`、`runtime.rs` | `builds` 字段与排序函数及单测 | `cargo test --all-targets` 通过 | 已完成 |
| B2 应用·控制台 | `jenkins_console.rs`、`icons.rs`、`i18n`、`preview.rs`、`app.rs`、`config.rs` | 控制台窗口、入口、在途与加速轮询 | 无头渲染测试 + 主二进制测试通过 | 已完成 |
| B3 插件 | `manifest.json`、`main.js`、`README.md` | 构建明细、触发、中止、配置项 | `official_jenkins_tests.rs` 全量通过 | 已完成 |
| B4 文档与发布 | `plugin-protocol.md`、`GLOSSARY.md`、ADR、集市 index 与签名 | 文档与 `1.1.0` 发布产物 | `check-marketplace-sync.ps1 -RequireAll` 通过 | 已完成 |
| B5 预演 | 真实 Jenkins 环境验证 | 预演结果清单回填本文件 | 见 §7 | 待真机预演 |

每个批次完成后跑 `cargo fmt --check`、`cargo clippy --bins --all-targets`（零告警）、`cargo test --all-targets`。
B1–B4 均已通过：`cargo fmt --check` 无差异、clippy 零告警、全量测试 1034 + 8 通过；
jenkins.monitor 1.1.0 已发布到集市（zip 14,816 字节，sha256 `946bba41…`，签名 `0a596bd5…`），
同步校验退出码 0。

## 6. 风险与边界

1. **CSRF crumb**：部分 Jenkins 开启 CSRF 保护后，`POST buildWithParameters` 可能返回 403 并要求 crumb。预演阶段先直连验证；若确需 crumb，再评估从 `/crumbIssuer/api/json` 获取并注入（本轮不预先实现）。
2. **中止边界**：触发到构建真正开始之间存在队列窗口，此时无构建号，中止会提示失败并保持置灰；这是已接受的边界。
3. **在途状态非持久**：在途集合存于内存，应用重启后丢失；重启后按钮恢复可用，但正在进行的构建不会被误判为在途（可接受）。
4. **构建明细上限**：卡片最多携带 100 条构建，超出按时间倒序截断；极老构建不再显示。
5. **快捷区密度**：服务名过多时标题行会拥挤。当前按原样平铺，若实际配置超过约 8 个服务，建议后续迭代改为第二行工具条；本轮不做。
6. **权限扩大**：新增 POST 属写权限扩大，依赖 `allowTrigger` 开关与 main 二次确认双重约束，与既有 Nacos 写操作口径一致。

## 7. 测试用例清单

### 7.1 旧场景回归

| 编号 | 场景 | 步骤 | 预期 |
| --- | --- | --- | --- |
| R1 | 预览面板既有卡片 | 打开预览面板 | Nacos/性能/电量/Jenkins 摘要卡排序与可见性不变 |
| R2 | Nacos 控制台 | 打开 Nacos 控制台 | 服务卡片、备注名、上下线、三按钮行为不变 |
| R3 | Jenkins 摘要卡 | 查看 Jenkins 卡片 | Job 数、构建中、失败、最近结果不变 |
| R4 | Jenkins 通知 | 触发一次构建 | 开始/结束气泡与 commit 展示不变 |
| R5 | 迷你条 Jenkins 项 | 查看迷你条 | 取值与颜色不变 |

### 7.2 新场景

| 编号 | 场景 | 步骤 | 预期 |
| --- | --- | --- | --- |
| N1 | 控制台入口 | 预览面板点击 Jenkins 卡片「打开控制台」 | 打开独立窗口，宽度与设置窗口一致 |
| N2 | 构建卡片内容 | 查看控制台 | 名称、父路径、`#号 · 分支`、`开始 · 结束 · 用时` 齐备 |
| N3 | 排序 | 多 Job 混合 | 按最近构建时间倒序，未构建最后，同时间按名称升序 |
| N4 | 状态色 | 成功/失败/构建中/未构建各一 | 绿/红/橙/灰 |
| N5 | 三按钮 | 点击设置/刷新/外链 | 分别跳转配置页、立即轮询、打开 server 根地址 |
| N6 | test 触发 | 点击 test 服务按钮 | 立即置灰并发起 `buildWithParameters`，参数符合 §4.2 |
| N7 | main 触发 | 点击 main 服务按钮 | 先二次确认，确认后触发且 TAG=yes、DEPLOY_TEST=no |
| N8 | 置灰恢复 | 等待构建结束 | 5 秒内按钮恢复原色 |
| N9 | 中止 | 置灰期间再次点击 | 调用 `stop`，成功后恢复；队列中则提示失败并保持置灰 |
| N10 | 开关关闭 | `allowTrigger=false` | 快捷区整体禁用并提示 |
| N11 | 清单为空 | `quickServices` 留空 | 不渲染快捷区 |
| N12 | 附加实例 | 安装第二个 Jenkins 实例 | 无控制台入口，仅摘要卡 |
| N13 | 快捷清单解析 | 输入空行、重复行、首尾空格 | 去空、保序去重 |

### 7.3 预演结果清单（实施后回填）

| 编号 | 预演动作 | 结果 | 是否符合预期 |
| --- | --- | --- | --- |
| P1 | 真实 Jenkins 触发 test 构建 | 待真机预演（离线单测已覆盖表单字段、开关与分支校验） | 待填 |
| P2 | 真实 Jenkins 触发 main 构建（含确认） | 待真机预演（离线单测已覆盖确认链路与表单差异） | 待填 |
| P3 | 构建中点击中止 | 待真机预演（离线单测已覆盖 stop 端点、pending 清除与队列窗口提示） | 待填 |
| P4 | 构建自然结束后按钮恢复时效 | 待真机预演（在途调和逻辑已由卡片排序与在途移除单测覆盖） | 待填 |
| P5 | CSRF 兼容性（是否需要 crumb） | 待真机预演 | 待填 |
| P6 | 控制台长时间开启的轮询压力 | 待真机预演 | 待填 |

离线已覆盖：`official_jenkins_tests.rs` 28 条（含触发表单与 Auth、开关拒绝、非法分支、
中止无记录与成功清除、构建明细排序与未构建最后），`ui::jenkins_console` 无头渲染 2 条，
数据模型与排序单测全量通过。

## 8. 不做什么

1. 不在预览面板内嵌构建明细，保持「摘要卡 + 入口」分层。
2. 不为队列中的构建做取消（仅覆盖已开始的构建）。
3. 不引入文件夹分组、置顶、悬浮详情（与 nacos-tray 的 ADR 0011 保持一致）。
4. 不在本轮为快捷区做溢出折叠或第二行工具条。

## 9. 附带修复：睡眠与锁屏唤醒后按键提示不弹（已修复）

状态：根因已用日志实证锁定，F1 已实施并通过全量回归；真机过夜验证待用户执行。
本节与 Jenkins 控制台功能无关，是排查用户反馈的既有缺陷，独立于第 3 至 7 节的设计决策。

### 9.1 现象

1. 电脑不关机，锁屏后息屏，过夜。
2. 次日上班打开电脑、解锁后，气泡不再弹出。
3. 点击设置页「发送测试通知」时气泡正常。
4. 退出软件并重新启动后恢复正常。

### 9.2 实证证据

数据来源：

| 来源 | 路径 | 说明 |
| --- | --- | --- |
| 应用日志 | `%APPDATA%\BubbleTool\logs\bubble-tool.log.2026-12-09`、`2026-12-10` | 按 UTC 午夜滚动，时间戳为 UTC，需加 8 小时换算为北京时间 |
| 通知历史 | `%APPDATA%\BubbleTool\history.jsonl` | 最近 200 条，含 `delivery` 结果（bubble 或 suppressed） |

关键时间线（北京时间）：

| 时间 | 事件 |
| --- | --- |
| 12-09 21:34 | 最后一条白天通知 |
| 12-10 03:06 至 03:08 | 两条 Nacos 上下线通知 |
| 12-10 08:10 | 全局键盘钩子重建两次（解锁或唤醒） |
| 12-10 08:36 | Jenkins 连接超时 |
| 12-10 09:05 | 键盘钩子连续重建 3 次 |
| 12-10 09:20 | Jenkins 连接失败（os error 10060） |
| 12-10 09:28 至 10:08 | 5 条通知，历史记录全部为 `delivery=bubble` |
| 12-10 09:41 | Nacos 登录成功（token TTL 18000 秒） |
| 12-10 10:15 | 设置页测试通知，`delivery=bubble` |
| 12-10 10:17:48 | 退出应用，10:18:03 重启 |

关键数据：

1. 重启前的全部通知 `delivery=bubble`，无 `suppressed`、无 `system`。
2. 全周期无「气泡已满」「气泡窗口创建超时」「气泡渲染失败」日志。
3. 历史 200 条中 bubble 180 条、suppressed 20 条；suppressed 原因只有 `cooldown`
   与 `fullscreen`，没有 `lockscreen`。
4. 故障窗口（北京 12-10 08:10 解锁至 10:18 重启）内钩子心跳 events 从 11711 增至 14115 以上，
   按键提示命中 0 次；12-09 全天命中 370 条，且 12-10 的 8 次命中全部出现在 10:18:44 重启之后。
5. 每次气泡上屏都伴随 `Cannot create transparent window: the GL config does not support it`。
   该日志来自 eframe，只表示 GL config 不支持透明，窗口仍会创建（见 eframe 0.31.1
   `native/glow_integration.rs`），并非创建失败。

### 9.3 已排除项

| 排除项 | 依据 |
| --- | --- |
| 免打扰静默 | 历史无 `SuppressedDnd { reason: LockScreen }`；测试通知为提醒级，若 `locked` 卡住会被静默，与「测试正常」矛盾 |
| 策略引擎或气泡容量 | 无「气泡已满」「创建超时」日志；历史记录全部为 bubble |
| 插件线程死亡 | 解锁后 Jenkins 与 Nacos 请求持续，09:28 起通知正常上屏 |
| 透明窗口创建失败 | 该报错每次必现，但窗口仍创建且通知照常上屏，属长期噪声而非本次故障 |
| 气泡渲染总体失效 | 测试通知与 5 条自动通知均成功上屏 |

### 9.4 根因结论

经用户确认现象为「按键提示不弹，插件通知正常」，结合日志可给出确定结论。

1. 确定：故障在键盘钩子规则引擎，不在通知链路。故障窗口内钩子回调计数持续增长
   （系统仍在投递按键），但按键提示零命中；同期插件通知与测试通知全部 `delivery=bubble`。
2. 确定：直接诱因是钩子重建未清空瞬态按键状态。`Runtime::install()` 挂载成功后
   只同步 Caps Lock，不清 `KeyHintMachine` 的 `pressed` 与 `modifiers`。
   睡眠或锁屏期间按键的 `WM_KEYUP` 可能丢失：残留的非修饰键会让 `pressed.insert()`
   返回 false，后续同键被当作自动重复吞掉；残留的修饰键会让 `Chord` 精确匹配失败。
3. 确定：这解释了「重启即恢复」。进程重启时 `KeyHintMachine` 重建、状态归零，
   而钩子重建（唤醒、会话切换）复用同一实例，状态残留会跨越重建持续存在。
4. 待排除的竞争假设：事件带 `LLKHF_INJECTED` 被过滤。release 构建下 `allow_injected=false`
   属设计意图，且该假设无法解释「重启即恢复」的必然性，故列为次要；
   若真机验证仍复现，再补注入事件计数做判定（见 F6）。
5. 已实施防御：针对气泡 viewport 唤醒后停摆与僵尸气泡，F2 每帧主动唤醒所有活动气泡，
   F3 回收首帧未绘制且超时、以及超过硬上限仍未结束的气泡。

### 9.5 修复方案

按根因分层对应，均为低风险防御性改动。F1 至 F6 已全部实施并通过全量回归；
真机过夜验证待用户执行。

1. F1 钩子重建清空瞬态按键状态（已实施）。`KeyHintMachine::reset_transient()`
   清空 `pressed` 与 `modifiers`，保留 `caps_lock_on`、`insert_on` 与 `last_fired`；
   `Runtime::install()` 在 `SetWindowsHookExW` 成功后、`set_caps_lock` 之前调用。
   配套单测两条：`reset_transient_clears_stuck_keys_after_lost_keyup`、
   `reset_transient_clears_stuck_modifiers_after_lost_keyup`。
2. F2 气泡 viewport 保活（已实施）。`BubbleManager::update` 每帧对所有活动气泡
   与爆发气泡调用 `ctx.request_repaint_of`，不再只依赖 `repaint` 或 `reflow` 变化。
3. F3 僵尸气泡回收（已实施）。新增纯函数 `should_reclaim` 与硬上限常量
   `ZOMBIE_HARD_LIMIT = 120s`：超过硬上限即回收；未超硬限时，仅当
   `revealed && attached` 才视为健康，否则按 `ATTACH_FALLBACK_DELAY` 回收并回退。
   回收区分「首帧未绘制超时」与「硬上限」两种日志。
4. F4 唤醒与解锁主动自愈（已实施）。`keyboard.rs` 处理 `WM_POWERBROADCAST` 与
   `WM_WTSSESSION_CHANGE` 时，除重建钩子外调用宿主注入的 `wake`（根窗口重绘加
   `WM_PAINT` 催帧），配合 F2 让气泡 viewport 恢复重绘。
5. F5 网络恢复后主动补拉（已实施）。`PluginSlot` 在 `PollFinished` 中判断
   `recovered = failures > 0`，恢复时 `delay` 取 0，下一 tick 立即补拉。
   既有退避测试断言同步更新为 0。
6. F6 可观测性（已实施）。气泡回收与回退日志统一 `target: "bubble"`；
   通知策略处理 `target: "notify"`；QuickJS 轮询与失败 `target: "quickjs"`。
   可用 `RUST_LOG=info,<target>=debug` 过滤定位。

### 9.6 测试用例清单

旧场景回归：

| 编号 | 场景 | 步骤 | 预期结果 |
| --- | --- | --- | --- |
| R1 | 设置页测试通知 | 打开设置，发送测试通知 | 气泡正常上屏 |
| R2 | 插件后台通知 | 隐藏窗口，等待 Jenkins 或 Nacos 事件 | 气泡正常上屏 |
| R3 | 按键提示 | 隐藏窗口，按 Ctrl+C、Ctrl+S、Caps Lock、Insert | 各自命中并上屏 |
| R4 | 同源合并与队列 | 短时间重复触发同源通知 | 行为与既有策略一致 |
| R5 | 气泡容量 | 制造超过容量的通知 | 超出部分退回队列，日志不变 |
| R6 | 系统通知回退 | 触发回退路径 | 行为与既有实现一致 |

新场景：

| 编号 | 场景 | 步骤 | 预期结果 |
| --- | --- | --- | --- |
| N1 | 睡眠唤醒后按键提示 | 隐藏窗口，睡眠 10 分钟后唤醒 | 按键提示立即恢复 |
| N2 | 锁屏解锁后按键提示 | 锁屏再解锁 | 按键提示立即恢复 |
| N3 | 唤醒后隐藏窗口插件通知 | 隐藏窗口，睡眠唤醒后等待插件事件 | 气泡正常上屏 |
| N4 | 未 revealed 气泡回收 | 构造首帧未绘制的气泡 | 超时后回收并回退系统通知 |
| N5 | 僵尸气泡回收 | 构造长期不 finished 的气泡 | 硬上限后强制回收，容量释放 |
| N6 | 网络恢复补拉 | 断开网络后恢复 | 插件立即补拉，空窗明显缩短 |
| N7 | 长挂起后气泡保活 | 隐藏窗口静置 30 分钟 | 新通知仍正常上屏 |

### 9.7 预演结果清单（实施后回填）

| 编号 | 预演动作 | 结果 | 是否符合预期 |
| --- | --- | --- | --- |
| P1 | 睡眠唤醒后按键提示 | 待真机过夜验证 | 待填 |
| P2 | 锁屏解锁后按键提示 | 待真机锁屏解锁验证 | 待填 |
| P3 | 过夜场景完整复现 | 待真机过夜验证 | 待填 |
| P4 | 僵尸气泡回收 | F3 已实施，`should_reclaim` 单测覆盖超时与硬上限 | 符合预期 |
| P5 | 网络恢复补拉时效 | F5 已实施，退避恢复测试断言 delay 为 0 | 符合预期 |
| P6 | 全量回归（cargo test、fmt、clippy） | fmt 无差异；clippy 零告警；test 全量 1033 通过（1017+8+8） | 符合预期 |

## 10. 附带修复：Nacos 写操作后 30 秒轮询补弹一次上线

状态：根因已用通知历史与日志实证锁定，修复方案待确认后实施。

### 10.1 现象

在监控预览中对某 Nacos 实例先下线再上线，两个操作气泡均正常弹出；
但到下一个 30 秒轮询点，同一实例又弹出一次「上线」通知。

### 10.2 实证证据

数据来源：`%APPDATA%\BubbleTool\history.jsonl`、`%APPDATA%\BubbleTool\logs\bubble-tool.log.2026-12-10`。

同一实例 `om 本机 192.168.33.180:8500` 的记录：

| 时间（北京） | 通知 | 说明 |
| --- | --- | --- |
| 10:18:14 | om 本机 下线 | 写操作成功气泡 |
| 10:18:20 | om 本机 上线 | 写操作成功气泡，距下线 6 秒 |
| 10:18:50 | om 本机 上线 | 距上次上线整 30 秒，为轮询补弹 |

日志对应：10:18:19.602 提交上线、10:18:20.098 写成功、10:18:50.168 气泡上屏。
同文件内 `edi 庞 192.168.33.107:7900` 多次呈现同一模式：
每次「上线」之后约 30 秒再出现一条「上线」；「下线」操作之后从不补弹。

### 10.3 根因结论

1. 确定：写操作成功气泡由 `reportWriteSuccess` 立即发出，与轮询无关。
2. 确定：补弹由边沿检测产生。`refreshAfterWrite` 调用 `pollOnce` 时设置
   `skipChangeDetectionOnce=true` 跳过告警，但 `pollOnce` 末尾仍执行
   `prev = collected.next`，把当次采集结果写为基线。
3. 确定：上线操作只改 Nacos 的 `enabled`，实例 `healthy` 要等下一次心跳才恢复。
   写后约 0.1 秒的刷新必然采到 `enabled=true、healthy=false`；
   而 `online = enabled !== false && healthy !== false`，因此当次 `online=false`。
   基线被污染为离线，30 秒后 `healthy` 恢复，轮询检测到 false→true，补弹上线。
4. 解释力：下线操作只改 `enabled`，写后刷新采到 `online=false` 与真实一致，
   故从不补弹；只有上线操作会因 `healthy` 延迟污染基线。

### 10.4 修复方案

1. F7 写操作意图对齐基线（推荐）。`pollOnce` 增加可选参数 `writeIntent`
   （含 service、ip、port、enable）；在 `prev = collected.next` 之前，
   将该实例的 `online` 与 `healthy` 强制为操作目标值，使基线反映操作意图而非中间态。
   卡片仍按真实采集结果显示，不误导用户。
   `refreshAfterWrite` 传入本次请求；刷新失败时同样把意图写入 storage 与内存基线，
   避免失败路径留下旧基线。
2. F8 补弹抑制窗口（可选，冗余防御）。记录最近一次写操作的实例与时刻，
   若 60 秒内该实例的状态变化与操作意图一致，则抑制该边沿告警。
   F7 实施后 F8 可不再实施。

### 10.5 测试用例清单

旧场景回归：

| 编号 | 场景 | 步骤 | 预期结果 |
| --- | --- | --- | --- |
| R1 | 上线操作 | 对实例点击上线 | 立即弹出上线气泡，30 秒轮询不再补弹 |
| R2 | 下线操作 | 对实例点击下线 | 立即弹出下线气泡，30 秒轮询不再补弹 |
| R3 | 连续上下线 | 6 秒内下线再上线 | 仅两条操作气泡，无轮询补弹 |

新场景：

| 编号 | 场景 | 步骤 | 预期结果 |
| --- | --- | --- | --- |
| N1 | 上线后健康延迟 | 写上线后立即刷新采到 healthy=false | 基线记为在线，后续不补弹 |
| N2 | 写后刷新失败 | 写操作成功后模拟刷新抛错 | 基线仍按意图对齐，后续不补弹 |
| N3 | 真实上线 | 未操作，实例自行上线 | 仍按边沿告警正常提示 |

### 10.6 预演结果清单（实施后回填）

| 编号 | 预演动作 | 结果 | 是否符合预期 |
| --- | --- | --- | --- |
| P1 | 上线后等待 30 秒轮询 | 待填 | 待填 |
| P2 | 下线后等待 30 秒轮询 | 待填 | 待填 |
| P3 | 连续上下线 | 待填 | 待填 |
