# 迷你条透明样式只作用于自身 viewport 帧

Status: accepted

背景：迷你条以独立 viewport 显示，需要透明背景覆盖在任务栏上。原实现进入迷你条 viewport 时把 `panel_fill`、`window_fill`、`extreme_bg_color` 三项全局样式改为透明，且**从不恢复**。`Context` 的样式是全局共享的，于是根窗口之后创建的所有 viewport（插件配置弹窗、集市确认弹窗等）都继承透明填充，底色被掏空、文字直接压在桌面上无法阅读。

## Considered Options

- **继续全局设置透明、依赖各弹窗自行覆盖**：每个新弹窗都要记得恢复或覆盖三项颜色，漏一个就复现半透明底色。否决。
- **给迷你条改用独立的 `Context`**：隔离彻底，但迷你条与根窗口共享字体、纹理与数据，复制上下文代价与风险都过高。否决。
- **进入迷你条 viewport 时设透明、该帧结束恢复（采用）**：作用域收敛到迷你条自己的一帧，其他窗口不受影响。

## Consequences

1. `MiniBarShared` 拆分为 `ensure_font`、`apply_transparent_style`、`restore_style`：首帧保存原始三项颜色（`Mutex` 只写一次），随后每帧设透明、帧末恢复。
2. 移除原 `transparent_style` 布尔状态，改为保存并恢复具体颜色值，避免「恢复成硬编码值」带来的主题漂移。
3. 恢复放在迷你条 viewport 回调的末尾，与设置透明同处一个函数，中间无提前返回路径。
4. 插件配置弹窗、集市确认弹窗等根窗口 viewport 不再被污染，背景跟随深色/浅色主题。
5. 迷你条自身的 DWM 穿透与窗口样式不受影响（ADR-0026）。
