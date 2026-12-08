# 发布密钥与集市初始化（M4-04 / #32）

本文覆盖发布侧密钥的生成、保管、嵌入与轮换，以及 `bubble-tool-marketplace` 公开仓库的
初始化清单。应用自更新与集市索引使用**两套独立的 ed25519 密钥**，与 Authenticode
代码签名（证书待办）互不替代；协议与规范化串见
[`docs/plugin-protocol.md`](plugin-protocol.md) §9/§10。

> 生产密钥的生成、录入与仓库创建由维护者在本地执行；仓库内只有公钥常量与签名工具，
> 任何私钥都不得提交、打印或写入日志。

## 1. 密钥一览

| 名称 | 用途 | 签名覆盖内容 | 客户端验签位置 |
| --- | --- | --- | --- |
| `APP_SIGNING_KEY` | 应用自更新清单 `latest.json` | 规范化串 `version\|sha256\|channel` | `src/core/updater.rs` 的 `UPDATE_PUBKEY_HEX` |
| `MARKETPLACE_SIGNING_KEY` | 集市索引 `index.json` | `index.json` 文件原始字节（分离签名 `index.json.sig`） | `src/core/marketplace/mod.rs` 的 `MARKETPLACE_PUBLIC_KEY_HEX` |

两把私钥都是 32 字节 ed25519 种子（或 64 字节 keypair `seed‖pub`），以 64/128 位 hex
或 base64 文本保存。工具同时接受 `hex:` / `base64:` 前缀强制指定编码。

## 2. 生成密钥（只在可信本地机器）

任选一种方式生成 32 字节随机种子，**离线保存**（密码管理器 / 加密磁盘），不要留在
shell 历史里：

```powershell
# OpenSSL
openssl rand -hex 32      # 64 位 hex，推荐
openssl rand -base64 32   # base64

# 或 PowerShell 5.1+（无 OpenSSL）
$bytes = New-Object byte[] 32
[System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
([System.BitConverter]::ToString($bytes) -replace '-', '').ToLowerInvariant()
```

约定文件（仅本机，勿提交）：

- `app-signing-key.txt` → 录入 Secret `APP_SIGNING_KEY`
- `marketplace-signing-key.txt` → 录入 Secret `MARKETPLACE_SIGNING_KEY`

## 3. 导出公钥并嵌入源码

先构建签名工具（CI 也会在 release 构建中生成）：

```powershell
cargo build --release --locked --bin bubble-sign
target\release\bubble-sign.exe pubkey --key-file app-signing-key.txt
```

输出的 64 位小写 hex 就是公钥，替换对应占位值后提交：

| 文件 | 常量 | 当前占位值 |
| --- | --- | --- |
| `src/core/updater.rs` | `UPDATE_PUBKEY_HEX` | 64 个 `0` |
| `src/core/marketplace/mod.rs` | `MARKETPLACE_PUBLIC_KEY_HEX` | 64 个 `0` |

占位值让验签**必然失败**（安全失败），在替换前应用不会接受任何更新或集市索引。两处
替换完成后跑一遍 `cargo test --locked`：其中
`signer_tool_output_is_accepted_by_the_manifest_verifier` 与
`signer_tool_output_is_accepted_by_the_index_verifier` 会用发布签名工具实际产出签名并
走客户端验签逻辑，保证格式（hex/base64、规范化串）一致。

开发期可临时覆盖公钥而不改源码：应用更新公钥用
`BUBBLETOOL_UPDATE_PUBKEY`（hex），清单地址用 `BUBBLETOOL_UPDATE_URL`。集市目前只支持
`BUBBLETOOL_MARKETPLACE_URL` 覆盖索引地址，公钥仍取内嵌常量。

## 4. GitHub Secrets 与变量

在 `janycode/bubble-tool` → Settings → Secrets and variables → Actions 配置（Secrets 标签页
建 secret，Variables 标签页建变量）：

| 名称 | 类型 | 用途 |
| --- | --- | --- |
| `APP_SIGNING_KEY` | Repository secret | 发布流水线签 `latest.json`；必需 |
| `MARKETPLACE_SIGNING_KEY` | Repository secret | 仅签名集市索引时使用；发布流水线**不读取**，如在本仓库 Actions 手动运行集市任务再配置 |
| `APP_SIGNING_KEY_NEXT_PUBKEY` | Repository variable（公开值） | 密钥轮换的过渡版本使用：允许内嵌公钥等于“下一把”公钥，见 §6 |

集市仓库 `bubble-tool-marketplace` 若用 Actions 签名，需要在该仓库单独配置
`MARKETPLACE_SIGNING_KEY` secret；手动签名则保存在本机即可。

注意：

- Secrets 不会出现在日志里；流水线只打印由私钥派生的**公钥**与签名（公开信息）。
- 不要在任何 issue、PR、聊天或文档里粘贴私钥；泄露即按 §6 轮换。
- fork/PR 触发的流水线拿不到 Secrets；发布只由 `v*` tag 推送触发。

