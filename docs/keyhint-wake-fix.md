# 按键提示无法唤醒（隐藏窗口帧循环停滞）修复总结

> 状态：已实施并验证（2026-12-03）
> 日期：2026-12-03
> 诊断来源：`.workbuddy/memory/2026-12-03.md`
> 范围：批次一最小修复；批次二可观测性加固的评估与建议

## 1. 根因（已由实验证实）

主窗口隐藏（托盘常驻）后，eframe/winit 的帧循环停滞：

1. 应用隐藏主窗口后，winit 的 Windows 后端收不到系统生成的 `WM_PAINT`；
2. eframe 只在 `WindowEvent::RedrawRequested` 里执行 `App::update`（eframe 0.31.1 `native/run.rs`）；
3. 钩子线程命中规则后投递 `Hint` 并调用 `ctx.request_repaint()`；该调用只能唤醒事件循环，
   最终落到 `window.request_redraw()` → `RedrawWindow(RDW_INTERNALPAINT)`，隐藏窗口依然没有
   `WM_PAINT`，`update` 不执行，`Hint` 滞留 channel（`src/platform/win/keyboard.rs:319-324`）；
4. 只有用户与托盘/窗口交互（走 `UiWindow::poke()`，见 `src/platform/win/tray.rs:186-194`）
   或打开设置窗口后，帧循环才恢复，`poll_key_hints` 才会消费 channel 并提交策略。

仓库内已有同一结论与既有规避：

- `src/platform/win/win_util.rs:91-92`、`144-146`：明确写明隐藏窗口收不到 `WM_PAINT`，
  `request_repaint` 无法驱动 `update`；
- `src/platform/win/tray.rs:188-192`：托盘事件必须先 `poke`；
- `src/platform/win/metrics.rs:33`、`src/ui/preview.rs:377`：预览/采样同样绕开根窗口帧循环。

实验红绿对照：修复前钩子日志有「命中」、8 秒内无「已提交通知策略」；用托盘交互唤醒后
立即出现「已提交通知策略」与 `outcome=Shown`。

## 2. 对拟议方案的必要修正

### 2.1 「心跳线程每 500ms 调 `request_repaint()`」不能生效

它与钩子现有的 `wake` 走完全相同的路径，只会重复已经证明无效的唤醒：

- eframe 0.31.1：`UserEvent::RequestRepaint` → `RepaintAt` → `check_redraw_requests`
  → `window.request_redraw()`（`native/run.rs:241-290`）；
- winit 0.30.13：`request_redraw` 等价于 `RedrawWindow(RDW_INTERNALPAINT)`
  （`platform_impl/windows/window.rs:152-157`）；
- winit 源码注释明确：窗口必须可见才能收到 `WM_PAINT`
  （`platform_impl/windows/event_loop.rs:957`）。

因此心跳必须「制造一次真实重绘」，而不只是请求重绘。

### 2.2 可行做法：心跳向根窗口投递 `WM_PAINT`

- winit 的 `WM_PAINT` 处理会无条件发出 `RedrawRequested`
  （`platform_impl/windows/event_loop.rs:1276-1288`），eframe 收到后执行 `run_ui_and_paint` →
  `update()`；
- `PostMessageW` 只入队、不阻塞，可在钩子回调线程直接调用，不违反低级钩子的超时约束；
- 不改变窗口可见性，不闪任务栏、不抢焦点。

回退方案：复用已验证可用的 `UiWindow::poke()`。但它包含
`ShowWindow + 50ms sleep + SW_HIDE`，作为 2 Hz 心跳会造成任务栏按钮闪烁与焦点风险，
只适合事件驱动的兜底，不适合做心跳。

## 3. 批次一：最小修复（实施清单）

### 3.1 `src/platform/win/win_util.rs`：新增 `UiWindow::nudge`

