# Spike：声明式插件引擎 v1（M2-05）

状态：已实现 · 日期：2026-12-02 · 关联：[issue #17](https://github.com/janycode/bubble-tool/issues/17)、`docs/plugin-protocol.md` §2–§4/§8、`docs/plan.md` §2.10/§5.11/§6

结论：`src/core/plugins/` 落地声明式插件 v1：manifest/包安装、configSchema 表单、DPAPI 凭据、ureq 宿主出站（白名单 + 逐跳重定向复核）、线性步骤 + JSONPath 捕获、五类触发器、首轮基线静默与指数退避、状态卡片共享缓存、设置页插件管理。测试使用假 HTTP 与注入时间，不依赖真实网络。

## 1. 包与磁盘布局（已实现）

```
<data>/plugins/
├─ installed.json          # [{id, version, enabled, installed_at_unix, source}]
└─ <id>/
   ├─ package/             # 解压后的 manifest.json / icon.png / main.js
   ├─ config.json          # {version:1, values:{非敏感字段}}
   └─ state.json           # 基线/捕获/实体/退避/最近错误
<data>/secrets.bin         # DPAPI 加密的 password 字段（plugin.<id>.<field>）
```

- 目录安装：`PluginStore::install_from_dir`；zip 安装：`PluginStore::install_from_zip`（manifest 必须在 zip 根目录；拒绝 `..`/绝对路径/符号链接，文件数 ≤512、解压体积 ≤32MB）。
- 重装只替换 `package/`，保留 `config.json`/`state.json`/启停状态。
- `apiVersion > 1` 拒绝并提示升级；id 限定点分小写；interval 实际值下限 5 秒；步骤 ≤3。
- 未知 manifest 字段宽容忽略；`minAppVersion` 目前只解析不强制（应用版本 0.1.0 与官方 1.0.0 包可共存，发布前再评估）。

## 2. manifest 实际形态与协议差异

协议未给出的细节按下列形态落地（#18/#19/#20 可直接复用）：

- **edge**：`"type":"edge"` + `"event":"appeared"|"disappeared"`；兼容别名 `"edge"`。
- **触发器动作**：`triggers[].actions` 支持 `[{label, openUrl}]`，最多 2 个；声明式插件不支持 `actionId`。
- **卡片**：`card` 额外支持可选 `title`/`status`；缺省 `title` 用 manifest `name`，缺省 `status` 取条目最严重 `tone`。共享卡片模型（`core::sources::status_card`）没有逐项 tone，写入时只保留卡片级 tone。
- **失败/恢复**：`failure`/`recovered` 触发器不需要额外字段，可用 `{{error}}` 渲染失败原因；失败跳变只提醒一次，恢复跳变只提醒一次。
- **动态域名**：`permissions.http.hosts` 中的 `{{config.<field>}}` 整项渲染；字段值可为完整 URL（取 host）或裸域名（去端口/路径），字段必须 `format:"url"`。
- **实体**：`entities.path` 从最后一个步骤的响应 JSON 选择；`entities.key` 模板可用条目字段与 `{{key}}`；状态持久化保留上一轮实体字段，用于 disappeared 文案。
- **changed**：比较触发器 `value` 渲染后的字符串；首轮只建立基线。
- **threshold**：数值比较 + 可选 `for` 秒；条件持续满足后只提醒一次，条件解除后重新武装。首轮基线不提醒，但开始计时。
- **退避**：连续失败 `interval * 2^failures`，上限 600 秒；恢复后回到正常间隔。

## 3. 出站 HTTP

- `HttpPolicy` 由静态域名 + 配置派生域名与 `permissions.http.methods`（缺省 GET/POST）组成；请求方法与每一跳 host 都校验。
- 重定向由 `HttpFetcher` 手动跟随（ureq `redirects(0)`），最多 3 跳；301/302/303 的 POST 降级为 GET 并丢弃请求体，307/308 保留。越界立即失败，不发出下一跳请求。
- 单请求超时默认 15 秒、上限 30 秒；非 2xx 视为本轮失败。
- `HttpTransport` 是注入点：生产 `UreqTransport`，测试 `FakeTransport`；后续 QuickJS 宿主可复用 `HttpFetcher` 与 `HttpPolicy`。

## 4. 运行时与 UI

- `PluginRuntime::spawn` 启动共享调度线程（200ms tick），每个启用的 `declarative` 插件一个引擎实例；配置保存/启停后发 `Reload` 重建引擎并重新读取 `installed.json`、配置与状态。
- 事件：`Notification`（进入 `NotificationBus` → 现有策略/冷却/历史）、`Card`（写入运行时 `CardCache` 与进程级共享 `sources::status_card::shared_store()`）、`Status`（最近错误/轮询时间）、`LoadError`。
- 设置页「插件」：已安装列表、启停、按 configSchema 渲染表单（text/password/number/switch/select/textarea）、显式保存、最近错误/最近轮询；不包含集市与远程安装。
- 表单草稿（`ui/plugin_form.rs`）纯逻辑：默认值、required、number min/max、select 选项；password 未修改不提交（保留旧密钥），输入新值加密覆盖，点「清除」并保存即删除。

## 5. 给后续工单的接口

- **#18/#19（QuickJS 官方包）**：manifest/安装/配置/启停/共享卡片可直接复用 `plugins::{manifest,install,config,runtime::CardCache}`；QuickJS 事件可映射为 `Notification`/`Card` 并复用 `NotificationBus` 与 `shared_store().upsert`。HTTP 建议把现有 `QuickJsPlugin` 的 `HttpStub` 适配到 `HttpFetcher`，即可获得白名单、逐跳重定向与超时。
- **#20（集市）**：安装前权限页所需数据：`manifest.permissions.http.hosts`（区分字面量/`{{config.*}}` 派生）、`methods`、`config.fields`（含 `format:"url"` 与 password）、`apiVersion`；下载校验后调用 `install_from_zip`；`installed.json` 管理启停/版本。动态域名与 DPAPI 密钥已由本票处理，不需要集市重复实现。
- **#14（预览面板）**：`core::sources::status_card::shared_store().snapshot(Instant::now())` 现在包含性能/电量与插件卡片；插件卡片 `id` 为插件 id（`StatusCard.id` 已改为 `String`）。运行时的 `CardCache` 可按插件读取原始逐项 tone。

## 6. 手工验证清单

1. 在 `<data>/plugins/<id>/package` 放置含 `manifest.json` 的夹具包；写 `<data>/plugins/installed.json`（`enabled` 为 false 可先禁用）。
2. 启动应用 → 设置 → 插件：可看到名称/版本/间隔/最近错误；启用后运行时立即进行首轮采集（首轮基线不通知）。
3. 填配置并保存：`config.json` 只含非敏感字段，`secrets.bin` 为 DPAPI 密文；运行时重启。
4. 第二次采集满足 changed/threshold 后应产生气泡并进入历史；失败后按 60/120/…秒退避，恢复提醒一次。
5. 预览面板（#14 落地后）应能看到插件卡片；不打开预览也会主动刷新共享缓存。
