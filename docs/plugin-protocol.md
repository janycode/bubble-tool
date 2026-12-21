# 插件协议 v1（apiVersion = 1）

> 适用于 BubbleTool 1.x。声明式插件与 QuickJS 插件共用 manifest、配置表单、卡片与通知模型。

## 1. 插件类型与包结构

插件包为 zip：

```
manifest.json
icon.png            # 可选，推荐 64x64
main.js             # 仅 QuickJS 插件
```

- `kind: "declarative"`：无代码，引擎执行 HTTP 采集与断言
- `kind: "quickjs"`：`main.js` 运行于宿主 QuickJS 沙箱

安装位置：`%APPDATA%\BubbleTool\plugins\<实例id>\package\`；配置与状态在上一级，更新包不覆盖。实例 id 规则见 §2.1。

## 2. 通用 manifest

```json
{
  "id": "ai.deepseek-balance",
  "kind": "declarative",
  "category": "ai-balance",
  "icon": "icon.png",
  "apiVersion": 1,
  "name": "DeepSeek 余额",
  "version": "1.0.0",
  "description": "余额低于阈值时提醒",
  "minAppVersion": "1.0.0",
  "interval": 60,
  "permissions": {
    "http": {
      "hosts": ["api.deepseek.com"],
      "methods": ["GET"]
    }
  },
  "config": { "fields": [] },
  "card": { "items": [] },
  "pipeline": { "steps": [], "triggers": [] }
}
```

| 字段 | 说明 |
| --- | --- |
| `id` | 全局唯一，点分小写 |
| `kind` | `declarative` / `quickjs` |
| `category` | 插件分类：`weather` / `ai-balance` / `middleware` / `other`；旧值 `component` 归入 `middleware`，未声明或未知归 `other` |
| `icon` | 可选，包内相对 PNG 路径，缺省按 `icon.png` 处理；非法路径按缺失 |
| `apiVersion` | 协议版本，本版为 1 |
| `interval` | 轮询秒数，最小 5，默认 30 |
| `permissions.http.hosts` | 允许访问的域名；支持字面量或 `{{config.<field>}}`（字段需声明 `format: "url"`） |
| `permissions.http.methods` | 允许的 HTTP 方法子集，默认 `GET`/`POST`；QuickJS 写操作可额外声明 `PUT`（声明式 pipeline 仅 `GET`/`POST`） |
| `minAppVersion` | 兼容的最低应用版本 |

宿主对未知字段宽容忽略；`apiVersion` 高于宿主支持时拒绝安装并提示升级。

### 2.1 插件实例

同一插件包可由用户安装多个实例（多账号）。首个实例 id 即插件 id（如 `ai.deepseek-balance`），附加实例为 `<插件id>#N`（N 从 2 起，如 `ai.deepseek-balance#2`）。

- 每个实例独立拥有配置、状态、启停开关与轮询；插件包代码共享。
- 通知 `source` 与卡片 `id` 均为实例 id，因此多实例的告警、卡片与历史互不影响。
- 插件无需感知实例：运行时以实例 id 调用 manifest、读取配置、上报卡片与通知。
- 集市更新按插件 id 覆盖所有实例的包文件，实例配置与状态保留；卸载按实例进行。
- 天气分类同一时刻只允许一个启用实例（见 ADR-0010）。

## 3. 配置表单（configSchema）

`config.fields[]` 由宿主渲染为设置表单：

| 类型 | 说明 |
| --- | --- |
| `text` | 单行文本；可加 `format: "url"` 参与动态域名权限 |
| `password` | 敏感字段，DPAPI 加密存储，表单掩码 |
| `number` | 数字，可设 `min`/`max` |
| `switch` | 布尔 |
| `select` | 下拉，需提供 `options: [{label,value}]` |
| `multiSelect` | 多选，复用 `options`；值为选项数组，`default` 必须是数组 |
| `textarea` | 多行文本（如服务过滤规则） |

公共属性：`key`、`label`、`required`、`default`、`placeholder`、`help`。

宿主会为所有插件自动追加一个开关字段 `cardExpanded`（标签「托盘监控预览默认展开」，默认 `false`），即使 manifest 未声明也可读写；插件不要复用该 key。

保存后宿主重启该插件运行时；配置值以 `{{config.<key>}}` 在模板中引用，运行时以对象传入脚本。

## 4. 声明式插件

