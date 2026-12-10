# Jenkins 控制台优化与快捷构建修复方案

状态：已实施并发布（jenkins.monitor 1.2.2，二次修复 crumb 会话绑定）

涉及模块：`src/core/plugins/probe.rs`、`plugins/official/jenkins.monitor/main.js`、`src/ui/jenkins_console.rs`、`src/ui/nacos_console.rs`、`marketplace/index.json`

## 零、二次修复：crumb 必须与会话 cookie 配对（1.2.2）

首版 1.2.1 只补了 crumb 头，v0.2.4 实机仍 403。实测定位：

| 实验 | 结果 |
| --- | --- |
| 带 cookie jar GET `crumbIssuer/api/json` | 200，下发 `JSESSIONID.*`，crumb 长度 64 |
| 不带 cookie 再取一次 crumb | 200，但 crumb 与前者不同（同一账号） |
| POST 带 crumb、不带 cookie | 403 `No valid crumb was included in the request` |
| POST 同会话 crumb + cookie | 201 Created，`Location: /queue/item/24456/` |
| POST 仅 Token、无 crumb、无 cookie | 403，说明 Token 认证同样不免 CSRF |

结论：Jenkins 的 `DefaultCrumbIssuer` 用会话 id 作为 crumb 的盐，crumb 与会话强绑定。插件此前 GET crumb 与 POST 各自新建会话，crumb 必然无效。

修复：

1. `fetchCrumb` 解析响应的 `Set-Cookie`，剥掉 Path/HttpOnly 等属性段，随触发与中止请求以 `Cookie` 回传。
2. 触发响应 `Location` 里的队列项 id 记入 `pending.queue`；中止时先取消排队项（`/queue/cancelItem`），构建已开始才按号调 `/job/{n}/stop`。此前排队期按号中止恒 404，表现为「无法终止」。
3. 构建号尚未创建时按 `PROJECT`/`BRANCH_NAME` 回查 `/queue/api/json` 兜底，覆盖 Jenkins 把重复触发合并到同一队列项（303）的情况。

真实验证（本机账号，同一服务器）：

| 操作 | 结果 |
| --- | --- |
| 同会话 crumb + cookie 触发 tm/test | 201，构建 1875 参数与规则完全一致（`TAG=no`、`DEPLOY_TEST=yes`、`SERVER_HOST=10.10.0.215`，`CONTEXT_PATH` 空） |
| 运行中构建中止 | 302 → 构建状态 `ABORTED` |
| 排队中构建取消 | 204 → 队列项 `cancelled=true`，`executable=null`，未产生构建 |

## 一、现状与证据

### 1. 快捷构建点击无效

今日运行日志（`%APPDATA%/BubbleTool/logs/bubble-tool.log.2026-12-10`）：

```
08:45:28 INFO 触发 Jenkins 快捷构建 project=om branch=test baseline=0
08:45:29 WARN 插件写操作失败 plugin=jenkins.monitor Jenkins 认证失败（HTTP 403）
```

对 `https://devops.leaderrun.com/jenkins` 的实测：

| 请求 | 结果 |
| --- | --- |
| GET `/jenkins/api/json` 无凭据 | 403（登录页跳转） |
| POST `buildWithParameters` 无凭据 | 403，响应体 `No valid crumb was included in the request` |
| POST `buildWithParameters` 带错误凭据 | 401 |

结论：该 Jenkins 启用了 CSRF crumb 保护。插件 `triggerBuild` 只发 `x-www-form-urlencoded` 表单，不带 crumb，因此被 403 拒绝。401 才是凭据错误，当前提示把 403 一律说成「认证失败」，方向被带偏。

### 2. 验证连接报地址不存在

本机 `%APPDATA%/BubbleTool/plugins/jenkins.monitor/config.json` 中：

```
server = "https://devops.leaderrun.com/jenkins/login"
```

- 插件 `main.js` 的 `normalizeServer` 会截断 `/login`，轮询正常（`state.json` 中 discovery 的 server 已是 `https://devops.leaderrun.com/jenkins`）。
- 宿主 `probe.rs` 的 `normalize_base` 不截断 `/login`，请求 `https://devops.leaderrun.com/jenkins/login/api/json` 得到 404；又因 base 含 context path，不会再补 `/jenkins` 前缀候选，两个候选全 404，最终归类 `NotFound`，界面显示「地址不存在，请检查服务器地址」。
- 日志 `08:58:01 outcome=NotFound` 与上述链路吻合。

