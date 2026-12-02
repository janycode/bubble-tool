# 安装包与便携包（M4-03 / #31）

本目录提供气泡工具的 NSIS 每用户安装器、便携 zip 的构建脚本和使用说明。tag 发布流水线见
[`.github/workflows/release.yml`](../.github/workflows/release.yml)（#32）；密钥、Secrets 与
集市初始化见 [`docs/release-keys.md`](../docs/release-keys.md)。代码签名证书与自更新助手
（#30）不在本工单内。

## Windows 要求

- Windows 10 1809（build 17763）及以上 / Windows 11，**仅 x64**；不支持 ARM64（plan §1）。
- 每用户安装，不需要管理员权限；安装目录固定为
  `%LOCALAPPDATA%\Programs\BubbleTool`（高级用法可用 NSIS `/D=` 覆盖）。
- 构建机：Rust stable（MSVC x64 工具链）、NSIS 3.x、Windows PowerShell 5.1+。

## 产物

| 产物 | 路径 | 说明 |
| --- | --- | --- |
| staging | `target\installer\payload\` | `BubbleTool.exe` + `plugins\official\**` + `README.txt` |
| 安装包 | `target\installer\BubbleTool-Setup-<version>.exe` | NSIS 每用户安装器 |
| 便携包 | `target\portable\BubbleTool-<version>-portable.zip` | zip 根目录即上面 staging 内容 |
| 原始 exe | `target\release\BubbleTool.exe` | 自更新（#30/#32）使用的独立资产 |

安装后目录：

```
%LOCALAPPDATA%\Programs\BubbleTool\
├─ BubbleTool.exe
├─ README.txt
├─ Uninstall.exe
└─ plugins\official\
   ├─ ai.deepseek-balance\ ...（5 个 AI 余额包）
   ├─ weather\ ...（4 个天气包）
   ├─ jenkins.monitor\
   └─ nacos.monitor\
```

用户数据仍在 `%APPDATA%\BubbleTool`（plan §6），与安装目录分离；便携包默认也使用该目录，
除非启动前设置 `BUBBLETOOL_DATA_DIR`（见随包 `README.txt`）。

## 构建

在仓库根目录执行：

```powershell
# 安装包（cargo build --release --locked → staging → makensis）
powershell -NoProfile -ExecutionPolicy Bypass -File installer\build.ps1

# 便携 zip（复用同一 staging）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package-portable.ps1
```

常用参数：

| 脚本 | 参数 | 作用 |
| --- | --- | --- |
| `installer\build.ps1` | `-SkipBuild` | 跳过 cargo，复用已有 `target\release\BubbleTool.exe` |
| | `-StageOnly` | 只生成 staging，不调用 makensis（无 NSIS 时也能检查目录） |
| | `-Version <ver>` | 覆盖版本号（默认读 `Cargo.toml`；自动去掉 tag 的 `v` 前缀） |
| | `-MakensisPath <exe>` | 显式指定 makensis 路径 |
| `scripts\package-portable.ps1` | `-SkipBuild` / `-Version` | 同上 |

未找到 makensis 时脚本会打印安装指引并以退出码 1 结束。安装方式任选：

```powershell
winget install --id NSIS.NSIS -e
choco install nsis -y
# 或从 https://nsis.sourceforge.io/Download 下载安装
```

脚本会自动查找 PATH、`Program Files (x86)\NSIS`、`Program Files\NSIS`、
`%LOCALAPPDATA%\Programs\NSIS` 与 Chocolatey bin 目录。

`installer\usage.txt` 是随包 README 模板，构建时把 `{{VERSION}}` 替换为当前版本并写入
staging 的 `README.txt`（UTF-8）。安装器与便携包共用 `scripts\release-common.ps1` 的
版本解析、cargo 构建与 staging 逻辑，避免两份包结构漂移。

## 安装与卸载行为

- **开始菜单快捷方式**：安装器创建普通 `$SMPROGRAMS\气泡工具 Bubble Tool.lnk`。应用首次
  运行会检查快捷方式目标与 `System.AppUserModel.ID`，发现安装器留下的快捷方式缺少 AUMID
  时就地重建，写入 `JiangYuan.BubbleTool`。因此安装后首次启动即可使用 WinRT Toast；若注册
  失败仍按原逻辑回退托盘 balloon。`src/platform/win/toast.rs` 为此增加了目标 + AUMID 双重
  校验（普通快捷方式不再被误判为"已就绪"）。
- **桌面快捷方式**：组件页可选，默认不勾选；卸载时一并删除。
- **开机自启**：安装器不写注册表，由应用启动时按设置同步
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\BubbleTool`（默认开启）。卸载仅在
  该值仍指向本安装目录时删除，避免误删便携版写入的自启。