### 4.1 步骤（pipeline.steps）

线性执行，最多 3 个请求；任一步失败则本轮中止并产生失败事件。声明式步骤只读，`method` 仅允许 GET/POST。

```json
{
  "request": {
    "method": "GET",
    "url": "https://api.deepseek.com/user/balance",
    "headers": { "Authorization": "Bearer {{config.apiKey}}" },
    "form": null,
    "json": null
  },
  "capture": {
    "balance": "$.balance_infos[0].total_balance",
    "currency": "$.balance_infos[0].currency"
  }
}
```

- 模板占位：`{{config.x}}`、`{{capture.var}}`（前序步骤捕获）、`{{now}}`（宿主注入的 Unix 秒）与相对时间 `{{now-30d}}` / `{{now-12h}}` / `{{now-15m}}` / `{{now-90s}}`；未注入时间时按缺失变量渲染为空串
- `capture` 使用 JSONPath，值转为字符串后进入变量表；`sum:<jsonpath>` 可对匹配到的数值数组求和（如 `sum:$.data[*].results[*].amount.value`，无匹配记为 0，遇到非数值按缺失处理）
- `form` 与 `json` 请求体支持递归模板（`{{capture.x}}` / `{{config.x}}`）
- 错误信息中的 URL 会去掉 userinfo、查询串与片段后再进入模板、日志与 state（凭据不回显）

### 4.2 实体（可选）

```json
"entities": { "path": "$.items[*]", "key": "{{id}}" }
```

实体用于 `edge` 触发的前后轮比较（appeared / disappeared）；v1 的 `changed` 比较的是捕获值（全局变量），不逐实体比较。

### 4.3 触发（pipeline.triggers）

| type | 语义 |
| --- | --- |
| `changed` | 指定字段相对上一轮发生变化；可选 `in` 为集合过滤，仅当新值落在集合内才提醒 |
| `threshold` | 数值比较，支持 `op`（> >= < <= == !=）、`threshold`、可选 `for`（持续秒数） |
| `edge` | 实体出现 / 消失（`appeared` / `disappeared`） |
| `failure` | 请求失败（同状态只提醒一次） |
| `recovered` | 从失败恢复（只提醒一次） |

```json
{
  "id": "low-balance",
  "type": "threshold",
  "value": "{{balance}}",
  "op": "<",
  "threshold": "{{config.threshold}}",
  "for": 0,
  "severity": "warn",
  "title": "AI 余额不足",
  "body": "余额仅剩 {{balance}} {{currency}}",
  "dedupKey": "balance-low"
}
```

- 首轮成功采集只建立快照，不触发通知（基线静默）
- 连续失败按指数退避（上限 10 分钟），恢复后回到正常间隔
- `changed` 的 `in` 为可选模板：渲染结果按 JSON 数组或逗号分隔解析为集合，数组元素可再按逗号展开（多选选项值常形如码表）；集合为空则一律不提醒，过滤只抑制通知，仍更新 `trigger_values`，离开后再次进入可再次提醒

### 4.4 卡片

```json
"card": {
  "items": [
    { "label": "余额", "value": "{{balance}} {{currency}}", "tone": "warn" }
  ]
}
```

`tone`: `neutral` / `ok` / `warn` / `critical`。卡片可附带静态 `title` 与 `status`（同上枚举），用于预览面板标题与徽标；v1 的 tone/status 不随阈值动态变化，告警语义由通知表达。

## 5. QuickJS 插件

### 5.1 生命周期

```js
export function onStart(ctx, config) {}          // 可选
export function onPoll(ctx, config) {}           // 必需，按 interval 调用
export function onAction(ctx, actionId, config) {} // 可选，动作回调
```

脚本为 ES Module，入口默认 `main.js`。所有宿主 API 均为同步调用（单线程运行时）；单次 poll 超时 30 秒被中断。

`onAction` 仅由宿主在用户交互（如预览卡片内二次确认）后触发；插件用 `ctx.actionResult({ok, message})` 回传结果，宿主负责内联展示、写通知历史与插件日志。

### 5.2 宿主 API