## 5. 发布流水线如何使用密钥

`.github/workflows/release.yml` 在推送稳定的 `v<X.Y.Z>` tag 后：

1. `cargo fmt` / `cargo clippy -D warnings` / `cargo test` / `cargo build --release --locked`；
2. 校验 tag 版本与 `Cargo.toml` 的 `version` 完全一致（否则更新清单版本会与二进制不符）；
3. 调用 `installer\build.ps1 -SkipBuild -Version <tag>` 与
   `scripts\package-portable.ps1 -SkipBuild -Version <tag>` 产出安装器与便携包；
4. **密钥一致性检查**：`bubble-sign pubkey --key $APP_SIGNING_KEY` 必须等于源码内嵌的
   `UPDATE_PUBKEY_HEX`（轮换过渡期允许等于 `APP_SIGNING_KEY_NEXT_PUBKEY` 变量），否则
   在发布前失败并给出修复提示；
5. `scripts\new-latest-json.ps1` 计算 `BubbleTool.exe` 的 SHA256/大小，用
   `version|sha256|stable` 签名并写 `target\latest.json`（脚本内自检验签）；
6. `gh release create` 上传 `BubbleTool.exe`、`BubbleTool-Setup-<ver>.exe`、
   `BubbleTool-<ver>-portable.zip`、`latest.json`。

`latest.json` 的 `asset.url` 固定指向
`https://github.com/<repo>/releases/download/<tag>/BubbleTool.exe`；更新服务默认读取
`.../releases/latest/download/latest.json`。

## 6. 密钥轮换

ed25519 公钥是编译进二进制的，换钥必须有一个**过渡版本**：旧版本仍用旧钥验签，过渡
版本的二进制内嵌新公钥。集市索引同理（客户端只认内嵌公钥，无法双签）。

### 应用更新密钥 A → B

1. 生成新钥 B，按 §3 把 `UPDATE_PUBKEY_HEX` 改成 B 的公钥并提交；
2. 仓库变量 `APP_SIGNING_KEY_NEXT_PUBKEY` 填 B 的公钥（hex），Secret
   `APP_SIGNING_KEY` 暂时仍是 A；
3. 推 `v*` tag 发布过渡版本：二进制内嵌 B，`latest.json` 由 A 签名——旧版本能验签并
   升级，过渡版本之后会用 B 验签；
4. 过渡版本发布并稳定后，把 Secret `APP_SIGNING_KEY` 换成 B、删除
   `APP_SIGNING_KEY_NEXT_PUBKEY`，后续版本用 B 签名；
5. 仍停留在过渡版本之前的用户无法自动验签后续清单，需要手动安装过渡版本或最新安装包。
   旧钥 A 应在确认无回滚需求后销毁。

### 集市密钥

客户端只认一个内嵌公钥，无法对索引双签，因此换钥的两个方向各有一小段不可用窗口：

1. 先发布内嵌新公钥 B 的应用版本。此时集市索引仍是 A 签名：旧客户端正常，**新版本在
   索引切换前会拒绝加载集市**；
2. 尽快用 B 重新签名 `index.json` 并提交 `index.json.sig`。此后新版本恢复，旧版本拒绝
   加载集市直到升级；
3. 如果想缩短新版本的窗口，可在发布新版本的同一天完成索引重签；无法同时兼容两代客户端，
   除非未来版本支持内嵌多把公钥。

### 泄露处置

立即按上述流程切换新钥；在过渡期用旧钥签名的窗口越短越好。若私钥可能已泄露，不要再用
它签名新内容，并尽快发布内嵌新公钥的版本。

## 7. 本地演练（不发布）

用临时密钥验证“签名 → 验签 → latest.json”全链路，不会触碰生产密钥：

```powershell
$tmp = Join-Path $env:TEMP 'bubble-sign-demo.txt'
$bytes = New-Object byte[] 32
[System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
([System.BitConverter]::ToString($bytes) -replace '-', '').ToLowerInvariant() |
    Set-Content -LiteralPath $tmp -Encoding ASCII

cargo build --release --locked --bin bubble-sign
target\release\bubble-sign.exe pubkey --key-file $tmp

$env:APP_SIGNING_KEY = Get-Content -LiteralPath $tmp -Raw
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\new-latest-json.ps1 `
    -Version 0.1.0 `
    -AssetPath target\release\BubbleTool.exe `
    -AssetUrl 'https://example.invalid/BubbleTool.exe' `
    -OutFile target\latest.json

# 校验（会打印“签名有效”）
$pub = target\release\bubble-sign.exe pubkey --key-file $tmp
$canonical = "0.1.0|$((Get-FileHash target\release\BubbleTool.exe -Algorithm SHA256).Hash.ToLowerInvariant())|stable"
$sig = (Get-Content target\latest.json -Raw | ConvertFrom-Json).signature
target\release\bubble-sign.exe verify-string --pubkey $pub -- $canonical $sig
Remove-Item -LiteralPath $tmp
```

