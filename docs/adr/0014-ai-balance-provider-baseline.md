# AI 余量提供商集合与告警基线

Status: accepted

背景：AI 余额类插件的提供商数量与接口差异较大，轮询间隔、告警级别若不统一，会出现同一类事件在不同提供商下轻重不一。首个实例 id 命名规则确定后（ADR-0012），还需要固定官方支持范围。

决定：官方 AI 余量插件固定为 6 家——DeepSeek、OpenRouter、GLM、WorkBuddy、Codex、豆包；Claude 暂缓。全部轮询间隔 `60` 秒。仅「余量不足」阈值触发器使用 `critical`（紧急、常驻）；采集失败用 `warn`，恢复用 `info`。下架 Moonshot、硅基流动、OpenAI 三个官方包（已安装用户保留可用，不主动卸载）。

## Considered Options

- **保留全部历史提供商**：覆盖面广，但多数接口不稳定或缺少可靠余量字段，维护成本高——否决。
- **仅保留两家老包**：改动最小，但用户常用的 GLM/Codex/豆包/WorkBuddy 需要自建插件——否决。
- **固定 6 家 + 统一 60 秒与 critical 阈值**：覆盖主流账号，告警语义一致——采用。

## Consequences

- 官方包：`ai.deepseek-balance`、`ai.openrouter-usage`、`ai.glm-quota`、`ai.workbuddy-quota`、`ai.codex-usage`、`ai.doubao-quota`；后四者使用声明式 HTTP 与凭据字段（密码字段走 DPAPI）。
- 阈值触发器统一 `severity: critical`；失败/恢复级别不变，避免告警疲劳。
- 60 秒轮询对接口压力可控；同类多账号通过实例拆分（ADR-0012），告警互不影响。
- 天气类轮询基线同步下调为 600 秒（ADR-0010 相关文档），与 AI 余量分开维护。
- 集市索引与官方 README 同步新集合；测试夹具覆盖认证头、字段捕获与级别。
