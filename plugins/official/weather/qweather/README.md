# 天气（和风天气 · Key）

- 插件 id：`official.weather-qweather`
- 数据源：和风天气 GeoAPI + DevAPI，需要 API Key
- 定位：手动城市（GeoAPI 解析 LocationID）
- 轮询：600 秒
- 主机权限：`geoapi.qweather.com`、`devapi.qweather.com`（仅 HTTPS GET）

## 配置

| key | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `dataSource` | select | 和风天气 | 本包固定数据源，仅用于卡片标题 |
| `city` | text | （必填） | 城市名、LocationID 或 `经度,纬度`；GeoAPI 取第一条 |
| `apiKey` | password | （必填） | 和风天气 Key；DPAPI 加密，以 `key` 查询参数发送 |
| `tempHigh` | number | 35 | 当前温度 ≥ 阈值提醒 |
| `tempLow` | number | -10 | 当前温度 ≤ 阈值提醒 |

## 卡片与通知

- 卡片：位置 / 天气文字 / 温度 / 当前预警标题
- 触发器：天气文字变化、高低温阈值、预警出现（按 `warning[].id` 边沿）、失败/恢复各一次
- 只做预警出现边沿，不做解除提醒，避免和风应用层错误清空列表时误报；通知级别统一 `warn`
- 首轮成功只建立基线，不通知；同一预警 id 不重复提醒

## 限制

- 引擎 v1 最多 3 步，本包已用于 GeoAPI、实时天气、预警，因此卡片没有今日高低温。
- 和风可能以 HTTP 200 + 非 200 `code` 表示应用层错误（旧版 v7 约定）；引擎只检查 HTTP 状态，
  这类响应不会触发失败退避（卡片显示空值）。网关直接返回 4xx/5xx 时会正常判失败。
- 和风 v7（City-based）已被官方标记为将废弃；如未来不可用，需要升级本包到新版 API。
- 不包含官方包首次运行自安装/播种。