| API | 说明 |
| --- | --- |
| `ctx.http.request(req)` | 发起请求，返回 `{ok, status, headers, json, text}`；域名与方法受权限约束 |
| `ctx.http.batch(reqs)` | 批量并发（≤8），返回数组，顺序与入参一致 |
| `ctx.storage.get(key)` / `set(key, value)` / `remove(key)` | 插件级 KV，JSON，总量上限 1MB |
| `ctx.notify(obj)` | 发送通知（见第 6 节） |
| `ctx.setCard(obj)` | 更新状态卡片（见第 7 节） |
| `ctx.openUrl(url)` | 打开外部链接 |
| `ctx.actionResult(obj)` | 回传 `onAction` 执行结果 `{ok, message}`；仅动作回调内可用 |
| `ctx.log(level, message)` | 写入插件日志（token 自动打码） |

`req` 字段：`method`、`url`、`headers`、`form`（表单编码）、`json`（JSON body）、`timeout`（默认 15 秒，上限 30）。
重定向最多 3 跳，每跳复核域名白名单；越界即失败。

### 5.3 限额

- 轮询间隔 ≥ 5 秒；单次 poll ≤ 30 秒（中断）
- 运行内存上限 64MB；KV 上限 1MB
- 仅可访问声明域名；无文件系统、无进程、无注册表 API

### 5.4 示例（Nacos 骨架）

```js
let token = "";
let tokenExpire = 0;
let baseline = true;
let prev = {};

function login(ctx, cfg) {
  const res = ctx.http.request({
    method: "POST",
    url: `${cfg.server}/nacos/v3/auth/user/login`,
    form: { username: cfg.username, password: cfg.password }
  });
  if (!res.ok) throw new Error(`login failed: ${res.status}`);
  token = res.json.accessToken;
  tokenExpire = Date.now() + (res.json.tokenTtl ?? 1200) * 1000 - 60000;
}

export function onPoll(ctx, cfg) {
  if (!token || Date.now() > tokenExpire) login(ctx, cfg);

  const list = ctx.http.request({
    method: "GET",
    url: `${cfg.server}/nacos/v3/admin/ns/service/list?pageNo=1&pageSize=500&namespaceId=${cfg.namespace}`,
    headers: { accessToken: token, Authorization: `Bearer ${token}` }
  });
  if (!list.ok) throw new Error(`list failed: ${list.status}`);

  const reqs = list.json.data.pageItems.map((s) => ({
    method: "GET",
    url: `${cfg.server}/nacos/v3/admin/ns/instance/list?serviceName=${s.name}`,
    headers: { accessToken: token, Authorization: `Bearer ${token}` }
  }));
  const results = ctx.http.batch(reqs);

  const next = {};
  results.forEach((r, i) => {
    if (!r.ok) return;
    const svc = list.json.data.pageItems[i];
    (r.json.data?.hosts ?? []).forEach((h) => {
      next[`${svc.name}:${h.ip}:${h.port}`] = h.enabled && h.healthy;
    });
  });

  if (!baseline) {
    Object.keys(next).forEach((key) => {
      if (prev[key] !== next[key]) {
        ctx.notify({
          severity: next[key] ? "info" : "warn",
          title: `Nacos 实例${next[key] ? "恢复" : "异常"}`,
          body: key,
          dedupKey: key,
          actions: [{ label: "打开控制台", openUrl: cfg.server }]
        });
      }
    });
  }

  const total = Object.keys(next).length;
  const online = Object.values(next).filter(Boolean).length;
  ctx.setCard({
    title: "Nacos",
    status: online < total ? "warn" : "ok",
    items: [{ label: "在线实例", value: `${online}/${total}`, tone: online < total ? "warn" : "ok" }]
  });

  prev = next;
  baseline = false;
}
```

## 6. 通知模型

```json
{
  "severity": "warn",
  "title": "AI 余额不足",
  "body": "余额仅剩 8.20 CNY",
  "dedupKey": "balance-low",
  "actions": [
    { "label": "查看详情", "openUrl": "https://platform.deepseek.com" },
    { "label": "去充值", "openUrl": "https://platform.deepseek.com/top_up" }
  ]
}
```

- `severity`：`info`（提醒）/ `warn`（警告）/ `critical`（紧急）
- `dedupKey`：去重/关联键，缺省为"来源 + 标题"；不同实体应使用不同键（待办用它关联条目）
- `actions`：最多 3 个；`openUrl` 直接打开链接；稍后/已完成等回调动作由宿主执行；QuickJS 插件可提供 `actionId` 交由 `onAction` 处理
- 宿主统一执行：同源合并、免打扰、通道选择、声音与历史（不做按 dedupKey 的冷却，见 ADR-0016）

