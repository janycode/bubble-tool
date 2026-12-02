# M3 集成验收清单（#28）

日期：2026-12-02 · 集成分支：`m3-core` · 关联：issues #22–#28、`docs/plan.md` §8

## 自动化结果

| 项目 | 结果 |
| --- | --- |
| `cargo fmt -- --check` | 通过 |
| `cargo clippy --all-targets -- -D warnings` | 通过 |
| `cargo test` | 614 passed / 0 failed |
| `cargo build --release` | 通过，0 警告 |
| code review（Standards + Spec 两轴） | 已完成；Jenkins 冷却键拆分、Nacos 失败/恢复通知、interval 配置生效、迷你条异常数、术语统一已修复 |

## 冒烟记录（临时数据目录 + 实例后缀隔离）

- 首次启动播种 11 个官方包（9 声明式 + 2 QuickJS）；仅 `official.weather-open-meteo` 默认启用。
- QuickJS 运行时启动 count=0（Nacos/Jenkins 默认停用，需用户配置后启用）；声明式运行时 count=1（天气）。
- debug 运行 Working Set ≈ 144 MB（含插件运行时/采样/迷你条）；release 资源口径沿用 M1/M2（≈129 MB），≤60MB 目标仍未达成（遗留）。
- 收尾：无 `HKCU\...\Run\BubbleTool` 残留；AUMID 快捷方式已清理；未干扰用户正在运行的 release 实例。

## 本轮新增能力

- **QuickJS 正式化**：manifest kind=quickjs/入口校验、每插件线程调度（interval≥5s，支持配置 `interval` 覆盖 5–3600）、30s 超时、64MB 限额、失败退避 10 分钟、配置变更重启；HTTP 白名单/动态主机/方法/超时/逐跳重定向复核、batch≤8；KV 持久化；通知/卡片/openUrl/日志接入现有链路。
- **官方 Nacos 插件**：v3 登录/TTL 重登、前缀回退、服务→实例扇出、边沿告警、首轮静默、过滤与部分失败容错；失败/恢复各提醒一次。
- **官方 Jenkins 插件**：递归发现（深度 6/2000/300s 缓存）、构建开始/结束、commit 去重、首轮静默；开始/结束使用独立 dedupKey（避免 30 分钟冷却吞掉结束提醒）。
- **迷你条**：悬浮模式（CPU/内存/网络/电量，1 Hz，点击开预览）与 Win11 任务栏嵌入 best-effort（UIA 探测左侧空白区，失败自动回退悬浮）；显示项扩展天气/AI 余额/待办/Nacos 异常数/Jenkins 失败数。

## 需人工验证（真实桌面/真实服务）

- [ ] 真实 Nacos 3.x（及 2.x v3 兼容）：登录、TTL 重登、命名空间/集群过滤、实例上下线边沿。
- [ ] 真实 Jenkins（含 Folder/MultiBranch）：发现、开始/结束通知、commit 去重、失败恢复。
- [ ] 设置页配置 Nacos/Jenkins/天气/AI 包（DPAPI 密码掩码），启用后卡片出现在预览与迷你条。
- [ ] 迷你条：开关/显示项排序/悬浮与嵌入切换、任务栏自动隐藏与 150% DPI、关闭小组件场景。
- [ ] QuickJS 包启停/配置保存后重启、错误展示；退出时长脚本 join 体感。
- [ ] 通知冷却/免打扰与插件失败/恢复的交互。

## 已知问题与遗留

1. QuickJS 通知的 `actionId` 动作尚未接入回调（按钮目前仅支持 openUrl）。
2. 日志脱敏仅覆盖 URL 中的凭据，脚本自由文本中的任意 token 模式未覆盖。
3. 任务栏嵌入为非官方 API，仅适配主屏底部任务栏；系统更新可能失效（自动回退悬浮）。
4. 迷你条插件摘要仍按卡片行序取值（耦合插件卡片格式）；卡片级图标/更新时间缺失（M2 遗留延续）。
5. 代码味道遗留（judgement）：manager 失败记账重复、官方包测试辅助重复、Jenkins/Nacos JS 状态复制、taskbar probe 未用字段、settings.rs 体量过大。
6. Nacos/Jenkins 轮询间隔现由配置 `interval` 生效（5–3600；Jenkins 10–3600），README 需随下一轮文档同步。
7. 资源占用目标（≤60MB）未达成，需重新评估口径或专项优化。
