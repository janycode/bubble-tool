# 迷你条纯文字与双层反色

Status: accepted

背景：用户要求迷你条与任务栏覆盖只保留文字，并按背景明暗自动反色，同时每项文字颜色可手动设置。

## Considered Options

- **保留背景/描边并叠加自动反色**：视觉仍与任务栏冲突，且透明度边界难控——否决。
- **两种模式去掉背景与线条，仅绘制文字**：悬浮按系统主题反色，任务栏覆盖按任务栏明暗反色，手动颜色优先——采用。

## Consequences

- 新增 HKCU 注册表读取（`SystemUsesLightTheme` / `ColorPrevalence` / `AccentColor`）与系统字体枚举；探测失败回退系统主题/内置字体。
- 配置新增 `minibar_item_colors`、`minibar_font_family`、`minibar_font_size`（9–16pt）、`minibar_auto_color`（默认 true），均 serde 兼容旧配置。
- 任务栏明暗判定与 plan.md §2.2 的主题口径并存：主题仍作用于气泡与设置窗口。
