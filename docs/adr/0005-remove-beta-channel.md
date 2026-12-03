# 移除 beta 更新通道但保留验签串格式

Status: accepted

背景：用户确认不发布 beta 版本，要求移除 beta 选项。

## Considered Options

- **从清单模型彻底删除 channel 并变更验签串**：会导致历史清单验签失败，破坏已发布的签名工具链——否决。
- **移除 UI 与枚举分支，保留 channel 字段与 `version|sha256|channel` 验签串，值固定 stable**——采用。

## Consequences

- `UpdateChannel` 仅剩 `Stable`；历史配置中的 beta 在加载时迁移为 stable，序列化固定 `"stable"`。
- beta 规范串的签名清单会被拒绝；既有 stable 清单验签与自更新流程零变更。
- 关于页以徽标突出稳定通道，不再提供切换项。
