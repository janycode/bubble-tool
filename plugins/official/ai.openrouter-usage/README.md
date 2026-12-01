# OpenRouter 用量（ai.openrouter-usage）

轮询 OpenRouter API Key 的**本月花费**，超过阈值时发一条警告气泡。声明式插件，无代码。

## 数据来源与语义

- `GET https://openrouter.ai/api/v1/key`
- 认证：`Authorization: Bearer <API Key>`
- 只请求 `openrouter.ai`，方法仅 `GET`（manifest `permissions.http`）

响应示例（节选）：

```json
{
  "data": {
    "label": "sk-or-v1-...",
    "limit": 50,
    "limit_remaining": 42.5,
    "usage": 7.5,
    "usage_daily": 0.4,
    "usage_weekly": 2.1,
    "usage_monthly": 7.5
  }
}
```

捕获 `data.usage_monthly`（当前 UTC 月该 Key 已用额度，单位美元），卡片显示「本月已用」。
阈值使用「高于」（`>`），因此本包是一个**花费阈值**插件，不是账户余额插件。

## 为什么不是余额

OpenRouter 的 `/api/v1/credits` 需要 **management key**，且只返回 `total_credits` 与
`total_usage` 两个累计值，没有可直接读取的剩余额度字段；普通调用 Key 请求它会被拒绝。
`/api/v1/key` 的 `limit_remaining` 只有在给 Key 设置了额度上限（`limit`）时才是数字，
无限额 Key 返回 `null`。为了对所有 Key 都可用，本包使用每月自动重置的 `usage_monthly`
做花费提醒。

如果你在 OpenRouter 控制台给 Key 设置了额度，可以自行复制本包，把阈值触发器改为
`{{remaining}}` `<` 阈值，并把 capture 改为 `"remaining": "$.data.limit_remaining"`。

## 配置

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `apiKey` | password（必填） | — | OpenRouter API Key；宿主用 DPAPI 加密，表单掩码 |
| `threshold` | number（必填） | 5 | 本月花费告警阈值（USD） |

轮询间隔固定 3600 秒（1 小时）。

## 提醒规则

- 首次成功采集只建立基线，不提醒。
- 本月花费 `>` 阈值时提醒一次；条件持续期间不重复提醒，条件解除后重新武装。
  每月 UTC 月初 `usage_monthly` 归零，自然重新开始。
- 401、网络失败、非 2xx 响应：失败提醒一次（正文含错误原因），恢复后提醒一次。
- 同一提醒键受宿主 30 分钟冷却与免打扰策略约束。
- 提醒动作「查看额度」打开 `https://openrouter.ai/settings/credits`。

## 限制

- `usage_monthly` 是该 API Key 的用量，不是整个账户的余额；多个 Key 各自安装/配置本包会
  分别统计。
- 金额单位为美元（OpenRouter credits），接口返回浮点数，卡片按原样展示。
- 只读接口，不改 Key、不查询账单明细。
