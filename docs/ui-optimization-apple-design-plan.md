# 界面与交互优化实施方案（Apple Design 原则迁移）

> 状态：已在 `integration/apple-design-ui` 完成实施（#70–#79），待真实 Win11 桌面人工验收
> 日期：2026-12-22
> 来源：三轮 grilling 访谈，全部决策已确认
> 范围：全部界面——设置窗口（14 页）、预览面板、气泡、迷你条、Nacos / Jenkins / 性能控制台、插件配置与集市 / 构建确认弹窗
> 依据：`apple-design` 技能 16 节逐节审计；术语见 `GLOSSARY.md`「界面与动效」；决策记录见 ADR-0041、ADR-0042

## 1. 决策摘要

| 编号 | 决策主题 | 确认结论 |
| --- | --- | --- |
| R1-1 | 优化范围 | 全部界面；先共享基础层（控件反馈、窗口进出场、排版与层级），再逐窗口精修 |
| R1-2 | 清单来源 | 由 apple-design 逐节审计产出候选清单，用户不再另提痛点 |
| R1-3 | 苹果化程度 | 原则迁移：保留深色卡片 + 蓝色强调色 + 岛仔设计语言 + Windows 系统字体；只迁移响应、直接操纵、可打断弹簧、空间一致、反馈与可访问性原则 |
| R1-4 | 材质与透明 | 窗口保持不透明；以表面层级 + 顶缘高光 + 阴影分级 + 弹窗遮罩表达深度；不做 Win11 Mica/Acrylic（ADR-0042） |
| R1-5 | 交付流程 | 先方案文档 + 必要 ADR + 术语，用户确认共识后再分批实施 |
| R2-1 | v1 纳入清单 | 下表 A–K 全部纳入，三批实施；明确不做清单见 §8 |
| R2-2 | 动效偏好 | 三档：完整动效（默认）/ 跟随系统 / 减少动效，放「通用」页；跟随系统读 `SPI_GETCLIENTAREAANIMATION`；减少动效为 ≤120ms 交叉淡化且无过冲（ADR-0041） |
| R2-3 | 排版 | 集中字号阶梯 + 字距 / 行高 token；不接 Windows 系统文字缩放；气泡字体与迷你条字体配置不动 |
| R2-4 | 弹窗模态 | 遮罩拦截背景交互；点击遮罩不关闭；Esc 关闭配置弹窗 / 取消确认框 |
| R2-5 | 弹簧预设 | 标准 k=320 ζ=1.0；浮层 k=440 ζ=0.85；惯性 k=380 ζ=0.75 |
| R3-1 | 预览面板退场 | 关闭播放 ≤140ms 缩回淡出后再 `Visible(false)`；期间不响应点击、不抢焦点；Esc / 失焦 / 再点托盘同一路径 |
| R3-2 | 减少动效与爆发 | 爆发降级为单条紧急气泡：不克隆九锚点、不放大、仍常驻需手动关闭 |
| R3-3 | 设置主窗口与迷你条 | 设置主窗口唤出首帧内容淡入约 150ms（不延迟显示时机）；迷你条保持零动效，只继承字号与表面 token |
| R3-4 | ADR | `0041-motion-preference-and-presets.md`、`0042-opaque-surface-layering.md` |

## 2. apple-design 审计结论

| # | 条款 | 现状（核对自代码） | 分诊 |
| --- | --- | --- | --- |
| 1 | §1 响应 | 自绘控件悬停瞬变，无按下态；点击均在松开触发 | 做：按压反馈 |
| 2 | §2 直接操纵 | 滑杆 1:1；预览卡片排序「拖把手 + 松手换位」不跟手；迷你条显示项用上移 / 下移按钮 | 做：跟手拖拽 |
| 3 | §3 可打断 | 气泡 `Spring` 已能重定目标保留速度 | 保持；新动效统一用 Spring |
| 4 | §4 弹簧 | 气泡 4 组参数；开关 83ms 线性过渡 | 做：三档统一预设 |
| 5 | §5 速度交接 | 无拖拽释放动画 | 随排序拖拽做 |
| 6 | §6 动量投影 | 无 | 随排序落位做 |
| 7 | §7 空间一致 | 页面切换、弹窗、预览面板、控制台、设置主窗均瞬时出现 / 消失 | 做：同路径进出场 + 锚定触发点 |
| 8 | §8 方向提示 | 开关、分段控件选中态瞬跳 | 做：滑块 / 指示块弹簧滑动 |
| 9 | §9 橡皮筋 | 无；egui ScrollArea 无越界阻尼 | 不做 |
| 10 | §10 手势细节 | 点击可移出取消；图标按钮命中区 18–22px | 做：命中区补足 ≥24×24 |
| 11 | §11 帧级平滑 | 气泡动画期 16ms 重绘、静止即停 | 保持：动画期才重绘，收敛即停 |
| 12 | §12 材质层级 | 三层表面配色；弹窗无遮罩、无顶缘高光 | 做（不透明）：层级 token + 顶缘高光 + 遮罩 + 阴影分级 |
| 13 | §13 多模态 | 已有通知音效体系；UI 无声音 / 触觉 | 不做 UI 声音与触觉 |
| 14 | §14 减少动效 | 完全没有 | 做：三档动效偏好 + 读系统动画开关 |
| 15 | §15 排版 | 字号 11–16 散落各文件；无字距 / 行高策略 | 做：集中字号阶梯 + 字距 / 行高 |
| 16 | §16 八原则 | 状态条、内联校验、Windows 惯例已具备 | 作为取舍准绳，不专项改 |

