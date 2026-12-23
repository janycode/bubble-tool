# 气泡工具 Bubble Tool 开发方案

> 状态：设计定稿（2026-12-01，grilling 全部决策已确认）
> 版本：v1 设计基线

## 1. 产品定位与范围

Rust 构建的 Windows 托盘气泡通知工具，常驻后台。核心是丝滑的气泡通知（同屏最多 3 条，支持系统通知回退），配套托盘图标、预览面板、迷你条、按键提示，以及"内置集市"插件体系。

v1 内置提醒：天气、系统性能、电量、日程待办、AI 余额；官方插件：Nacos 监控、Jenkins 构建监控。

不做（v1）：灵动岛、外部日历（ICS/CalDAV）、Exchange ActiveSync、Jenkins 写操作、插件自定义 UI、亚克力/毛玻璃、ARM64、云同步、遥测。

## 2. 已锁定的产品行为

### 2.1 托盘与生命周期

- 托盘图标常驻。**左键单击打开预览面板（M1 阶段以设置窗口占位，预览面板在 M2 实现）；右键弹菜单**（监控预览 / 暂停通知 1 小时或今天 / 通知历史 / 设置 / 检查更新 / 退出）
- 单实例运行，二次启动唤出预览面板
- 开机自启默认开启（HKCU Run），设置可关
- 显示名"气泡工具 Bubble Tool"，可执行文件 `BubbleTool.exe`，AUMID `JiangYuan.BubbleTool`

### 2.2 气泡

- 锚点九宫格单选：左上 / 上中 / 右上 / 左中 / 中心 / 右中 / 左下 / 下中 / 右下，默认**右下**（与 Windows 通知一致）
- 显示器默认主屏，另提供"跟随鼠标所在屏"开关
- 堆叠：底部锚点最新一条在最下、向上生长（Windows 行为）；顶部与中部锚点最新一条在最上、向下生长；中部三类整组垂直居中；组间距 8px、距工作区边缘 16px
- 同屏最多条数可配置（1–10，默认 3），超出排队（队列上限 20 条）；超出工作区高度时自动收敛到可容纳条数；同源 60 秒内合并到屏上气泡（重置计时与轻推动画，不显示计数）
- 不做按 `dedupKey` 的冷却：重复触发逐个弹出，是否刷屏由同屏上限与合并窗口约束（ADR-0016）
- 生命周期：提醒 6 秒 / 警告 10 秒（可配）/ 紧急常驻；悬停暂停计时；带关闭按钮；整卡点击执行主动作；最多 3 个动作按钮
- 全局不透明度滑杆 40%–100%，默认 96%，仅作用于卡片背景，文字/图标不透明
- 气泡大小滑杆 80%–150%，默认 100%：同比例缩放卡片、字体、图标、内边距与按钮；边距/阴影/堆叠间距固定
- 弹簧滑入/淡出动画；配色跟随主题，深浅色跟随系统
- 按键提示气泡特殊策略：提醒级、不响铃、不计历史、同规则 2 秒节流、队列满时优先丢弃

### 2.3 通道与回退

- 每个通知源的通道偏好：自动（默认）/ 仅气泡 / 仅系统通知
- 自动模式下：全屏程序运行或专注助手开启 → 提醒/警告静默，紧急回退系统通知；锁屏 → 全部静默；气泡渲染失败 → 回退系统通知（专注助手/演示模式以 `SHQueryUserNotificationState` 最佳努力识别，QUNS_BUSY/PRESENTATION/QUIET_TIME 归入全屏类规则）
- 系统通知通道使用 WinRT Toast（AUMID 注册，进通知中心，点击打开预览面板）；注册失败或便携版未注册时回退 Shell_NotifyIcon 气泡
- 系统通知声音由 Toast 控制（默认音/静音，设置页"系统通知静音"可配）

### 2.4 免打扰与声音

