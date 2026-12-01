# Spike：气泡窗口（deferred viewport）验证结论（M1-02）

状态：已结论 · 日期：2026-12-01 · 关联：[issue #2](https://github.com/janycode/bubble-tool/issues/2)、`docs/plan.md` §2.2/§5.2、`docs/adr/0002-rust-egui-stack.md`

结论：**用 eframe 0.31 的 deferred viewport 承载独立气泡窗口可行**，配合 Win32 子类化与 DWM 合成可做到透明、无边框、置顶、不抢焦点、阴影留白穿透。已在 2560×1440 / 150% 缩放的 Windows 11 桌面上用截图冒烟验证：气泡出现、悬停暂停、移开后恢复计时并自动消失。

## 实现结构

- `BubbleManager` 每帧为每条活动气泡注册 `ctx.show_viewport_deferred`；窗口标题唯一（`BubbleTool-Bubble-<serial>`），`BubbleWindow` 用它 `FindWindowW` 找到 HWND 后接管。
- 接管后补三件事：
  1. `WS_EX_NOACTIVATE` + `WS_EX_TOOLWINDOW`，去掉标题栏/边框样式（winit 在 viewport 下仍带 `WS_CAPTION` 等，客户区会偏小）；`WM_MOUSEACTIVATE → MA_NOACTIVATE` 双保险；每帧 `apply_style` 兜底，因为 winit 会在显示/属性变化时重写样式。
  2. 子类化 `WM_NCHITTEST`：命中矩形（卡片）返回 `HTCLIENT`，阴影留白返回 `HTTRANSPARENT`（跨进程穿透；同进程多气泡重叠需自行分发，#4 注意）。
  3. 物理像素 `SetWindowPos(HWND_TOPMOST)`，避开逻辑点换算的舍入误差。
- 逐像素 alpha：`DwmEnableBlurBehindWindow`（空区域）+ `DwmExtendFrameIntoClientArea(-1)`；窗口背景清成全透明（`App::clear_color` 返回 `[0,0,0,0]`）。
- 动效：`ui::anim::Spring` 二阶弹簧（移植参考项目 anim.rs），入场滑入+淡入、退场滑出+淡出，目标可打断不跳变。
- 生命周期：`ui::bubble::life::BubbleLife` 状态机（提醒级 6s），入队/悬停/关闭都由纯逻辑驱动，便于测试。

## 踩到的坑

1. **glow 不支持透明窗口**：eframe 会打印 `Cannot create transparent window: the GL config does not support it`。实测通过 DWM blur-behind + 框架延伸后仍能正确合成（截图验证透明与圆角阴影），故保留 glow。若后续出现合成异常，备选是切 wgpu 渲染器（DX12）。
2. **无激活窗口收不到 `PointerGone`**：egui 的 `pointer.hover_pos()` 会长期停留在最后位置。最初把「原生光标判定 OR egui 指针」做回退，导致悬停永远为真、气泡永不消失。**必须**在窗口就绪后只用 `GetCursorPos` 原生轮询；egui 指针只作为窗口未 attach 时的临时回退。
3. **静止后无帧**：悬停期间不能只依赖输入事件唤醒，展示期固定 `request_repaint_after(250ms)`，悬停进入/离开与倒计时都靠它推进。
4. 阴影留白的命中不可依赖 winit，必须子类化处理；`HTTRANSPARENT` 只对跨进程下层窗口生效。
5. 调试构建是控制台子系统，冒烟时会带一个 console 窗口；发布构建 (`windows_subsystem = "windows"`) 无此问题。

## 验证方式

调试构建带 `--test-bubble`（仅 debug 生效）启动即发一条测试通知；测试脚本启动应用、移动系统光标进出气泡、截屏并核对日志时间线（Entering → Shown → hover paused → Exiting → 消失）。测试数据目录通过 `BUBBLETOOL_DATA_DIR` 指向临时目录，settings 里 `autostart=false`，避免写真实启动项。

## 给后续工单的结论

- #3：布局函数已按「工作区 + 逻辑尺寸 + scale」建模，增加九宫格分支即可；窗口查找/样式/physical 定位可直接复用。
- #4：`BubbleManager` 当前单气泡复用（新通知打断旧气泡）。三条堆叠需要扩展为按序管理多条 `ActiveBubble`；命中矩形需处理同进程窗口重叠。
- #5：策略引擎应插在 `NotificationBus` 与 `BubbleManager` 之间；本工单未做队列/合并/冷却。