## 3. v1 清单与批次

### 3.1 清单（A–K）

- **A. 导航选中态**：设置侧栏选中项改为浮动指示块，切换时用标准弹簧滑到新选中项（跨分组同样滑动）。
- **B. 设置页切换**：内容淡入 + 6px 方向性微位移（选中项在导航顺序中位于旧页下方 → 内容从 +6px 上移进入；位于上方 → 从 −6px 下移进入），≤200ms，可打断。
- **C. 分段控件**：选中滑块用标准弹簧滑动，替代瞬时填充。
- **D. 开关**：83ms 线性过渡换成标准弹簧（临界阻尼）。
- **E. 弹窗**（插件配置、集市安装权限确认、集市卸载确认、Jenkins 生产构建确认）：遮罩淡入 + 弹窗 0.97→1.0 缩放与淡入，缩放原点锚定触发控件；关闭同路径反向 120–150ms。
- **F. 预览面板**：从托盘锚点侧 0.96→1.0 + 8px 位移淡入；关闭播放 ≤140ms 缩回淡出后再隐藏（R3-1）。
- **G. 控制台弹窗**（Nacos / Jenkins / 性能）：内容 160ms 淡入微位移，关闭不做退场。
- **H. 可展开卡片与行**：展开 / 收起高度弹簧 + 箭头旋转（预览面板可展开卡片为主）。
- **I. 按压反馈与命中区**：可点击控件 pointer-down 即刻反馈（缩放 ≤0.98 或底色加深，按控件形态取一）；悬停 / 按压过渡 100–120ms；命中区不足 24×24 的图标按钮补足热点（视觉尺寸不变）。
- **J. 拖拽排序**（预览卡片、迷你条显示项）：1:1 跟手 + 其余行弹簧让位 + 松手速度交接 / 投影落位 + Esc 取消。
- **K. 气泡**：保留现有弹簧，参数按 §4.1 归并进统一预设；减少动效模式下改纯淡入淡出；爆发降级（R3-2）。

### 3.2 批次划分

| 批次 | 内容 | 对应清单 |
| --- | --- | --- |
| 批次 1 共享基础层 | 弹簧预设、动效偏好与减少动效、按压反馈与命中区、开关、分段控件、表面层级 token、字号阶梯 | I、D、C、K（预设）/ 排版 / 层级 / 偏好 |
| 批次 2 页面、窗口与弹窗 | 导航选中指示块、设置页切换、弹窗遮罩与进退场、预览面板进退场、控制台内容淡入、设置主窗口首帧淡入、可展开卡片 | A、B、E、F、G、H、R3-1、R3-3 |
| 批次 3 手势与气泡对齐 | 跟手拖拽排序（预览卡片、迷你条显示项）、气泡参数归并、减少动效气泡与爆发降级 | J、K、R3-2 |

每批独立可回归：完成后跑 `cargo fmt --check`、`cargo clippy --bins --all-targets`、`cargo test --bins`，批次末回填本文件 §9。

## 4. 实施要点

### 4.1 弹簧预设（`src/ui/anim.rs`）

1. 增加三档共享常量与构造函数（等效 response = 2π/√k）：

   | 预设 | k | ζ | 等效 response | 用途 |
   | --- | --- | --- | --- | --- |
   | 标准 `Standard` | 320 | 1.0 | ≈0.35s | 按压 / 悬停 / 开关 / 分段滑块 / 导航指示块 / 页面切换 / 设置主窗淡入 |
   | 浮层 `Sheet` | 440 | 0.85 | ≈0.30s | 弹窗、预览面板进出场 |
   | 惯性 `Momentum` | 380 | 0.75 | ≈0.32s | 拖拽释放、气泡 |

2. `Spring` 增加按预设构造的入口（如 `Spring::preset(value, Preset::Standard)`）；各处不再写魔法数。
3. 气泡现有 4 组参数就近归并（批次 3 落地）：

   | 现有参数（`ui/bubble/mod.rs`） | k / ζ | 归入 |
   | --- | --- | --- |
   | 窗口跟随 `window_y` | 380 / 0.85 | 浮层 |
   | 滑入 `slide` | 330 / 0.7 | 惯性 |
   | 淡出 `fade` | 260 / 0.9 | 标准 |
   | 缩放 `scale` | 260 / 0.85 | 浮层 |

