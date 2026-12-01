# 采用纯 Rust + egui/eframe，不使用 WebView

Status: accepted

本工具是常驻托盘的后台应用，需要托盘图标、透明置顶不抢焦点的多窗口气泡、全局键盘钩子、Win11 任务栏嵌入、DPAPI 等大量原生集成，参考项目 xiaotang-daozai 采用纯 Rust + egui 技术栈。我们决定沿用：eframe/egui 0.31（glow 默认、wgpu 回退）+ winit 0.30 + windows crate 0.58，界面全部自绘；设置窗口、预览面板、气泡、迷你条均为 egui viewport。

## Considered Options

- **Tauri 2**：HTML/CSS 的表现力与开发效率更好，但引入 WebView2 运行时依赖与体积；多视口气泡（透明、无激活、click-through）和 IPC 反而更绕，托盘/钩子仍要写 Rust——放弃。
- **原生 Win32 自绘**：性能与可控性最好，但 UI 开发效率过低，动画与表单都要手写——放弃。

## Consequences

UI 表现力受限于 egui，复杂动画需要自研弹簧系统（参考项目已有 anim/paint 实现可借鉴），社区主题资源少。换来单 exe 无 WebView 依赖、启动快、内存占用低、与 Windows 原生能力配合直接，符合常驻工具的定位。

## 实施记录（2026-12-01）

v1 实际只启用 glow 渲染器；wgpu 作为透明合成异常时的备选方案记录在 `docs/spikes/viewport.md`，尚未启用。原决定中的 glow 默认保持不变，此处修正“wgpu 回退”的表述。
