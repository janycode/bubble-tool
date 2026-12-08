# 集市发布手册与版本同步保障

状态：已定位一次真实事故（nacos.monitor 1.1.1 未发布），本文沉淀根因、发布流程与防回归措施。
密钥与签名机制见 [`release-keys.md`](release-keys.md)，协议见 [`plugin-protocol.md`](plugin-protocol.md) §9/§10。

## 1. 事故：官方清单已 1.1.1，集市还是 1.0.0

### 1.1 现象

维护者本机「集市中 Nacos 已经是 1.1.1」，同事安装后始终是 1.0.0。

### 1.2 根因

插件有**两条互不相通的分发路径**，版本号各说各话：

| 路径 | 版本来源 | 消费者 |
| --- | --- | --- |
| 随包播种 | 安装目录 / exe 同级 `plugins/official/<id>/manifest.json`，启动时由 `src/core/plugins/seed.rs` 播种到 `%APPDATA%\BubbleTool\plugins`；已安装且随包版本更高时直接覆盖升级 | 装了对应版本应用的所有用户（含维护者本机） |
| 集市 | 远程索引 `https://raw.githubusercontent.com/janycode/bubble-tool-marketplace/main/index.json` 声明的 `version` 与 `zip` | 从「设置 → 插件 → 集市」安装/更新的用户 |

`plugins/official/nacos.monitor/manifest.json` 在提交 dd36574 升到 **1.1.1**（并新增 `PUT`
权限），但集市仓库从未发布 1.1.1：远程索引仍是 `version 1.0.0`、`zip` 指向
`nacos.monitor-1.0.0.zip`、权限只有 `GET/POST`。走集市路径的同事因此永远停在 1.0.0。

实测证据（2026-12-08）：

- 远程索引 nacos.monitor 条目：`version 1.0.0`，`sha256 ee43255b…`，methods `GET, POST`；
- 下载该 zip 解压，包内 manifest 为 `1.0.0`，zip 的 SHA256 与索引一致（即索引自身自洽，只是陈旧）；
- 主仓库 `plugins/official/nacos.monitor/manifest.json` 为 `1.1.1`。

仓库根目录的 `marketplace/index.json` 只是**模板**（`<owner>`、`<64-hex-sha256-of-zip>` 占位，
见 `marketplace/README.md`），不参与客户端加载，改它不会让任何人拿到新版。

### 1.3 影响面

任何「改了 `plugins/official/**` 清单但没走集市发布」的插件都会复现。判断方法见 §3 的同步校验。

## 2. 发布流程（每个插件版本必做）

以 nacos.monitor 1.1.1 为例。**第 1、3 步可用 staging 脚本自动完成**（推荐，减少手填出错）：

```powershell
# 在 bubble-tool 仓库根目录；集市仓库已克隆到 ..\bubble-tool-marketplace
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\stage-marketplace-plugin.ps1 `
    -PluginId nacos.monitor -MarketplaceRepoPath ..\bubble-tool-marketplace
```

脚本会打包 zip（根目录含 `manifest.json`）、计算 sha256/size，并把版本、摘要、分类、zip 地址、
校验值、方法集合回写进集市仓库的 `index.json`（不签名、不推送）。手动等价步骤：

1. **打包**：zip 根目录必须直接包含 `manifest.json`。
   ```powershell
   Compress-Archive -Path plugins\official\nacos.monitor\* `
       -DestinationPath dist\nacos.monitor-1.1.1.zip -CompressionLevel Optimal
   ```
2. **挂 Release**：在 `bubble-tool-marketplace` 仓库建 tag `nacos.monitor-v1.1.1` 并上传该 zip，
   记录资产直链。
3. **改索引**：`version`、`summary`、`zip`、`sha256`、`size`、`permissions` 全部按**包内 manifest**
   填写，不能凭记忆。`permissions.http.methods` 允许 `GET`/`POST`，QuickJS 写操作可加 `PUT`；
   索引方法集合必须与包内 manifest 完全一致，否则安装前会被 `verify_entry_matches_manifest`
   拒绝。声明式插件的写操作仍被禁止（ADR-0004）。
