# 插件分组重构、多实例与窗口/Nacos 体验修复 实施方案

> 状态：已实施（除需真机冒烟的新增 AI 包接口外，自动化测试全绿）
> 日期：2026-12-04
> 依据：grilling 三轮已确认决策 + 本地代码现状
> 术语：见 `GLOSSARY.md`「插件分类 / 天气变化类别 / 插件图标 / 插件实例」

## 1. 已确认决策

| # | 决策 |
| --- | --- |
| 1 | 分类重命名与顺序：`weather`（天气）→ `ai-balance`（AI 余量）→ `middleware`（中间件）→ `other`；展示顺序 系统 → 天气 → AI 余量 → 中间件 → 其他 |
| 2 | AI 余量最终集合：DeepSeek、GLM、WorkBuddy、OpenRouter、Codex、Claude、豆包；下架 Moonshot、硅基流动、OpenAI |
| 3 | 同一插件支持多实例（多账号），通用实例化 |
| 4 | 默认轮询：天气 600s，AI 余量 60s |
| 5 | 仅「余量不足」阈值告警改为 `critical`（紧急、常驻）；失败/恢复级别不变 |
| 6 | 移除两个自动定位天气包，只留手动城市包；城市必填 |
| 7 | 分组说明只在设置页与集市展示；预览面板只显示分组名+图标 |
| 8 | 设置窗口默认宽 1080、宽度固定不可拖、可最大化；控制台类弹窗同样固定 1080 宽 |
| 9 | Nacos 写结果改为宿主气泡 toast（移除被遮挡的内联结果行） |
| 10 | 写操作联动：乐观更新共享卡片 + 立即 `poll_now` 纠正 |
| 11 | 置顶图标：未置顶用当前色，已置顶用橙色 `palette.warning` |
| 12 | 移除 Nacos 控制台 IP 行的整行点击备注编辑（保留「备注」按钮），并压缩行高/间距 |
| 13 | 设置界面任何设置项不得被遮挡 |
| 14 | 设置页「预览卡片」更名为「托盘监控预览」 |
| 15 | 所有插件都可配置「托盘监控预览」默认展开/折叠（复用 `cardExpanded`） |

## 2. 分类与展示

- `PluginCategory` 枚举值调整：`Weather / AiBalance / Middleware / Other`（`component` 值废弃；官方包与文档同步）。`rank()` 改为 天气=1、AI 余量=2、中间件=3、其他=4；系统（性能/电量）固定 0。
- 分类说明文案（设置页、集市分组标题下小字）：
  - 天气：`都必须添加城市才能生效，轮询间隔默认 10 分钟`
  - AI 余量：`相同模型可添加多个，余量告警使用紧急气泡，轮询间隔默认 1 分钟`
  - 中间件：`服务与构建监控，按需启用`
- 预览面板：分组标题仅 图标 + 名称，顺序同上，空组不显示。
- 设置页与集市：分组标题 + 图标 + 名称 + 说明小字。
- 更名：设置导航与页面标题「预览卡片」→「托盘监控预览」（`settings.tab.preview_cards`、`settings.preview_cards`、hint 文案）；预览面板自身标题仍为「监控预览」。
- 通用展开配置：宿主为**所有插件**的配置表单注入 `cardExpanded`（switch，默认关，标签「托盘监控预览默认展开」）；manifest 未声明也生效（在内存中并入 schema，参与校验与保存，写入插件 config）；多实例下每个实例独立。预览初始化时按该实例配置的 `cardExpanded` 决定明细卡默认展开。Nacos 现有 `cardExpanded` 语义保持不变。
- 生效范围：所有卡片。明细卡（`services` 非空）展开显示服务/实例明细；摘要卡展开显示该来源**最近 5 条通知**（相对时间 + 级别 + 标题，无则「暂无通知」），数据取自通知历史（按来源，多实例带实例后缀）。折叠态：摘要卡显示现有指标行，明细卡显示摘要 + 展开提示。

## 3. 插件实例（多实例）

- 实例标识：`插件id#序号`（如 `ai.deepseek-balance#1`）；`installed.json` 主键由 `id` 改为实例 id，每条含 `plugin_id / index / name / enabled / version / installed_at`。
- 每个实例独立：`config.json`、`state.json`、启停、卡片与通知 source（`plugin_id#index`）。
- 设置页：插件卡片「添加实例」按钮 → 命名（默认「插件名 #N」）；实例可单独启停、配置、删除实例；卡片显示实例名。
- 迁移：存量已安装记录迁移为 `#1`，配置与状态不变；旧目录 `<plugins>/<id>` 迁移为 `<plugins>/<id>/<index>`（或维持现布局 + 实例清单，二选一在实施中定，优先不移动用户文件）。
- 更新：官方包更新按整包下发到所有实例（各自配置/状态保留）；卸载按实例。
- 天气互斥改为「天气组同一时刻仅 1 个启用实例」（启用新实例自动停用同组其他实例）。
- 影响面：`install.rs`、`seed.rs`、`plugins/runtime.rs`、`quickjs/manager.rs`、`marketplace/*`、`preview.rs`、`minibar.rs`、通知 source/历史、`StatusCardStore`、i18n、测试。

