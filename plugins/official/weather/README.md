# 官方天气插件包（声明式）

本目录是 BubbleTool 的官方天气包族，轮询间隔固定 **900 秒（15 分钟）**，支持：

- 天气现象变化提醒（`changed`）
- 高/低温阈值提醒（`threshold`，可配阈值）
- 和风天气气象预警出现提醒（`edge`）
- 采集失败与恢复各提醒一次，失败按指数退避
- 首轮成功采集只建立基线，不产生通知（引擎保证）

## 1. 为什么是多个包目录

声明式引擎 v1（`docs/plugin-protocol.md` §4）的一个插件包只有**一条固定线性管线**（最多 3 步、
最多 3 个 HTTP 请求），没有条件步骤，也不能按配置切换数据源或定位方式。因此“数据源 × 定位方式”
的四种组合无法塞进一个 manifest：

| 包目录 | 插件 id | 数据源 | 定位 | 需要 Key | 预警 | 卡片高低温 |
| --- | --- | --- | --- | --- | --- | --- |
| `open-meteo/` | `official.weather-open-meteo` | Open-Meteo | 手动城市 | 否 | 否 | 是 |
| `open-meteo-auto/` | `official.weather-open-meteo-auto` | Open-Meteo | 自动（ipwho.is） | 否 | 否 | 是 |
| `qweather/` | `official.weather-qweather` | 和风天气 | 手动城市（GeoAPI） | 是 | 是 | 否¹ |
| `qweather-auto/` | `official.weather-qweather-auto` | 和风天气 | 自动（ipwho.is） | 是 | 是 | 否¹ |

¹ 和风版需要 GeoAPI/定位、实时天气、预警三个请求，已用满引擎的 3 步上限，因此卡片只有
“位置 / 天气 / 温度 / 预警”，不含今日高低温。Open-Meteo 版在同一请求内同时返回实时与逐日数据，
所以有高低温。

> 安装/启用哪个包，就等于选择了哪个数据源与定位方式。请勿同时启用多个天气包，否则会出现重复通知。

## 2. 配置项

每个包的表单都包含：

| key | 类型 | 说明 |
| --- | --- | --- |
| `dataSource` | select | 本包固定的数据源（只有一个选项），用于卡片标题展示；切换数据源请安装另一官方包 |
| `city` | text | 仅手动城市版：城市名 / LocationID / `经度,纬度`（和风），Open-Meteo 用城市名 |
| `apiKey` | password | 仅和风版：和风天气 API Key，DPAPI 加密存储，不写入日志 |
| `tempHigh` | number | 高温阈值，默认 35°C；当前温度 ≥ 阈值时提醒 |
| `tempLow` | number | 低温阈值，默认 -10°C；当前温度 ≤ 阈值时提醒 |

说明：

- 温度阈值是**绝对值比较**（引擎 v1 的 `threshold` 语义），不是“与上一轮相差多少度”。
  条件持续成立只提醒一次；回到阈值内会重新武装，再次越界可再次提醒。
- 首轮成功采集静默；阈值从第二轮起才可能通知。
- 城市留空或解析不到坐标/城市时，采集通常会失败或只得到空卡片：Open-Meteo 缺少经纬度会返回
  HTTP 400；ipwho.is 失败会留下空坐标/空城市；和风的应用层错误见 3.2 限制 2。失败通知只发一次，
  后续按退避重试，恢复后发一次恢复通知。

## 3. 数据源与限制

### 3.1 Open-Meteo（默认，免 Key）

- 城市解析：`https://geocoding-api.open-meteo.com/v1/search`
- 天气：`https://api.open-meteo.com/v1/forecast`，`current=temperature_2m,weather_code` +
  `hourly=temperature_2m,weather_code` + `daily=temperature_2m_max,temperature_2m_min&timezone=auto`
  （逐时数据当前不显示，预留给后续扩展；卡片与触发器使用 current + daily）
