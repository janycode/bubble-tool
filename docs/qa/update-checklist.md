# 应用自更新自测清单

日期：2026-12-07 · 关联：`docs/plan.md` §2.11/§5.14、`docs/release-keys.md`、`src/core/updater.rs`、`src/ui/settings/pages/about.rs`

## 目标与范围

- **主线**：本地端到端演练。临时 ed25519 密钥 + 本地 HTTP 服务 + 便携包（release 构建），走完「检查 → 下载 → 就绪 → 重启替换 → 自动重启」全链路。不触碰生产密钥、不打 tag、不影响真实安装。
- 自动化单测（`cargo test`，`src/core/updater.rs` 内 30+ 项）已覆盖纯逻辑；本清单只补**端到端**与**负向**验证，两者互补。
- 真实 Release 最终验收见文末「可选：真实发布链路验收」。

## 前置

| 项 | 说明 |
| --- | --- |
| 构建 | `cargo build --release --locked`，产出 `target\release\BubbleTool.exe` 与 `target\release\bubble-sign.exe` |
| 便携包 | `powershell -File scripts\package-portable.ps1 -SkipBuild` → `target\portable\BubbleTool-0.1.6-portable.zip` |
| Python | 用于本地 HTTP 服务（`python -m http.server`） |
| 当前版本 | `Cargo.toml` version = `0.1.6`；清单版本必须 > 0.1.6，本清单用 `0.1.7` |

## 一次性准备（临时目录）

```powershell
$tmp = Join-Path $env:TEMP 'bubbletool-update-selftest'
Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
$serve   = Join-Path $tmp 'serve'
$portable = Join-Path $tmp 'portable'
$staging = Join-Path $tmp 'staging'
$data    = Join-Path $tmp 'data'
$key     = Join-Path $tmp 'key'
New-Item -ItemType Directory -Path $serve,$staging,$data,$key -Force | Out-Null

# 1) 临时私钥（32 字节种子，hex；用后即删）
$bytes = New-Object byte[] 32
[System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
$seed = ([System.BitConverter]::ToString($bytes) -replace '-', '').ToLowerInvariant()
$seed | Set-Content -LiteralPath (Join-Path $key 'app-signing-key.txt') -Encoding ASCII

# 2) 公钥（启动时通过 BUBBLETOOL_UPDATE_PUBKEY 注入，不改源码）
$pub = (target\release\bubble-sign.exe pubkey --key-file (Join-Path $key 'app-signing-key.txt')).Trim()
Write-Host "公钥：$pub"

# 3) 「新版本」二进制：复制当前 release exe（同一二进制，成功判据见下）
Copy-Item target\release\BubbleTool.exe (Join-Path $serve 'BubbleTool-0.1.7.exe')

# 4) 解压便携包（当前版本 0.1.6）
Expand-Archive target\portable\BubbleTool-0.1.6-portable.zip -DestinationPath $portable -Force

# 5) 生成清单（手工构造：本地 http 需绕过发布脚本的 https 限制）
$asset = Join-Path $serve 'BubbleTool-0.1.7.exe'
$hash = (Get-FileHash -LiteralPath $asset -Algorithm SHA256).Hash.ToLowerInvariant()
$size = (Get-Item -LiteralPath $asset).Length
$canonical = "0.1.7|$hash|stable"
$sig = (target\release\bubble-sign.exe sign-string --key-file (Join-Path $key 'app-signing-key.txt') --format hex -- $canonical).Trim()
target\release\bubble-sign.exe verify-string --pubkey $pub -- $canonical $sig   # 应输出「签名有效」
$manifest = [ordered]@{
  version   = '0.1.7'
  channel   = 'stable'
  notes     = '自测更新包'
  pubDate   = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
  asset     = [ordered]@{ url = 'http://127.0.0.1:8799/BubbleTool-0.1.7.exe'; sha256 = $hash; size = $size }
  signature = $sig
}
[System.IO.File]::WriteAllText((Join-Path $serve 'latest.json'), (($manifest | ConvertTo-Json -Depth 5) + "`n"), (New-Object System.Text.UTF8Encoding($false)))

