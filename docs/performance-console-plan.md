# 性能控制台实施方案

状态：已实施完成（批次 1–3 全部落地，随 v0.2.0 发布；ADR 0032、0033 已入库）。
范围：预览面板性能卡片的「打开控制台」入口、独立性能控制台窗口、本机性能采集扩展（GPU、温度、进程排行、多分区）、订阅式实时数据、自绘渲染层。
原则：不改变既有通知协议与数据格式之外的约定；每批改动可独立回归；远程设备只留数据结构与接口占位，不做可见 UI。

## 一、需求与决策对照

| 编号 | 需求 | 已确认决策 |
|---|---|---|
| 1 | 性能卡片增加「打开控制台」 | 复用 Nacos 控制台范式的独立 deferred viewport 弹窗，与预览面板互斥，宽度跟随设置窗口，高度自适应，Esc 关闭；入口在性能卡片标题行右侧 |
| 2 | 弹窗命名 | 叫「性能控制台」，按钮沿用「打开控制台」；GLOSSARY 新增词条并注明不是预览面板 |
| 3 | 数据来源 | 本期只实现本机；定义远程设备框架的数据结构与接口占位，不做 SSH、不做可见远程 UI 与设置入口 |
| 4 | 视觉 | 尽量照搬岛仔视觉；在 bubble-tool 内重建精简自绘渲染原语层 |
| 5 | 指标集合 | 全集：CPU、内存、磁盘（含多分区）、网络、GPU、显存、CPU 温度、GPU 温度、进程排行 |
| 6 | 布局结构 | 完整岛仔结构：总览三张大卡 + 磁盘/网络窄条 + 程序双栏排行 + 5 个详情页 |
| 7 | 实时性 | 给采样服务增加订阅通道，控制台打开时接收样本，关闭即退订 |
| 8 | 远程框架边界 | 只做数据结构与接口占位，本机实现接入 |
| 9 | 测试 | 采集层与模型层新增强制单元测试，UI 层沿用无头 egui 取文字断言 |
| 10 | 渲染实现 | 自建精简自绘渲染原语（圆角矩形、渐变、描边、圆点、折线、弧、裁剪、文字、发光） |
| 11 | 动效 | 保留岛仔全部动效含 90ms 颗粒闪烁；设性能预算，超预算则回退到「去掉持续粒子闪烁」 |
| 12 | 详情页内容 | 与岛仔一致，含多分区列表与 GPU 引擎占用细分 |
| 13 | 采集实现 | 新增 `nvml-wrapper`；温度走原生方案并降级；进程排行用 `windows` crate 自实现 |
| 14 | 设置项 | 新增「温度监测」与「进程排行」两个开关，默认开启；进程排行仅在控制台打开时采集 |
| 15 | 版本与发布 | 提升至 `v0.2.0`，实施完成后走既有 `latest.json` 签名发布流程 |

## 二、总体设计

### 2.1 分层与模块

```
core/sources/performance.rs     样本模型、阈值提醒（已有，扩展）
core/sources/device.rs          设备框架：DeviceSample / DeviceError / DeviceRegistry（新增）
platform/win/metrics.rs         采样服务：本机采集 + 订阅广播（扩展）
platform/win/performance_extra.rs  GPU、温度、进程、分区采集（新增）
ui/performance/                 性能控制台（新增目录）
  mod.rs                        窗口生命周期与动作
  render.rs                     自绘渲染原语
  overview.rs                   总览页
  detail.rs                     5 个详情页
  process.rs                    程序排行
ui/preview.rs                   性能卡片入口按钮（改动）
ui/settings/pages/performance.rs 两个开关（改动）
```

### 2.2 数据模型

统一快照 `DeviceSample`，字段全部可选，采集失败降级为 `None`，绝不 panic：

| 字段 | 类型 | 来源 |
|---|---|---|
| `device_id` / `name` | `String` | 本机固定 `local`，名称为计算机名 |
| `cpu_percent` | `Option<f32>` | `GetSystemTimes` 差分 |
| `cpu_cores` | `Vec<f32>` | 每逻辑处理器占用（新增） |
| `cpu_frequency_mhz` | `Option<f32>` | 性能计数器（新增） |
| `memory_used` / `memory_total` / `memory_available` | `u64` | `GlobalMemoryStatusEx` |
| `disks` | `Vec<DiskPartition>` | 全部固定磁盘卷（新增，替代单一系统盘） |
| `net_rx_bps` / `net_tx_bps` | `Option<u64>` | `GetIfTable2` 差分 |
| `net_link_bps` | `Option<u64>` | 网卡链路速率（新增） |
| `gpus` | `Vec<GpuSample>` | NVML，失败为空 |
| `cpu_temperature` / `gpu_temperature` | `Option<f32>` | 原生方案，失败为 `None` |
| `processes` | `Vec<ProcessSample>` | 进程快照，仅控制台打开时采集 |
| `battery` | `Option<BatterySample>` | `GetSystemPowerStatus` |
| `sampled_at` | `Instant` | 采样时刻 |

