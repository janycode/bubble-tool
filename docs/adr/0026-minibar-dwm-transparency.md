# 迷你条启用 DWM 背景穿透，嵌入任务栏时透明

Status: accepted

背景：迷你条以纯文字覆盖在 Win11 任务栏空白区上，但窗口创建后 DWM 会为其填充不透明底色，在任务栏上形成一块可见背景（见需求 10 截图）。egui 侧已设置 `with_transparent(true)` 与三项透明色，但原生窗口仍需显式启用 DWM 穿透，且 owner 切换可能触发窗口重建后样式丢失。

## Considered Options

- **仅依赖 egui 的 transparent 标志**：只作用于渲染层，DWM 仍会填充窗口底色——不足，否决。
- **每帧重复设置 DWM 与 owner**：DWM 调用与 owner 切换开销不必要，且 owner 切换可能触发重建——否决。
- **窗口创建后一次性启用 DWM 穿透，owner 仅在变化时设置（采用）**：样式设置与定位都在补丁内按固定顺序执行，窗口重建时以新实例重新启用。

## Consequences

1. `MiniBarWindow` 新增 `transparent_enabled` 状态：首次 attach 且样式设置完成后调用 `DwmExtendFrameIntoClientArea`（四边 -1）与 `DwmEnableBlurBehindWindow`（整窗模糊、启用标志），仅执行一次。
2. `GWLP_HWNDPARENT` 保持「仅 owner 实际变化时设置」，避免每帧切换导致窗口重建；任务栏句柄失效时仍按既定回退策略处理。
3. 样式顺序固定为：安装子类 → 扩展样式 → DWM 穿透 → 定位，确保扩展样式不被 winit 后续写入覆盖。
4. 窗口重建（显示项、模式或 DPI 变化）产生新的 `MiniBarWindow` 实例，透明状态随实例重建自动恢复。
5. 测试断言透明参数（四边 -1、启用整窗模糊）与句柄未就绪时返回 Pending；真实透明效果依赖 Win11 窗口合成，需在真实桌面环境人工验证。
