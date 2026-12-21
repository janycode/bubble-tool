# Jenkins 构建监控（jenkins.monitor）

- 插件 id：`jenkins.monitor`
- 类型：QuickJS 插件（`main.js` 运行于宿主沙箱）
- 数据源：Jenkins REST API，读为主；快捷触发与中止构建为写操作
- 轮询：manifest `interval` 为 30 秒；打包时可按需调整为 10–3600 秒（宿主保证 ≥5 秒）
- 主机权限：`{{config.server}}` 的域名，方法 `GET` 与 `POST`

监控 Jenkins 上 Folder / MultiBranch 里的叶子 Job，在构建开始、构建结束时发气泡；
失败构建按警告级别提醒。所有请求走 Basic Auth。写操作（触发、中止构建）只在
`allowTrigger` 开启且宿主二次确认后执行，不在轮询中自动触发，失败不自动重试。

## 配置

| key | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `server` | text（`format: url`） | 是 | Jenkins 根地址，如 `https://jenkins.example.com`；可带子路径，自动去掉尾部 `/` 与 `/login` |
| `username` | text | 是 | Basic Auth 用户名 |
| `apiToken` | password | 是 | Jenkins API Token；宿主 DPAPI 加密，运行时解密进内存，不落日志 |
| `jobsFilter` | text | 否 | 逗号分隔的 Job 过滤词，按完整路径做不区分大小写的包含匹配；`!` 或 `-` 前缀表示排除，排除优先。留空监控全部 |
| `allowTrigger` | switch | 否 | 允许快捷触发构建，默认开启；关闭后控制台快捷按钮不可用，main 环境仍需二次确认 |
| `buildTimeoutMinutes` | number | 否 | 快捷构建触发后超过该时长仍未结束，宿主发紧急提醒并恢复按钮；5–180，缺省 20 |
| `quickServices` | textarea | 否 | 后端快捷服务名，一行一个，测试与生产两个环境共用；留空则不显示后端快捷区 |
| `quickWebServices` | textarea | 否 | 前端快捷项目名，一行一个（如 `om-web`）；测试环境对应同名 Job，生产环境统一走 `client-prod` 并按 `PROJECT_NAME` 区分；留空则不显示前端快捷区 |

示例：`api,web,!archive` 表示只监控路径含 `api` 或 `web` 且不含 `archive` 的 Job；
只写 `!archive` 表示监控除 `archive` 外的全部 Job。

`apiToken` 不是登录密码。在 Jenkins「用户 → 设置 → API Token」中生成后填入；
401/403 会提示认证失败，错误信息不回显 Token。

## 数据采集

1. 递归发现：从根地址 `GET /api/json?tree=jobs[name,url,_class]` 开始，
   仅当 `_class` 含 `Folder` 或 `MultiBranch`（`MatrixProject` 除外）时继续展开；
   最大深度 6、最多 2000 个叶子 Job，结果缓存 300 秒（存插件 KV），
   期间只轮询 `lastBuild`；服务器地址变更时缓存与 Job 状态自动失效。
2. 每个叶子 Job：`GET {job}/lastBuild/api/json?tree=number,building,result,timestamp,duration,url,actions[parameters[name,value]],changeSet[items[id,commitId,msg,author[fullName],timestamp]]`，
   通过 `ctx.http.batch` 以 6 个一批并发请求（协议 §11 的 Jenkins 并发数）。
3. 从未构建的 Job（lastBuild 404）按空基线处理，之后第一次构建可以提醒开始。

## 事件与静默规则

- **首轮基线静默**：第一次观察某个 Job 时只把构建号、结果与已展示 commit 写入插件 KV
  （`state.json` 的 `storage`），不补发通知。若首轮已在构建，开始不提醒，但该构建结束会正常提醒。
- **构建开始**：同一 Job 的 `building=true` 且构建号比上次观察大 → `info` 提醒。
- **构建结束**：`building=false` 且构建号大于已通知构建号 → 一条提醒；
  `SUCCESS` 为 `info`，其余结果（FAILURE / UNSTABLE / ABORTED 等）为 `warn`。
  若该构建匹配本机快捷触发且仍在途的生产（main）记录，则清掉该 `pending` 记录，
  且 `SUCCESS` 升级为 `critical`（紧急气泡，常驻需手动关闭）；失败仍为 `warn`，
  未匹配的其他生产构建与 test 构建维持原级别。
- **commit**：每次结束最多展示 3 条新 commit，格式 `「7 位前缀」 提交信息 <作者>`；
  与已展示过的 commit 去重，超过 3 条时追加「等 N 条」（N 为本轮新提交总数）。
- **去重键**：`<完整 Job 路径>#<构建号>`；宿主统一做冷却、合并与免打扰。
- **失败/恢复**：发现或全部 Job 轮询失败时发一条 `Jenkins 连接失败`（`warn`，含原因），
  脚本继续抛错交给宿主管理器指数退避（上限 10 分钟）；恢复后发一条 `Jenkins 连接已恢复`。
  单个 Job 失败只记日志，不影响其他 Job。
- 通知动作「查看构建」直接打开构建地址（`ctx.openUrl` 由宿主处理）。

## 卡片

宿主预览面板显示 `Jenkins` 卡片：