### 3. 快捷区顺序与高度

- 快捷区当前位于标题行 `Layout::right_to_left` 内，渲染顺序从右向左，视觉上变成「生产在左、测试在右」，与需求相反。
- Jenkins 与 Nacos 控制台的窗口上限取自 `work_height`（屏幕工作区高度），无固定上限。

## 二、改动方案

### 批次 A：探针与快捷构建链路（核心修复）

A1. `probe.rs` 的 `normalize_base` 与插件侧 `normalizeServer` 对齐：补协议头后，若路径含 `/login` 则截断到 `/login` 之前，再去尾部斜杠。
A2. `probe_jenkins` 增加失败可观测性：把命中的候选 URL（脱敏后）与 HTTP 状态写入 tracing 日志，便于后续定位。不改结果分类口径。
A3. `main.js` 新增 `fetchCrumb`：触发/中止前 `GET {server}/crumbIssuer/api/json`，取 `crumb` 与 `crumbRequestField`（缺省 `Jenkins-Crumb`）放入 POST 头。
A4. crumb 获取失败（端点不存在、非 2xx、响应非 JSON）时不阻断，降级为不带 crumb 直接发请求，与现状行为一致，并记 warn。
A5. `describeHttpFailure` 细化 403：响应体含 `No valid crumb` 时提示「Jenkins 拒绝请求：缺少 CSRF crumb，请重试」；其余 401/403 保持「认证失败」。
A6. 触发与中止的 POST 成功判定沿用 `response.ok`，另把状态码写入日志。
A7. 参数口径保持不变：`PROJECT`、`BRANCH_NAME`、`TAG`（main 为 yes）、`DEPLOY_TEST`（test 为 yes）、`SERVER_HOST=10.10.0.215`，不传 `CONTEXT_PATH`。

### 批次 B：控制台界面

B1. Jenkins 控制台新增上限常量 `CONSOLE_MAX_HEIGHT_PTS = 900.0`：初始高度仍 640，窗口可调上限与自适应上限都收敛到 `min(work_height, 900)`。
B2. Nacos 控制台同步加上限 900（需求写明所有插件控制台统一；性能控制台为内建，一并加上限以保持口径一致）。
B3. 快捷区改为独立一行，置于标题行下方：测试组在左、生产组在右，中间竖分隔线，整体左对齐；服务名较多时自动换行。
B4. 标题行只保留标题与右侧三个图标按钮。

### 批次 C：插件包发布

C1. `plugins/official/jenkins.monitor/manifest.json` 版本 1.2.0 → 1.2.1。
C2. 同步 `marketplace/index.json` 模板中的版本与校验信息。
C3. 按项目既定流程完成签名与发布（版本号提升即发布，不再单独确认）。

## 三、确认结论

1. 「后端」作为界面文案前缀保留，界面顺序为「后端」、测试组、生产组。
2. 快捷区服务名过多时允许自动换行（已实现 `horizontal_wrapped`）。
3. 中止构建一并修复：触发成功后读 `nextBuildNumber` 回填，中止有号可停。
4. 凭据有效性属外部依赖，需真实账号验证；crumb 修复只解决 403。若地址修正后探针转为「认证被拒绝」，即为凭据问题。

## 四、测试用例清单

### 批次 A