4. **签名**：`index.json` 与 `index.json.sig` 必须同时更新。两种方式择一：

   - **CI 签名（推荐，私钥不落本地）**：仓库 `.github/workflows/marketplace-sign.yml`
     手动触发，`mode=sign` 并粘贴 `index_json` 全文；日志打印 `signature=<128 hex>`（公开信息），
     取回写入 `index.json.sig`（hex + 换行）。`mode=verify` 可用 Secret 派生公钥与内嵌常量比对。
   - **本地签名**：
     ```powershell
     $env:MARKETPLACE_SIGNING_KEY = Get-Content marketplace-signing-key.txt -Raw
     powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-marketplace-index.ps1 `
         -IndexPath <marketplace-repo>\index.json -SignerPath target\release\bubble-sign.exe
     ```

   两条路径都会把索引规范化为 UTF-8 无 BOM + LF（必要时就地改写），签名覆盖的正是这些字节；
   提交前确认工作区是规范化后的版本。
5. **提交推送**：两个文件一起进 `main`。只推索引不推签名（或反过来）会被客户端整体拒绝。
6. **验证**：见 §4。

## 3. 防回归：同步校验

目标：**集市中的插件一经发布，所有用户都能拉到；漏发布在本地/CI 就失败，而不是等同事反馈。**

三层保障，均已落地（见文末「落地状态」）：

1. **离线守卫（仓库内）**：单元测试读取 `plugins/official/**/manifest.json` 与
   `marketplace/index.json` 模板，断言模板中每个条目都能在官方目录找到同 id、同 version、同
   HTTP 方法的包。防止「改了清单忘了改模板」这类半成品提交；反向不强制（新包在发布前允许尚未进
   模板），反向缺口由第 2 层在线校验覆盖。
2. **在线同步校验脚本**：`scripts/check-marketplace-sync.ps1` 拉取远程索引，逐个比对官方清单的
   `id`、`version`、`permissions.http.methods`；任一条目落后即非零退出。发布流水线与本地发布前
   各跑一次。这是捕捉本次事故的直接闸门。
3. **运行时兜底（已实现）**：`seed.rs` 的 `is_newer_version` 保证已装新版应用的用户在每次启动时
   用随包官方包覆盖升级，无需等集市。它的边界是「应用版本没升级的用户」，正是第 2 层要覆盖的缺口。

## 4. 验证清单

发布后逐项确认，全部通过才算完成：

- [ ] 远程 `index.json` 中该条目 `version` 等于包内 manifest 版本，`sha256`/`size` 与 zip 实际值一致。
- [ ] `index.json.sig` 与 `index.json` 同次提交（改动任一文件后必须重签）。
- [ ] 用内嵌正确公钥的构建，设 `BUBBLETOOL_MARKETPLACE_URL` 指向索引地址，集市刷新能看到新版本。
- [ ] 安装走通：SHA256/大小校验 → 包内 manifest 与索引一致性 → 权限确认页 → 落盘版本正确。
- [ ] 已装旧版的机器触发自动更新（`settings.marketplace.auto_update`）后版本变为新版；不自动更新时
      列表显示「可更新」。
- [ ] `scripts/check-marketplace-sync.ps1` 退出码为 0。
- [ ] `cargo test --locked` 全绿（含 §3 第 1 层守卫）。

注意：`raw.githubusercontent.com` 有缓存，验证时用 `?cachebust=<随机串>` 或等缓存刷新，
避免「改了却看起来没生效」误判。

## 5. 常见失败对照

| 现象 | 原因 |
| --- | --- |
| 同事装的版本总比官方清单旧 | 该插件版本未发布到集市（本次事故）；跑同步校验确认 |
| 应用提示索引签名失败 | `index.json` 与 `.sig` 不同步，或签名后文件被改写（含行尾转换） |
| 安装时 SHA256/大小不一致 | zip 重新打包后未回写索引 |
| 安装时报「索引版本与包内 manifest 不一致」 | 索引 `version` 与 zip 内 manifest 不符，`verify_entry_matches_manifest` 拦截 |
| 模板与官方清单版本不一致 | 直接改应用会失败；先同步模板再提交 |

## 6. 落地状态

已完成：

1. `scripts/check-marketplace-sync.ps1`：远程索引 vs 官方清单同步校验，落后即非零退出；
   `-RequireAll` 可把「本地有、索引无」也判失败。
2. `scripts/stage-marketplace-plugin.ps1`：打包 + 校验值 + 回写索引条目。
3. Rust 守卫 `core::plugins::marketplace_sync_tests`：模板条目必须与官方清单同 id/version/方法。
4. 索引校验放宽为 `GET`/`POST`/`PUT`，与 manifest 规则一致（否则 nacos 1.1.1 因 `PUT` 无法上架），
   `plugin-protocol.md` / `release-keys.md` 同步修订。

5. 签名走 CI（`.github/workflows/marketplace-sign.yml`，`mode=verify` 已确认 Secret 派生公钥等于
   内嵌常量），不再依赖本地私钥；私钥从未落盘。
6. 已发布并验证（远端实拉验签通过 + 同步校验退出码 0）：nacos.monitor 1.1.1；
   ai.deepseek-balance、ai.openrouter-usage、jenkins.monitor、official.weather-open-meteo、
   official.weather-qweather 各 1.0.1。
7. 待你定夺：本地新增但未上架的 ai.codex-usage、ai.doubao-quota、ai.glm-quota、
   ai.workbuddy-quota 是否发布到集市；索引独有的 moonshot/openai-usage/siliconflow/weather-auto
   五条（本地官方目录已无对应包，但存量用户仍装着）是保留还是下架。
8. （可选）把同步校验加进发布流水线，让漏发布在 CI 直接失败。

注意：`raw.githubusercontent.com` 有缓存，推送后短时间内校验脚本可能仍读到旧索引；
用 `-CacheBust <随机串>` 或等缓存过期再判定，避免误以为没生效。