设备框架：

```rust
pub enum DeviceError { Unsupported, PermissionDenied, Disconnected, Timeout }
pub struct DeviceSample { /* 上表字段 */ }
pub trait DeviceRegistry {
    fn sample(&mut self) -> DeviceSample;
    fn name(&self) -> &str;
}
pub struct LocalDevice { /* 本机采集器 */ }
```

本期未单独建 `LocalDevice` 类型，而是把 `PerformanceSample` 通过 `From` 转成 `DeviceSample`（`device_id` 固定 `local`），避免重复采集；`DeviceRegistry` 与 `DeviceError` 作为远程框架占位保留。

### 2.3 采集扩展与降级矩阵

| 指标 | 实现 | 不可用时 |
|---|---|---|
| GPU 占用/显存/温度 | `nvml-wrapper` 动态加载 `nvml.dll` | 无 NVIDIA 或加载失败：`gpus` 为空，界面显示「不可用」 |
| CPU 温度 | 先尝试性能计数器/原生方案 | 失败：`None`，界面显示「不可用」，不报错 |
| GPU 温度 | NVML | 同上 |
| 进程排行 | `CreateToolhelp32Snapshot` + 私有工作集 + CPU 时间差分 | 枚举失败：空列表，界面显示「正在统计」 |
| 多分区 | 遍历固定磁盘卷 | 失败卷跳过 |
| 每核占用 | 性能计数器 | 失败：空列表，总览只显示总占用 |
| 链路速率 | `GetIfTable2` 的 `TransmitLinkSpeed` | 失败：`None` |

### 2.4 订阅机制

`MetricsService` 在现有采样循环外向订阅者投递样本。实现说明：`crossbeam-channel` 无广播通道，改用「订阅者发送端列表 + 无界通道」：

1. 新增 `subscribe() -> MetricsSubscription`；服务持有 `Arc<Mutex<Vec<(id, Sender<DeviceSample>)>>>`，每次订阅分配自增 id。
2. 句柄 Drop 时按 id 移除发送端，即退订，无需显式 `unsubscribe`。
3. 采样线程每采一条，除既有 `samples` 通道外，向所有订阅者各发一条（`try_send`，满则丢弃该订阅者的样本，绝不阻塞采样）。
4. 控制台打开时订阅，关闭时退订。
5. 采样节拍保持现有 `minibar.refresh_interval()`（默认 2 秒）不变，不因控制台打开而改变，避免影响迷你条与通知采样；控制台曲线按实际到达样本绘制。
6. 进程排行与温度仅在「至少一个订阅者且对应开关开启」时采集，关闭即停。

### 2.5 渲染层

自建 `ui/performance/render.rs`，提供原语：

1. 圆角矩形填充与描边（含渐变）；
2. 线段与折线（曲线）；
3. 圆点与圆环（读数环）；
4. 裁剪区（曲线不越界）；
5. 文字（复用 egui 字体，保证主题与无障碍）；
6. 辉光（半透明叠加）。

布局坐标用逻辑点，随窗口宽度自适应；不引入岛仔的固定像素布局。颜色使用语义变量与 `--viz-series` 系列，跟随深浅主题。

### 2.6 窗口与交互

1. 复用 Nacos 控制台范式：`PerformanceConsole` 持有 viewport、共享动作状态；根窗口负责创建与销毁。
2. 打开：预览面板先 `dismiss`，再在光标所在屏居中打开；与设置窗口同宽，最小高度 360，最大高度取设置窗口记忆高度。
3. 关闭：Esc、点击关闭按钮、失焦策略与 Nacos 控制台一致。
4. 动效：总览与详情交叉淡入缩放、数值过渡、hover 浮起与辉光、读数柱动画、90ms 颗粒闪烁。

### 2.7 设置项

`PerformanceSettings` 新增两个布尔字段，默认 `true`：

1. `temperature_monitoring`：温度监测开关；
2. `process_ranking`：程序排行开关。