4. 约束：悬停 / 按压等颜色过渡用 `animate_bool_with_time(…, 0.10–0.12)` 短淡化，不算弹簧；所有动画只在活动期 `ctx.request_repaint()`，`Spring::settled` 后停止；不新增定时器或常驻重绘。

### 4.2 动效偏好与减少动效

1. `src/core/config.rs`：
   - 新增 `MotionPreference { Full（默认）, System, Reduced }`（serde 小写：`full` / `system` / `reduced`）；
   - `Settings` 新增 `#[serde(default)] pub motion: MotionPreference`，缺省即完整动效，旧配置零迁移；
   - 纯函数 `effective_motion(pref, system_animations_enabled) -> EffectiveMotion { Full, Reduced }`，供单测直接覆盖。
2. 平台层（`src/platform/win/`）：新增 `animations_enabled() -> bool`，调用 `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, …)`，失败按 `true` 处理。
3. 生效档位下发：`src/ui/motion.rs`（新增，或并入 `anim.rs`）提供 `set_effective(ctx, reduced)` / `reduced(ctx) -> bool`，经 egui 临时数据读取；`app.rs` 在启动、切换偏好落盘成功后、以及唤出设置 / 预览窗口时重新读取系统开关并写入。deferred viewport 共享同一 `egui::Context`，气泡与控制台同样生效。
4. 设置页（`pages/general.rs` + i18n）：新增「动效偏好」分段控件三选一与说明文案；新增 `SettingsAction::SetMotionPreference(MotionPreference)`，`app.rs` 落盘并刷新生效档位。
5. 减少动效行为矩阵：

   | 场景 | 完整动效 | 减少动效 |
   | --- | --- | --- |
   | 悬停 / 按压反馈 | 缩放 ≤0.98 或底色加深 + 短过渡 | 仅底色加深，无缩放，≤120ms 淡化 |
   | 页面切换 / 设置主窗 / 控制台 | 淡入 + 微位移 | 纯淡入 ≤120ms，无位移 |
   | 弹窗 / 预览面板 / 气泡 | 缩放 + 位移 + 弹簧 | 交叉淡化 ≤120ms，无缩放无过冲 |
   | 开关 / 分段 / 导航指示块 | 弹簧滑动 | 直接切到目标位置（短淡化） |
   | 可展开卡片 | 高度弹簧 + 箭头旋转 | 直接展开 / 收起（短淡化） |
   | 拖拽排序 | 1:1 跟手 + 让位弹簧 + 落位 | 1:1 跟手保留，取消让位 / 落位弹簧 |
   | 爆发（强烈待办） | 九锚点克隆 + 放大 | 单条紧急气泡，常驻需手动关闭 |

### 4.3 按压反馈与控件（`src/ui/settings/widgets.rs`）

1. 统一按压语义：`response.is_pointer_button_down_on()` 为真即进入按压态（当帧生效，不等松开）；松开触发原有动作；移出后松开由 egui 点击语义取消。
2. 逐控件：
   - `switch`：改为标准弹簧驱动位置（0..1，临时数据保存 `Spring`）；轨道颜色随弹簧位置插值；按压时滑块或轨道微缩 / 加深。
   - `segmented`：选中指示块位置改用标准弹簧（按选项 x 像素插值），切换时从当前位滑到新位；文字选中色随接近目标切换；返回值语义不变。
   - `nav_row`：整行悬停底色 110ms 过渡 + 按压加深；选中态填充移到 §4.6 的浮动指示块。
   - `icon_button` / `hold_icon_button` / `drag_handle`：视觉尺寸不变，用 `ui.interact` 将命中区向外补足到至少 24×24（如 18px 补到 24px，四周各 +3px）；按下加深 + 缩放 ≤0.98；tooltip 与拖拽语义不变，`hold_icon_button` 的「按住才生效」语义不变。
   - `primary_button_enabled` / `danger_button`：按下缩放 0.97（减少动效时仅加深）；禁用态不反馈。
3. 缩放仅作用于绘制，不改变布局矩形与命中几何（命中矩形以扩展后的热区为准）；无头首帧缺省即终态。

### 4.4 表面层级与字号阶梯（`src/ui/theme.rs`）

1. `SettingsPalette` 增补：
   - `surface_raised`（浮层，比卡片再高一档；深色约 44,44,48，浅色为白 + 阴影）；
   - `edge_highlight`（卡片顶缘 1px 高光：深色白色约 7%，浅色白色约 75%）；
   - `scrim`（弹窗遮罩：深色黑色约 40%，浅色黑色约 25%）；
   - 阴影分级常量（卡片 / 浮层 / 弹窗）。
