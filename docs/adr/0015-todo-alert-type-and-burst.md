# 待办通知类型与鬼畜合并

Status: accepted

背景：待办到期原来固定生成「警告」级通知，无法按条目区分轻重；同时「鬼畜模式」是 per-kind（kind=todo）的全局开关，无法逐条选择。用户希望每条待办可单独选择通知类型：提醒 / 警告 / 紧急 / 强烈（鬼畜）。

决定：

- `Todo` 增加 `alert` 字段（`TodoAlert`：`reminder` / `warning` / `urgent` / `intense`），默认 `reminder`，旧文件反序列化自动补默认。
- 前三种映射到既有 `Severity`（提醒 / 警告 / 紧急）；`intense`（强烈）= `Severity::Urgent` + 强制爆发。
- `Notification` 增加 `burst` 标志；`ReminderFilter::wants_burst` 对 `burst` 通知直接返回真，不受全局鬼畜开关与 `burst_kinds` 限制。全局开关仍控制其余提醒项的鬼畜。

## Considered Options

- **新增 `Severity::Intense` 级别**：会牵动排序、声音批次、自动消失时长与免打扰策略，改动面大且与其它来源的级别语义混淆——否决。
- **扩展 `burst_kinds` 为 per-todo**：需要把提醒项 id 从 `todo` 细化到 `todo#<id>`，影响历史/免打扰归属——否决。
- **通知携带 `burst` 覆盖标志（采用）**：复用现有爆发、冷却与免打扰策略，改动最小。

## Consequences

- 待办设置页新增类型选择，清单支持行内编辑标题、到期与类型。
- 「强烈」逐条生效，不依赖「实验性设置 → 鬼畜模式」总开关；总开关仍是其余提醒项的鬼畜总闸。
- 历史与冷却去重键不变（仍按待办 id），级别变化不影响既有去重。
