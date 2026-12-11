# Jenkins 快捷构建支持前端项目（方案草案）

状态：已实现（插件 1.3.0 / 应用 0.2.8）

## 一、背景与目标

当前 Jenkins 快捷构建只覆盖后端：插件固定向 `job/server-builder-image` 发参数化构建，宿主在途键为 `项目:分支`。

本次要让 Jenkins 控制台与监控预览卡片的快捷区同时支持前端项目，前端与后端分组并列，前端同样区分测试与生产两个环境，交互与后端完全一致（触发、在途再点中止、生产行内二次确认、`allowTrigger` 总开关）。

## 二、现状（已核对代码）

| 事实 | 位置 |
| --- | --- |
| 后端触发固定 `job/server-builder-image/buildWithParameters`，参数 PROJECT / BRANCH_NAME / TAG / DEPLOY_TEST / SERVER_HOST | `plugins/official/jenkins.monitor/main.js:1114` |
| 中止依赖插件内 `pending`（键 `项目:分支`，存 number 与 queue），排队期 `queue/cancelItem`，已开始 `/stop`，失败回查队列 | `main.js:1169` |
| 宿主在途键 `项目:分支`，无前后端区分 | `src/ui/jenkins_console.rs:41` |
| 宿主按卡片构建中“号数超过基线且已完成”结束在途 | `src/app.rs:1914` |
| 快捷服务名仅 `quickServices` 一个字段，测试与生产共用 | `plugins/official/jenkins.monitor/manifest.json` |
| 快捷区三行：标题行 + 测试行 + 生产行（后端标题词条 `jenkins_console.quick_group` = 后端） | `src/ui/preview.rs`、`src/ui/jenkins_console.rs`、`src/i18n/mod.rs:867` |
| 插件递归发现全部 job（受 `jobsFilter` 过滤），构建明细与气泡提醒均来自这些 job | `main.js:430` |

## 三、决策汇总（已经用户确认）

| 编号 | 决策 |
| --- | --- |
| Q1 | 新增配置字段 `quickWebServices`（label“前端快捷服务名”，textarea，一行一个，留空则不渲染前端快捷区） |
| Q2 | 前端组与后端组上下排列，每组保持三行（标题行 + 测试行 + 生产行） |
| Q3 | 快捷动作加类型标识 `kind`（backend / frontend），在途键与插件 pending 键加前缀区分 |
| Q4 | 触发统一用 `buildWithParameters`；前端测试与前端生产走不同 job 与不同参数 |
| Q5 | 前端测试参数：`BRANCH_NAME=test`、`SERVER_HOST=http://10.10.0.215`、`MAIL=`（空字符串） |
| Q6 | 前端生产参数：仅 `PROJECT_NAME=<服务名>` |
| Q7 | 前端生产中止：排队期按队列参数匹配 `PROJECT_NAME` 取消；已开始回查 client-prod 构建参数匹配后 `/stop` 最新一个；匹配不到则提示失败，不误伤其他项目 |
| Q8 | 前端测试中止：与后端同构（nextBuildNumber 基线 + 队列回查兜底），仅 job 路径不同 |
| Q9 | 交互全部沿用：`allowTrigger` 总开关、生产行内二次确认、在途“构建中”再点为中止、气泡提醒沿用插件既有逻辑 |
| Q10 | 后端组在上，前端组在下 |
| Q11 | 预览卡片折叠态两组都可见，高度估算计入 |
| Q12 | 前端生产在途结束用近似判定：按 client-prod 最新构建判定，任一前端生产构建完成即结束全部前端生产在途（实施偏差见 §7.2：实际按 `PROJECT_NAME` 精确匹配，已消除该近似） |
| Q13 | 兼容：插件侧 `kind` 缺省按 backend；宿主侧仅当插件版本不低于 1.3.0 才渲染前端快捷区 |

## 四、配置设计

`manifest.json` 在 `quickServices` 之后新增字段：

| key | label | 类型 | 说明 |
| --- | --- | --- | --- |
| `quickWebServices` | 前端快捷服务名 | textarea | 一行一个；留空则不显示前端快捷区 |