2. 语义：窗口底（body）→ 侧栏（sidebar）→ 卡片（card）→ 浮层（raised）；设置、预览面板、控制台共用同一组 token；不改现有主题模式（跟随系统 / 浅色 / 深色）与气泡样式体系。
3. 字号阶梯（`theme.rs` 提供 role 表与 `RichText` 构造辅助；`extra_letter_spacing` / `line_height` 为 egui 0.31.1 自带能力）：

   | Role | 字号 | 字距 | 行高 | 用途 |
   | --- | --- | --- | --- | --- |
   | 页标题 `PageTitle` | 20 | 负（约 −0.3） | 1.25 | 设置页标题 |
   | 卡片标题 `CardTitle` | 13.5 | 负（约 −0.1） | 1.3 | 分组 / 卡片标题 |
   | 正文 `Body` | 13 | 0 | 1.45 | 设置项标题、正文 |
   | 次要 `Secondary` | 11.5 | 微正（约 +0.1） | 1.4 | 说明、副文本 |
   | 说明 `Caption` | 11 | 微正（约 +0.15） | 1.35 | 提示、分区小标题、芯片 |

4. 替换范围：设置窗口 14 页、`settings.rs` 页标题、预览面板与三个控制台中的散落 `.size(...)` / `FontId::proportional(...)`；**不替换**气泡字族（`bubble_font` / 外观页样例）与迷你条字体配置；不改写死的间距 / 行高布局常量（字体自身行高除外），既有几何断言语义保持不变。
5. 不接 Windows 系统文字缩放（`TextScaleFactor`）。

### 4.5 批次 2：页面、窗口与弹窗

1. **导航选中指示块（A）**：`nav_sidebar` 记录上一选中项与当前选中项 rect；选中变化时指示块以标准弹簧从旧 rect 滑到新 rect（跨分组、跨「关于」同样生效）；选中变化途中的再次点击从当前位置重定目标；减少动效下直接跳到新 rect。
2. **设置页切换（B）**：`settings_page()` 在 CentralPanel 记录上一页与切换时刻；新页首帧起 200ms 内内容淡入（`ui.set_opacity`）+ 6px 方向位移（按导航顺序的页序号比较，下方页从 +6px 进入、上方页从 −6px 进入）；连续切换可打断（从当前值继续）；减少动效下仅 120ms 淡入、无位移。
3. **弹窗遮罩与模态（E，R2-4）**：
   - 用 `egui::Modal`（egui 0.31.1 自带：居中、`Order::Foreground`、遮罩拦截背景交互）替换现有 4 个 `egui::Window` 弹窗：`plugins.rs` 插件配置弹窗（移动端 `plugin_config_window`）、`marketplace.rs` 安装权限确认与卸载确认、`jenkins_console.rs` 生产构建确认；
   - 遮罩色取 `palette.scrim`（`Modal::backdrop_color`），随打开淡入；
   - **不使用** `ModalResponse::should_close()`（它把点遮罩也算关闭）：点遮罩无动作；仅当 `is_top_modal` 且 `Esc` 按下时，配置弹窗发 `SelectPlugin(None)`，确认框发对应取消动作；
   - 弹窗内容沿用现有字段与按钮，保存 / 取消 / 确认语义不变。
4. **弹窗进退场（E）**：打开时内容淡入 + 0.97→1.0 缩放，缩放原点锚定触发控件（取触发 rect 中心相对弹窗中心的方向，经 `Context::set_transform_layer(LayerId::new(Order::Foreground, modal_id), TSTransform…)` 让触发点缩放期间保持不动）；关闭先播 120–150ms 反向动画再移除内容（关闭请求挂起至动画结束）；无头首帧缺省即终态；若某后端图层变换不生效，退化为内容淡入 + 6px 位移，验收以观感为准。
5. **预览面板进出场（F，R3-1）**：`preview.rs` 在 panel viewport 回调内维护进场 / 退场状态：
   - 进场：自托盘锚点侧 0.96→1.0 + 8px 位移 + 淡入（浮层预设），同时保持既有「隐藏创建 → 首帧后 `Visible(true)`」防白闪流程；
   - 退场：Esc / 失焦 / 再点托盘 / 跳设置统一进入退场态，播放 ≤140ms 缩回淡出后再发 `Visible(false)`；退场期间忽略输入、不重新抢焦点；过期时间上限硬性 140ms，避免失焦关闭产生可感延迟；
   - 减少动效：仅 ≤120ms 交叉淡化，无缩放位移。
6. **控制台内容淡入（G）**：Nacos / Jenkins / 性能控制台首次可见后 160ms 内内容淡入 + 微位移；关闭不做退场。
7. **设置主窗口首帧淡入（R3-3）**：`app.rs::show_settings` 记录唤出时刻，唤出后约 150ms 内根窗口内容淡入；仍先 `Visible(true)` 再淡入，不延迟显示时机；减少动效为 120ms 淡入。
8. **可展开卡片（H）**：预览面板可展开卡片（明细卡 / 摘要卡 / 内建卡）展开收起时高度以标准弹簧收敛到目标高度，箭头 chevron 角度同步弹簧旋转；减少动效下直接切换。

