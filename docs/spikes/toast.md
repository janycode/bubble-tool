# Spike：系统通知通道（WinRT Toast）验证结论（M1-09）

状态：已结论 · 日期：2026-12-01 · 关联：[issue #9](https://github.com/janycode/bubble-tool/issues/9)、`docs/plan.md` §2.3、`src/platform/win/toast.rs`

结论：**非打包（unpackaged）应用发送 WinRT Toast 可行**，前提是注册 AUMID（开始菜单快捷方式 + `System.AppUserModel.ID`）。Toast 不可用或发送失败时按 Toast → 托盘 balloon 顺序回退；点击 Toast 在应用运行时会打开设置窗口。

## AUMID 注册

- AUMID：`JiangYuan.BubbleTool`；快捷方式：`%APPDATA%\Microsoft\Windows\Start Menu\Programs\气泡工具 Bubble Tool.lnk`。
- 首次运行调用 `register_aumid()`：
  1. 用 `IShellLinkW` 创建指向当前 exe 的快捷方式；
  2. 通过 `IPropertyStore` 写入 `PKEY_AppUserModel_ID`；
  3. `SetCurrentProcessExplicitAppUserModelID` 把本进程 Toast 归到同一 AUMID。
- 通知中心显示的应用名来自该快捷方式；删除快捷方式会导致 Toast 发送失败，从而触发回退。

## 可用性与回退

- `ToastNotifier::Setting()` 为 `Enabled` 时视为可用；未打包应用在首次 Toast 前可能返回 `E_ELEMENT_NOT_FOUND`，实现按"可用并尝试发送"处理。
- 发送失败重试一次；仍失败则回退托盘 balloon（`Shell_NotifyIconW` NIF_INFO）。连续失败达到阈值后，本次运行内不再尝试 Toast（只走 balloon）。
- 诊断开关 `BUBBLETOOL_DISABLE_TOAST`：设置任意值强制 Toast 不可用，用于验证回退路径。
- 便携版（无安装器创建快捷方式）首次运行也会尝试自建快捷方式；无权限或被阻止时静默回退 balloon，不影响应用其余功能。

## 点击与声音

- Toast 的 `Activated` 事件由 `WinToastSender` 持有处理器并在退出时注销；点击后唤出设置窗口。
- 默认播放系统提示音；设置页"系统通知静音"勾选后 Toast XML 增加 `<audio silent="true"/>`。
- 应用内音效只为气泡与 balloon 回退播放，Toast 送达不再叠加应用音效（避免双响）。

## 已知限制

- 全屏/锁屏下 Toast 的行为由系统决定；本应用在锁屏时会先静默，不会把消息交给系统通道。
- Toast 内嵌动作按钮不在 v1 范围，点击仅打开设置窗口。