- **官方插件包**：随安装目录/zip 分发到 `plugins\official`；应用启动时播种到
  `%APPDATA%\BubbleTool\plugins`，来源优先级为 `BUBBLETOOL_OFFICIAL_PLUGINS_DIR` >
  exe 同级 `plugins\official` > 源码树。升级时安装器整目录替换 `plugins\official`，避免
  旧包残留被再次播种。
- **升级**：安装器先结束同名运行实例，再覆盖 exe 并替换官方包目录；设置与用户插件保留。
- **卸载**：`Uninstall.exe` 先 `taskkill /F /IM BubbleTool.exe /T`（会结束所有同名实例，
  包括便携版；单实例模型下同时运行多份并非常规场景），然后删除开始菜单/桌面快捷方式、
  exe、README、Uninstall.exe、`plugins` 目录与卸载注册表项，最后仅在目录为空时移除安装
  目录。**默认保留 `%APPDATA%\BubbleTool`**，交互式卸载会弹窗提示可手动删除；静默卸载
  （`/S`）不弹窗。
- **静默安装/卸载**：`BubbleTool-Setup-<version>.exe /S`、
  `"$env:LOCALAPPDATA\Programs\BubbleTool\Uninstall.exe" /S`。静默安装不会创建可选桌面
  快捷方式，也不会自动运行应用。

## 代码签名与图标（待办）

- 当前产物**未做 Authenticode 代码签名**，SmartScreen 可能提示"未知发布者"；验证来源后
  可选择"仍要运行"。证书申请/采购完成后补：
  ```powershell
  signtool sign /fd SHA256 /td SHA256 /tr http://timestamp.digicert.com /f cert.pfx /p <password> `
      target\release\BubbleTool.exe
  signtool sign /fd SHA256 /td SHA256 /tr http://timestamp.digicert.com /f cert.pfx /p <password> `
      target\installer\BubbleTool-Setup-<version>.exe
  ```
  先签 exe 再打包，安装包内就是已签名的 exe；便携 zip 同理。签名私钥/密码必须放 CI
  Secrets，不能进仓库（#32）。
- Authenticode 与应用自更新的 `latest.json` ed25519 签名（#32 已实现签名工具与流水线）是
  两套独立机制，不能互相替代。私钥/密码必须放 CI Secrets，不能进仓库（见
  [`docs/release-keys.md`](../docs/release-keys.md)）。
- 图标/版本资源为占位：NSIS 安装器已写入 `VIProductVersion`、`ProductName`、
  `FileVersion`、`ProductVersion` 与版权信息；仓库暂无图标资源时使用 NSIS 默认图标。
  放入 `assets\bubbletool.ico` 后 `installer\build.ps1` 会自动通过 `/DAPP_ICON` 启用
  安装器/卸载器图标。应用 exe 自身的图标与版本资源尚未嵌入，需要在 Cargo 构建侧补
  `build.rs` + winres/embed-resource（本工单未改应用构建），在此之前 exe 与快捷方式显示
  系统默认图标。

## 验证

本地快速检查（无需 NSIS）：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File installer\build.ps1 -StageOnly
Get-ChildItem target\installer\payload
Get-ChildItem target\installer\payload\plugins\official -Recurse -Filter manifest.json
```

手工验收矩阵（需真实 Windows 桌面）：

1. 干净 Win10 1809 / Win11 x64 上以普通用户安装，确认安装到
   `%LOCALAPPDATA%\Programs\BubbleTool`、开始菜单出现"气泡工具 Bubble Tool"。
2. 首次启动后用 Shell.Application 读取快捷方式属性，确认
   `System.AppUserModel.ID = JiangYuan.BubbleTool`：
   ```powershell
   $shell = New-Object -ComObject Shell.Application
   $folder = $shell.Namespace("$env:APPDATA\Microsoft\Windows\Start Menu\Programs")
   $folder.ParseName("气泡工具 Bubble Tool.lnk").ExtendedProperty("System.AppUserModel.ID")
   ```