## 7. 卡片模型

```json
{
  "title": "Nacos",
  "status": "warn",
  "items": [
    { "label": "在线实例", "value": "23/25", "tone": "warn" }
  ],
  "services": [
    {
      "name": "demo-service",
      "port": "8080",
      "online": 1,
      "total": 2,
      "instances": [
        {
          "name": "10.0.0.1:8080",
          "online": true,
          "healthy": true,
          "weight": "1",
          "cluster": "DEFAULT",
          "lastOnline": "12:00:01"
        }
      ]
    }
  ],
  "builds": [
    {
      "job": "folder/om",
      "name": "om",
      "folder": "folder",
      "number": 12,
      "building": false,
      "result": "SUCCESS",
      "branch": "main",
      "project": "om",
      "timestamp": 1700000000000,
      "duration": 65000,
      "url": "https://jenkins.example.com/job/folder/job/om/12/"
    }
  ],
  "link": "http://127.0.0.1:8848/nacos"
}
```

`status` / `tone`：`neutral` / `ok` / `warn` / `critical`。预览面板与迷你条使用宿主统一模板渲染，v1 不接受自定义 UI。

`services`（可选）：结构化明细（服务→实例），宿主按统一模板渲染（服务名、端口、在线数、实例行含在线/健康状态）。为空或缺省时退回 `items` 摘要卡。`link`（可选）：卡片上的「打开控制台」链接，仅接受 `http(s)`。字段名 camelCase（`lastOnline`）。

`builds`（可选）：构建明细（Jenkins 控制台用）。字段 `job`（完整 Job 路径）、`name`（短名）、`folder`（父路径）、`number`、`building`、`result`、`branch`、`project`（触发参数中的项目名）、`timestamp`（Unix 毫秒）、`duration`（毫秒）、`url`。宿主按 `timestamp` 倒序、未构建（`timestamp` 为 0）最后排序，插件侧最多携带 100 条。缺省或为空时控制台显示空态。

## 8. 权限与信任

- 安装确认页展示：静态域名、配置派生域名（"你在配置中填写的服务器"）与允许的方法
- 敏感字段 DPAPI 加密；运行时解密进内存，不落日志
- QuickJS 沙箱无系统 API；HTTP 全部经宿主代理并强制白名单
- 写方法（如 `PUT`）必须在清单 `permissions.http.methods` 显式声明，且仅 QuickJS 插件可用；声明式 pipeline 只允许 GET/POST，写操作仅在用户二次确认后经 QuickJS `onAction` 触发
- v1 集市只收录官方插件（审核制）

## 9. 集市索引与签名

独立公开仓库 `bubble-tool-marketplace`：

```
index.json        # 插件清单
index.json.sig    # ed25519 分离签名
releases/...      # 各插件 zip（GitHub Release 资产）
```

```json
{
  "schema": 1,
  "generatedAt": "2026-12-01T00:00:00Z",
  "plugins": [
    {
      "id": "nacos.monitor",
      "kind": "quickjs",
      "category": "middleware",
      "name": "Nacos 监控",
      "summary": "服务实例健康与上下线提醒",
      "version": "1.0.0",
      "apiVersion": 1,
      "minAppVersion": "1.0.0",
      "zip": "https://github.com/owner/bubble-tool-marketplace/releases/download/nacos-v1.0.0/nacos.monitor-1.0.0.zip",
      "sha256": "…",
      "size": 12345,
      "permissions": { "http": { "hosts": ["{{config.server}}"], "methods": ["GET", "POST"] } }
    }
  ]
}
```

客户端内嵌集市公钥；索引签名校验失败即拒绝。安装包 SHA256 必须与索引一致。索引条目可携带 `category`（缺省归 `other`），取值与 manifest 相同，用于集市分类筛选。索引条目的 `permissions.http.hosts` 与 `methods` 必须与包内 manifest 完全一致（含方法集合），安装前强制校验；方法仅允许 `GET`/`POST`/`PUT`。

## 10. 应用更新清单（latest.json）

```json
{
  "version": "1.0.1",
  "channel": "stable",
  "notes": "修复若干问题",
  "pubDate": "2026-12-01T00:00:00Z",
  "asset": {
    "url": "https://github.com/<owner>/bubble-tool/releases/download/v1.0.1/BubbleTool.exe",
    "sha256": "…",
    "size": 12345678
  },
  "signature": "<ed25519 over 'version|sha256|channel'>"
}
```

