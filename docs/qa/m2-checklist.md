# M2 集成验收清单（#21）

日期：2026-12-02 · 集成分支：`m2-core` · 关联：issues #13–#21、`docs/plan.md` §8

## 自动化结果

| 项目 | 结果 |
| --- | --- |
| `cargo fmt -- --check` | 通过 |
| `cargo clippy --all-targets -- -D warnings` | 通过 |
| `cargo test` | 514 passed / 0 failed |
| `cargo test official_packs` | 11 passed（五家 AI 包夹具） |
| 官方天气夹具 | 8 passed（基线/变化/阈值/预警/失败恢复） |
| code review（Standards + Spec 两轴） | 已完成；凭据脱敏、协议文档、监控预览入口、官方包播种等已修复 |

## 冒烟记录（临时数据目录 + 实例后缀隔离）

- 首次启动播种 9 个官方包：五家 AI 余额全部安装但默认停用；四个天气包安装，仅 `official.weather-open-meteo` 默认启用；声明式运行时启动 count=1。
- 插件配置与凭据：password 字段走 DPAPI；错误信息中的 URL 已去除 userinfo/查询串（防和风 Key 等进入历史/状态）。
- 托盘右键"监控预览"与左键均进入预览面板；设置页插件区可启停/配置/查看最近错误。
- debug 构建三条气泡冒烟（M1 复测）：堆叠、动作、透明度正常。
- 资源：debug 运行 Working Set ≈ 138 MB（含插件运行时/采样线程）；release 口径沿用 M1 记录（≈129 MB），**仍未达 ≤60MB 目标**，列为遗留。
- 收尾：无 `HKCU\...\Run\BubbleTool` 残留；AUMID 快捷方式已清理；未误杀用户正在运行的 release 实例。

## 需人工验证（真实桌面）

- [ ] 首次启动后设置页天气包填入城市，等待 Open-Meteo 卡片出现在预览面板/插件页。
- [ ] AI 余额包填入真实 Key（DPAPI 掩码），触发阈值与 401 失败恢复。
- [ ] 和风有效 Key 下的城市解析、预警边沿；旧 v7 端点若下线需升级包。
- [ ] 预览面板：插件卡片点击定位插件设置、无插件占位行、Esc/失焦关闭、多插件滚动。
- [ ] 按键提示：Caps Lock/Insert 实际生效、管理员窗口限制、会话切换后钩子重建。
- [ ] 待办到期警告与免打扰/冷却交互；性能/电量阈值真实触发。
- [ ] 混合 DPI 副屏与托盘图标定位。

## 已知问题与遗留（建议后续工单）

1. **天气"温度骤变"未实现**：当前只有绝对高低温阈值；需要引擎增加 `delta` 触发或包内双变量比较。
2. **预览卡片保真**：所有插件卡统一占位图标、更新时间取全局快照时间；需卡片级 `updated_at`/icon 与动态 tone。
3. **StatusCard 双模型**：`plugins/card.rs` 与 `sources/status_card.rs` 各有一套并做转换，建议统一。
4. **电量"充满提醒默认关"** 未实现；预览未加"今日待办"卡（plan §2.6）。
5. 官方天气包需手动填城市；Open-Meteo 天气为 WMO 数字码，中文映射依赖宿主/后续 lookup。
6. OpenRouter/OpenAI 采用"花费阈值"语义（接口无余额），已在包 README 说明。
7. 预览面板为支持 Esc/失焦关闭会取得焦点（`with_active(true)`），与 M1 文档中"不抢焦点"的表述需以本节为准。
8. 官方包播种来源顺序：环境变量 `BUBBLETOOL_OFFICIAL_PLUGINS_DIR` > exe 同级 `plugins/official` > 源码树（开发期）；M4 安装器需把官方包目录随包分发。