3. 触发一次系统通知（配置天气/插件或使用 debug 构建 `--test-toast`），确认 Toast 进入
   通知中心且点击打开预览面板；设置 `BUBBLETOOL_DISABLE_TOAST=1` 时回退 balloon。
4. 确认 `HKCU\...\Run\BubbleTool` 指向安装目录，设置中关闭自启后该值消失。
5. 检查日志中首次启动播种 11 个官方包、仅 `official.weather-open-meteo` 默认启用。
6. 运行中直接执行卸载，确认进程被结束、快捷方式与程序目录删除、
   `%APPDATA%\BubbleTool` 保留且弹窗提示。
7. 便携 zip 解压到任意目录运行；设置 `BUBBLETOOL_DATA_DIR` 后确认数据写到指定目录。
8. 覆盖安装升级：确认旧 `plugins\official` 被替换、用户设置与插件配置保留。

## CI 发布流水线（#32）

`.github/workflows/release.yml` 在推送 `v<X.Y.Z>` tag 时运行（Windows runner）：

1. `cargo fmt --all -- --check`、`cargo clippy --all-targets --locked -- -D warnings`、
   `cargo test --locked`、`cargo build --release --locked`；
2. 校验 tag 版本与 `Cargo.toml` 的 `version` 完全一致（不一致会给出明确错误，避免
   `latest.json` 版本与二进制不符）；
3. 用 `choco install nsis` 安装 NSIS，再以
   `installer\build.ps1 -SkipBuild -Version <tag>` 与
   `scripts\package-portable.ps1 -SkipBuild -Version <tag>` 复用 release 构建产物；
4. 用 GitHub Secret `APP_SIGNING_KEY` 生成并签名 `latest.json`（脚本
   `scripts\new-latest-json.ps1`，签名覆盖 `version|sha256|stable`），发布前检查 Secret
   公钥与 `src/core/updater.rs` 的 `UPDATE_PUBKEY_HEX` 一致（占位值会直接失败）；
5. `gh release create` 上传 `BubbleTool.exe`、`BubbleTool-Setup-<version>.exe`、
   `BubbleTool-<version>-portable.zip` 与 `latest.json`。

流水线失败时最后一步 “Diagnostics on failure” 会打印工具链版本、makensis 路径、各产物
目录与 `latest.json`，并对常见原因（tag/版本不一致、密钥不一致、缺 NSIS、资产缺失）给出
提示。步骤命名为英文，便于在 Actions 日志中定位。

发布前的人工配置（密钥生成、GitHub Secrets、公钥嵌入、轮换与集市初始化）见
[`docs/release-keys.md`](../docs/release-keys.md)。签名工具：

```powershell
cargo build --release --locked --bin bubble-sign
target\release\bubble-sign.exe pubkey --key-file app-signing-key.txt
target\release\bubble-sign.exe sign-string --key-file app-signing-key.txt -- "1.0.0|<sha256>|stable"
```

### 给流水线维护者的提示

- Windows runner 预装 NSIS 3.x（`choco install nsis -y` 或
  `winget install --id NSIS.NSIS -e`），或直接使用
  `-MakensisPath "$env:ProgramFiles(x86)\NSIS\makensis.exe"`。
- 先 `cargo build --release --locked`，再以 `-SkipBuild -Version "${{ github.ref_name }}"`
  调用两个脚本（`v0.1.0` 会自动归一为 `0.1.0`），避免重复编译。
- 需要上传的资产：`target\release\BubbleTool.exe`、
  `target\installer\BubbleTool-Setup-<version>.exe`、
  `target\portable\BubbleTool-<version>-portable.zip`，以及 `target\latest.json`。
- 调试安装器内容可用 `installer\build.ps1 -StageOnly` 先检查 `target\installer\payload`；
  makensis 失败时脚本以非零退出码结束，日志级别为 `/V2`。
- 执行策略：`powershell -NoProfile -ExecutionPolicy Bypass -File ...`；脚本兼容
  Windows PowerShell 5.1（windows-latest 默认）。