### 4.6 批次 3：拖拽排序与气泡

1. **跟手拖拽排序（J）**：抽出一套共享排序拖拽模型（`preview_cards.rs` 与 `pages/minibar.rs` 共用）：
   - 拖动把手指针捕获：被拖行以绘制偏移 1:1 跟随指针（尊重按下时的 grab offset，不跳到行中心）；被拖行加抬起阴影（表面层级 → raised + 阴影）；
   - 其余行按目标槽位用标准弹簧让位（重定目标保留速度）；
   - 指针历史保留最近若干帧位置 / 时间戳；松手按 Apple 指数衰减投影公式 `v/1000 · d/(1−d)`（d≈0.998）求投影终点，落到最近槽位，并以释放速度交给弹簧（速度交接）；
   - 拖动中按 Esc 取消：顺序恢复原样、不写盘；松手落位后才发既有 `SetPreviewCardOrder` / `SetMiniBar` 动作；
   - 预览卡片沿用既有拖拽把手；迷你条显示项现有排序是上移 / 下移按钮——按 J 在行首新增拖拽把手，↑ / ↓ 按钮保留（键盘 / 可达性与旧习惯不丢）；
   - 减少动效：保留 1:1 跟手与投影落位，取消让位 / 落位弹簧（松手即换位）。
2. **气泡（K，R3-2）**：
   - 四组现有参数按 §4.1 表归并到预设（行为与视觉手感不变，既有气泡测试继续通过）；
   - 减少动效：气泡进场 / 退场改为纯淡入淡出（无滑入位移、无缩放、无过冲）；倒计时线条与悬停暂停逻辑不变；
   - 减少动效下的爆发（「强烈」待办 / 鬼畜测试）：不克隆到九锚点、不做同步放大，只送达单条紧急气泡（常驻、需手动关闭），历史与声音策略仍按紧急级别执行。

## 5. 不改动

- 导航结构、页面分组、默认窗口尺寸与自由缩放（ADR-0017）；
- 主题模式（跟随系统 / 浅色 / 深色）与气泡样式、气泡字体 / 字号、迷你条字体配置；
- 通知策略、三级显示时长、队列 / 合并 / 免打扰 / 历史逻辑；
- 插件协议、集市签名与安装 / 卸载流程、数据存储结构（仅新增 `settings.json` 的 `motion` 字段）；
- 既有公开命令行 / 环境变量（`BUBBLETOOL_SETTINGS_PAGE` 等）。

## 6. 测试与验收

### 6.1 无头测试（新增）

| 编号 | 批次 | 场景 | 预期 |
| --- | --- | --- | --- |
| T1 | 1 | 三档弹簧预设 | 标准无过冲收敛；浮层 / 惯性有界过冲并收敛；帧率无关 |
| T2 | 1 | `motion` 配置往返 | 旧配置缺字段 → 完整动效；`full/system/reduced` 往返；未知值回退默认 |
| T3 | 1 | 有效档位解析 | 系统开关关 + 跟随系统 → 减少；开 → 完整；完整 / 减少直通 |
| T4 | 1 | 按压反馈时机 | pointer-down 当帧（未松开）呈按压态；松开恢复；移出后松开不触发 |
| T5 | 1 | 图标按钮命中区 | 视觉 18 / 20 / 22px 时命中矩形 ≥24×24，视觉尺寸不变 |
| T6 | 1 | 开关弹簧 | 切换从当前位置出发收敛到目标且无过冲；中途反向不跳变 |
| T7 | 1 | 分段控件指示块 | 切换后指示块位置收敛到新选项；中途再切换保留当前位置与速度 |
| T8 | 1 | 表面层级 token | 深浅两套层级明度单调；遮罩透明度在约定范围内 |
| T9 | 1 | 字号阶梯 | 五个 role 字号单调、大字号负字距、小字号正字距、行高符合表值 |
| T10 | 2 | 导航指示块 | 切换页面后指示块收敛到新项 rect；跨分组同样生效 |
| T11 | 2 | 页面切换方向 | 下方页从 +6px 进入、上方页从 −6px 进入并收敛；减少动效位移为 0 |
| T12 | 2 | 弹窗遮罩与模态 | 弹窗期间存在遮罩且背景控件不可点；点遮罩无动作；Esc 关闭配置 / 取消确认 |
| T13 | 2 | 弹窗进退场 | 打开 scale 0.97→1.0 收敛；关闭先退场再移除内容 |
| T14 | 2 | 预览面板进退场 | 打开 opacity 0→1、scale 0.96→1.0；关闭先退场，≤140ms 后才 `Visible(false)`；退场期间点击被忽略；减少动效只淡化 |
| T15 | 2 | 设置主窗首帧淡入 | 唤出后 opacity 从 0 收敛到 1（约 150ms），显示时机不变 |
| T16 | 2 | 可展开卡片 | 展开高度弹簧收敛到内容高度、收起反向；chevron 角度收敛；减少动效即时 |
| T17 | 2 | 控制台内容淡入 | 首次可见后 160ms 内 opacity 收敛 |
| T18 | 3 | 拖拽 1:1 与 grab offset | 拖动 Δy 时被拖行绘制位移与指针位移一致（含抓取偏移） |
| T19 | 3 | 动量投影落位 | 松手按释放速度投影到最近槽位；无速度时落最近行；速度交接到弹簧 |
| T20 | 3 | Esc 取消拖拽 | 顺序恢复原样，不产生写盘动作 |
| T21 | 3 | 迷你条显示项拖拽 | 与 T18–T20 同模型；↑ / ↓ 按钮仍可排序 |
| T22 | 3 | 气泡预设归并 | 四组参数映射到预设表，既有气泡布局 / 生命周期测试通过 |
| T23 | 3 | 减少动效气泡 | 进场 / 退场为纯淡入淡出，无位移、无缩放 |
| T24 | 3 | 减少动效爆发降级 | 「强烈」待办到期只送达 1 条紧急气泡（无克隆、无放大），常驻需手动关闭 |

