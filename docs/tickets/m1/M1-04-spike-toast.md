# M1-04 Spike：WinRT Toast AUMID 与点击回调

状态：待开始 · 估算：1d · 依赖：M1-01

## 目标

验证系统通知通道：以非打包（unpackaged）方式注册 AUMID 并发送 WinRT Toast，通知进入操作中心，点击可回调应用。

## 需要验证

1. AUMID 注册方式：开始菜单快捷方式（System.AppUserModel.ID）与注册表方式的可行性，安装版与便携版分别验证
2. 发送 Toast（标题/正文），确认在通知中心可见、专注助手可抑制
3. 应用运行时点击通知的 Activated 回调（打开预览面板的入口）
4. Toast 声音（默认/静音）控制方式
5. 注册失败/不可用时的判定信号，供回落 Shell_NotifyIcon 气泡（M1-12 实现）

## 产出

- `platform/win/toast.rs` 原型 + 结论文档 `docs/spikes/toast.md`
- 明确 AUMID 命名（`JiangYuan.BubbleTool`）与安装器需配合的步骤清单

## 验收标准

- [ ] 安装版（存在快捷方式）与便携版（无快捷方式）各自的可达路径有结论
- [ ] Toast 出现在通知中心，点击后应用收到 Activated
- [ ] 声音控制可生效（默认音/静音二选一即可）
- [ ] 注册失败的检测方式明确，写入结论文档

## 实现要点

- windows crate 的 `Windows.UI.Notifications`、`ToastNotificationManager`
- 快捷方式创建需 COM（IShellLink + IPropertyStore），可放到安装器或首次运行逻辑
- 便携版若无法可靠注册，则明确走 balloon 回退，不当成缺陷