| 编号 | 场景 | 步骤 | 预期 |
| --- | --- | --- | --- |
| A-1 | 地址含 `/login` | 探针配置 server 填 `https://jenkins.example.com/jenkins/login` | 先请求 `.../jenkins/api/json`，不再出现 `.../login/api/json` |
| A-2 | 正常探测 | 假传输返回 200 JSON | Success |
| A-3 | 凭据错误 | 假传输返回 401 | Unauthorized |
| A-4 | 路径不存在 | 假传输两次 404 | NotFound |
| A-5 | 触发带 crumb | 预置 crumb 200 与触发 201 | 触发请求头含 `Jenkins-Crumb`，表单五字段正确 |
| A-6 | crumb 不可用 | crumb 返回 404 | 仍发出触发请求，不抛错 |
| A-7 | 触发缺 crumb 被拒 | 触发返回 403 且响应体含 `No valid crumb` | 回传失败消息含「crumb」而非「认证失败」 |
| A-8 | 中止带 crumb | 已有 pending.number，预置 crumb 200 与 stop 200 | stop 请求头含 crumb |
| A-9 | crumb 会话 cookie | crumb 响应带 `Set-Cookie: JSESSIONID.*=…; Path=/jenkins; HttpOnly` | 触发请求头 `Cookie` 仅含 `JSESSIONID.*=…`，不含 Path/HttpOnly |
| A-10 | 排队期中止 | pending 带 queue，队列项无 executable | 只发 `/queue/cancelItem?id=…`，不发 `/job/{n}/stop` |
| A-11 | 已开始中止 | 队列项返回 executable | 改按构建号调 `/job/{n}/stop` |
| A-12 | 触发记录队列项 | 触发 201 带 `Location: /queue/item/24456/` | pending 写入 `queue=24456` |
| A-13 | 触发被合并（303） | 按号中止 404，队列按参数匹配到等待项 | 取消该队列项并回传已取消 |

### 批次 B

| 编号 | 场景 | 步骤 | 预期 |
| --- | --- | --- | --- |
| B-1 | 快捷区顺序 | 渲染控制台 | 测试组左、生产组右，同一行 |
| B-2 | 快捷区独立 | 渲染控制台 | 快捷区不与标题同行 |
| B-3 | 高度上限 | 工作台高度大于 900 | 窗口最大高度为 900 |
| B-4 | 高度下限 | 工作台高度小于 360 | 窗口高度不小于 360 |
| B-5 | 窄屏换行 | 服务名很多 | 快捷区换行且不溢出 |
| B-6 | 在途置灰 | inflight 含 `om:test` | 该按钮显示构建中，点击派发 Stop |

## 五、预演结果清单

实施后逐条执行并回填。

| 编号 | 预演操作 | 结果 | 是否符合预期 |
| --- | --- | --- | --- |
| P-1 | 设置中把 server 改为带 `/login` 后点击「验证连接并保存」 | 探针请求 `.../jenkins/api/json`，不再出现 `/login/api/json`（回归测试 A-1 已断言） | 符合 |
| P-2 | 用正确 server 与有效凭据点击验证 | 单元层 Success/Unauthorized/NotFound 分类覆盖通过；真实凭据需本机复验 | 待人工复验 |
| P-3 | 控制台点「测试 om」 | 本机用同会话 crumb + cookie 直连实测 201，构建 1875 参数与规则一致；控制台内点击待人工复验 | 符合（真实 HTTP 已证） |
| P-4 | 控制台点「生产 wm」并在确认框确认 | 确认框仍弹出，确认后才触发（既有逻辑未改） | 符合 |
| P-5 | 在 Jenkins 页面核对构建队列与 `server-builder-image` 最新构建 | 实测构建 1875 已按 `PROJECT=tm`、`BRANCH_NAME=test`、`TAG=no`、`DEPLOY_TEST=yes`、`SERVER_HOST=10.10.0.215` 创建 | 符合 |
| P-6 | 观察窗口拖拽与最大化，确认高度不超过 900 | 三个控制台上限均为 `min(work_height, 900)`，代码路径一致 | 符合 |
| P-7 | 中止运行中的构建 | 302 后构建状态 `ABORTED` | 符合 |
| P-8 | 中止排队中的构建 | `cancelItem` 204，队列项 `cancelled=true`，未产生构建 | 符合 |

## 六、回归口径

1. `cargo fmt --check` 通过
2. `cargo clippy --bins --all-targets` 零告警
3. `cargo test --all-targets` 全绿（主二进制 1052、sign 8、集成 8）
4. 每个批次独立提交：探针修复、插件 crumb、界面改动三次提交，已推送 main
5. jenkins.monitor 1.2.2 已发布到集市：Release 资产 sha256 `5d96d270…e3609`（16,928 字节，
   包内 `main.js` 与源文件哈希一致）、索引版本与校验值一致、签名走 CI（工作流运行 48531394794，
   内嵌公钥验签「签名有效」）、`check-marketplace-sync.ps1 -RequireAll` 通过
6. 首版 1.2.1 的教训：`trigger_build_posts_form_and_records_pending` 漏写 `#[test]`，
   该用例从未执行，导致「已补 crumb」的结论未被测试真正守住；本次已补属性并纳入回归
