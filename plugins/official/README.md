# 官方插件包

`plugins/official/` 下是随仓库维护的官方插件包。每个目录本身就是一个插件包（manifest
在目录根），可单独安装、启停、配置；互不依赖。

- 五个声明式 AI 余额包（`kind: "declarative"`，无代码），见下表；
- `jenkins.monitor/`：官方 Jenkins 构建监控 QuickJS 插件（`kind: "quickjs"`），
  需要配置 Jenkins 地址与凭据，官方播种后默认不启用；用法见包内 README；
- `nacos.monitor/`：官方 Nacos 服务实例监控 QuickJS 插件（`kind: "quickjs"`），
  需要配置 Nacos 地址与账号，只读，官方播种后默认不启用；用法见包内 README。

| 目录（插件 id） | 提供方 | 指标 | 触发 | 默认阈值 | API 主机 |
| --- | --- | --- | --- | --- | --- |
| `ai.deepseek-balance` | DeepSeek | 账户余额（CNY/USD） | 低于 | 10 | `api.deepseek.com` |
| `ai.moonshot-balance` | Moonshot / Kimi | 可用余额（CNY） | 低于 | 10 | `api.moonshot.cn` |
| `ai.siliconflow-balance` | 硅基流动 | 总余额（CNY） | 低于 | 10 | `api.siliconflow.cn` |
| `ai.openrouter-usage` | OpenRouter | 本月花费（USD） | 高于 | 5 | `openrouter.ai` |
| `ai.openai-usage` | OpenAI 组织 | 近 30 天花费（USD） | 高于 | 20 | `api.openai.com` |

OpenRouter 与 OpenAI 公开接口没有普通 Key 可读的账户余额，因此这两包是花费阈值语义；
详见各自 README。

官方 QuickJS 插件：

| 目录（插件 id） | 提供方 | 能力 | 默认启用 |
| --- | --- | --- | --- |
| `jenkins.monitor` | Jenkins | Folder/MultiBranch 递归发现、构建开始/结束、失败与 commit 提醒（只读） | 否 |
| `nacos.monitor` | Nacos | v3 登录/TTL 重登、服务→实例扇出、实例出现/翻转/消失边沿（只读） | 否 |

## 公共约定

- 每包配置字段只有两个：`apiKey`（`password`，宿主 DPAPI 加密）与 `threshold`（`number`）。
- 轮询间隔 3600 秒；`permissions.http.methods` 仅 `GET`，`hosts` 只列该提供方的 API 主机。
- 首轮成功采集只建立基线、不通知；阈值条件持续期间只提醒一次；失败/恢复各提醒一次。
- 卡片只展示最近一次成功采集的数值与告警阈值，不发起额外请求。

## 卡片状态

声明式 v1 的卡片 `status`/`tone` 是 manifest 里的静态值，无法按采集值动态变色。五包都
不显式声明 `status`，条目 tone 保持 `neutral`，宿主按条目推导出中性徽标；「余额/花费不足」
的语义由警告通知表达。预览面板（#20）如需动态徽标，需要在引擎/卡片模型侧扩展，而不是
在包内伪造静态状态。

## 引擎能力说明

OpenAI costs 接口需要时间窗参数且按日分桶，现有声明式 v1 模板/JSONPath 无法直接表达，
本仓库在引擎中补充了两个向后兼容的扩展（协议扩展已回写 `docs/plugin-protocol.md` §4.1，
本节仅作包作者提示）：

- `{{now}}` / `{{now-30d}}` / `{{now-12h}}` / `{{now-15m}}` / `{{now-90s}}`：由宿主注入
  当前 Unix 秒并计算相对偏移；未注入时间时按缺失变量渲染为空串。
- capture 路径的 `sum:` 前缀（如 `sum:$.data[*].results[*].amount.value`）：把全部匹配的
  数值相加后作为一个数字捕获；没有匹配时合计为 0，遇到非数值按缺失处理。

这两个扩展是通用的，不包含任何提供方专用逻辑；其余包只使用协议 v1 的常规 JSONPath。

## 安装与测试

- 安装：把单个目录作为包源交给宿主（`PluginStore::install_from_dir`），或由集市（#20）
  打包为 zip 后安装；安装后配置 API Key 并保存即可。
- 夹具测试：`cargo test official_packs`。测试直接读取本目录下的真实 manifest，用假 HTTP
  transport 覆盖五家的正常解析、阈值触发、401 失败与恢复，以及包结构校验。
- Jenkins QuickJS 夹具：`cargo test official_jenkins`，见
  `src/core/quickjs/official_jenkins_tests.rs`。
- Nacos QuickJS 夹具：`cargo test official_nacos`，见
  `src/core/plugins/official_nacos_tests.rs`。
- 新增/修改包时，请同步检查 `src/core/plugins/official_packs.rs`、
  `src/core/quickjs/official_jenkins_tests.rs` 与
  `src/core/plugins/official_nacos_tests.rs` 中的夹具断言。
