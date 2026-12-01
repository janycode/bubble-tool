# 硅基流动余额（ai.siliconflow-balance）

轮询硅基流动账户的总余额，低于阈值时发一条警告气泡。声明式插件，无代码。

## 数据来源

- `GET https://api.siliconflow.cn/v1/user/info`
- 认证：`Authorization: Bearer <API Key>`
- 只请求 `api.siliconflow.cn`，方法仅 `GET`（manifest `permissions.http`）

响应示例：

```json
{
  "code": 20000,
  "message": "OK",
  "status": true,
  "data": {
    "id": "userid",
    "balance": "0.88",
    "chargeBalance": "88.00",
    "totalBalance": "88.88"
  }
}
```

捕获 `data.totalBalance`（总余额 = 充值余额 + 赠送余额，人民币元，字符串）。
`data.balance` 只是赠送余额，`data.chargeBalance` 只是充值余额，二者都不如总余额适合
做告警，因此本包不使用。

## 配置

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `apiKey` | password（必填） | — | 硅基流动 API Key；宿主用 DPAPI 加密，表单掩码 |
| `threshold` | number（必填） | 10 | 总余额告警阈值（CNY） |

轮询间隔固定 3600 秒（1 小时）。

## 提醒规则

- 首次成功采集只建立基线，不提醒。
- 总余额 `<` 阈值时提醒一次；条件持续期间不重复提醒，条件解除后重新武装。
- 401、网络失败、非 2xx 响应：失败提醒一次（正文含错误原因），恢复后提醒一次。
- 同一提醒键受宿主 30 分钟冷却与免打扰策略约束。
- 提醒动作「打开控制台」打开 `https://cloud.siliconflow.cn/`。

## 限制

- 本包面向国内站 `api.siliconflow.cn` / `cloud.siliconflow.cn`。国际站
  `api.siliconflow.com` 不在权限域名内；如需国际站，请复制本包并同时修改 URL 与
  `permissions.http.hosts`。
- 只读用户信息接口，不读取账单明细；`code`/`status` 字段不参与判断，HTTP 200 即视为成功。
- 余额是字符串（接口可能返回多位小数），卡片按原样展示，阈值比较按数值解析。