```rust
/// 直接投递一条 WM_PAINT，让隐藏窗口也跑一帧。
///
/// winit 的隐藏窗口收不到系统生成的 WM_PAINT，`request_redraw` /
/// `request_repaint` 都无法驱动 `update`；winit 的 WM_PAINT 处理会无条件
/// 发出 `RedrawRequested`，eframe 据此执行一帧。仅唤醒，不改变可见性。
pub fn nudge(&self) -> bool {
    let Some(hwnd) = self.handle() else {
        return false;
    };
    unsafe { PostMessageW(hwnd, WM_PAINT, WPARAM(0), LPARAM(0)).is_ok() }
}
```

### 3.2 `src/app.rs`：新增独立心跳 `FrameHeartbeat`

- 持有 `Arc<UiWindow>`、`egui::Context`、停止标志与线程句柄；
- 线程每 500ms 执行一次：`ctx.request_repaint()` + `ui.nudge()`；不依赖 `update()` 是否在跑；
- `Drop` 置停止标志，线程最多 500ms 内自行退出（不 join，避免拖慢退出路径）；
- `BubbleApp` 增加字段持有它，保证与 App 同生命周期。

### 3.3 `src/app.rs`：接线

- `BubbleApp::new` 中先启动心跳，再把现有 `wake` 闭包（`src/app.rs:472-473`）改为：

```rust
let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
    ctx.request_repaint(); // 可见窗口的即时路径
    ui.nudge();            // 隐藏窗口：投递 WM_PAINT 立即催帧
});
```

- `Tray`、Toast、迷你条、`KeyHintService`（`src/app.rs:585`）继续共用同一个 `wake`，
  钩子命中后即时催帧；心跳作为所有后台轮询（插件、待办、性能、免打扰边界）的兜底。
- 保留 `update` 末尾的 `request_repaint_after(500ms)`（`src/app.rs:2233`），
  它仍是可见窗口的正常节奏；隐藏窗口由心跳接管。

### 3.4 `src/platform/win/keyboard.rs`：清理 `[DEBUG-k9x2]`

- 删除 `keyboard_proc` 里的每键 `debug!` 日志（`src/platform/win/keyboard.rs:311-312`）；
- 去掉 `[DEBUG-k9x2]` 标记，改为正式诊断注释；
- 注入放行开关按 §4.3 的结论保留为 debug-only，不进入设置页；
- `KeyEvent.injected` 仍由该开关决定是否放行注入键。

精确说明：`allow_injected` 在 release 下确实被常量折叠为 `false`；但两处 `debug!` 在
release 仍可被 `RUST_LOG=debug` 打开，每键日志既是噪声也有隐私风险，必须删除。

### 3.5 不改动的内容

- 不新增/修改 `settings.json` 字段，不做配置迁移；
- 不改通知策略、免打扰、冷却、合并、队列与系统通知回退；
- 不改气泡窗口创建与生命周期；
- 不恢复已停止的诊断实例与临时目录。

## 4. 批次二：可观测性加固（评估结论）

### 4.1 三段链路的受控诊断日志（推荐）

现状已有、均为 `debug` 级：

| 链路 | 位置 | 内容 |
| --- | --- | --- |
| 按键命中 | `src/platform/win/keyboard.rs` | `rule_id`（仅命中时，含 2 秒节流） |
| 提交通知策略 | `src/app.rs:1379-1386` | `rule_id` 与入队结果 |
| 策略处理结果 | `src/app.rs:2138-2148` | `source`、`title`、`outcome` |

建议：保留命中日志并统一 `target: "keyhint"`，提交日志同样加 target；策略结果本身是通用
日志，可在 `notification.source == KEYHINT_SOURCE` 时补一条 `target: "keyhint"`
的结果日志。这样 `RUST_LOG=info,keyhint=debug` 即可看到完整链路，且不记录任何按键内容。

### 4.2 设置页自检项（本轮不做）

需要把钩子阶段（`HookPhase`）、最近命中时间等跨线程状态暴露到 UI，并新增 i18n 文案与测试；
且设置窗口打开时帧循环必然运行，自检无法证明「隐藏窗口能被唤醒」。收益低于成本，列为后续可选。

