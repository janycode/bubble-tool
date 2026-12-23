# 气泡工具 Bubble Tool

[![界面总览](docs/images/hero.jpg)](docs/images/hero.jpg)

## 常驻托盘的气泡通知工具

气泡工具是一款 Rust + egui 构建的 Windows 托盘应用：把天气、系统性能、电量、待办、AI 额度、
Nacos / Jenkins 等监控数据，用丝滑的气泡通知和卡片式预览面板呈现给你。不依赖 Electron，
空闲时几乎不占 CPU，常驻内存目标 ≤ 60 MB。

| 功能 | 可以做什么 |
| --- | --- |
| 气泡通知 | 九宫格锚点、同屏最多 3 条堆叠、三级严重程度配色、悬停暂停、动作按钮、鬼畜爆发 |
| 监控预览 | 托盘左键唤出卡片仪表盘：性能、电量、天气、AI 余量、Nacos、Jenkins 一屏总览 |
| 迷你条 | 悬浮桌面或嵌入 Win11 任务栏，CPU / 内存 / 网络 / 电量等显示项可配置、可排序 |
| 按键提示 | 组合键触发气泡反馈，默认关闭，只做匹配、不记录按键内容 |
| 通知策略 | 手动 / 计划免打扰、同源合并、可配置同屏堆叠上限、系统通知回退、分级声音、历史回看 |
| 插件集市 | 声明式 + QuickJS 两类插件，签名索引、权限确认、多实例、独立配置 |

> 下方界面图依据当前版本的界面规范制作，用于说明布局与交互，实际细节以最新发布为准。

### 丝滑气泡，出现在该在的位置

[![气泡通知与鬼畜模式](docs/images/bubbles.jpg)](docs/images/bubbles.jpg)

- 锚点九宫格单选，默认右下角（与 Windows 通知一致），可切换「跟随鼠标所在屏」。
- 同屏最多 3 条，底部锚点向上生长、顶部与中部向下生长；超出排队（队列上限 20 条）。
- 提醒、警告、紧急三级配色与图标；提醒 6 秒、警告 10 秒（可配）、紧急常驻，悬停暂停计时。
- 卡片背景不透明度 40%–100%（默认 96%），气泡大小 80%–150%（默认 100%）。
- 支持最多 2 个动作按钮，整卡点击执行主动作；同源 60 秒内并入屏上气泡（重置消失计时与轻推动画，不显示计数）。
- 待办的「强烈」类型会叠加**鬼畜模式**：在九个锚点上顺次弹出克隆气泡，同步放大后统一消失。
- 通道偏好可选自动 / 仅气泡 / 仅系统通知。自动模式下：全屏程序或专注助手开启时，提醒 / 警告
  静默、紧急回退系统通知；锁屏时全部静默；气泡渲染失败时回退系统通知。系统通知使用 WinRT
  Toast + AUMID（注册失败再回退托盘 balloon）。

### 一屏看全，监控预览

[![监控预览面板](docs/images/preview.jpg)](docs/images/preview.jpg)

从托盘左键唤出宽 400px 的卡片面板，数据来自各来源的轮询缓存，打开不新增请求：

- 卡片按插件分类分组：系统 → 天气 → AI 余量 → 中间件 → 其他，空组不显示。
- 卡片可见性逐卡开关，默认全部隐藏，与采集、提醒、历史解耦。
- Nacos 明细卡展开服务与实例，可就地编辑实例备注名；显式开启并支持二次确认后，可对实例执行
  上线 / 下线。摘要卡展开后显示该来源最近 5 条通知。
- 顶部显示全局状态（暂停中、更新就绪），支持手动刷新；失焦或 Esc 关闭。

### 迷你条，常驻但不打扰

[![迷你条](docs/images/minibar.jpg)](docs/images/minibar.jpg)

- 两种模式：悬浮（贴屏幕底部、置顶不抢焦点）与 Win11 任务栏覆盖（best-effort，失败自动回退
  悬浮并在设置中提示）。
- 显示项默认 CPU / 内存 / 网络 / 电量，可选温度、显卡、天气、AI 余额、待办数、Nacos 异常数、
  Jenkins 失败数，多选且可排序。
- 文字整体不透明度 0–100%（默认 100%）；刷新频率 1–10 秒（默认 2 秒），同时驱动系统采样与
  迷你条重绘；远端数据只读最近快照。

### 设置与个性化

[![设置窗口](docs/images/settings.jpg)](docs/images/settings.jpg)

设置窗口默认 1080 × 682，宽度固定、高度可拖。页面覆盖：

- **通用**：开机自启、语言、通知测试。
- **外观**：气泡位置、跟随鼠标所在屏、不透明度、主题（跟随系统 / 浅色 / 深色）、气泡大小，
  并实时预览三级样例气泡。