# 6) 本地 HTTP 服务：在单独终端保持运行
#    python -m http.server 8799 --directory $serve
```

## 启动被测实例（便携 0.1.6）

```powershell
$env:BUBBLETOOL_UPDATE_URL    = 'http://127.0.0.1:8799/latest.json'
$env:BUBBLETOOL_UPDATE_PUBKEY = $pub
$env:BUBBLETOOL_UPDATE_DIR    = $staging
$env:BUBBLETOOL_DATA_DIR      = $data
$env:BUBBLETOOL_INSTANCE_SUFFIX = 'selftest'   # 隔离单实例，避免与开发实例互斥
Set-Location $portable
.\BubbleTool.exe
```

打开 **设置 → 关于与更新**。

## 成功判据（重要）

「新版本」二进制是当前 release exe 的副本，因此安装后应用**仍报告 0.1.6**——这是测试 artifact，不是 bug。真实成功判据：

1. 目标 exe 的 SHA256 == `serve\BubbleTool-0.1.7.exe` 的 SHA256；
2. 应用被更新助手自动重启（进程回来、托盘图标在）；
3. `staging\update-helper.log` 含 `replaced BubbleTool.exe` 与 `restarted BubbleTool`。

如需验证「版本号真的变化」，额外把 `Cargo.toml` version 改成 `0.1.7` 重新构建一次并作为「新」二进制（可选，见 O7）。

## 必做用例

| # | 用例 | 操作 | 预期 |
| --- | --- | --- | --- |
| U1 | 检查 + 下载 + 就绪 | 启动后点「立即检查」 | 状态「新版本已就绪，重启后安装」；`staging\BubbleTool-0.1.7.exe` 存在且 SHA256 == 清单；收到就绪气泡 |
| U2 | 重启并安装 | 点「重启并安装」 | 应用退出 → 自动重启；目标 exe SHA256 == staged；`BubbleTool.exe.bak` 存在；日志含 replaced/restarted |
| U3 | 签名错误 | 改 `latest.json` 的 `signature` 一个字符，点「立即检查」 | 状态「更新检查失败」，错误含「签名」；不产生 staged |
| U4 | 哈希不符（自洽签名） | 用同一私钥重签：`sha256` 改成 `"cd"*32`，size 不变 | 下载后失败，错误含「SHA256」；staging 无残留 |
| U5 | 大小不符（自洽签名） | 重签：`size` + 1 | 失败含「大小」；无残留 |
| U6 | 清单损坏 | `latest.json` 改非法 JSON，或删掉 `asset` | 失败含「清单」 |
| U7 | 网络失败 | `BUBBLETOOL_UPDATE_URL` 指向未占用端口 | 失败含「网络」 |
| U8 | 预发布 / 非稳定 | version 改 `0.1.8-beta.1` 并重签 | 「已是最新版本」，不下载 |
| U9 | 同 / 旧版本 | version 改 `0.1.6` 或 `0.1.5` 并重签 | 「已是最新版本」 |
| U10 | 跳过版本 | 对 0.1.7 点「跳过此版本」 | 状态「已跳过此版本」；staging 文件被删；设置记录 `skipped_version`；「不再跳过」可恢复 |
| U11 | 强制后台下载与限速 | 设置页确认已无「后台自动下载」开关；检查发现新版本后不点任何按钮 | 自动进入「正在下载…」并按约 256 KB/s 推进，完成后就绪并弹气泡（ADR-0043） |
| U12 | 关闭自动检查 | 设置关「自动检查更新」 | 启动后不自动检查；「立即检查」仍可用（手动检查发现新版本仍强制后台下载） |
| U13 | 调试构建防护 | 用 `target\debug\BubbleTool.exe` 重复 U1 | 可到就绪，但「重启并安装」被拦截（显示调试构建提示），不生成 `apply-update.ps1` |
| U14 | 就绪每日重弹 | 下载完成弹第一次气泡后关掉气泡但不重启 | 24 小时后再次弹就绪气泡；跳过该版本后不再重弹（单测用短间隔覆盖，真机等 24 小时可选） |

> **负向用例 U4/U5 必须先重签**：清单签名覆盖 `version|sha256|channel`，只改数值不重签会先失败在验签，测不到下载校验。

## 可选 / 边界用例

| # | 用例 | 说明 |
| --- | --- | --- |
| O1 | 5 分钟自动首检 | 真等一次，验证 `CheckSchedule`；6 小时间隔靠单测，不必真等 |
| O2 | 更新助手等待超时 | 120s 超时路径，成本高 |
| O3 | 替换失败不破坏原 exe | 对目标目录拒绝写 ACL，验证失败后原 exe 仍在 |
| O4 | 回滚恢复 | e2e 构造困难，依赖单测 `install_script_*` + 脚本审查 |
| O5 | Start-Process 重启失败 | 已知遗留 #3：重启失败不回滚，记录即可 |
| O6 | 真实发布链路验收 | 见文末 |
| O7 | 版本号真实变化 | 临时把 `Cargo.toml` version 提到 0.1.7 构建，作为「新」二进制重复 U1/U2 |

## 证据留存

- 每步记录「预期 / 实际 / 结论」。
- 保留：`latest.json`、`update-helper.log`、目标 exe 与 staged 的 SHA256 输出、关键状态截图。
- 清理：停止 python 服务；`Remove-Item $tmp -Recurse -Force`；删除临时密钥文件。

## 可选：真实发布链路验收（发版前）

1. 用生产 `APP_SIGNING_KEY` 按 `docs/release-keys.md` 签 `latest.json`（`scripts\new-latest-json.ps1`）。
2. 打 `v<X.Y.Z>` tag，CI 产出 Release（exe + 安装器 + 便携包 + `latest.json`）。
3. 安装上一正式版本，等待自动检查或手动检查，确认升级后版本号变化、`.bak` 保留。
4. 负向：临时改坏 `latest.json` 一个字节，确认客户端拒绝。

## 已知限制

- 本地 HTTP 绕过发布脚本的 https 校验，仅用于自测；生产清单仍以 `scripts\new-latest-json.ps1` 为准。
- 「新版本」与当前为同一二进制时，版本号不变属预期；版本号验证见 O7。
- 更新助手 `Start-Process` 失败不回滚（遗留 #3）。

## 执行记录（2026-12-07 本地演练）

**环境限制**：本机通过自动化工具的合成点击无法驱动 egui 内容（窗口标题栏可点，页面控件不响应），因此 U1 走 headless 自动检查、U2 直接执行助手脚本；U3/U4 等负向用例由 `updater` 单测覆盖。

| 项 | 结果 | 证据 |
| --- | --- | --- |
| U1 自动检查→下载→就绪 | 通过 | release 便携实例 19:44:13 启动，19:49:13 触发；日志「更新包已下载并通过校验」「新版本已下载并就绪」；`staging\BubbleTool-0.1.7.exe` 的 SHA256 == 清单 `asset.sha256`；HTTP 服务日志记录同秒拉取 `latest.json` 与 exe |
| U2 替换机制 | 通过 | 助手脚本等待旧进程退出→备份→替换→重启，退出码 0；目标哈希 == staged，备份哈希 == 替换前 |
| 回滚路径 | 通过 | 构造替换失败后目标被恢复为原哈希，日志含 `replace failed` 与 `restored the previous executable`，退出码 1 |
| 负向（自动化） | 通过 | `cargo test --bin BubbleTool updater` 32 passed / 0 failed |
| 负向（真实网络失败） | 通过 | 服务未启动时自动检查失败，界面与日志均报「更新检查失败」，未产生 staged |

**未执行（受 GUI 限制）**：手动「立即检查」按钮、跳过版本、自动检查开关的界面路径；对应逻辑由 `updater` 单测与设置镜像测试覆盖。