| 条目 | 含义 |
| --- | --- |
| Job | 过滤后参与监控的 Job 数 |
| 构建中 | 最近一轮正在构建的 Job 数 |
| 失败 | 最近结果非 SUCCESS 的 Job 数 |
| 最近结果 | 最近一次构建的 Job 短名、构建号与结果（构建中/成功/失败） |

整体状态：有失败构建为 `warn`，正常为 `ok`，没有 Job 为 `neutral`。

卡片同时携带 `builds` 构建明细（最多 100 条，按开始时间倒序，未构建最后），
供宿主 Jenkins 控制台展示：名称、父路径、构建号、分支、开始时间、耗时与结果。

## 快捷触发与中止

由宿主 Jenkins 控制台或监控预览触发，插件经 `onAction` 执行，轮询不自动触发。
动作请求带 `kind`（`backend` / `frontend`，缺省后端）与 `project` / `branch`：

1. `trigger`：校验 `allowTrigger`、项目名与分支（仅 `test` / `main`），按类型选 Job 与表单：
   - 后端：`POST {server}/job/server-builder-image/buildWithParameters`，表单
     `PROJECT`、`BRANCH_NAME`、`TAG`（main 为 `yes`）、`DEPLOY_TEST`（test 为 `yes`）、
     `SERVER_HOST=10.10.0.215`。
   - 前端测试：`POST {server}/job/<project>/buildWithParameters`，表单
     `BRANCH_NAME=test`、`SERVER_HOST=http://10.10.0.215`、`MAIL=`（留空）。
   - 前端生产：`POST {server}/view/prod/job/client-prod/buildWithParameters`，
     表单仅 `PROJECT_NAME=<project>`。

   成功后读一次对应 Job 的 `nextBuildNumber` 作基线，记录 `Location` 队列项 id，
   写 `pending[kind:project:branch]` 为 `{ at, number, queue, project, kind, branch }`。
2. `stop`：读取 `pending[kind:project:branch]`：队列项仍在排队则
   `POST {server}/queue/cancelItem?id=<queue>`；否则有构建号就
   `POST {server}/<job>/<number>/stop`；两者都不可用时按 Job 与参数回查
   （前端测试匹配 `BRANCH_NAME=test`，前端生产匹配 `PROJECT_NAME=<project>`，
   生产回查最近 20 条构建），命中后取消或中止；匹配不到回传失败，不误伤其他构建。
3. 结果统一经 `ctx.actionResult({ok, message})` 回传；失败消息不回显凭据，且不自动重试。
4. 本机触发的生产构建完成时按 `pending` 记录匹配（后端按 `server-builder-image` + `main` 参数，
   前端生产按 `client-prod` 共享 Job + `PROJECT_NAME`，优先核对构建号），成功升级为 `critical`；
   仅 bubble-tool 内快捷触发算“本机手动触发”，Jenkins 网页或他人触发的生产构建不受影响。

### 在途与超时（宿主侧）

- 触发后宿主记录在途（`类型:项目:分支` → 触发时刻 + 当时最新构建号），期间按钮显示「构建中」，
  再点击为中止；控制台打开时每 5 秒补拉一次卡片。
- 结束判定：卡片出现「号数超过基线且不在构建中」的构建即结束。后端共用 `server-builder-image`，
  若该 Job 的 `lastBuild` 已被其他项目顶掉，宿主回退按该 Job 的最新构建号单调判定，避免永久卡住。
- 超时兜底：超过 `buildTimeoutMinutes`（缺省 20）仍未结束，宿主结束在途、恢复按钮，
  并发送一条紧急气泡，主动作「打开控制台」打开应用内 Jenkins 控制台；每个在途键只提醒一次。
- 在途仅存在于内存，应用重启即清空；超时按触发时刻的墙上时长计算。

## 限制

- 触发与中止属写操作，需 `allowTrigger` 开启；不在轮询中自动执行，失败不重试。
- 触发到构建真正开始之间存在队列窗口，此时优先取消队列项；取消失败才提示。
- 前端生产走共享 Job `client-prod`，中止依赖构建参数回查，参数不可读或构建已完成时无法中止。
- 构建明细最多 100 条，超出按时间倒序截断，极老构建不再显示。
- 分支名仅从构建参数 `BRANCH_NAME` / 含 `BRANCH` 的参数提取；无参数时标题不带分支。
- 访问权限由 Jenkins 账号决定：看不到的 Job 不会出现在发现结果里。
- 插件 KV 上限 1MB（协议 §5.3）；2000 个 Job 的发现缓存与状态会占用较多额度，
  实际监控大量 Job 时建议用 `jobsFilter` 收敛范围。
- 发现缓存 300 秒：新增 Job 最多延迟 5 分钟出现；删除的 Job 在下一次发现后从状态中清理。

## 测试

```bash
cargo test official_jenkins
```

夹具在 `src/core/quickjs/official_jenkins_tests.rs`，直接读取本目录真实的
`manifest.json` / `main.js`，用假 HTTP stub 覆盖：包结构与官方播种、Basic Auth
（UTF-8 base64）、递归发现与 300 秒缓存、深度 6 截断、开始/结束事件、非 SUCCESS、
commit 去重与最多 3 条、首轮/重启静默、jobsFilter、401/网络失败与恢复。测试不触网。