设置页「性能与电量」页新增两个开关行，紧贴阈值滑块下方。

## 三、批次划分

### 批次 1：数据层与采集扩展

落点：`core/sources/performance.rs`、新增 `core/sources/device.rs`、`platform/win/metrics.rs`、新增 `platform/win/performance_extra.rs`、`core/config.rs`。

1. 扩展 `PerformanceSample` 字段；新增 `GpuSample`、`ProcessSample`、`DiskPartition`。
2. 新增 `device.rs`：`DeviceSample`、`DeviceError`、`DeviceRegistry`、`LocalDevice`。
3. 新增 `performance_extra.rs`：NVML 封装（动态加载、可降级）、温度、进程排行、多分区、每核占用、链路速率。
4. `MetricsService` 增加订阅广播；进程排行与温度按开关与订阅状态采集。
5. `PerformanceSettings` 新增两个开关，`clamp` 与默认值同步。
6. 采集层与模型层单元测试。

验收：`cargo test --all-targets` 全绿；新增测试覆盖降级路径；采样冒烟打印 GPU/温度/进程实测值。

### 批次 2：渲染层与控制台窗口

落点：新增 `ui/performance/`、`ui/preview.rs`、`app.rs`、`ui/mod.rs`。

1. `render.rs` 自绘原语。
2. `overview.rs` 总览三卡 + 磁盘网络条 + 程序双栏排行。
3. `detail.rs` 5 个详情页。
4. `process.rs` 程序排行行与图标回退。
5. `PerformanceConsole` 窗口生命周期与动作回传。
6. 预览面板性能卡片标题行加入口按钮；`PreviewAction::OpenPerformanceConsole`。

验收：新增无头测试覆盖「按钮触开控制台」「总览包含三类指标文字」「详情页签切换」「无数据时显示不可用」；`cargo test --all-targets` 全绿。

### 批次 3：收尾与发布

落点：`ui/settings/pages/performance.rs`、`i18n/mod.rs`、`GLOSSARY.md`、`docs/adr/`、`Cargo.toml`。

1. 设置页两个开关与中英文案。
2. GLOSSARY 新增词条；新增 ADR 0032、0033（实施阶段顺延，见第九节）。
3. 动效性能测量：控制台打开前后帧时间与采样线程 CPU 占用对比；超预算则移除持续粒子闪烁。
4. 全量回归与预演；发布 `v0.2.0`。

## 四、测试用例清单

### 旧场景回归

| 编号 | 场景 | 步骤 | 预期结果 |
|---|---|---|---|
| R1 | 预览面板性能卡片 | 打开预览面板 | 仍显示 CPU/内存/磁盘/网络四项，标题行右侧多出「打开控制台」 |
| R2 | 阈值提醒 | 触发 CPU/内存/磁盘/电量阈值 | 通知文案、去重键、级别与改造前一致 |
| R3 | 迷你条性能项 | 打开迷你条 | 刷新频率与显示不变，采样节拍不被打乱 |
| R4 | 卡片可见性与排序 | 隐藏/排序性能卡片 | 行为不变 |
| R5 | 采样线程 | 启动应用 | 每秒/每 2 秒采样与卡片缓存刷新不变 |
| R6 | 设置页性能阈值 | 调整六个阈值滑块 | 保存与生效不变 |

### 新场景

| 编号 | 场景 | 步骤 | 预期结果 |
|---|---|---|---|
| N1 | 打开控制台 | 点击性能卡片「打开控制台」 | 预览面板收起，控制台在光标屏居中打开 |
| N2 | 关闭控制台 | Esc / 关闭按钮 | 窗口关闭，订阅退订，采集恢复原状 |
| N3 | 总览显示 | 打开控制台 | 显示 CPU/显卡/内存三卡、磁盘网络条、程序双栏排行 |
| N4 | 详情页切换 | 点击卡片 / 页签 | 进入对应详情页，返回总览正常 |
| N5 | 无 GPU | 在无 NVIDIA 环境打开 | GPU 卡显示「不可用」，不 panic |
| N6 | 无温度 | 温度采集失败 | 温度显示「不可用」，不报错 |
| N7 | 进程排行关闭 | 设置关闭进程排行 | 总览不显示程序区，采样不枚举进程 |
| N8 | 温度监测关闭 | 设置关闭温度监测 | 不采集温度，界面显示「不可用」 |
| N9 | 曲线绘制 | 控制台打开 30 秒 | 曲线随样本推进，无越界或闪烁异常 |
| N10 | 多分区 | 存在多个固定卷 | 磁盘详情列出各分区容量 |
| N11 | 设置开关 | 切换两个开关 | 立即生效并持久化 |
| N12 | 动效预算 | 打开控制台测帧时间 | 帧时间与采样 CPU 在预算内，否则回退 |