- 全部走 HTTPS；无需 API Key。
- **天气现象是 WMO 数字天气码**，Open-Meteo 不返回文字描述。卡片与通知显示 `WMO <code>`，
  可对照下表阅读；这也是天气现象变化触发器的比较值。

| 代码 | 含义 | 代码 | 含义 |
| --- | --- | --- | --- |
| 0 | 晴 | 51/53/55 | 毛毛雨（轻/中/密） |
| 1 | 大部晴朗 | 56/57 | 冻毛毛雨（轻/密） |
| 2 | 多云 | 61/63/65 | 雨（小/中/大） |
| 3 | 阴 | 66/67 | 冻雨（轻/大） |
| 45 | 雾 | 71/73/75 | 雪（小/中/大） |
| 48 | 雾凇 | 77 | 米雪 |
| 80/81/82 | 阵雨（小/中/暴） | 85/86 | 阵雪（小/大） |
| 95 | 雷暴 | 96/99 | 雷暴伴冰雹 |
| 97 | 强雷暴 |  |  |

- Open-Meteo 免费接口适合个人低频使用；本包每 15 分钟一次请求（城市解析 + 天气共 2 次），
  请勿把间隔改得远低于默认值。

### 3.2 和风天气（可选，需要 Key）

- 城市解析：`https://geoapi.qweather.com/v2/city/lookup`
- 实时天气：`https://devapi.qweather.com/v7/weather/now`
- 气象预警：`https://devapi.qweather.com/v7/warning/now`
- 全部走 HTTPS；`apiKey` 以 `key` 查询参数传递（和风 v7 Web API 的兼容方式）。
- 城市字段支持城市名、LocationID 或 `经度,纬度`；GeoAPI 会取第一条结果。
- 预警按 `warning[].id` 做 `edge` 比较：新预警出现提醒一次；**只做出现边沿，不做解除提醒**，
  避免和风应用层错误（HTTP 200 + 非 200 `code`）导致预警列表清空时误报“解除”。
- 引擎 v1 的通知级别是 manifest 静态值，无法按和风 `severity` 动态映射；本包统一用 `warn`。
- **限制**：
  1. 引擎 v1 最多 3 步，和风版已用于 GeoAPI/定位、实时天气、预警，因此没有今日高低温。
  2. 和风可能以 **HTTP 200 + 非 200 `code`** 表示应用层错误（旧版 v7 的约定）；引擎 v1 只看 HTTP
     状态，这类响应不会触发失败通知/退避，卡片会显示空值。若网关直接返回 4xx/5xx，则会正常判失败。
  3. 和风 v7（City-based）已被官方标记为将废弃；若未来 host/path 不可用，会按失败退避，需要升级
     本包到新版 API（新版需要自定义 API Host 与 JWT，超出本包“Key 模式”的范围）。

### 3.3 自动定位（仅 HTTPS）

- 使用 `https://ipwho.is/?fields=success,city,latitude,longitude&lang=zh-CN`，不使用任何明文 HTTP。
  Open-Meteo 版取 `latitude`/`longitude`；和风版取 `city` 作为 `location`（和风 v7 的经纬度
  只保证两位小数，城市名更稳妥）。
- 定位精度为 IP 级（通常城市级），VPN/代理/机房出口可能定位到错误城市。
- ipwho.is 免费端点限流约 1000 次/日/IP；请求失败按引擎退避重试。
- 隐私说明：启用自动定位会把你的公网 IP（由服务端识别）发送给 ipwho.is；不接受这一点请使用手动城市版。
- IP 定位失败（`success: false` 或网络错误）会导致本轮采集失败；Open-Meteo 会因经纬度为空而失败，
  和风版会因 `location`（ipwho.is 返回的城市名）为空或无法匹配而返回应用层错误（见 3.2 限制 2）。

## 4. 触发器一览