- **预览卡片**：逐卡可见性；**待办**：本地待办与提醒类型；**声音**：分级音效、全局音量、
  系统通知静音；**迷你条**：模式、位置、显示项与顺序。
- **按键提示**：内置 Ctrl+C / Ctrl+S / Caps Lock / Insert，支持自定义「组合键 → 文案」规则
  （上限 20 条）。
- **插件 / 集市**：插件列表、配置表单、集市浏览与安装。
- **气泡提醒**：按提醒项配置免打扰；**历史**：最近 200 条通知回看与清空；**关于**：版本、
  检查更新、脱敏诊断包导出。

### 界面样式概念示意图（v0.2.13 优化方向）

以下 6 张概念示意图对应界面样式还原方案（见 [界面样式 UI 优化方案](docs/ui-style-reproduction-plan.md)），用于说明设置、气泡、预览、控制台与弹窗的视觉目标。

**C1 设置窗口 · 通用页**

[![C1 设置窗口](docs/ui-concepts/c1-settings.jpg)](docs/ui-concepts/c1-settings.jpg)

**C2 通知气泡样式合集**

[![C2 通知气泡样式合集](docs/ui-concepts/c2-bubbles.jpg)](docs/ui-concepts/c2-bubbles.jpg)

**C3 托盘监控预览面板**

[![C3 托盘监控预览面板](docs/ui-concepts/c3-preview-panel.jpg)](docs/ui-concepts/c3-preview-panel.jpg)

**C4 Nacos 插件控制台**

[![C4 Nacos 插件控制台](docs/ui-concepts/c4-nacos-console.jpg)](docs/ui-concepts/c4-nacos-console.jpg)

**C5 生产环境构建确认弹窗**

[![C5 生产环境构建确认弹窗](docs/ui-concepts/c5-confirm-modal.jpg)](docs/ui-concepts/c5-confirm-modal.jpg)

**C6 拖拽排序与迷你条**

[![C6 拖拽排序与迷你条](docs/ui-concepts/c6-reorder-minibar.jpg)](docs/ui-concepts/c6-reorder-minibar.jpg)

## 官方插件

`plugins/official/` 下随仓库维护 10 个官方插件包，随安装包 / 便携包分发，首次启动播种到
`%APPDATA%\BubbleTool\plugins`。其中仅 Open-Meteo 天气默认启用，其余插件需填写凭据后手动启用。

| 分类 | 插件 | 说明 |
| --- | --- | --- |
| 天气 | 天气（Open-Meteo） | 免 Key，手动城市；天气现象变化（多选）、高低温阈值、今日高低温卡片 |
| 天气 | 天气（和风天气 · Key） | 需 Key；实时天气、气象预警出现提醒 |
| AI 余量 | DeepSeek 余额 | 账户余额低于阈值提醒 |
| AI 余量 | OpenRouter 用量 | 本月花费高于阈值提醒 |
| AI 余量 | 智谱 GLM 额度 | 额度已用率高于阈值提醒 |
| AI 余量 | ChatGPT Codex 用量 | 主窗口已用率高于阈值提醒 |
| AI 余量 | 豆包会员额度 | 额度已用率高于阈值提醒 |
| AI 余量 | WorkBuddy 额度 | 资源包剩余容量低于阈值提醒 |
| 中间件 | Nacos 监控 | v3 登录 / TTL 重登、服务 → 实例扇出、出现 / 翻转 / 消失边沿告警（默认只读） |
| 中间件 | Jenkins 监控 | Folder / MultiBranch 递归发现、构建开始 / 结束、失败与 commit 提醒（只读） |

AI 余量包统一 60 秒轮询，阈值告警为紧急级别；天气包 10 分钟轮询，同一时刻仅允许一个天气实例
启用。插件凭据（API Key、密码、Token、Cookie）使用 Windows DPAPI 加密保存，不写入配置文件、
日志或通知正文。

### 插件协议与集市

- 插件包为 zip（`manifest.json` + 可选 `icon.png` + QuickJS 的 `main.js`），分**声明式**（无代码，
  最多 3 步 HTTP 采集 + JSONPath 捕获 + 变化 / 阈值 / 边沿 / 失败 / 恢复断言）与 **QuickJS**
  （沙箱脚本，域名白名单、单次 poll ≤ 30 秒、内存 ≤ 64 MB、KV ≤ 1 MB）两类。
- 同一插件可安装多个实例（多账号），实例独立持有配置、启停状态与通知来源。
- 内置集市从独立公开仓库读取 `index.json` + ed25519 签名，安装前展示将访问的域名、方法与配置
  表单，确认后下载并校验 SHA256。v1 只收录官方插件。
