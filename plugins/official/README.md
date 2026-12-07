# 官方插件包

`plugins/official/` 下是随仓库维护的官方插件包。每个目录本身就是一个插件包（manifest
在目录根），可单独安装、启停、配置；互不依赖。

- 六个声明式 AI 余额/额度包（`kind: "declarative"`，无代码），见下表；
- `jenkins.monitor/`：官方 Jenkins 构建监控 QuickJS 插件（`kind: "quickjs"`），
  需要配置 Jenkins 地址与凭据，官方播种后默认不启用；用法见包内 README；
- `nacos.monitor/`：官方 Nacos 服务实例监控 QuickJS 插件（`kind: "quickjs"`），
  需要配置 Nacos 地址与账号，只读，官方播种后默认不启用；用法见包内 README；
- `weather/`：官方天气包族（Open-Meteo / 和风天气），见该目录 README。

## AI 余额/额度包

| 目录（插件 id） | 提供方 | 指标 | 触发 | 默认阈值 | API 主机 |
| --- | --- | --- | --- | --- | --- |
| `ai.deepseek-balance` | DeepSeek | 账户余额（CNY/USD） | 低于 | 10 | `api.deepseek.com` |
| `ai.openrouter-usage` | OpenRouter | 本月花费（USD） | 高于 | 5 | `openrouter.ai` |
| `ai.glm-quota` | 智谱 GLM | 额度已用率（%） | 高于 | 80 | `open.bigmodel.cn` |
| `ai.codex-usage` | ChatGPT Codex | 主窗口已用率（%） | 高于 | 80 | `chatgpt.com` |
| `ai.doubao-quota` | 豆包会员 | 额度已用率（%） | 高于 | 80 | `www.doubao.com` |
| `ai.workbuddy-quota` | WorkBuddy | 资源包剩余容量 | 低于 | 100 | `www.codebuddy.cn` |

公共约定：

- 轮询间隔 60 秒；`permissions.http.methods` 仅该包实际使用的方法（`GET` 或 `POST`），
  `hosts` 只列该提供方的 API 主机。
- 阈值触发器级别为 `critical`（宿主映射为紧急常驻气泡）；失败 `warn`、恢复 `info`。
- 首轮成功采集只建立基线、不通知；阈值条件持续期间只提醒一次；失败/恢复各提醒一次。
- 卡片只展示最近一次成功采集的数值与告警阈值，不发起额外请求。
- 凭据字段（`apiKey` / `accessToken` / `accountId` / `uid` / `cookie`）由宿主 DPAPI
  加密保存，不写入 config.json、日志或通知正文。

各包凭据字段：

| 包 | 凭据/标识字段 | 请求认证方式 |
| --- | --- | --- |
| `ai.deepseek-balance`、`ai.openrouter-usage`、`ai.glm-quota` | `apiKey` | `Authorization`（GLM 为裸 Key，其余 `Bearer`） |
| `ai.codex-usage` | `accessToken` + `accountId` | `Authorization: Bearer` + `ChatGPT-Account-Id` |
| `ai.doubao-quota` | `cookie` | `Cookie` |
| `ai.workbuddy-quota` | `accessToken` + `uid` | `Authorization: Bearer` + `X-User-Id` |

官方 QuickJS 插件：

| 目录（插件 id） | 提供方 | 能力 | 默认启用 |
| --- | --- | --- | --- |
| `jenkins.monitor` | Jenkins | Folder/MultiBranch 递归发现、构建开始/结束、失败与 commit 提醒（只读） | 否 |
| `nacos.monitor` | Nacos | v3 登录/TTL 重登、服务→实例扇出、实例出现/翻转/消失边沿（只读） | 否 |

## 卡片状态

声明式 v1 的卡片 `status`/`tone` 是 manifest 里的静态值，无法按采集值动态变色。这些包都
不显式声明 `status`，条目 tone 保持 `neutral`，宿主按条目推导出中性徽标；「余额/额度不足」
的语义由警告通知表达。预览面板（#20）如需动态徽标，需要在引擎/卡片模型侧扩展，而不是
在包内伪造静态状态。

## 引擎能力说明

引擎在协议 v1 之上保留了两个向后兼容的通用扩展（协议扩展已回写 `docs/plugin-protocol.md`
§4.1，本节仅作包作者提示）：

- `{{now}}` / `{{now-30d}}` / `{{now-12h}}` / `{{now-15m}}` / `{{now-90s}}`：由宿主注入
  当前 Unix 秒并计算相对偏移；未注入时间时按缺失变量渲染为空串。
- capture 路径的 `sum:` 前缀（如 `sum:$.data[*].results[*].amount.value`）：把全部匹配的
  数值相加后作为一个数字捕获；没有匹配时合计为 0，遇到非数值按缺失处理。

这两个扩展是通用的，不包含任何提供方专用逻辑；当前官方包均未使用，保留给第三方包。

## 安装与测试

- 安装：把单个目录作为包源交给宿主（`PluginStore::install_from_dir`），或由集市（#20）
  打包为 zip 后安装；安装后配置凭据并保存即可。
- 夹具测试：`cargo test official_packs`。测试直接读取本目录下的真实 manifest，用假 HTTP
  transport 覆盖六家的正常解析、阈值触发、401 失败与恢复，以及包结构校验。
- 天气夹具：`cargo test official_weather`，见 `src/core/plugins/official_weather_tests.rs`。
- Jenkins QuickJS 夹具：`cargo test official_jenkins`，见
  `src/core/quickjs/official_jenkins_tests.rs`。
- Nacos QuickJS 夹具：`cargo test official_nacos`，见
  `src/core/plugins/official_nacos_tests.rs`。
- 新增/修改包时，请同步检查 `src/core/plugins/official_packs.rs`、
  `src/core/plugins/official_weather_tests.rs`、
  `src/core/quickjs/official_jenkins_tests.rs` 与
  `src/core/plugins/official_nacos_tests.rs` 中的夹具断言。