- 手动暂停：1 小时 / 今天，全部静默（历史照记）
- 计划免打扰：默认关闭；开启默认 23:00–08:00；时段内提醒/警告静默、紧急仍弹气泡
- 声音：每级可独立选择 内置音效 / Windows 系统事件音 / 自定义 wav / 静音；全局音量可调；同一批通知只响一次；免打扰、锁屏、手动暂停时静音

### 2.5 通知历史

- 本地保留最近 200 条（JSONL），记录送达与被抑制（免打扰/静音/溢出等）的通知；按键提示不入历史；设置窗口内查看

### 2.6 预览面板

- 从中托盘左键唤出，按「卡片可见性」显示卡片（性能、电量、天气、AI 余量、今日待办、Nacos 健康、Jenkins 构建等），显示最近快照关键指标与状态徽标；卡片平铺展示，默认按「插件分类」排序（系统 → 天气 → AI 余量 → 中间件 → 其他），并可在「托盘监控预览」页拖动手动排序（ADR-0021）；可见性逐卡开关、默认全关（存量升级保持原可见状态），与采集/通知解耦
- 数据来自轮询缓存，打开不新增请求；提供手动刷新按钮
- 插件卡片点击原地展开/收起：明细卡（含服务实例）展开服务与实例，摘要卡展开该来源最近 5 条通知（相对时间+级别+标题，无则「暂无通知」）；默认是否展开由插件实例的 `cardExpanded` 决定；内置卡片（性能/电量）点击进入设置；Nacos 显式开启后支持实例上下线（二次确认）；顶部显示全局状态（暂停中、更新就绪）
- 宽 400px，高度随卡片滚动；失焦自动关闭，Esc 可关

### 2.7 迷你条

- 两种模式：悬浮（v1 默认，贴屏幕底部、置顶不抢焦点、可开关）与 Win11 任务栏覆盖（best-effort）
- 覆盖位置在"小组件与开始按钮之间"空白区，可选左（贴小组件）/右（贴开始按钮，默认）两侧，宽度自适应；点击打开预览面板；随任务栏自动隐藏/显示，前台全屏应用时暂时隐藏；覆盖失败或系统更新后失效时自动回退悬浮并在设置中提示
- 显示项默认 CPU / 内存 / 网络 / 电量；可选加：温度、显卡、天气、AI 余额、待办数、Nacos 异常数、Jenkins 失败数，多选可排序；CPU/内存只显示百分比
- 文字整体不透明度 0–100%（10 刻度，默认 100%）；刷新频率可配 1–10s（默认 2s），同时驱动系统采样与迷你条重绘；远端数据仍按各自轮询、迷你条只读快照

### 2.8 按键提示

- 内建原生能力，默认全局关闭；内置四项可逐项开关：Ctrl+C（复制成功）、Ctrl+S（保存成功）、Caps Lock（大写开/关）、Insert（插入/改写）
- 支持自定义"组合键 → 文案"规则（上限 20 条）；文案可编辑
- 全局低级键盘钩子实现，只做组合键匹配，不记录、不落盘任何按键内容；管理员权限窗口内的按键监听不到（已知限制）
- "复制成功/保存成功"仅为按键反馈，不校验实际结果

### 2.9 数据源

- 天气：只保留手动城市包——Open-Meteo（免 Key）与和风天气（Key），城市必填；触发：天气现象变化（可多选）、温度骤变（阈值可配）、和风可用时追加气象预警；轮询 10 分钟
- AI 余量：DeepSeek、OpenRouter、GLM、WorkBuddy、Codex、豆包 6 家官方包（Claude 暂缓）；同一模型可添加多个实例（多账号）；余额低于阈值使用紧急气泡；轮询 1 分钟；其余提供商由用户自建声明式插件或模板库添加
- 系统性能：CPU/内存 ≥90% 持续 5 分钟、磁盘剩余 <10% 默认开启；GPU/温度等可选项
- 电量：≤20% 警告、≤10% 紧急（阈值可配）；充满提醒默认关
- 日程待办：本地待办（原生），到期提醒，提醒发出后自动标记已完成；每条可单独选择通知类型（提醒/警告/紧急/强烈[鬼畜]，默认提醒）；提醒弹窗提供「稍后 5 分钟 / 稍后 30 分钟 / 已完成」快捷按钮；外部日历推迟到 v1.1