| 触发器 | 类型 | 行为 |
| --- | --- | --- |
| 天气变化 | `changed` | 天气码/天气文字相对上一轮变化时提醒一次；首轮静默 |
| 高温提醒 | `threshold` `>= tempHigh` | 当前温度达到阈值提醒一次，回到阈值内重新武装 |
| 低温提醒 | `threshold` `<= tempLow` | 同上 |
| 气象预警 | `edge` appeared | 和风版：新 `warning[].id` 出现时提醒一次 |
| 采集失败 | `failure` | 首次失败提醒一次，同一失败状态不重复 |
| 采集恢复 | `recovered` | 失败后首次成功提醒一次 |

失败退避由引擎计算：`interval × 2^连续失败次数`，上限 600 秒；本包 interval 为 900 秒，
因此失败后的重试间隔为 600 秒（上限低于正常间隔），恢复后回到 900 秒。

## 5. 安装与发现

- 每个子目录都是完整的插件包（根目录含 `manifest.json`），可直接用
  `PluginStore::install_from_dir` 安装，或由后续集市/内置播种机制安装。
- 本仓库当前**不包含**“官方包首次运行自安装/播种”逻辑（留给后续集成工作）；测试使用仓库内
  真实 manifest + 假 HTTP 传输层，不访问网络。
- 安装后配置与状态保存在 `<data>/plugins/<id>/config.json`、`state.json`，更新包不会覆盖。

## 6. 手工冒烟建议

1. 安装 `open-meteo/`，城市填 `Hangzhou`，保存后等待首次轮询：应出现卡片，无通知。
2. 把 `tempHigh` 改到低于当前温度并保存：下一轮应收到一次高温提醒；之后不再重复。
3. 断网或把城市改成不存在的名称：应收到一次采集失败提醒；恢复后收到一次恢复提醒。
4. 安装 `qweather/`，填入 Key 与城市，确认卡片天气文字/温度；在预警生效地区验证预警出现。
5. 安装 `open-meteo-auto/`，确认卡片位置来自公网 IP；用代理切换出口可验证位置变化。

## 7. 测试覆盖

`src/core/plugins/official_weather_tests.rs` 用假 HTTP 加载本目录全部真实 manifest，覆盖：

- 四个包的 manifest/权限/配置表单/卡片/触发器结构校验
- 四个包的 `FormDraft` 默认值、必填校验与填好后可保存
- 四个包的目录安装与 `load_manifest`
- Open-Meteo 手动城市：基线静默、天气变化、温度阈值只触发一次与重新武装
- Open-Meteo 自动定位：定位失败、接口失败、退避与恢复
- 和风手动城市：GeoAPI、实时天气、预警出现、温度阈值、天气变化
- 和风自动定位：ipwho.is 城市名、接口失败/恢复、预警出现

## 8. 开发机冒烟记录（2026-12-02）

以下仅为一次性手工验证，不是测试依赖；自动化测试全部使用假 HTTP。

- `GET https://geocoding-api.open-meteo.com/v1/search?name=Hangzhou&count=1&language=zh&format=json`
  → `杭州`，`latitude=30.29365`，`longitude=120.16142`
- `GET https://api.open-meteo.com/v1/forecast?latitude=30.29365&longitude=120.16142&current=temperature_2m,weather_code&hourly=temperature_2m,weather_code&daily=temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=1`
  → `current.temperature_2m=12.3`、`weather_code=2`、`daily` 高/低 `19.4/9.1`
- `GET https://ipwho.is/?fields=success,city,latitude,longitude&lang=zh-CN`
  → `success=true`、`city=广州`、`23.1166689,113.2518369`
- QWeather 旧版端点未持有有效 Key：`geoapi` 城市搜索返回 HTTP 404，`devapi` 天气/预警返回 HTTP 403；
  有效 Key 的数据路径与预警字段仍需人工冒烟确认。若旧端点已下线，需要按 3.2 限制 3 升级本包。
