# DeepSeek 余额（ai.deepseek-balance）

轮询 DeepSeek 开放平台的账户余额，余额低于阈值时发一条警告气泡。声明式插件，无代码。

## 数据来源

- `GET https://api.deepseek.com/user/balance`
- 认证：`Authorization: Bearer <API Key>`
- 只请求 `api.deepseek.com`，方法仅 `GET`（manifest `permissions.http`）

响应示例：

```json
{
  "is_available": true,
  "balance_infos": [
    {
      "currency": "CNY",
      "total_balance": "110.00",
      "granted_balance": "10.00",
      "topped_up_balance": "100.00"
    }
  ]
}
```

捕获 `balance_infos[0].total_balance` 与 `balance_infos[0].currency`：卡片显示「余额 + 币种」，
阈值比较使用同一数值。若账户同时返回 CNY 与 USD 两条，本包只取第一条；阈值请按该账户的
主币种填写。

## 配置

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `apiKey` | password（必填） | — | DeepSeek API Key；宿主用 DPAPI 加密，表单掩码 |
| `threshold` | number（必填） | 10 | 告警阈值，与余额同币种 |

轮询间隔固定 3600 秒（1 小时）。

## 提醒规则

- 首次成功采集只建立基线，不提醒。
- 余额 `<` 阈值时提醒一次；条件持续期间不重复提醒，条件解除后重新武装。
- 401、网络失败、非 2xx 响应：失败提醒一次（正文含错误原因），恢复后提醒一次。
- 同一提醒键受宿主 30 分钟冷却与免打扰策略约束。
- 提醒动作「去充值」打开 `https://platform.deepseek.com/top_up`。

## 限制

- 只读余额接口，不读取用量明细；`is_available` 不参与判断，余额为 0 时按阈值触发。
- 余额接口需要有效 Key；失效 Key 返回 401，会走失败/恢复提醒，不会静默。
- 余额精度以接口返回的字符串为准，插件不做四舍五入。