### 2.10 插件与集市

- 两级插件：声明式插件（无代码）+ QuickJS 插件（沙箱脚本）；系统指标与按键提示为内建原生模块，不是插件
- 每个 manifest 声明 `category`（天气 / AI 余量 / 中间件 / 其他，旧值 `component` 归中间件）与可选 `icon`；设置页、集市按此分组，预览面板按此默认排序（支持手动拖动覆盖），插件图标加载包内 PNG，缺失回退分类图标（ADR-0009）
- 同一插件支持多实例（`<插件id>#N`，首个即插件 id），实例独立配置/状态/启停/卡片/通知 source（ADR-0012）
- 天气组同一时刻只允许一个启用实例：启用新实例自动停用同组其他实例，启动与集市安装后收敛（ADR-0010）
- AI 余量 6 家官方包统一 60 秒轮询、阈值告警为 `critical`（ADR-0014）
- 天气包支持「提醒天气」多选（`multiSelect` + `changed.in`），仅在天气现象变化为所选类别时提醒（ADR-0011）
- Nacos / Jenkins 为官方 QuickJS 插件，行为对齐参考项目 nacos-tray
- 集市索引托管在独立公开仓库，`index.json` + ed25519 签名；插件 zip 挂 Release；v1 只收录官方插件
- 安装前展示权限（静态域名、配置派生域名、可执行类型）与配置表单，用户确认后安装
- 插件默认手动更新（可更新徽标），可选自动更新开关（默认关）；插件更新与应用版本互不影响

### 2.11 应用更新

- 主仓库公开（方案 A），GitHub Release 直接分发
- 检查：启动后立即首检 + 每 6 小时 + 手动；仅稳定通道（beta 通道已移除，见 ADR-0005）
- 流程：发现新版本强制后台限速下载（256 KB/s）→ ed25519 签名校验 → 提示"新版本已就绪"（立即一次，此后每 24 小时重弹一次）→ 确认后由更新助手替换 exe 并重启；支持跳过版本（ADR-0043）；可选"空闲时静默重启"（默认关）
- 更新源默认 GitHub，镜像源列入后续路线

### 2.12 凭据与隐私

- 非敏感配置明文可读；敏感凭据（nacos/jenkins 密码、API Key、Token）用 Windows DPAPI 加密存储，设置界面掩码显示
- 日志本地滚动保留 7 天，token/密码打码；无遥测、无云端；设置内提供脱敏诊断包导出

## 3. 技术选型

| 领域 | 选择 | 说明 |
| --- | --- | --- |
| 语言 | Rust 2021 | 与参考项目一致 |
| UI | egui / eframe 0.31（glow 默认，wgpu 回退）+ winit 0.30 | 纯自绘，无 WebView（ADR-0002） |
| Windows | windows 0.58 | 托盘、Toast、钩子、DPAPI、注册表、PDH/DXGI |
| 脚本 | rquickjs | 与参考项目同方案（ADR-0001） |
| HTTP | ureq（宿主侧统一出站） | 插件经宿主代理，域名白名单强制 |
| 音频 | rodio + winmm PlaySound | 音量可控 / 系统事件音 |
| 序列化 | serde / serde_json | 配置与清单 |
| 日志 | tracing + 文件滚动 | 保留 7 天 |
| 签名 | ed25519-dalek | 更新包、集市索引 |
| 打包 | NSIS（每用户）+ 便携 zip；GitHub Actions | tag 触发发布流水线 |

非功能目标：空闲 CPU ≈ 0（事件驱动重绘）、常驻内存 ≤ 60MB、触发到气泡可见 < 100ms、配置原子写（崩溃不损坏）、9 锚点/多屏/DPI 正确。