### 4.3 注入键放行开关（不转正式配置）

结论：不写入 `settings.json`，不进入设置页。

- 正式配置意味着任何本机进程都可以用 `SendInput` 伪造按键触发气泡，形成通知骚扰面；
- 与「按键提示不记录、隐私优先」的产品定位冲突；
- 该能力只有诊断/回归测试需要。

建议保留为 debug-only 环境变量（`cfg!(debug_assertions)` 门控），release 不编译入口；
若你更倾向彻底删除，验证时改用物理按键即可，其余清单不变。

## 5. 验证清单

### 5.0 实施第 0 步：先验证 `nudge` 假设

在隔离实例中隐藏窗口，注入一次 Ctrl+C（或物理按键），确认 `update` 在无任何托盘/窗口交互的
情况下被驱动（日志出现「已提交通知策略」与 `outcome=Shown`）。若 `nudge` 无效，停止实施并
切回 `poke` 回退方案（事件驱动 + ≥1 秒去抖），不继续叠加改动。

### 5.1 隔离环境

```powershell
cargo build
$env:BUBBLETOOL_DATA_DIR = "$env:TEMP\bubble-tool-wake"
$env:BUBBLETOOL_INSTANCE_SUFFIX = "wake"
$env:RUST_LOG = "info,bubble_tool=debug,keyhint=debug"
$env:BUBBLETOOL_KEYHINT_ALLOW_INJECTED = "1"   # 仅 debug 构建、仅注入回归
.\target\debug\BubbleTool.exe
```

隔离数据目录中需先把 `keyhint.enabled` 置为 `true`（设置页操作或预置 `settings.json`）。
日常运行的 release 实例无需关闭，但它的按键提示同样会被触发（当前缺陷下不显示气泡）。

### 5.2 新场景（修复前红、修复后绿）

| 场景 | 期望 |
| --- | --- |
| 隐藏窗口按 Ctrl+C | 1 秒内出现气泡，无需先点托盘 |
| 隐藏窗口按 Ctrl+S | 同上 |
| 隐藏窗口按 Caps Lock | 显示「大写锁定：开/关」，连续两次文案交替 |
| 隐藏窗口按 Insert | 显示「插入/改写」，连续两次文案交替 |
| 静置 10 分钟后再按 Ctrl+C（含锁屏解锁后） | 仍立即出现气泡（心跳 + 钩子重建） |

每条用例检查日志顺序：命中 → 已提交通知策略 → `outcome=Shown`，且时间差在百毫秒级。

### 5.3 旧场景回归

| 场景 | 验证方式 |
| --- | --- |
| 设置页测试通知 | 打开设置 → 发送测试通知 → 气泡正常 |
| 后台来源通知 | 隐藏窗口下等待待办提醒（或天气插件下一次轮询）→ 气泡正常 |
| 免打扰静默 | 暂停 1 小时 → 发测试通知 → 无气泡，历史记录免打扰抑制，日志 `SuppressedDnd` |
| 30 分钟冷却 | 以单元测试为准（`policy.rs` 冷却用例） |
| 同源合并 | 以单元测试为准（`policy.rs` 合并用例） |
| 队列溢出 | 以单元测试为准（`policy.rs` 溢出淘汰用例） |
| 系统通知回退 | 设置页发送系统测试通知 / `--test-toast` → Toast 或 balloon 正常 |
| 托盘预览、迷你条、Toast 点击 | 均能正常唤出预览面板，无闪窗或焦点异常 |

### 5.4 自动化

- `cargo test`：全部通过（含现有 43 项按键提示与策略测试）；
- 新增 `UiWindow::nudge` 无句柄返回 `false` 的小单测；
- `cargo clippy --all-targets`（若仓库当前无告警基线，则至少确认本次改动无新增告警）。

## 6. 风险与回滚

