# Codex 用量（ai.codex-usage）

轮询 ChatGPT Codex 订阅额度（`/backend-api/wham/usage`），超过阈值时发一条**紧急**气泡。

## 数据来源

- `GET https://chatgpt.com/backend-api/wham/usage`
- 认证：`Authorization: Bearer <accessToken>` + `ChatGPT-Account-Id: <账号ID>`
- 只请求 `chatgpt.com`，方法仅 `GET`

响应 `rate_limit.primary_window.used_percent` 为主窗口已用百分比。

## 配置

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `accessToken` | password（必填） | — | Codex/ChatGPT access token；DPAPI 加密保存 |
| `accountId` | text（必填） | — | `ChatGPT-Account-Id` 头取值 |
| `threshold` | number（必填） | 80 | 已用率阈值（%），高于该值紧急提醒 |

轮询间隔固定 60 秒。

## 提醒规则

- 首次成功采集只建立基线，不提醒。
- `primary_window.used_percent > threshold` 时紧急提醒一次；持续期间不重复，解除后重新武装。
- 失败/恢复各提醒一次。

## 限制

- 只读主窗口（`primary_window`）；主窗口缺失（部分套餐只有 `secondary_window`）时不提醒。
- token 来自本机 Codex 登录，失效后走失败/恢复提醒，需要重新登录获取。