如需让应用实例接受演练清单，构建时设置 `BUBBLETOOL_UPDATE_PUBKEY=<演练公钥>` 并把
`BUBBLETOOL_UPDATE_URL` 指向本地 HTTP 服务；演练密钥用后即删。

## 8. 集市仓库初始化清单（人工执行）

1. **创建仓库**：新建公开仓库 `bubble-tool-marketplace`（默认分支 `main`，可为空）。
   客户端默认索引地址：
   `https://raw.githubusercontent.com/janycode/bubble-tool-marketplace/main/index.json`。
2. **准备索引**：复制本仓库 [`marketplace/index.json`](../marketplace/index.json) 模板，
   替换 `<owner>`、`<64-hex-sha256-of-zip>`、`size` 占位值；条目字段约束：
   - `schema` 固定 `1`；`apiVersion` 当前只支持 `1`；
   - `id` 小写点分（与插件包 `manifest.json` 的 `id` 一致），不得重复；
   - `version` 为三段式数字版本，`minAppVersion` 可选；
   - `zip` 必须是 http(s) 直链；`sha256` 为 64 位小写 hex；`size` 可选但建议填写；
   - `permissions.http.hosts` 只写域名（可含 `{{config.xxx}}`）；`methods` 允许 `GET`/`POST`，
     QuickJS 写操作可加 `PUT`，且必须与包内 manifest 的方法集合完全一致；
   - 索引上限 1MB，单个 zip 上限 32MB。
3. **打包插件**：每个官方插件目录本身就是包内容（`manifest.json` 在 zip 根目录）：
   ```powershell
   Compress-Archive -Path plugins\official\nacos.monitor\* `
       -DestinationPath dist\nacos.monitor-1.0.0.zip -CompressionLevel Optimal
   ```
   在集市仓库为每个插件/版本建 Release 并上传 zip（例如 tag `nacos.monitor-v1.0.0`），
   把 Release 资产直链填入 `zip`。
4. **填写校验值**：
   ```powershell
   Get-FileHash dist\nacos.monitor-1.0.0.zip -Algorithm SHA256
   (Get-Item dist\nacos.monitor-1.0.0.zip).Length
   ```
5. **签名索引**（模板与签名脚本见本仓库 `marketplace/` 与 `scripts/`）：
   ```powershell
   $env:MARKETPLACE_SIGNING_KEY = Get-Content marketplace-signing-key.txt -Raw
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-marketplace-index.ps1 `
       -IndexPath <marketplace-repo>\index.json `
       -SignerPath target\release\bubble-sign.exe
   ```
   脚本输出 `index.json.sig`（默认 hex；也支持 `-Format base64`）并自检验签。签名覆盖文件
   原始字节：脚本会先把 `index.json` 规范化为 UTF-8 无 BOM + LF（必要时就地改写，请提交
   改写后的文件），避免 Git 在提交时转换行尾导致发布后验签失败；建议集市仓库根目录加
   `.gitattributes`（`*.json text eol=lf`）。
6. **发布**：`index.json` 与 `index.json.sig` 必须**同时**提交到 `main`；只更新索引不更新
   签名会被客户端整体拒绝。raw.githubusercontent 有缓存，用
   `?cachebust=` 或等待缓存刷新验证时注意。
7. **端到端验证**：
   - 内嵌正确 `MARKETPLACE_PUBLIC_KEY_HEX` 的构建，设置
     `BUBBLETOOL_MARKETPLACE_URL` 指向索引地址（`.sig` 同名同目录）；
   - 在应用「插件 → 集市」刷新，确认列表出现；改动索引任一字节后确认加载被拒绝（负向用例）；
   - 安装一个插件，确认 SHA256、大小、包内 `manifest` 与索引一致后进入权限确认页。
8. **治理**：v1 只收录官方插件；每个 zip 上传前过一遍仓库 review。密钥轮换按 §6 执行。

### 常见失败诊断

| 现象 | 原因 |
| --- | --- |
| 流水线在 “Check signing keys” 失败 | Secret 与内嵌公钥不一致，或仍是占位值；按 §3/§6 处理 |
| 应用提示“集市公钥尚未配置（占位值）” | `MARKETPLACE_PUBLIC_KEY_HEX` 未替换 |
| 应用提示索引签名失败 | `index.json.sig` 与当前 `index.json` 不同步、密钥不匹配或签名文件损坏 |
| 安装时 SHA256/大小不一致 | zip 重新打包后未更新索引 |
| 更新提示“新版本已就绪”但安装后版本未变 | tag 版本与 `Cargo.toml` 版本不一致，流水线版本校验会拦截 |
