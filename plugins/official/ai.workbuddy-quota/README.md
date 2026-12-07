# WorkBuddy 额度（ai.workbuddy-quota）

轮询 WorkBuddy 资源包周期剩余容量，低于阈值时发一条**紧急**气泡。

## 数据来源

- `POST https://www.codebuddy.cn/billing/meter/get-user-resource-summary`，body `{}`
- 认证：`Authorization: Bearer <accessToken>` + `X-User-Id: <uid>` + `X-Client-Platform: web`
- 只请求 `www.codebuddy.cn`，方法仅 `POST`

响应取 `data.Packages[0].CycleRemainCapacity`（剩余容量）与 `data.Packages[0].PackageCode`（资源包名）。

## 配置

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `accessToken` | password（必填） | — | WorkBuddy 登录 access token；DPAPI 加密保存 |
| `uid` | text（必填） | — | `X-User-Id` 头取值 |
| `threshold` | number（必填） | 100 | 剩余容量阈值，低于该值紧急提醒 |

轮询间隔固定 60 秒。

## 提醒规则

- 首次成功采集只建立基线，不提醒。
- `remaining < threshold` 时紧急提醒一次；持续期间不重复，解除后重新武装。
- 失败/恢复各提醒一次。

## 限制

- 插件不读取本机 CodeBuddy 登录文件，token 与 uid 需手动填写；token 失效按失败退避。
- 只取 `Packages[0]`；多资源包/额度组场景需要真机冒烟确认字段。
