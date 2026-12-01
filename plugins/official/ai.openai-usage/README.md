# OpenAI 组织用量（ai.openai-usage）

轮询 OpenAI 组织近 30 天的 API 花费，超过阈值时发一条警告气泡。声明式插件，无代码。

> 这是**花费阈值**插件，不是余额插件。OpenAI 公开 API 不提供可查询的账户余额；
> `costs` 接口给出的是按日分桶的实际花费，因此本包只能回答「最近花了多少」，
> 不能回答「还剩多少」。卡片文案与提醒文案都按花费表述。

## 数据来源

- `GET https://api.openai.com/v1/organization/costs?start_time=<30 天前>&bucket_width=1d&limit=31`
- 认证：`Authorization: Bearer <Admin API Key>`（组织管理 Key，通常以 `sk-admin-` 开头）
- 只请求 `api.openai.com`，方法仅 `GET`（manifest `permissions.http`）

响应按日分桶，每个桶的 `results[].amount.value` 是美元金额：

```json
{
  "object": "page",
  "data": [
    {
      "object": "bucket",
      "start_time": 1730419200,
      "end_time": 1730505600,
      "results": [
        {
          "object": "organization.costs.result",
          "amount": { "value": 0.06, "currency": "usd" },
          "line_item": null,
          "project_id": null
        }
      ]
    }
  ],
  "has_more": false,
  "next_page": null
}
```

本包用引擎的 `sum:` 捕获把响应中所有桶、所有结果的金额相加：

```json
{ "capture": { "spend": "sum:$.data[*].results[*].amount.value" } }
```

时间窗用引擎的 `{{now-30d}}` 时间变量渲染为当前 Unix 秒减去 30 天；没有花费时合计为 0。

## 配置

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `apiKey` | password（必填） | — | 组织 Admin API Key；项目 Key 无法访问组织成本接口 |
| `threshold` | number（必填） | 20 | 近 30 天花费告警阈值（USD） |

轮询间隔固定 3600 秒（1 小时）。

## 提醒规则

- 首次成功采集只建立基线，不提醒。
- 近 30 天花费 `>` 阈值时提醒一次；条件持续期间不重复提醒，条件解除后重新武装。
- 401/403（Key 不是组织管理 Key 或已失效）、网络失败、非 2xx 响应：失败提醒一次
  （正文含 HTTP 状态），恢复后提醒一次。
- 同一提醒键受宿主 30 分钟冷却与免打扰策略约束。
- 提醒动作「查看用量」打开 `https://platform.openai.com/usage`。

## 限制与语义

- **不是余额**：无法得知预付额度/信用余额，只统计已发生的花费。
- Admin Key 需要组织管理员在 OpenAI 控制台创建；普通项目 Key 访问会失败（401/403）。
- 成本数据由 OpenAI 侧聚合，可能存在延迟（以 OpenAI 文档为准），最近一两天可能偏低。
- 金额单位固定为美元；组织若有多币种账单，接口仍以 USD 记账。
- `limit=31` 覆盖 30 天窗口的日桶；`has_more` 为真时只统计首批返回的桶。
- 只读成本接口，不修改组织设置，也不读取逐请求明细。
