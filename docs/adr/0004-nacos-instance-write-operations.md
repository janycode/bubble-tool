# Nacos 实例上下线写操作纳入 v1

Status: accepted

背景：v1 原定不做 Nacos/Jenkins 写操作（plan.md §1）。用户要求监控卡片能直接操作实例上线与下线。

## Considered Options

- **维持只读，仅跳转 Nacos Web 控制台**：权限边界最小，但无法在卡片内完成操作——否决。
- **纳入 v1 写操作**：以显式开启、二次确认、操作留痕三项约束实现；API 固定 `PUT /v3/console/ns/instance`（console 前缀），403 不自动降级 admin——采用。

## Consequences

- manifest 方法白名单扩展至 PUT，但仅 QuickJS 插件可声明；声明式 pipeline 仍只允许 GET/POST，写请求只能经 QuickJS `onAction` 在二次确认后触发。
- 插件权限边界扩大，依赖插件配置 `allowWrite`（默认 false）与宿主内联二次确认双重兜底；失败不自动重试，写警告通知与插件日志。
- 通知历史记录写操作结果；凭据不得进入日志与错误文案。
