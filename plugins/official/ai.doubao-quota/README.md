# 豆包额度（ai.doubao-quota）

轮询豆包会员额度（会员额度汇总接口），超过阈值时发一条**紧急**气泡。

## 数据来源

- `POST https://www.doubao.com/alice/commerce/sale/subscription/quota/summary/`
- 认证：`Cookie: <sessionid=...>`
- 只请求 `www.doubao.com`，方法仅 `POST`

响应取
`data.window_limit_section.window_limit_groups[0].window_limits[0].used_percent`
作为已用百分比。

## 配置

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `cookie` | password（必填） | — | 形如 `sessionid=...` 的登录 Cookie；DPAPI 加密保存 |
| `threshold` | number（必填） | 80 | 已用率阈值（%），高于该值紧急提醒 |

轮询间隔固定 60 秒。

## 提醒规则

- 首次成功采集只建立基线，不提醒。
- `used_percent > threshold` 时紧急提醒一次；持续期间不重复，解除后重新武装。
- 失败/恢复各提醒一次。

## 限制

- 取第一个额度窗口的 `used_percent`；若该字段缺失（接口用 `used_amount`/`total_amount` 展示），
  不会提醒，需要真机冒烟后补捕获路径。
- Cookie 失效会走失败提醒，需要重新复制登录 Cookie。