## 4. 总体架构

```
┌────────────────────── BubbleTool.exe ──────────────────────┐
│ UI 主线程 (eframe/egui)                                     │
│   设置窗口 · 预览面板 · 气泡组 · 迷你条                      │
│        ▲ 事件                 │ 命令                        │
│ ┌──────┴───────────────────────────────────────────────┐   │
│ │ 通知策略引擎：暂停/免打扰 → 去重/合并 → 通道 → 队列    │   │
│ │ 输出：气泡渲染 · Toast · 声音 · 历史                  │   │
│ └──────▲───────────────────────────────────────────────┘   │
│        │ 通知事件                                           │
│ 来源注册表：内建采集器(性能/电量/待办/按键) | 声明式引擎 |    │
│            QuickJS 运行时(每插件独立线程)                    │
│ 平台层：托盘 · Toast · 键盘钩子 · 任务栏 · DPAPI · 自启      │
└──────────┬──────────────────────────────────────────────────┘
           │ 下载 / 校验                    │ HTTP（宿主代理）
   GitHub Release / 集市索引              外部服务（白名单）
```

线程模型（无 async 运行时，阻塞线程 + 通道）：

- UI 主线程：eframe 事件循环，承载所有 egui 窗口（多 viewport）
- 托盘线程：消息专用窗口 + Shell_NotifyIcon 回调
- 键盘线程：WH_KEYBOARD_LL 消息循环
- 采集线程：系统指标 1 秒刷新（迷你条/预览可见时）
- 插件线程：每个插件实例独立线程 + 独立 QuickJS 运行时；声明式引擎共用调度线程池
- HTTP 批量池：`http.batch` 最多 8 并发
- 事件总线：crossbeam-channel，采集/插件 → UI；UI 命令回发

通知数据流：来源产生 `Notification` → 策略引擎（暂停/免打扰过滤、60s 同源合并、通道决策）→ 气泡队列（同屏上限可配置）或 Toast → 声音/历史。

## 5. 子系统设计

### 5.1 托盘与生命周期