## 4. AI 余量包

- 保留并改造：`ai.deepseek-balance`、`ai.openrouter-usage`。
- 新增 4 个（Claude 暂缓，见 §11）：`ai.glm-quota`、`ai.workbuddy-quota`、`ai.codex-usage`、`ai.doubao-quota`。
- 下架：删除 `ai.moonshot-balance`、`ai.siliconflow-balance`、`ai.openai-usage` 目录（已装用户保留可用，不主动卸载）。
- 全部 interval=60；阈值触发器 `severity: critical`。
- 接口与认证（声明式 HTTP，Key/Token/Cookie 走 DPAPI）：
  - GLM：`GET https://open.bigmodel.cn/api/monitor/usage/quota/limit`，`Authorization: <裸 Key>`，取 `data.limits[]`。
  - Codex：`GET https://chatgpt.com/backend-api/wham/usage`，`Authorization: Bearer <token>` + `ChatGPT-Account-Id: <账号ID>`，取 `rate_limit.primary_window.used_percent`。
  - 豆包：`POST https://www.doubao.com/alice/commerce/sale/subscription/quota/summary/`，`Cookie: sessionid=<password>`，body `{"product_line":"membership"}`。
  - WorkBuddy：`POST https://www.codebuddy.cn/billing/meter/get-user-resource-summary`，`Authorization: Bearer <accessToken>` + `X-User-Id: <uid>`。
- 多实例：同模型多账号各持 Key/阈值，告警互不影响。

## 5. 天气包

- 保留 `official.weather-open-meteo`、`official.weather-qweather`（手动城市，city 必填）；删除两个 `*-auto` 包。
- interval 900 → 600。
- 天气变化类别 `alertTypes` 多选与互斥逻辑保留（多实例后按实例独立）。

## 6. 窗口尺寸

- 设置窗口：默认 `1080 × 720`；宽度固定（min=max=1080，工作区不足时取工作区宽）；高度可拖（min 480、max 工作区高）；可最大化。
- 控制台类弹窗口（Nacos 及未来同类）：宽度固定 1080（工作区不足时收窄），可最大化；默认高度沿用现值。
- 预览面板（400）、迷你条、气泡不受影响。
- 设置项不被遮挡：所有设置页已有 `ScrollArea`；新增无头测试遍历全部设置页在 1080×480 / 1080×720 下渲染，断言无控件被裁切、页面可滚动到底。

## 7. Nacos 控制台体验

- 结果反馈：写成功/失败改为宿主气泡（成功 immediate 跳过合并与冷却；失败警告）；删除 `nacos_console.rs:180` 与 `preview.rs:1287` 的内联结果行；保留「操作中…」。
- 联动：`write_nacos_instance` 成功后（1）乐观更新该实例 `online/healthy` 并 upsert 共享卡片，（2）立即 `poll_now` 该插件；轮询结果以服务端为准，若失败回滚乐观值并提示。控制台与预览读同一 store，故两处同步；迷你条同步。
- 置顶图标：未置顶 `palette.text_secondary`，已置顶 `palette.warning`。
- IP 行：删除整行 `interact(click)` 进备注编辑（保留「备注」按钮）；行 `inner_margin` 与图标按钮尺寸压缩，行间距归零，保证两列不溢出。

## 8. 文档

- 新增 ADR-0012 插件实例；ADR-0013 窗口尺寸策略；ADR-0014 AI 提供商集合与轮询/级别基线。
- 修订 ADR-0009（分类命名/顺序）、ADR-0010（互斥粒度=实例）。
- GLOSSARY 已更新；补「分类说明」如需要。
- `plugin-protocol.md`（实例 model/多实例索引）、天气与 AI 包 README、`plan.md` 同步。

## 9. 测试

- 实例：安装/迁移/多实例独立启停与配置/删除实例/更新整包/通知与卡片 source 带实例。
- 互斥：天气组多实例仅 1 个启用。
- AI：4 个新包夹具（假 HTTP）覆盖认证头、字段捕获、阈值 critical、60s 间隔；下架包不再播种。
- 天气：600s、城市必填。
- 窗口：1080 默认/宽度固定/可最大化（手动验证 + viewport 单测）。
- 无遮挡：全部设置页 1080×480/720 渲染测试。
- Nacos：toast 成功/失败；写后乐观+轮询联动；置顶配色；IP 行不再整行可击。

## 10. 实施顺序

1. 多实例基础设施（install/registry/runtime/quickjs/marketplace/通知 source）+ 迁移 + 测试。
2. 分类重命名/顺序 + 分类说明 + 预览分组名。
3. AI 包新增/改造/下架 + 天气包改造。
4. 窗口尺寸与设置页无遮挡测试。
5. Nacos 修复（toast、联动、置顶、IP 行）。
6. 文档（ADR/协议/README/plan）。
7. `cargo test` 全量 + 手动冒烟。

## 11. 待你确认

已确认：Claude 暂缓（AI 最终 6 家）；天气组同时仅 1 个启用实例；设置窗口高度可拖（min 480）；小屏按工作区宽降级。

无（全部确认）。摘要卡展开内容按 (c)：显示该来源最近 5 条通知。