插件 `readSettings` 增加 `quickWebServices` 解析，复用 `parseQuickServices`（trim、去空、保序去重）。

i18n 新增词条 `jenkins_console.quick_group_web` = 前端；`quick_test` / `quick_main` / `building` / `confirm_inline` 等复用。

## 五、协议设计

### 5.1 动作请求（宿主 → 插件 onAction）

```json
{ "op": "trigger", "kind": "backend", "project": "om", "branch": "test" }
{ "op": "trigger", "kind": "frontend", "project": "om-web", "branch": "test" }
{ "op": "trigger", "kind": "frontend", "project": "om-web", "branch": "main" }
{ "op": "stop",   "kind": "frontend", "project": "om-web", "branch": "main" }
```

- `kind` 缺省或为其他值时按 `backend` 处理（兼容旧宿主）。
- `op=trigger` 且 `allowTrigger !== true` 时拒绝，沿用现有文案。

### 5.2 插件 pending 存储

键改为 `kind:project:branch`，值扩展为：

```json
{ "at": 0, "number": 0, "queue": 0, "project": "om-web", "kind": "frontend" }
```

- `project` 为宿主传入的服务名，供前端生产过程按 `PROJECT_NAME` 匹配。
- 旧键（无 kind 前缀）不再被读取，不主动迁移也不清理，无行为影响。

## 六、插件改动

### 6.1 触发

按 `kind` 与 `branch` 分三条路径，均先取 crumb 与会话 cookie：

| 路径 | 端点 | 参数 |
| --- | --- | --- |
| backend（原有） | `job/server-builder-image/buildWithParameters` | PROJECT、BRANCH_NAME、TAG、DEPLOY_TEST、SERVER_HOST |
| frontend + test | `job/<project>/buildWithParameters` | BRANCH_NAME=test、SERVER_HOST=http://10.10.0.215、MAIL= |
| frontend + main | `view/prod/job/client-prod/buildWithParameters` | PROJECT_NAME=<project> |

三条路径均：触发成功读一次对应 job 的 `nextBuildNumber` 作为基线，记录 `Location` 的队列项 id，写 pending，发既有气泡与 `actionResult`。读号失败保持 0 并记 warn。

### 6.2 中止

| 路径 | 定位方式 |
| --- | --- |
| backend（原有） | 原逻辑不变 |
| frontend + test | 排队期用记录的 queue id 取消；已开始用 `/job/<project>/<number>/stop`；失败回查队列（task url 含 `job/<project>` 且 params 含 `BRANCH_NAME=test`） |
| frontend + main | 排队期回查队列，匹配 task url 含 `view/prod/job/client-prod` 且 params 含 `PROJECT_NAME=<project>`，取消之；已开始回查 `view/prod/job/client-prod/api/json?tree=builds[number,building,actions[parameters[name,value]]]`（限最近若干条），取参数 `PROJECT_NAME` 等于目标且最新的一条，按号 `/stop`；匹配不到则 `actionResult` 失败“无法确定对应构建” |

- 前端生产回查构建参数时，只取最近 20 条构建，避免大 job 拉取过慢。
- 同名 `PROJECT_NAME` 存在多条时取构建号最大者。

### 6.3 采集与提醒

不改动。前端 job 只要在 `jobsFilter` 范围内，其构建会自然进入卡片构建明细与开始/结束提醒。

## 七、宿主改动

### 7.1 类型与键

- `JenkinsQuickAction` 增加 `kind: JenkinsBuildKind`（`Backend` / `Frontend`），`key()` 输出 `kind:project:branch`。
- 插件侧与宿主侧键格式一致，避免漂移。
- `split_quick_key` 适配三段格式；缺 kind 时按 backend 解析（兼容）。

### 7.2 在途与调和

- `jenkins_inflight` 键加前缀；`reconcile_jenkins_inflight` 按 kind 分支：
  - backend：原逻辑（按项目 + 分支匹配卡片构建）。
  - frontend + test：该 Job 无项目名参数，按 `CardBuild.name`（Job 短名）与 `test` 分支匹配。
  - frontend + main：`PROJECT_NAME` 已由插件解析进 `CardBuild.project`，按项目 + 分支精确匹配（相对 Q12 的优化偏差，见 §十三）。