回归：既有全部 `cargo test --bins` 用例（含无头首帧「形状不越界、首帧不产生操作」与布局断言）必须继续通过；动画临时数据缺省即终态。

### 6.2 人工验收清单（真实 Win11 桌面）

1. 各按钮 / 图标按钮 / 导航项 / 拖动把手：按下当帧即见反馈，悬停过渡柔和；18–22px 图标按钮点按更容易命中。
2. 开关、分段控件、导航选中指示块：弹簧滑动、可打断；快速连点不跳变。
3. 设置页连点切换：内容方向与导航方向一致，无闪烁；减少动效下只淡入。
4. 四个弹窗：遮罩拦截背景点击；点遮罩不关闭；Esc 关闭配置弹窗 / 取消确认；开关动画同路径。
5. 预览面板：从托盘侧缩放入场；Esc / 失焦 / 再点托盘均有 ≤140ms 缩回退场，无延迟感；不抢焦点、不白闪。
6. 设置主窗口唤出淡入；三个控制台内容淡入。
7. 预览卡片与迷你条显示项拖拽：1:1 跟手、让位、落位、Esc 取消。
8. 动效偏好：默认完整动效；切「减少动效」逐项核对 §4.2 行为矩阵（含气泡纯淡化、强烈待办单条紧急）；切「跟随系统」后在 Windows 设置里关「显示动画」并重新唤出窗口，确认降级生效。
9. 空闲观察：所有窗口静置时任务管理器 CPU ≈ 0，动画结束即停止重绘；内存不超 60MB 目标。

## 7. 约束与风险

1. **空闲 CPU ≈ 0**：全部动效仅在活动期 `request_repaint`，`settled` 即停；不新增常驻定时器。
2. **内存 ≤ 60MB**：不新增依赖、字体或纹理资源。
3. **首帧与无头测试确定性**：所有动画状态存于 egui 临时数据且缺省即终态（scale=1、alpha=1、无位移），保证首帧几何与既有断言不变；缩放仅作用于绘制层，不改布局矩形与命中几何（页面切换位移与拖拽跟手除外，命中随视觉同步）。
4. **变换 API 依赖 egui 0.31.1**：使用 `Ui::set_opacity`、`Context::set_transform_layer`、`egui::Modal`、`RichText::extra_letter_spacing` / `line_height`；若某 viewport 的图层变换不生效，按 §4.5 退化方案处理，验收以真实观感为准。
5. **字号替换回归**：集中替换散落字号可能触动按文本尺寸断言的测试，逐页替换并同步修正断言，仅调排版不调布局常量。
6. **迷你条排序事实修正**：迷你条显示项目前是上移 / 下移按钮而非拖拽（与访谈问题描述不一致），按已确认的 J 项新增拖拽把手并保留 ↑ / ↓ 按钮。
7. **不改通知语义**：三级显示时长、队列 / 合并、免打扰、历史与插件协议均不受影响。

## 8. 明确不做

窗口级动画（原生窗移动 / 最小化缩放）、橡皮筋越界、UI 声音与触觉、Windows 系统文字缩放（`TextScaleFactor`）、高对比主题适配、Win11 Mica / Acrylic 材质、迷你条任何过渡动效。

## 9. 术语与 ADR 回填