移植参考项目 [src/tray.rs](file:///D:/code/xiaotang-daozai/src/tray.rs)：Shell_NotifyIconW + 独立消息线程 + 菜单。单实例用命名 mutex，二次启动通过 IPC 唤出预览。自启写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`。

### 5.2 气泡引擎

- 每条气泡一个 egui viewport：透明、无边框、置顶、不抢焦点、不进任务栏；创建后 Win32 子类化补 `WS_EX_NOACTIVATE`，阴影留白区 `WM_NCHITTEST` 返 `HTTRANSPARENT`
- 位置：按锚点 + 目标显示器工作区（排除任务栏）+ 物理像素计算；Per-Monitor V2 DPI
- 布局：栈随锚点方向生长；组内按状态机管理入队/出队/合并反馈与收缩动画
- 透明度作用于卡片填充；阴影与文字保持不透明
- 动画复用参考项目 [src/anim.rs](file:///D:/code/xiaotang-daozai/src/anim.rs) 的弹簧思路（临界阻尼、可打断）

### 5.3 通知策略引擎

- 输入：来源事件（含 severity、dedupKey、动作、通道偏好）
- 过滤链：手动暂停 → 免打扰/全屏/锁屏 → 同源 60 秒合并 → 通道决策
- 同屏上限可配置（1–10，默认 3，超出工作区自动收敛）；等待队列上限 20，溢出丢弃最旧低级别；按键提示可直接丢弃
- 输出：气泡、Toast、声音、历史（含抑制原因）

### 5.4 系统通知通道

- Toast：WinRT `ToastNotificationManager` + AUMID；安装器创建带 AUMID 的开始菜单快捷方式；应用内创建 `ToastNotifier` 并订阅 Activated（点击打开预览）
- 回退：AUMID 不可用或 Toast 创建失败 → Shell_NotifyIcon NIF_INFO 气泡（参考项目同款）
- 专注助手由系统对 Toast 自行生效；气泡侧依据全屏/锁屏/免打扰规则

### 5.5 声音

每级配置：内置（3 个 CC0 短音效）/ 系统事件音 / 自定义 wav / 静音；rodio 播放并控制音量；批次只响一次；静默期内不响。

### 5.6 历史

`history.jsonl` 环形 200 条：时间、来源、级别、标题、正文、通道、抑制原因。设置窗口内虚拟列表查看、清空。

### 5.7 预览面板

从托盘图标矩形定位，egui 无边框窗口；卡片数据来自各来源最新快照；手动刷新触发一次采集；点击卡片跳转设置对应页；顶部状态条显示暂停/更新状态。

### 5.8 迷你条

- 悬浮模式：置顶、无边框、不抢焦点、不进任务栏；贴屏幕底部；点击打开预览
- 覆盖模式（Win11 best-effort）：顶层置顶窗口浮在任务栏空白区上（Win11 任务栏 XAML 内容层会盖住 `Shell_TrayWnd` 子窗口，见 ADR-0003），以 `GWLP_HWNDPARENT` 关联任务栏；几何（位置/尺寸/可见性）每帧廉价刷新，UIA 锚点限频；失败自动回退悬浮并提示
- 数据：本机指标 1 秒刷新；远端数据（天气/余额/Nacos 等）显示最近快照
- 显示项与顺序可配置，宽度自适应，溢出截断

### 5.9 按键提示

- WH_KEYBOARD_LL 钩子线程；规则表（预设 4 项 + 自定义，上限 20）；组合键精确匹配，忽略自动重复
- Caps Lock / Insert 读取切换后状态生成文案
- 节流：同规则 2 秒；恢复唤醒后重建钩子（WM_POWERBROADCAST）
- 安全：不缓存、不落盘任何按键内容；钩子全局开关默认关

### 5.10 内建数据源

移植参考项目 [src/performance/windows.rs](file:///D:/code/xiaotang-daozai/src/performance/windows.rs) 的 PDH/DXGI 采集思路（CPU/内存/磁盘/网络；GPU/温度可选）；电量用 `GetSystemPowerStatus`；待办为本地 JSON 清单，到期提醒发出后自动完成。

### 5.11 声明式引擎

线性步骤（≤3 个 HTTP 请求）+ JSONPath 变量捕获 + 断言触发（变化 / 阈值 / 边沿 / 失败恢复）+ 消息模板 + 卡片模板。首轮基线静默，失败指数退避（上限 10 分钟）。详细 schema 见 [plugin-protocol.md](file:///D:/code/bubble-tool/docs/plugin-protocol.md)。

### 5.12 QuickJS 运行时

每插件独立线程与运行时；宿主暴露 `http.request/batch`（域名白名单、超时、重定向复核）、`storage`（插件级 KV）、`notify`、`setCard`、`openUrl`、`log`；poll 中断超时 30 秒、内存限额、失败退避；配置变更重启运行时。官方插件：

- Nacos：v3 Open API 登录（token TTL 重登）、服务→实例扇出、实例上下线边沿、首轮静默、集群/命名空间可配
- Jenkins：Basic Auth、Folder/MultiBranch 递归发现（深度 6）、构建开始/结束事件、commit 去重、首轮静默、发现缓存

语义对齐参考项目 nacos-tray，详情见协议附录。

### 5.13 集市

公开索引仓库 `bubble-tool-marketplace`：`index.json` + ed25519 签名，插件 zip 挂 Release。安装流程：校验索引签名 → 权限确认页 → 下载 → SHA256 校验 → 解压到 `%APPDATA%\BubbleTool\plugins\<id>` → 启用。支持启用/停用/卸载/手动更新；配置与状态保留于独立目录，更新不覆盖。

### 5.14 应用自更新

Release 资产：`BubbleTool.exe`、`latest.json`（version/channel/url/sha256/signature）。签名覆盖 `version|sha256|channel` 规范化串。下载到 `%LOCALAPPDATA%\BubbleTool\update`（后台限速 256 KB/s），校验通过后由更新助手（PowerShell 脚本）在退出后替换 exe 并重启；失败保留旧版。跳过版本记忆于设置；就绪后在重启安装或跳过前每 24 小时重弹就绪气泡（ADR-0043）。

### 5.15 设置窗口

默认 `1080 × 682`；宽高均可自由拖动，不设最小/最大限制（仅 winit/系统最小限制），尺寸与位置原样持久化；窄于内容最小宽度时由 `ScrollArea` 横向滚动。控制台类弹窗（Nacos 等）宽度跟随设置窗口。所有设置项不得被遮挡（ADR-0017，取代 ADR-0013）。

页面分组：常规（通用）、通知与提醒（外观、声音、免打扰、按键提示、气泡提醒、通知历史）、监控（待办、性能与电量、托盘监控预览、迷你条）、扩展（插件、集市）、实验性；关于与更新固定底部。

## 6. 配置与存储

```
%APPDATA%\BubbleTool\
├─ settings.json          # 全局设置（含 schema 版本）
├─ secrets.bin            # DPAPI 加密的敏感凭据
├─ history.jsonl          # 通知历史（200 条）
├─ todos.json             # 本地待办
├─ plugins\
│  ├─ installed.json      # 实例 id / 插件 id / 序号 / 启停/版本/来源
│  └─ <实例id>\
│     ├─ config.json      # 非敏感配置（含宿主字段 cardExpanded）
│     ├─ state.json       # 插件 KV
│     └─ package\         # manifest/main.js/icon
├─ logs\
└─ cache\
```

原子写（临时文件 + rename）；settings 带版本号做迁移；卸载默认保留用户数据（可选清除）。

## 7. 目录结构

```
bubble-tool/
├─ Cargo.toml
├─ src/
│  ├─ main.rs
│  ├─ app.rs                     # eframe App / 全局状态 / 路由
│  ├─ core/
│  │  ├─ config.rs  secrets.rs  events.rs  scheduler.rs
│  │  ├─ notify/                 # 模型/策略/队列/合并
│  │  ├─ history.rs  sound.rs
│  │  ├─ sources/                # 来源注册表 + 内建采集器
│  │  ├─ declarative/            # 声明式引擎
│  │  ├─ quickjs/                # 运行时 + host API
│  │  ├─ marketplace/  updater/
│  ├─ platform/win/              # tray/toast/hook/metrics/taskbar/power/
│  │                             # autostart/single_instance/win_util
│  ├─ ui/                        # bubble/preview/settings/minibar/anim/theme/widgets
│  └─ i18n/
├─ plugins/official/{weather/…,ai.*,nacos.monitor,jenkins.monitor}/
├─ assets/{icons,sounds}/
├─ installer/                    # NSIS 脚本
├─ .github/workflows/release.yml
├─ docs/{plan.md,plugin-protocol.md,adr/}
└─ tests/
```

## 8. 里程碑与验收标准

先行 spike（M1 内完成）：S1 egui 透明无激活置顶多窗口 + 子类化命中测试；S2 WinRT Toast AUMID（安装/便携）；S5 rquickjs 宿主函数与中断超时。M3 前补 S3 Win11 任务栏嵌入可行性、S4 键盘钩子兼容性。

### M1 内核（约 15–18 人日，工单见 [tickets/README.md](./tickets/README.md)）

托盘（左预览/右菜单）、单实例、自启、气泡引擎（九宫格/堆叠/透明度/动作/悬停）、策略引擎（队列/合并/冷却/免打扰）、声音、系统通知通道 + 回退、设置骨架、通知历史。

验收：
- 9 个锚点、主屏/跟随鼠标、3 条堆叠与排队、同源合并、冷却、透明度生效
- Toast 在气泡禁用/锁屏/渲染失败场景送达且点击打开预览；AUMID 注册失败回退 balloon
- 设置持久化与历史 200 条；单实例与自启生效
- 策略引擎单元测试通过

### M2 数据源（约 10–12 人日）

系统性能、电量、本地待办、按键提示、声明式引擎 + 天气/DeepSeek 余额包、预览面板。

验收：
- 四类内建提醒按阈值/规则触发，按键提示默认关闭且不扰民
- 声明式引擎加载官方包，变化/阈值触发，首轮静默、失败恢复各提醒一次
- 预览面板展示缓存快照与手动刷新

### M3 扩展（约 15–20 人日，含任务栏嵌入风险）

QuickJS 引擎、官方 Nacos/Jenkins 插件、迷你条悬浮 + 任务栏嵌入（best-effort + 自动回退）。

验收：
- 两个官方插件行为对齐参考项目（Nacos：TTL 重登/扇出/边沿/首轮静默；Jenkins：开始/结束事件/commit 去重/首轮静默）
- 迷你条悬浮模式稳定；嵌入在目标 Win11 构建可用，失效自动回退并提示

### M4 交付（约 8–10 人日）

集市、应用自更新、NSIS/便携包、签名流水线、打磨与发布。

验收：
- 从签名索引安装/更新/卸载插件，权限确认页展示域名与配置项
- 完成一次真实自更新（签名校验、跳过版本）
- CI 打 tag 产出安装包、便携 zip、latest.json；安装后 Toast/自启/快捷方式正确

## 9. 风险与对策

| 风险 | 概率/影响 | 对策 |
| --- | --- | --- |
| Win11 任务栏嵌入随系统更新失效 | 高/中 | 兜底悬浮模式 + 启动探测自动回退 + 版本开关 |
| egui 多 viewport 透明/无激活/IME 异常 | 中/高 | M1 先 spike；必要时气泡窗口改为独立 Win32 窗口 + egui 渲染 |
| Toast AUMID 在便携版不可用 | 中/低 | 注册失败回退 balloon；文档说明 |
| 键盘钩子被杀软误报 | 中/中 | 默认关闭、开源、文档说明用途 |
| 安装包未签名触发 SmartScreen | 高/低 | 文档指引；后续评估代码签名证书 |
| QuickJS 卡死/内存膨胀 | 低/中 | 中断超时、内存限额、单插件线程隔离 |
| 多屏/DPI 定位偏差 | 中/中 | Per-Monitor V2 + 物理像素 + 多屏测试矩阵 |
| GitHub 访问不稳定 | 中/低 | 更新源可配置化，镜像源列入后续路线 |

## 10. 参考项目复用清单

- [src/tray.rs](file:///D:/code/xiaotang-daozai/src/tray.rs)：托盘/菜单/自启/单实例
- [src/native.rs](file:///D:/code/xiaotang-daozai/src/native.rs)、display_layout.rs、window_bounds.rs：形状窗/透明/穿透/多屏 DPI
- [src/anim.rs](file:///D:/code/xiaotang-daozai/src/anim.rs)、paint.rs、theme.rs：弹簧动画/绘制/字体
- [src/model.rs](file:///D:/code/xiaotang-daozai/src/model.rs)：原子持久化
- [src/performance/windows.rs](file:///D:/code/xiaotang-daozai/src/performance/windows.rs)：PDH/DXGI/D3DKMT 采集
- [src/updates.rs](file:///D:/code/xiaotang-daozai/src/updates.rs) + [installer/update.ps1](file:///D:/code/xiaotang-daozai/installer/update.ps1)：更新流程思路（换用 ed25519 清单）
- nacos-tray：仅协议语义与状态机规格（Python 代码不直接复用），见协议附录

## 11. 后续路线（v1.1+）

- 外部日历：ICS 订阅 → CalDAV；Exchange ActiveSync 不承诺
- 更多 AI 提供商与声明式模板库
- 集市开放社区投稿与审核流程
- 镜像更新源（beta 通道已移除，仅稳定通道）
- 可选亚克力背景、插件自定义 UI 能力评估
- ARM64 构建