- `jenkins_build_baseline` 按 kind 取对应 job 的最新构建号。

### 7.3 配置读取

`jenkins_quick_config()` 扩展为返回 `JenkinsQuickConfig { allow_trigger, backend, frontend }`；预览卡片与控制台视图新增前端清单字段。宿主读 manifest 版本做 Q13 gate。

### 7.4 UI 布局

- 快捷区改为六行：后端标题行、后端测试行、后端生产行、前端标题行、前端测试行、前端生产行。
- 每个分组行沿用 `horizontal_wrapped`，组内服务名过多在该行内折行。
- 行内二次确认沿用 `确认生产 {service}` + 取消；确认态存于现有 `Option<JenkinsQuickAction>`，键含 kind 可区分两组。
- 高度估算：`jenkins_quick_rows` 扩展为“标题 1 行 × 2 组 + 两组各自测试行数 + 两组各自生产行数”，按钮宽度复用现有字符宽估算。实施说明：清单为空的分组整体不计入（与“留空则不渲染”一致），因此实际估算为各非空分组分别累加。

### 7.5 触发与中止

`trigger_jenkins_build` / `stop_jenkins_build` 的 payload 带 `kind`，其余（立即重绘、快速轮询、ActionResult 处理）不变。

## 八、兼容与迁移

1. 旧宿主（无 kind）→ 新插件：按 backend 处理，行为不变。
2. 新宿主 → 旧插件（< 1.3.0）：不渲染前端快捷区，仅后端可用。
3. 插件升级后旧 pending 键残留：不读取、不清理，仅占用少量存储。

## 九、测试用例清单

### 9.1 旧场景回归

| 编号 | 场景 | 预期 |
| --- | --- | --- |
| R1 | 后端测试环境点击触发 | 产出 trigger 动作，kind=backend |
| R2 | 后端生产首次点击 | 进入行内确认态，不产出动作 |
| R3 | 后端生产确认后再点击 | 产出 trigger 动作 |
| R4 | 后端在途点击 | 产出 stop 动作 |
| R5 | `allowTrigger=false` | 两组快捷区均禁用，点击不产出动作 |
| R6 | `quickServices` 为空 | 后端组不渲染 |
| R7 | 服务名过多 | 组内折行，卡片高度随之增加 |
| R8 | 在途完成 | 卡片到达后按钮恢复可点 |
| R9 | 键冲突 | 后端 `om-web` 与前端 `om-web` 互不干扰 |

### 9.2 新场景

| 编号 | 场景 | 预期 |
| --- | --- | --- |
| N1 | 配置 quickWebServices 后折叠态 | 前端组可见，标题为“前端” |
| N2 | 前端测试点击 | payload 指向 `job/<项目>/buildWithParameters`，参数含 BRANCH_NAME=test、SERVER_HOST=http://10.10.0.215、MAIL= |
| N3 | 前端生产首次点击 | 进入行内确认态 |
| N4 | 前端生产确认后点击 | payload 指向 `view/prod/job/client-prod/buildWithParameters`，参数仅 PROJECT_NAME |
| N5 | 前端在途点击 | 产出 stop 动作，kind=frontend |
| N6 | 前端生产过程匹配不到参数 | 返回失败提示，不中止其他构建 |
| N7 | 旧插件版本 | 宿主不渲染前端快捷区 |
| N8 | 旧 pending 残留 | 不读取、不报错 |

## 十、预演结果清单

实施后已回填。离线用例由 `cargo test --all-targets` 全量执行（1074 通过 / 0 失败，另 sign 8 通过），`cargo fmt --check` 与 `cargo clippy --bins --all-targets` 均零告警。