- `GLOSSARY.md` 新增「界面与动效」分组 7 个术语：动效偏好、减少动效、弹簧预设、按压反馈、弹窗遮罩、表面层级、字号阶梯（已写入）。
- `docs/adr/0041-motion-preference-and-presets.md`（动效偏好三档与统一弹簧预设）。
- `docs/adr/0042-opaque-surface-layering.md`（以不透明表面分层替代系统模糊材质）。

## 10. 预演结果

> 实施完成于集成分支 `integration/apple-design-ui`（`1fd0715` → `69174fc`，含 #70–#78 共 9 个提交及审查清理）。以下为 2026-12-22 本机 Windows 实测结果；人工验收 1–9 留待用户在真实 Win11 桌面确认。

### 10.1 回归命令

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --check` | 通过（exit 0，零差异） |
| `cargo clippy --bins --all-targets -- -D warnings` | 通过（exit 0，零告警） |
| `cargo test --bins` | 通过：`BubbleTool` 1153 passed / 0 failed；`sign` 8 passed / 0 failed（合计 1161） |

### 10.2 无头测试 T1–T24

| 编号 | 结果 | 对应用例 / 说明 |
| --- | --- | --- |
| T1 | ✅ | `ui::anim::tests::{motion_presets_use_shared_parameters, standard_preset_settles_without_overshoot, sheet_and_momentum_presets_overshoot_within_bounds_then_settle, motion_presets_are_frame_rate_independent}` |
| T2 | ✅ | `core::config::tests::{motion_preference_defaults_to_full_for_legacy_settings, motion_preference_roundtrips_as_lowercase_names, motion_preference_setter_persists_to_disk}` |
| T3 | ✅ | `core::config::tests::effective_motion_resolves_system_switch`；`ui::motion::tests::{system_preference_flows_into_reduced_flag, effective_motion_roundtrips_through_context_data}` |
| T4 | ✅ | `ui::settings::widgets::tests::{icon_button_press_feedback_fires_on_pointer_down_and_clicks_on_release, primary_button_scales_and_darkens_on_pointer_down}` |
| T5 | ✅ | `ui::settings::widgets::tests::{icon_button_hit_target_is_at_least_24_without_growing_layout, drag_handle_hit_target_is_at_least_24}` |
| T6 | ✅ | `ui::settings::widgets::tests::switch_spring_settles_without_overshoot_and_reverses_mid_flight` |
| T7 | ✅ | `ui::settings::widgets::tests::segmented_indicator_slides_on_spring_and_handles_interruption` |
| T8 | ✅ | `ui::theme::tests::{surface_elevation_is_monotonic_per_theme, scrim_and_edge_highlight_tokens_stay_in_expected_range}` |
| T9 | ✅ | `ui::theme::tests::{type_scale_is_monotonic_with_size_specific_tracking, rich_text_keeps_content_and_role_font_matches_scale}` |
| T10 | ✅ | `ui::settings::tests::nav_indicator_springs_across_groups_and_about` |
| T11 | ✅ | `ui::settings::tests::page_switch_fades_in_with_direction_and_reduced_motion` |
| T12 | ✅ | `ui::settings::pages::plugins::tests::{config_modal_scrim_blocks_background_and_ignores_backdrop_click, config_modal_escape_closes_after_exit_animation}`；`ui::settings::tests::marketplace_uninstall_confirm_escape_cancels_after_exit`；`ui::jenkins_console::tests::prod_confirm_modal_cancels_or_confirms_after_exit_animation` |
| T13 | ✅ | `ui::settings::widgets::tests::{modal_animation_scales_fades_and_exits_before_finishing, modal_show_scales_around_anchor_and_removes_after_exit, reduced_motion_modal_only_cross_fades}` 及四个弹窗各自退场用例 |
| T14 | ✅ | `ui::preview::tests::{panel_enter_scales_fades_from_tray_side_and_exit_hides_within_140ms, reduced_motion_panel_only_cross_fades_within_120ms}` |
| T15 | ✅ | `ui::motion::tests::{settings_window_intro_fades_in_over_150ms, reduced_motion_intro_only_fades_within_120ms}` |
| T16 | ✅ | `ui::preview::tests::{expandable_card_height_and_chevron_angle_spring_converge, reduced_motion_expandable_card_switches_instantly}` |
| T17 | ✅ | `ui::motion::tests::{console_intro_fades_in_over_160ms_and_moves_up_6px, reduced_motion_intro_only_fades_within_120ms}`（Nacos / Jenkins / 性能三控制台共用同一 `intro_at`） |
| T18 | ✅ | `ui::settings::reorder::tests::dragged_row_tracks_pointer_one_to_one_with_grab_offset`；`ui::settings::pages::preview_cards::tests::preview_card_drag_reorders_after_settle` |
| T19 | ✅ | `ui::settings::reorder::tests::{release_projects_to_nearest_slot_and_hands_velocity_to_spring, projection_distance_matches_apple_exponential_decay, nearest_slot_and_reorder_helpers}` |
| T20 | ✅ | `ui::settings::reorder::tests::cancel_reports_cancelled_and_order_is_unchanged`；`ui::settings::pages::preview_cards::tests::preview_card_drag_escape_cancels_without_action` |
| T21 | ✅ | `ui::settings::pages::minibar::tests::{minibar_items_drag_reorders_and_keeps_arrow_buttons, minibar_arrow_buttons_still_reorder}`；让位 / 减少动效见 `ui::settings::reorder::tests::{other_rows_spring_out_of_the_way, reduced_motion_keeps_direct_tracking_and_projection_without_springs}` |
| T22 | ✅ | `ui::bubble::tests::bubble_springs_use_shared_motion_presets`；既有气泡布局 / 生命周期 / 爆发用例全部通过（`ui::bubble` 101 passed） |
| T23 | ✅ | `ui::bubble::tests::reduced_motion_bubble_enters_and_exits_as_pure_fade`（纯淡化、无位移、无过冲；槽位直接到位） |
| T24 | ✅ | `ui::bubble::tests::{reduced_motion_burst_downgrades_to_single_persistent_urgent_bubble, reduced_motion_wants_burst_disabled_but_filter_query_keeps_original_semantics}`；`app::tests::reduced_motion_downgrades_burst_to_single_urgent_bubble_for_history_and_sound` |

### 10.3 人工验收清单（真实 Win11 桌面）

> 以下 9 项需在真实桌面逐项确认，当前未勾选；无头测试已覆盖对应的状态机与几何约束。

- [ ] 1. 各按钮 / 图标按钮 / 导航项 / 拖动把手：按下当帧即见反馈，悬停过渡柔和；18–22px 图标按钮点按更容易命中。
- [ ] 2. 开关、分段控件、导航选中指示块：弹簧滑动、可打断；快速连点不跳变。
- [ ] 3. 设置页连点切换：内容方向与导航方向一致，无闪烁；减少动效下只淡入。
- [ ] 4. 四个弹窗：遮罩拦截背景点击；点遮罩不关闭；Esc 关闭配置弹窗 / 取消确认；开关动画同路径。
- [ ] 5. 预览面板：从托盘侧缩放入场；Esc / 失焦 / 再点托盘均有 ≤140ms 缩回退场，无延迟感；不抢焦点、不白闪。
- [ ] 6. 设置主窗口唤出淡入；三个控制台内容淡入。
- [ ] 7. 预览卡片与迷你条显示项拖拽：1:1 跟手、让位、落位、Esc 取消（含拖出窗口边缘时的指针跟踪观感）。
- [ ] 8. 动效偏好：默认完整动效；切「减少动效」逐项核对 §4.2 行为矩阵（含气泡纯淡化、强烈待办单条紧急）；切「跟随系统」后在 Windows 设置里关「显示动画」并重新唤出窗口，确认降级生效。
- [ ] 9. 空闲观察：所有窗口静置时任务管理器 CPU ≈ 0，动画结束即停止重绘；内存不超 60MB 目标。

### 10.4 双轴审查（code-review）

- 固定点：`81858fc`（方案文档提交）；审查范围：`git diff 81858fc...HEAD`（#70–#78 共 9 个提交 + 审查清理提交）。
- **Standards（仓库规范 + Fowler 坏味道基线）**：0 项硬违规。已修复 1 项清理：将仅供测试断言的 `Spring::stiffness/damping_ratio`、`StackMotion::new`、`BubbleAnim::entering` 收窄为 `#[cfg(test)]`，避免非测试构建保留死代码。判断项（保留）：`BubbleState::new` 8 参与 `preview::card_widget` 12 参沿用仓库既有 `#[allow(clippy::too_many_arguments)]` 先例；预览卡片与迷你条两处 UI 接入存在相似的「推进模型 / 写回临时数据 / Esc 取消 / 覆盖层」胶水代码（可能的 Duplicated Code），核心逻辑已下沉到 `ui::settings::reorder`，若出现第三个接入方再抽取渲染辅助。
- **Spec（本方案 §1–§8）**：0 项缺失或走样。清单 A–K 全部落地（A/B→#74，C/D→#71–#73，E→#75，F/G/H→#76，I→#73，J→#77，K→#78）；§4.2 减少动效矩阵各格均有对应无头用例；未引入 §8 明确不做项，未改通知语义、气泡样式 / 字体 / 字号与迷你条字体配置。唯一未在自动化内验证的是真实桌面观感与空闲资源（人工验收 1–9）。

### 10.5 遗留事项

- 人工验收清单 1–9 待用户在真实 Win11 桌面逐项确认；#70–#79 全部 issue 已关闭。
- 非阻塞观察：拖拽跟手依赖 egui 的拖拽交互与每帧指针位置读取（未使用平台级显式指针捕获），拖出窗口边缘的行为纳入人工验收第 7 项确认。