## 五、预演结果清单

| 编号 | 预演项 | 方法 | 结果 |
|---|---|---|---|
| P1 | GPU 采集 | 运行冒烟测试打印 NVML 返回 | 本机无 NVIDIA GPU，NVML 初始化降级，`gpus` 为空，符合预期 |
| P2 | 温度采集 | 运行冒烟测试打印温度 | Core Temp 未运行，`cpu_temperature` 为 `None`，符合降级预期 |
| P3 | 进程排行 | 运行冒烟测试打印前 5 名 | 实测 WorkBuddy-app.exe 194.7%、BubbleTool.exe 91.1%、python.exe 75.9%、sandbox-center.exe 20.7%、dwm.exe 19.3%，按 CPU 降序 |
| P4 | 多分区 | 打印卷列表 | 实测 C: 剩余 193.5/500.0 GiB；D: 剩余 195.1/451.6 GiB |
| P5 | 订阅开销 | 进程 CPU 时间对比订阅/退订前后（10 秒窗口，两轮） | 控制台全开时采样线程进程 CPU 占比 0.78%（基线 0.16%–0.62%），额外开销约 0.2%–0.6%，满足 1% 预算；分项：仅 GPU 0%–0.31%，含进程排行 0.62%–0.94% |
| P6 | 动效开销 | 无头连续渲染 120 帧测墙钟耗时 | 总览平均 0.683 ms/帧，CPU 详情平均 0.376 ms/帧（CPU 侧布局与绘制指令，不含 GPU 光栅化），远低于 8ms 预算，无需回退动效 |
| P7 | 全量回归 | `cargo test --all-targets`、`fmt`、`clippy` | 主二进制 1014 + sign 8 + 集成 8 全通过，`fmt --check` 通过，`clippy --bins --all-targets` 零告警 |

## 六、性能预算与回退

1. 预算：控制台打开期间，采样线程额外 CPU 占用不超过 1%（不含既有采样），控制台帧时间不超过 8ms（60Hz 下留一半余量）。
2. 回退触发：实测超预算时，先移除 90ms 持续粒子闪烁（保留其余动效）；仍超预算则进一步移除辉光与液体动画。
3. 回退实现方式：动效强度作为常量或设置项集中管理，不散落各渲染函数。
4. 实测处理：进程排行最初跟随 2 秒采样节拍，实测额外 CPU 达 2.8%–3.4%（本机 478 个进程，`CreateToolhelp32Snapshot` 单次约 17.5ms，占枚举耗时约 2/3），超预算。改为独立 4 秒节拍后，10 秒窗口实测额外开销降至 0.2%–0.6%，满足预算；排行刷新慢于曲线属可接受取舍。

## 七、风险与开放问题

1. NVML 只覆盖 NVIDIA；AMD/Intel 核显本期不采集，界面显示不可用。是否后续接入 ADL/WMI 待定。
2. CPU 温度在部分台式机需管理员权限或特定驱动，可能长期不可用；已降级处理。
3. 进程枚举在海量进程下有一定开销，仅控制台打开时采集以限制影响。
4. 自绘渲染层与既有 egui 主题、字体、无障碍读屏的兼容性需实测；文字仍走 egui 文本管线。
5. 采样节拍保持迷你条刷新间隔（默认 2 秒），控制台曲线为 2 秒一点；如需 1 秒曲线需另评估对迷你条的影响。

## 八、版本与发布

1. `Cargo.toml` 版本提升至 `0.2.0`。
2. 发布走既有 `latest.json` 签名流程（`docs/release-keys.md`）。
3. 发布前完成全量回归与预演清单。

## 九、文档与术语产出

1. `GLOSSARY.md` 新增：性能控制台、设备、程序排行、温度监测。
2. `docs/adr/0032-performance-console.md`：独立窗口、自绘渲染层、订阅式采样、动效预算与回退。
3. `docs/adr/0033-performance-collection-extension.md`：采集扩展与降级策略。

编号说明：编写方案时 0027/0028 尚未占用，实施阶段 UI 优化 7 项已使用 0027–0031，故本主题顺延为 0032、0033。
