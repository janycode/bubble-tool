# 任务栏图标归 AUMID 应用身份，需在窗口创建前注册并修复遗留快捷方式

Status: accepted

背景：设置窗口与 Nacos 控制台弹出后，任务栏按钮显示白底通用占位图而非应用 logo。用单一变量差分实验证明：进程调用 `SetCurrentProcessExplicitAppUserModelID` 后，顶层窗口的任务栏图标改由「AUMID 对应的应用身份」决定，窗口自身的 `WM_SETICON` 被系统忽略。该 AUMID 在本机解析不到可用图标，于是退化为占位图。同一进程、同一窗口，仅改 AUMID 即可在「exe 图标 / 占位图 / 其它应用图标」之间切换。

同时发现 `%APPDATA%\Microsoft\Windows\Start Menu\Programs` 下存在多个带同一 AUMID 的快捷方式，其中一个指向已删除的调试构建产物，本机对该文件只读不可写。

## Considered Options

- **补窗口图标（`.with_icon()`）或更换 eframe 版本**：窗口侧与 exe 资源均已核对正常，`WM_GETICON` 导出的是 logo；AUMID 生效后这些不再参与任务栏取图——否决。
- **在注册表写 `HKCU\Software\Classes\AppUserModelId\<AUMID>\IconUri`**：以四种写法（exe 路径、`exe,0`、ico、png）实测均不改变任务栏按钮图标，该键只影响通知身份——否决（但 `DisplayName` 仍写入，见 Consequences）。
- **删除失效快捷方式**：不删用户文件，且本机对目标文件无写权限无法执行；仅在脚本中做需要时人工介入的清理——不作为代码方案。
- **就地改写同 AUMID 的历史遗留快捷方式（采用）**：只更新目标 exe、描述与图标，保留原文件的其余属性（含 AUMID），不删除任何用户文件。
- **放弃 AUMID**：能换回正确任务栏图标，但 Toast 的归组与点击激活依赖它，通知会退化为 balloon——代价过大，否决。

## Consequences

1. `register_aumid()` 上移到 `main()` 的 `run_app()` 之前，确保第一个窗口创建前进程 AUMID 已生效；原先放在 `BubbleApp::new()` 内晚于主窗口创建。
2. `repair_legacy_shortcuts()` 枚举开始菜单 Programs 下的 `.lnk`，凡带本 AUMID 且目标缺失或不是当前 exe 的，就地改写为当前 exe。判定集中在 `needs_legacy_repair()`，读不到属性的条目跳过，其它应用的快捷方式不动。
3. 改写实现为「Load 原条目 → 覆盖目标/描述/图标 → Save 到临时文件 → rename 替换」；直接对原文件 `Save` 会被 Windows 拒绝。测试中发现 Shell 会把目标写回 8.3 短名形式，断言需容忍该差异。
4. 附带写入 `HKCU\Software\Classes\AppUserModelId\<AUMID>\DisplayName`，统一通知中心显示名；明确记录它不参与任务栏图标。
5. 若某台机器对遗留快捷方式确实无写权限（本次诊断机即如此），应用会记警告日志，仍需人工删除；代码路径不保证在所有环境下都能自愈，交付说明中必须如实告知。
