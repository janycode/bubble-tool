# 天气（和风天气 · Key · 自动定位）

- 插件 id：`official.weather-qweather-auto`
- 数据源：和风天气 DevAPI，需要 API Key
- 定位：ipwho.is（仅 HTTPS），把公网 IP 对应的城市名作为和风 `location`
- 轮询：900 秒
- 主机权限：`ipwho.is`、`devapi.qweather.com`（仅 HTTPS GET）

## 配置

| key | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `dataSource` | select | 和风天气 | 本包固定数据源，仅用于卡片标题 |
| `apiKey` | password | （必填） | 和风天气 Key；DPAPI 加密，以 `key` 查询参数发送 |
| `tempHigh` | number | 35 | 当前温度 ≥ 阈值提醒 |
| `tempLow` | number | -10 | 当前温度 ≤ 阈值提醒 |

## 卡片与通知

- 卡片：位置（IP 城市）/ 天气文字 / 温度 / 当前预警标题
- 触发器：天气文字变化、高低温阈值、预警出现（按 `warning[].id` 边沿）、失败/恢复各一次
- 只做预警出现边沿，不做解除提醒，避免和风应用层错误清空列表时误报；通知级别统一 `warn`
- 首轮成功只建立基线，不通知

## 限制

- 引擎 v1 最多 3 步，本包已用于 ipwho.is、实时天气、预警，因此没有今日高低温。
- 定位精度为 IP 级；VPN/代理可能定位到错误城市；ipwho.is 免费端点约 1000 次/日/IP。
- 和风可能以 HTTP 200 + 非 200 `code` 表示应用层错误（旧版 v7 约定）；引擎只检查 HTTP 状态，
  这类响应不会触发失败退避（卡片显示空值）。网关直接返回 4xx/5xx 时会正常判失败。
- 启用自动定位会把公网 IP（由服务端识别）发送给 ipwho.is。
- 不包含官方包首次运行自安装/播种。