客户端以 `version|sha256|channel` 规范化串验签；通过后才允许替换运行中的 exe。v1 已移除 beta 通道，`channel` 字段保留且值固定为 `stable`，验签串格式不变。

## 11. 官方插件行为基线（对齐 nacos-tray）

### Nacos

- v3 Open API：`POST /v3/auth/user/login`（form）取 `accessToken` 与 `tokenTtl`（默认 1200s），提前 60s 重登；base 候选 `/v3`、`/nacos/v3`，管理前缀 `/admin/ns` 失败回退 `/console/ns`
- `GET /service/list`（pageSize 500、ignoreEmptyService、namespaceId）→ 逐服务 `GET /instance/list`；在线 = `enabled && healthy`
- 轮询默认 30s（下限 5s）；401/403 重登重试 ≤2 次
- 仅边沿告警（出现、翻转、消失），首轮基线静默
- 写操作默认关闭，插件配置 `allowWrite` 显式开启：`PUT /v3/console/ns/instance`（query：`serviceName`、`ip`、`port`、`enabled`、`namespaceId`、`groupName`、`clusterName`），固定 console 前缀，403 不降级 admin；宿主内联二次确认后经 `onAction` 触发，结果经 `actionResult` 回显，失败写警告通知与插件日志且不自动重试

### Jenkins

- Basic Auth；`GET {job}/api/json?tree=jobs[...]` 递归 Folder/MultiBranch（深度 6、上限 2000）
- `lastBuild/api/json?tree=number,building,result,timestamp,duration,url,actions[parameters[name,value]],changeSet[items[id,commitId,msg,author[fullName],timestamp]]`
- 事件：构建开始（building 且号数增加）、构建结束（非 SUCCESS 即失败）；commit 去重最多展示 3 条；匹配本机快捷触发 `pending` 记录的 main 生产构建结束时清除该记录，`SUCCESS` 升级为 `critical`，其余保持 `info` / `warn`
- 发现缓存 300s；轮询默认 30s（10–3600 可配）；6 并发；首轮基线静默
- 卡片携带 `builds` 明细（最多 100 条，字段见 §7），按开始时间倒序、未构建最后
- 在途构建（快捷触发后至完成/中止/超时）由宿主维护：目标 Job 最新构建号超过触发基线且非构建中即判定完成；共享 builder Job 的 `lastBuild` 被其他项目顶掉时，回退按该 Job 的最新构建号单调判定。超过插件配置 `buildTimeoutMinutes`（缺省 20，5–180 分钟）仍未完成，宿主结束在途、恢复按钮，并发送一条 `critical` 通知，主动作打开应用内 Jenkins 控制台；每个在途键只提醒一次
- 快捷触发与中止为写操作，需清单声明 `POST`，且插件配置 `allowTrigger` 开启；动作请求带 `kind`（`backend` / `frontend`，缺省后端）与 `project` / `branch`（分支仅 `test` / `main`）：
  - `trigger` 按类型选 Job 与表单：后端 `POST {server}/job/server-builder-image/buildWithParameters`（form：`PROJECT`、`BRANCH_NAME`、`TAG`、`DEPLOY_TEST`、`SERVER_HOST`）；前端测试 `POST {server}/job/<project>/buildWithParameters`（form：`BRANCH_NAME=test`、`SERVER_HOST=http://10.10.0.215`、`MAIL=` 留空）；前端生产 `POST {server}/view/prod/job/client-prod/buildWithParameters`（form 仅 `PROJECT_NAME=<project>`）。成功后记录 `pending[kind:project:branch]`（含 `number`、`queue`、`project`、`kind`、`branch`）
  - `stop`：先按 `pending` 队列项 `POST {server}/queue/cancelItem?id=<queue>`；再按构建号 `POST {server}/<job>/<number>/stop`；都不可用时按 Job 与参数回查（前端测试匹配 `BRANCH_NAME=test`，前端生产匹配 `PROJECT_NAME=<project>`，生产回查最近 20 条构建），命中后取消或中止；匹配不到回传失败，不误伤其他构建
  - 结果统一经 `ctx.actionResult({ok, message})` 回传，失败不自动重试
  - 宿主按插件 manifest 版本 gate 前端快捷区（不低于 1.3.0）；旧插件仅后端可用，旧 `pending` 键不读取
