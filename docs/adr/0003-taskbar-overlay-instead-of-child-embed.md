# 任务栏覆盖层代替子窗口嵌入

Status: accepted

> _Contradicts ADR-0002（其中把「Win11 任务栏嵌入」列为选用 egui/原生集成的理由之一），但值得重新讨论，因为实测表明 Win11 任务栏的 XAML 内容层会盖住 `Shell_TrayWnd` 子窗口，子窗口方案在该平台上不可行；ADR-0002 的技术栈结论不受影响，仅修正「嵌入」的实现机制表述。_

迷你条要显示在 Win11 任务栏「小组件与开始按钮之间」的空白区。初版（#26）用 `SetParent` 把迷你条窗口改成 `Shell_TrayWnd` 的 `WS_CHILD` 子窗口、按客户区坐标摆放。本机实测（Windows 11 build 26300）发现：窗口树里子窗口确实存在、可见、z 序第一、坐标正确，但屏幕上完全不可见——Win11 任务栏的 XAML 内容层（`Windows.UI.Composition.DesktopWindowContentBridge`，覆盖整条任务栏）合成在所有子窗口之上。同机 TrafficMonitor 在同一空白区显示正常，其窗口是顶层 popup（`WS_POPUP | WS_EX_TOOLWINDOW | WS_EX_LAYERED`），并非任务栏子窗口。

## Considered Options

- **继续 WS_CHILD 嵌入**：结构最简单、随任务栏裁剪/隐藏天然正确；但 Win11 XAML 内容层覆盖子窗口，实测不可见，且没有可靠的 z 序手段压过合成层——放弃。
- **顶层覆盖层**：`WS_POPUP + WS_EX_TOPMOST + WS_EX_TOOLWINDOW + WS_EX_NOACTIVATE`，屏幕坐标定位到任务栏空白区，`GWLP_HWNDPARENT` 关联任务栏（owned 窗口始终在 owner 之上）。需要自己管理显隐：任务栏自动隐藏缩回（探测 `visible`）或前台全屏应用时 `SW_HIDE`，恢复时 `SW_SHOWNOACTIVATE`——采用。

## Consequences

- 迷你条不再被任务栏裁剪，需要显式跟随任务栏几何与可见性：几何（位置/尺寸/DPI/可见性）每帧廉价刷新，UIA 锚点仍限频；探测失败回退悬浮并提示。
- 覆盖层默认停靠右侧（贴开始按钮），避开常见驻留任务栏左侧的第三方工具（如 TrafficMonitor）；设置页可切换左/右。
- 任务栏自动隐藏缩回或前台全屏应用时暂时隐藏（悬浮模式同样遵守），任务栏重新可见后自动恢复。
- 依赖非官方窗口行为：系统更新若改变任务栏布局/合成方式，覆盖层仍会置顶显示在空白区，最坏情况是位置漂移，由探测兜底回退悬浮。

## 实施记录（2026-12-03）

v0.1.6 落地：`src/platform/win/minibar.rs` 改为顶层 popup + owner 关联；`TaskbarWatcher::refresh` 拆分为几何每帧 + UIA 限频；`MiniBarPlacement::Hidden` 表达暂时隐藏。真机验证：默认右侧显示在开始按钮左侧，左侧选项显示在小组件右侧，悬浮模式不受影响。
