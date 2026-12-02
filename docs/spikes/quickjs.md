# Spike：QuickJS 插件运行时验证（M1-11）

状态：已结论 · 日期：2026-12-02 · 关联：[issue #11](https://github.com/janycode/bubble-tool/issues/11)、[ADR-0001](../adr/0001-plugin-model.md)、`docs/plugin-protocol.md` §5、`docs/plan.md` §5.12

结论：rquickjs 0.8.1 能支撑“每插件独立线程 + 独立运行时 + 同步宿主 API + 超时中断 + 内存限额”的底座。原型位于 `src/core/quickjs/`，9 个测试覆盖 issue 验收项，全部通过。两点必须按本文件调整：**宿主函数不得捕获 `Ctx`**；**内存限额改用自定义 allocator**（内置 `set_memory_limit` 的 OOM 不可观测）。

## 1. 依赖与模块加载

- 版本：`rquickjs = "0.8.1"`，features `default`（`classes`、`properties`）+ `allocator`。与参考项目 `D:\code\xiaotang-daozai` 的 0.8.1 一致，沿用其 `Runtime::new` / `set_memory_limit` / `set_max_stack_size` / `set_interrupt_handler` 用法；`allocator` 是本 spike 新增。
- 加载方式：`Module::declare(ctx, "main.js", source)` → `Module::eval()` → `Promise::finish::<()>()` → `module.get::<_, Option<Function>>("onStart" | "onPoll" | "onAction")`。导出函数存入全局 `__bubble_on_*`，后续每次调用重新取句柄（rquickjs 的 `Ctx` 生命周期不允许把 `Function<'js>` 存到 `with` 闭包外）。
- 单文件入口：不启用 `loader` feature，暂不支持 `import` 与顶层 `await`；顶层 `await` 会让 `Promise::finish` 返回 `WouldBlock`，按启动错误处理。多文件导入留给 M2/M3（启用 `loader` + 限定解析到插件包目录）。
- 参考项目是 `ctx.eval` 脚本 + 全局函数；本项目协议要求 ES Module 导出，所以用 Module API，其余运行时配置照搬。

## 2. 线程模型

```
宿主（UI/调度线程）               插件线程（每实例一条）
  QuickJsPlugin                      Runtime + Context + HostBridge
  ├─ commands: Sender<Command> ───▶  Start / Poll / Action(id) / Stop
  └─ events: Receiver<PluginEvent> ◀─ Ready / Started / PollFinished / ActionFinished
                                        Notification / Card / OpenUrl / Log / Error / Stopped
```

- `QuickJsPlugin::spawn(spec)` 立即返回；线程内创建 `Runtime`、`Context`、加载模块，然后发 `Ready { has_on_start, has_on_poll, has_on_action }`（加载失败发 `Error(Startup)` + `Stopped`）。
- `start()` / `poll()` / `action(id)` 只是往命令 channel 发消息；`poll` 完成发 `PollFinished { duration }`，失败发 `Error`，实例继续可用。
- `shutdown()` 发 `Stop` 并 join；`Drop` 只发 `Stop` 不 join，避免宿主退出被慢脚本卡住（最坏等一个超时周期）。正式集成应由插件管理器统一停用并 join。
- 宿主 API 全部同步：脚本调用期间只阻塞插件线程；事件在调用线程内同步 `send`，顺序稳定。
- 每个实例的 KV、模块状态、运行时完全独立；测试 `two_instances_run_independently` 验证一个死循环实例超时不影响另一实例继续轮询。

## 3. 宿主 API 绑定

两层结构（`src/core/quickjs/host.rs`）：

1. Rust 注册 `__bubble_host.*` 原生函数，参数/返回值均为 JSON 字符串；返回统一 envelope：`{"ok":true,"data":...}` 或 `{"ok":false,"error":"..."}`。
2. 求值一段 JS 前导脚本，把原生函数包装成协议要求的 `ctx.http.request/batch`、`ctx.storage.get/set/remove`、`ctx.notify`、`ctx.setCard`、`ctx.openUrl`、`ctx.log`，随后 `delete globalThis.__bubble_host`，脚本只能看到 `ctx`。

关键坑（已实测）：**Rust 闭包不能捕获 `Ctx`**。`Ctx: Clone` 会 `JS_DupContext`，而闭包又存放在该 context 的 JS 函数里，形成引用环；线程结束释放 `Runtime` 时 QuickJS 断言 `list_empty(&rt->gc_obj_list)` 失败，进程直接 abort。因此原生函数一律返回 envelope，错误解包/抛 `Error` 放在 JS 前导脚本里。

- `ctx.storage.get(key)`：缺失键返回 `undefined`（宿主绑定返回 `Option<String>`）；其余值按 JSON 往返。
- KV 上限：`BTreeMap<String, String>`，按 key+value 字节数累计，默认 1MB；超限抛 `Error`，本轮 poll 以脚本错误上报（未单独设错误类别）。
- `ctx.http.request/batch`：注入 `HttpStub` trait，默认 stub 返回空 200；batch 在 mock 阶段顺序执行、≤8 个，真实并发在 M3。
- `ctx.log(level, message)`：级别限 `debug/info/warn/error`，同时写 `tracing` 与 `PluginEvent::Log`。敏感信息打码的挂点在 `HostBridge::log` 入口，M2 接入。
- `ctx.notify` / `ctx.setCard`：即时做模型校验（severity/status/tone 枚举、actions ≤2、action 必须带 `openUrl` 或 `actionId`）。冷却、合并、免打扰、通道选择均为宿主策略，不在运行时。
- `ctx.openUrl`：暂限 `http(s)://`；M2 是否放开自定义协议需产品确认。

## 4. 中断、内存与错误隔离

### 超时中断

- `Runtime::set_interrupt_handler`：每次生命周期调用前重置 deadline（默认 30s，可配置）；handler 到期置 `interrupted` 标志并返回 `true`，QuickJS 抛不可捕获异常。
- 实测：150ms 超时的死循环在约 150ms 内被中断，宿主收到 `Error { kind: Timeout }`；**同一运行时随后仍可继续 poll**（再次超时而非崩溃）。模块顶层死循环同样受启动超时约束。
- 中断只在 JS 引擎执行字节码/job 时检查；宿主原生函数内部阻塞无法被打断。M3 的真实 HTTP 必须由宿主层保证超时（且只阻塞插件线程）。

### 内存限额（与参考项目不同的结论）

- 直接 `Runtime::set_memory_limit(64MB)` 能阻止继续分配，但 QuickJS 在 OOM 时抛出的异常对象本身也分配失败，rquickjs 侧只剩 `null` 异常值，宿主无法区分“内存超限”与“脚本抛 null”。
- 采用 `allocator` feature：实现 `LimitedAllocator` 包装 rquickjs 的 `RustAllocator`，分配前累计 `used`，超过 `spec.memory_limit_bytes` 返回空指针并置位 `exceeded`。错误归类优先看 `exceeded`，稳定得到 `Error { kind: MemoryLimit }`。
- 默认 64MB（含 Runtime/Context 基线）；测试 `memory_limit_terminates_script_without_crashing_host` 用默认 64MB 实测触发，耗时约 0.25s。`limit = 0` 沿用 QuickJS 语义表示不限制。
- OOM 后运行时可能处于不一致状态；本 spike 只保证“上报错误、宿主不崩溃、其他实例不受影响”。**M2 建议收到 MemoryLimit 后销毁并重建该插件运行时**，不要继续复用。
- `set_max_stack_size(512KB)`（QuickJS 默认 256KB），防深层递归打爆宿主栈；栈溢出同样表现为脚本错误。

### 错误隔离与日志

- 每个生命周期调用都在插件线程内捕获错误，转成 `PluginEvent::Error { kind, message }`；`message` 含 `Error: ...` 与 JS 堆栈（rquickjs `CaughtError` Display）。
- 线程体包 `catch_unwind`，Rust 侧 panic 转 `Error { kind: Panic }` + `Stopped`，不会拖垮进程。
- 错误类别：`Startup`（加载/绑定/缺少 onPoll）、`Script`（脚本异常或宿主 API 参数非法）、`Timeout`、`MemoryLimit`、`Panic`。宿主可据此做退避/禁用策略（M2）。
- 每次错误既发 `PluginEvent::Error`，也写一条 `tracing::warn!`（plugin id + kind + message），日志侧可直接观测。
- 事件 channel 当前无界；M2 需要限制并做丢弃计数，避免脚本刷 `notify` 打爆 UI 队列。

## 5. 测试覆盖（`src/core/quickjs/mod.rs`）

| 测试 | 覆盖 |
| --- | --- |
| `normal_poll_emits_notification_and_card` | ES Module 加载、onStart/onPoll/onAction、config、http.request、storage 跨轮持久化、notify/card/openUrl/log 事件 |
| `dead_loop_is_interrupted_by_timeout` | 150ms 超时中断、超时后运行时仍可复用 |
| `startup_timeout_interrupts_top_level_loop` | 模块顶层死循环受启动超时约束 |
| `two_instances_run_independently` | 两实例并行，一个超时不影响另一个 |
| `memory_limit_terminates_script_without_crashing_host` | 默认 64MB 限额触发、归类 MemoryLimit |
| `missing_on_poll_is_rejected_at_startup` | onPoll 必需，Startup 错误 + Stopped |
| `script_error_is_isolated_and_runtime_recovers` | 脚本异常堆栈可读、异常后下一轮恢复 |
| `http_batch_preserves_request_order` | batch 顺序与入参一致 |
| `storage_limit_blocks_oversized_writes` | KV 上限拒绝写入并抛错 |

fixture 位于 `src/core/quickjs/fixtures/`（normal/loop/top_loop/memory/boom/batch/no_poll/storage_limited）。

## 6. 给 M2/M3 的集成建议

1. **接口层**：保留 `PluginSpec` / `QuickJsPlugin` / `PluginEvent` 作为运行时边界；新增 `core/quickjs/manager.rs` 管理实例表、启停、配置变更重启、事件分发到通知/卡片/历史。UI 只消费事件，不直接触碰运行时。
2. **API 绑定草图位置**：`host.rs` 的 `PRELUDE_JS` + `install()` 是协议到原生函数的唯一映射点。M3 接真实 HTTP 时替换 `HttpStub` 为宿主代理（白名单、重定向复核、超时），保持“同步返回、JSON envelope”形态，脚本侧 API 不变。持久化 KV 时在 `HostBridge` 创建/退出处加载/落盘，协议字段不动。
3. **调度**：`Command::Poll` 由调度器按 `interval`（≥5s）投递；失败按指数退避（上限 10 分钟）由管理器实现；配置变更重建实例（协议要求）。
4. **线程收尾**：生产路径统一走 `shutdown()`（join），并在应用退出时逐个 join；`Drop` 只发 Stop 的宽松语义仅适合原型与测试。
5. **内存/超时**：保持 allocator 方案；把 64MB、30s 做成插件级可配置但对外不暴露关闭。Timeout 连续 N 次、MemoryLimit 一次即重启运行时并记录日志。
6. **升级 rquickjs**：0.15 已发布，但参考项目与本次验证均基于 0.8.x；升级单独评估，重点回归 Module API、interrupt handler 与 allocator 行为。
7. **敏感信息**：在 `HostBridge::log` 之前统一打码（token/密码/Authorization），HTTP 请求头不写日志；这也是协议 §8 的落点。

## 7. 与协议/计划的差异与待确认

- **onStart/onAction 也受同一超时约束**（协议只写 poll ≤30s）；实现上更安全，建议写入 M2 文档。
- **storage.get 缺失键**协议未定义，当前返回 `undefined`；需在插件开发文档中明确。
- **log 级别**协议未枚举，当前限 `debug/info/warn/error`。
- **openUrl** 当前只接受 http(s)，协议未限 scheme。
- **memory 限额口径**是 QuickJS 分配器字节数（不含宿主/线程栈）；M2 需要决定是否把 64MB 解释为“JS 堆”。
- **http.batch** mock 顺序执行；协议要求并发（≤8），留给 M3。
- 协议要求“单次 poll 超时 30 秒被中断”，当前默认值一致；测试用短超时验证机制，生产默认 30s。

## 8. M3-01 正式化结论（2026-12）

- **管理器**：`src/core/quickjs/manager.rs` 的 `QuickJsRuntime` 接管启用插件的实例表、interval 调度（manifest ≥5s）、30s 超时、64MB 限额与失败指数退避（上限 10 分钟，成功重置）；配置保存/启停通过 `reload()` 重建实例，应用退出走 `on_exit` + `Drop` 统一 `shutdown()` join。
- **宿主能力**：HTTP 复用声明式插件的 `HttpFetcher`（域名/动态 `{{config.x}}` 主机/方法/超时/逐跳重定向复核），`http.batch` 改为真实并发（≤8，结果顺序不变）；代理拒绝统一返回 `{ok:false,status:0,text}`，不中断脚本。KV 落 `state.json` 的 `storage` 字段（与运行状态共用一把锁，重启保留）；notify 映射为宿主通知（source=插件 id），卡片写入共享 `status_card`，openUrl 走系统默认浏览器，log 按级别写 tracing，最近错误写 state 供设置页摘要展示。
- **已知边界**：仅单文件入口（`entry` 默认 main.js），未启用 loader/import；通知动作的 `actionId` 尚未接入 `onAction` 按钮回调（#22 只保证 notify 送达）；内存限额仍是 QuickJS 分配器字节口径；rquickjs 仍为 0.8.x。
