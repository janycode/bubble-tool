# M1 集成验收清单（#12）

日期：2026-12-01 · 集成分支：`m1-core`（含 code review 修复提交 `b1f16b4` 及其后续） · 参考：`docs/plan.md` §8、issues #1–#12

## 自动化结果

| 项目 | 结果 |
| --- | --- |
| `cargo fmt -- --check` | 通过 |
| `cargo clippy --all-targets -- -D warnings` | 通过 |
| `cargo test` | 298 passed / 0 failed |
| `cargo build --release` | 通过（release 警告已清零） |
| 单元覆盖 | 布局九锚点/多屏/DPI、策略合并/冷却/队列、DND 4 状态 × 3 级别、历史映射、声音批次/静默、Toast 静音 XML、气泡 attach 超时回退、专注助手状态映射 |

## 冒烟记录

- `--test-stack`（debug）：三档气泡按底部锚点堆叠显示，动作按钮、合并计数、半透明卡片正常（截图核对）。
- 声音批次：三条同时送达只播放一次最高级别（日志 `batch ... severity=Urgent`）。
- 托盘图标、单实例、自启注册：启动与退出后无 `HKCU\...\Run\BubbleTool` 残留。
- AUMID：首次运行自动创建开始菜单快捷方式，冒烟后已清理；Toast 通知器初始化成功。
- 数据目录仅使用临时 `BUBBLETOOL_DATA_DIR`，未污染 `%APPDATA%`。

## 资源实测（Working Set）

- debug，`--test-stack` 三条气泡：约 144.7 MB
- release，空闲（无气泡）：约 129.4 MB
- release，三条气泡：约 126.1 MB

结论：**未达到 plan §3 的 ≤60MB 目标**。Working Set 含 GPU/共享映射，建议后续用私有内存复核并重新评估目标；列入遗留项。

## 需人工验证（真实桌面）

- [ ] 托盘左键唤出设置（M1 占位）、右键菜单各项；暂停子菜单勾选与 tooltip 状态。
- [ ] 气泡悬停手感、关闭按钮、动作按钮打开浏览器、阴影留白点击穿透。
- [ ] 设置页九宫格/透明度/警告时长/声音试听/历史筛选与清空。
- [ ] 系统通知：Toast 出现在通知中心、点击打开设置、静音开关生效、Toast 不可用时 balloon 回退。
- [ ] 锁屏（Win+L）三级静默与解锁恢复；全屏视频/游戏规则与紧急转系统通知。
- [ ] 副屏跟随鼠标与 100%/150% 混合 DPI 真实定位。
- [ ] 键盘提示（M2 范围）与任务栏嵌入（M3 范围）不在本清单。

## 已知问题与决策记录

1. glow 渲染器会打印 `Cannot create transparent window`，但 DWM 合成下透明度正常（`docs/spikes/viewport.md`）；wgpu 为备选未启用（ADR-0002 已注明）。
2. 策略链为「合并 → 冷却」，与 plan 旧顺序不同；原因与结论已回写 plan §5.3。
3. 专注助手识别为最佳努力（`SHQueryUserNotificationState`），部分系统版本可能只能依赖 Toast 自身的免打扰行为。
4. 左键单击在 M1 唤出设置窗口，预览面板按计划在 M2 实现。
5. SystemDelivered(Failed) 现在记录为抑制原因 `system_failed`；不产生送达记录。
