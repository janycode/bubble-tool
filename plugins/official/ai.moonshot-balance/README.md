# Moonshot / Kimi 余额（ai.moonshot-balance）

轮询 Moonshot（Kimi）开放平台的可用余额，低于阈值时发一条警告气泡。声明式插件，无代码。

## 数据来源

- `GET https://api.moonshot.cn/v1/users/me/balance`
- 认证：`Authorization: Bearer <API Key>`
- 只请求 `api.moonshot.cn`，方法仅 `GET`（manifest `permissions.http`）

响应示例：

```json
{
  "code": 0,
  "data": {
    "available_balance": 49.58894,
    "voucher_balance": 46.58893,
    "cash_balance": 3.00001
  },
  "scode": "0x0",
  "status": true
}
```

捕获 `data.available_balance`（人民币元，包含代金券与现金余额）。该值小于等于 0 时
Moonshot 会拒绝推理请求，因此阈值通常不要低于一个最小可用金额。

## 配置

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `apiKey` | password（必填） | — | Moonshot API Key；宿主用 DPAPI 加密，表单掩码 |
| `threshold` | number（必填） | 10 | 可用余额告警阈值（CNY） |

轮询间隔固定 3600 秒（1 小时）。

## 提醒规则

- 首次成功采集只建立基线，不提醒。
- 可用余额 `<` 阈值时提醒一次；条件持续期间不重复提醒，条件解除后重新武装。
- 401、网络失败、非 2xx 响应：失败提醒一次（正文含错误原因），恢复后提醒一次。
- 同一提醒键受宿主 30 分钟冷却与免打扰策略约束。
- 提醒动作「打开控制台」打开 `https://platform.moonshot.cn/`。

## 限制

- 本包面向国内站 `api.moonshot.cn` / `platform.moonshot.cn`。国际站 `platform.kimi.ai`
  的 Key 与国内站完全独立，混用会返回 401；如需国际站，请复制本包并把域名改为
  `api.moonshot.ai` 后自行安装。
- 只读余额接口，不读取逐日用量；`code`/`status` 字段不参与判断，HTTP 200 即视为成功。
- 余额为 JSON 数字（不是字符串），卡片按接口原样保留小数。
