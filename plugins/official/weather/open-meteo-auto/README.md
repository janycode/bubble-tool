# 天气（Open-Meteo · 自动定位）

- 插件 id：`official.weather-open-meteo-auto`
- 数据源：Open-Meteo，免 Key
- 定位：ipwho.is（仅 HTTPS），使用公网 IP 的经纬度
- 轮询：900 秒
- 主机权限：`ipwho.is`、`api.open-meteo.com`（仅 HTTPS GET）

## 配置

| key | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `dataSource` | select | Open-Meteo | 本包固定数据源，仅用于卡片标题 |
| `tempHigh` | number | 35 | 当前温度 ≥ 阈值提醒 |
| `tempLow` | number | -10 | 当前温度 ≤ 阈值提醒 |

## 卡片与通知

- 卡片：位置（IP 城市）/ 天气（WMO 数字码）/ 温度 / 今日 `低 ~ 高`
- 触发器：天气码变化、高低温阈值、失败/恢复各一次；首轮基线静默

## 限制

- 定位精度为 IP 级；VPN/代理/机房出口可能定位到错误城市。
- ipwho.is 免费端点约 1000 次/日/IP；失败会进入退避（本包 interval 900 秒，退避上限 600 秒）。
- 启用自动定位会把公网 IP（由服务端识别）发送给 ipwho.is；不接受请改用手动城市版。
- 不包含官方包首次运行自安装/播种。