- 协议细节见 [插件协议 v1](docs/plugin-protocol.md)。

## 安装与更新

1. 前往 [Releases](https://github.com/janycode/bubble-tool/releases/latest)，下载
   `BubbleTool-Setup-<version>.exe`（每用户安装器）或 `BubbleTool-<version>-portable.zip`
   （便携包）。当前版本 v0.1.7。
2. 安装包双击即可，无需管理员权限，默认装到 `%LOCALAPPDATA%\Programs\BubbleTool`；便携包解压后
   直接运行 `BubbleTool.exe`。
3. 首次启动会在开始菜单创建带 AUMID 的「气泡工具 Bubble Tool」快捷方式（系统通知依赖它），
   并将官方插件包播种到 `%APPDATA%\BubbleTool\plugins`。

安装版也可用 `BubbleTool-Setup-<version>.exe /S` 静默安装，或用
`%LOCALAPPDATA%\Programs\BubbleTool\Uninstall.exe` 卸载。卸载默认保留 `%APPDATA%\BubbleTool`
中的用户数据。

应用内检查更新：启动后立即首检、此后每 6 小时以及手动触发；发现新版本强制后台限速下载（256 KB/s），
经 ed25519 签名校验（`latest.json`）后就绪并弹气泡提醒重启，未重启前每 24 小时重弹一次；确认后由更新助手替换 exe 并重启。仅稳定通道。

**系统要求：** Windows 10 1809（build 17763）及以上 / Windows 11，仅 x64，不支持 ARM64。

**校验下载：** Release 的 `latest.json` 含 `BubbleTool.exe` 的 SHA256，可用
`Get-FileHash -Algorithm SHA256` 比对。当前安装包与便携包未做 Authenticode 代码签名，
Windows 可能提示「未知发布者」，请核对仓库与文件校验值后再决定运行。

## 数据与隐私

- 设置、通知历史、待办、插件配置与状态保存在 `%APPDATA%\BubbleTool`；便携版可通过
  `BUBBLETOOL_DATA_DIR` 指定数据目录。
- 敏感凭据使用 Windows DPAPI 加密存储，设置界面掩码显示。
- 日志本地滚动保留 7 天，token / 密码自动打码；无遥测、无云端。
- 按键提示默认关闭，全局键盘钩子只做组合键匹配，不记录、不落盘任何按键内容。
- 插件 QuickJS 沙箱无文件系统、进程、注册表能力；所有出站 HTTP 经宿主代理并强制域名白名单。
- 设置内提供脱敏诊断包导出，便于排查问题。

## 从源码构建

需要 Rust stable（MSVC x64 工具链）、MSVC C++ 构建工具与 Windows SDK。

```powershell
rustup default stable-x86_64-pc-windows-msvc
cargo build --locked --release --bin BubbleTool
.\target\release\BubbleTool.exe
```

运行测试与打包：

```powershell
cargo test --locked
powershell -NoProfile -ExecutionPolicy Bypass -File installer\build.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package-portable.ps1
```

低内存设备可设置 `$env:CARGO_BUILD_JOBS = "1"`。CI 在推送 `v<X.Y.Z>` tag 时执行
`cargo fmt`、`cargo clippy -D warnings`、`cargo test`、release 构建、NSIS 安装包与便携包打包，
并生成签名 `latest.json` 后发布 Release。密钥与集市配置见
[发布密钥说明](docs/release-keys.md)。

## 项目结构

```
bubble-tool/
├─ src/
│  ├─ main.rs  app.rs
│  ├─ core/            # 配置、通知策略、历史、声音、插件引擎、集市、更新
│  ├─ platform/win/    # 托盘、Toast、键盘钩子、任务栏、DPAPI、自启
│  ├─ ui/              # 气泡、预览面板、迷你条、设置窗口、主题
│  └─ i18n/            # zh-CN 文案表
├─ plugins/official/   # 10 个官方插件包
├─ installer/          # NSIS 安装器与构建脚本
├─ marketplace/        # 集市索引模板
├─ docs/               # 设计方案、插件协议、ADR、发布密钥
└─ assets/             # 图标
```

设计文档：[开发方案](docs/plan.md) · [插件协议](docs/plugin-protocol.md) ·
[领域词汇表](GLOSSARY.md) · [架构决策](docs/adr/) · [安装包说明](installer/README.md)

## 开源与致谢

本项目代码采用 MIT License（见 `Cargo.toml` 的 `license` 字段；仓库暂未附带独立 LICENSE 文件）。
Rust 依赖、第三方图标及品牌标识沿用各自的许可或权利声明，MIT 不授予这些服务的商标使用权，
也不代表官方合作或认证。

感谢 egui / eframe、rquickjs、rodio 等开源社区，以及提供交互参考的同类项目。