| 风险 | 说明与应对 |
| --- | --- |
| 依赖 winit 对 `WM_PAINT` 的内部映射 | `Cargo.lock` 锁定 winit 0.30.13；升级 winit 时必须复跑 §5.0。失效则切 `poke` 回退 |
| 隐藏时 2 Hz 帧开销 | 与现有 `request_repaint_after(500ms)` 的设计意图一致；实施后实测 CPU，异常则把心跳降到 1 Hz |
| 心跳线程生命周期 | Drop 置停止标志，线程最多 500ms 自行退出；不 join，不影响退出速度 |
| 隐私 | 删除每键日志，仅保留命中/提交/结果（无按键内容、含节流） |
| 回滚 | 只涉及 `win_util.rs`、`app.rs`、`keyboard.rs` 三个文件，无配置迁移、无数据变更 |

## 7. 实施结果（2026-12-03）

按推荐项实施：`nudge` + 500ms 心跳；`target: "keyhint"` 三段日志；注入开关保留为
debug-only；ADR 未新增，约束记录在 `UiWindow::nudge` 与心跳的代码注释中。

隔离实例验证（debug 构建，独立数据目录与实例后缀，窗口全程隐藏、未与托盘/窗口交互）：

```text
09:00:30.632105Z DEBUG keyhint: 按键提示命中 rule=copy
09:00:30.635771Z DEBUG keyhint: 按键提示已提交通知策略 rule=copy
09:00:30.635997Z DEBUG BubbleTool::app: 通知策略处理完成 source=keyhint ... outcome=Shown
09:00:30.636005Z DEBUG keyhint: 按键提示策略结果 outcome=Shown
```

命中到提交间隔约 3.7ms，气泡窗口随后创建，证明隐藏窗口已被心跳/即时唤醒可靠驱动。
`cargo test` 全部通过（784 项主程序测试），`cargo build` 与 `cargo fmt` 通过。

## 8. 第二次根因：系统界面窗口被误判为「全屏程序」（2026-12-03 追加）

用户复测反馈「点一下 Windows 任务栏后快捷键才出气泡」。隔离环境无法直接复现，
但通过受控实验定位到真正的根因，与帧循环无关：

- 本机 `GetForegroundWindow()` 会返回铺满显示器的系统界面窗口：
  `Windows.UI.Core.CoreWindow`，进程为 `LockApp`（标题「Windows 默认锁屏界面」）
  或 `TextInputHost`（标题「Windows 输入体验」）。
- `session::is_fullscreen` 只按「类名 + 矩形覆盖 + 非最大化」判定，
  这些系统窗口类名不在 `SHELL_CLASS_NAMES` 里，于是 `fullscreen=true`。
- 免打扰规则：全屏 → 提醒级静默。按键提示是提醒级，被
  `SuppressedDnd { reason: Fullscreen }` 抑制，所以「命中并提交」却没有气泡。
- 点击任务栏后前台变成 `Shell_TrayWnd`（已在排除名单），全屏判定转 false，
  按键提示恢复 —— 与用户描述完全一致。

证据（修复前，隔离实例）：

```text
11:06:11.186 INFO keyhint: 按键提示命中 rule=copy
11:06:11.187 INFO keyhint: 按键提示已提交通知策略 rule=copy
11:06:11.187 INFO keyhint: 按键提示策略结果 outcome=SuppressedDnd { reason: Fullscreen }
```

修复：`session.rs` 新增 `SYSTEM_SURFACE_PROCESSES` 与 `is_system_surface_process`，
在 `is_fullscreen` 判定前按**进程映像名**排除锁屏 / 输入面板 / 开始菜单 / 搜索等宿主。
用进程名而不是类名，避免把真实 UWP 应用（同为 `Windows.UI.Core.CoreWindow`）一并排除。

修复后同一场景：

```text
11:18:16.282 INFO keyhint: 按键提示策略结果 outcome=Shown
```

另注：`is_locked()` 依赖 `OpenInputDesktop`，本机在注入输入后会出现约 30 秒的
`ACCESS_DENIED` 假阳性（表现为 `SuppressedDnd { reason: LockScreen }`）。
它不影响真实按键场景，本次未改动；如后续复现锁屏误判再单独处理。