| 编号 | 场景 | 结果 | 对应测试 |
| --- | --- | --- | --- |
| R1 | 后端测试触发 kind=backend | 通过 | `ui::preview::tests::*`、`official_jenkins_tests::trigger_build_posts_form_and_records_pending` |
| R2 | 后端生产首次点击进入确认态 | 通过 | `ui::jenkins_console::tests::quick_area_groups_stack_on_separate_rows` 等 |
| R3 | 后端生产确认后触发 | 通过 | 同上（确认态逻辑未改） |
| R4 | 后端在途点击产出 stop | 通过 | `ui::preview::tests::inflight_service_shows_building_and_emits_stop_candidate` |
| R5 | `allowTrigger=false` 两组禁用 | 通过 | `official_jenkins_tests::trigger_build_requires_allow_trigger`、`ui::preview::tests::disabled_trigger_ignores_clicks` |
| R6 | `quickServices` 为空后端组不渲染 | 通过 | `ui::preview::tests::no_quick_services_renders_no_quick_area` |
| R7 | 服务名过多折行且高度增加 | 通过 | `ui::preview::tests::many_quick_services_wrap_into_multiple_rows`、`jenkins_card_height_includes_quick_rows_in_both_states` |
| R8 | 在途完成恢复可点 | 通过 | `app::tests::latest_quick_build_picks_newest_match` + 调和逻辑 |
| R9 | 前后端同名项目互不干扰 | 通过 | `official_jenkins_tests::frontend_and_backend_same_project_pending_keys_do_not_collide` |
| N1 | 配置后前端组可见且标题为“前端” | 通过 | `ui::preview::tests::jenkins_quick_groups_stack_on_separate_rows`、`ui::jenkins_console::tests::quick_area_groups_stack_on_separate_rows` |
| N2 | 前端测试触发参数 | 通过 | `official_jenkins_tests::frontend_test_trigger_posts_to_same_name_job` |
| N3 | 前端生产首次点击进入确认态 | 通过 | 与后端共用确认态逻辑，组序断言覆盖 |
| N4 | 前端生产触发参数仅 PROJECT_NAME | 通过 | `official_jenkins_tests::frontend_main_trigger_posts_only_project_name_to_shared_job` |
| N5 | 前端在途点击产出 stop | 通过 | `app::tests::jenkins_build_kind_key_and_parse` + `PreviewAction::JenkinsQuick { kind }` |
| N6 | 前端生产过程匹配不到参数返回失败 | 通过 | `official_jenkins_tests::frontend_main_stop_reports_unknown_build_when_params_unreadable` |
| N7 | 旧插件版本不渲染前端区 | 通过 | `app::tests::version_at_least_compares_semver_prefix`（gate 逻辑） |
| N8 | 旧 pending 键不读取不报错 | 通过 | `app::tests::split_quick_key_reads_kind_and_legacy_format`（旧键按后端解析，不崩） |

真机待复验项：前端 job 触发返回 201、生产 client-prod 按参数中止返回 302 或 204、气泡时序。

## 十一、发布计划

| 项 | 版本 |
| --- | --- |
| 插件 jenkins.monitor | 1.2.2 → 1.3.0（manifest version、description、README 同步） |
| 应用 | 0.2.7 → 0.2.8（Cargo.toml + Cargo.lock） |

发布按既有规则执行：插件版本提升即发布集市，应用版本提升即打 tag 触发流水线。

## 十二、术语与文档

- `GLOSSARY.md`：“快捷构建”“在途构建”已改写，“快捷服务清单”改为“后端快捷服务清单”并新增“前端快捷服务清单”。
- 新增 `docs/adr/0037-jenkins-frontend-quick-build.md`：前端构建走“独立 job（测试）+ 共享 job（生产）”两条路径的决策与取舍。

## 十三、风险与遗留

1. Q12 近似判定已在实施中消除：核对代码发现 `CardBuild.project` 由插件 `resolveParam(["PROJECT","PROJECT_NAME"])` 填充，前端生产的 `PROJECT_NAME` 已进入该字段，因此宿主改用项目 + 分支精确匹配，不会因其他前端项目完成而误解除在途。前端测试因无项目名参数仍按 Job 短名匹配。
2. client-prod 构建参数回查受 Jenkins 权限与 API 稳定性影响；匹配失败时明确报错，不静默中止。
3. 卡片构建明细中 client-prod 的多项目构建仍只显示 job 短名与号数，不区分项目；如需区分需扩展 builds 协议，本次不做。
4. 真机端到端（前端触发、生产按参数中止、气泡时序）需人工复验。
