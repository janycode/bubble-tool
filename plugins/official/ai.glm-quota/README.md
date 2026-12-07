# GLM 额度（ai.glm-quota）

轮询智谱开放平台 Coding Plan 额度使用率，超过阈值时发一条**紧急**气泡。声明式插件，无代码。

## 数据来源

- `GET https://open.bigmodel.cn/api/monitor/usage/quota/limit`
- 认证：`Authorization: <套餐 Key>`（裸 Key，不带 Bearer）
- 只请求 `open.bigmodel.cn`，方法仅 `GET`

响应 `data.limits[]` 中每项含 `type` / `unit` / `number` / `percentage` / `nextResetTime`。
本包取 `limits[0].percentage` 作为「已用百分比」，卡片与阈值共用该值。

## 配置

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `apiKey` | password（必填） | — | Coding Plan 套餐 Key；宿主 DPAPI 加密，表单掩码 |
| `threshold` | number（必填） | 80 | 已用率阈值（%），高于该值紧急提醒 |

轮询间隔固定 60 秒。

## 提醒规则

- 首次成功采集只建立基线，不提醒。
- `percentage > threshold` 时紧急提醒一次；条件持续期间不重复，解除后重新武装。
- 失败/恢复各提醒一次（失败 warn、恢复 info）。

## 限制

- 仅取 `limits[0]`；若首项不是编程额度（`TOKENS_LIMIT` / `CREDIT_LIMIT`），展示值可能不符。
  需要真机用有效套餐 Key 冒烟一次确认 `limits` 顺序与字段语义。
- 部分业务错误以 HTTP 200/3xx + 业务码返回，引擎只看 HTTP 状态；异常时按失败退避。
