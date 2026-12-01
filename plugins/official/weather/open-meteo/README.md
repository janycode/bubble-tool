# 天气（Open-Meteo）

- 插件 id：`official.weather-open-meteo`
- 数据源：Open-Meteo，免 Key
- 定位：手动城市（Open-Meteo Geocoding）
- 轮询：900 秒
- 主机权限：`geocoding-api.open-meteo.com`、`api.open-meteo.com`（仅 HTTPS GET）

## 配置

| key | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `dataSource` | select | Open-Meteo | 本包固定数据源，仅用于卡片标题 |
| `city` | text | （必填） | 城市名，中文/英文均可，由 Geocoding 解析经纬度 |
| `tempHigh` | number | 35 | 当前温度 ≥ 阈值提醒 |
| `tempLow` | number | -10 | 当前温度 ≤ 阈值提醒 |

## 卡片与通知

- 卡片：位置 / 天气（WMO 数字码）/ 温度 / 今日 `低 ~ 高`
- 触发器：天气码变化（changed）、高温/低温阈值（threshold）、失败/恢复各一次
- 首轮成功只建立基线，不通知；温度条件持续成立只提醒一次，回到阈值内重新武装

## 限制

- Open-Meteo 只返回 WMO 数字天气码，卡片显示 `WMO <code>`；对照表见上一级 `README.md`。
- 城市解析失败时经纬度为空，天气请求会失败并进入退避；不会用旧坐标兜底。
- 不包含官方包首次运行自安装/播种；由引擎安装机制或后续集市/播种加载。
