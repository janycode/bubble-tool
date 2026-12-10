# 托盘气泡工具体验优化（11 项）实施方案

状态：已实施完成（批次 1 至 7 全部收口，仅批次 6 需真实桌面人工验证）。
范围：设置页交互、插件配置隔离、气泡布局与外观、迷你条透明、更新通知级别。
原则：不改变既有公开协议与数据格式之外的约定；每批改动可独立回归。

## 一、需求与决策对照

| 编号 | 需求 | 已确认决策 |
|---|---|---|
| 1 | 保存提示移到顶部中间 | 改 `paint_status_banner` 锚点，内容区顶部居中，避开页标题与导航栏 |
| 2 | 密码明文 + 眼睛图标 | 输入框默认明文；按住左键显示、松开恢复掩码；存储仍走 DPAPI 加密 |
| 3 | 密码/轮询间隔输入框右侧边距对齐 | 统一控件区宽度，消除右缘留白 |
| 4 | Jenkins 验证误报地址不存在 | 探针增加上下文路径候选回退，并把重定向链纳入判定 |
| 5 | 新增实例影响旧实例 | 配置与凭据按实例 id 物理隔离，存量迁移到首实例键 |
| 6 | 预览序号 + 内建卡展开 | 左侧显示序号；性能/电量支持可见性与默认展开（作用于预览面板） |
| 7 | 边缘气泡与屏幕留任务栏高度间距 | 靠边方向的边距取任务栏高度值（逻辑点），非任务栏方向保持原边距 |
| 8 | 三级时长独立配置 | 去掉警告时长滑杆，改为预览页每条气泡下时间配置条 |
| 9 | 内容与图标水平居中 | 卡片保持固定高度 96，标题/正文/按钮整块在卡内垂直居中，与左侧图标中心对齐 |
| 10 | 迷你条嵌入背景色 | 原生层补 DWM 透明扩展，并调整 owner/定位顺序 |
| 11 | 更新提醒为紧急 | Available 与 Ready 两个节点均改为 Urgent |

## 二、批次划分

### 批次 1：设置页交互（需求 1、2、3）

落点：`src/ui/settings/widgets.rs::paint_status_banner`、`src/ui/settings/pages/plugins.rs:489`、`src/ui/icons.rs`。

1. 提示条锚点由「内容区底部」改为「内容区顶部中间」，横向以中央面板中心对齐，纵向距顶缘 12 逻辑点；成功/失败配色与计时常量不变。
2. Password 字段渲染改造：
   1. 移除 `TextEdit::password(true)` 的强制掩码；
   2. 新增眼睛图标按钮（Segoe MDL2 `EYE` 对应私用区码位），按住左键期间明文、松开恢复掩码，交互语义与「清除密码」按钮并存；
   3. 已保存密钥仍以 `secret_is_set` 展示占位提示，保存逻辑（空串保留、显式清空）不变。
3. 控件区宽度统一：Password 由 `430.0 / 输入框 300` 改为与 Text 一致的 `320.0` 控件区 + `320.0` 输入框；Number 控件区由 `140.0` 调整为与其它数字控件一致的有效宽度，右缘与开关按钮对齐。

验收：新增无头测试覆盖「提示条顶缘位置」「眼睛按住明文/松开掩码」「密码与数字控件右缘齐平」。

### 批次 2：插件配置隔离（需求 5）

根因：`core/plugins/config.rs` 的 `load_for/save_for` 与 `secret_key()` 以 `manifest.id` 为键，`ConfigRepository` 未接收实例 id；而 `PluginStore.config_file/state_file` 已按实例 id 分目录。多实例因此共享同一份 `config.json` 与同一条 `secrets.bin` 记录，保存新实例会覆盖首实例配置。

落点：`src/core/plugins/config.rs`、`runtime.rs`、`quickjs/manager.rs`、`ui/settings/pages/preview_cards.rs`、`app.rs`。

方案：
1. `ConfigRepository` 增加实例 id 维度：`load_for(store, manifest, instance_id)`、`save_for(..., instance_id)`、`secret_key(instance_id, field)`；内部读 `store.config_file(instance_id)`。
2. 运行时调用点一律传 `installed.id`：声明式插件在 `runtime.rs::load_active`；QuickJS 在 `manager.rs` 启动槽位时读取 `installed.id`。
3. 设置页保存、连通性验证、备注名读写、预览页 `cardExpanded` 与实例配置的读写，全部按 `summary.id`（实例 id）传入。
4. 存量迁移：首次加载若目标实例 `config.json` 缺失且该插件（插件 id）目录下存在旧文件，则把旧 `config.json` 复制为实例文件，并把 `plugin.<插件id>.<字段>` 的密钥重命名为 `plugin.<实例id>.<字段>`；迁移只在新键缺失时执行，避免覆盖新数据。
5. `add_instance` 不再需要复制配置；新实例从 schema 默认值开始，符合「新增即可用」预期。

验收：新增测试覆盖「保存第二实例不影响首实例配置与凭据」「迁移只执行一次」「删除实例不影响其余实例」。

### 批次 3：Jenkins 探针（需求 4）

根因：`probe_jenkins` 仅请求 `{base}/api/json`，若用户填写的是子路径或反向代理前缀，实际端点不在根下，返回 404 即报「地址不存在」；此外 3xx 重定向未跟随会导致分类漂移。

落点：`src/core/plugins/probe.rs`、`src/core/plugins/http.rs`（复用既有重定向能力）。

方案：
1. 抽出通用「带鉴权 GET + 重定向跟随」的探测请求构造，供 Nacos/Jenkins 复用；
2. Jenkins 候选回退：依次尝试 `base/api/json`、`base/jenkins/api/json`（子路径部署常见前缀），并在返回 404 时继续下一个候选；
3. 判定顺序固定为：2xx 且响应为 JSON 视为成功；401/403 未授权；候选全部 404 视为地址不存在；传输层错误视为不可达；
4. 禁止把重定向到登录页后的 200 当作成功（校验响应体是否为 JSON）。

验收：新增测试覆盖「子路径前缀回退」「404 全候选报地址不存在」「重定向后校验响应体」。

### 批次 4：气泡几何与绘制（需求 7、9）

落点：`src/ui/bubble/layout.rs`、`src/ui/bubble/mod.rs`、`src/ui/bubble/view.rs`、`src/platform/win/screen.rs`、`src/ui/minibar.rs`。

需求 7：
1. `WorkAreaPx` 增加任务栏高度（物理像素）字段，由 `screen.rs` 计算（监视器底部减工作区底部）；
2. `place_stack`/`place` 计算边距时：靠屏幕边缘的方向使用该边距 = 任务栏高度换算的逻辑点值（若该边有任务栏）否则沿用 `work_margin`；其余方向用 `work_margin`；
3. `max_stack_fit` 同步使用调整后的边距，避免堆叠溢出。

需求 9：
1. 卡片保持固定逻辑高度 96（`BubbleMetrics.card.height` 不变），不改布局尺寸；
2. `draw_bubble_card` 内先完成标题、正文（按可用行数）、动作行的排版并测量总高，再把整块内容的垂直中心对齐卡片中心（即图标中心）；
3. 无动作时正文最多两行、有动作时最多一行，超出部分按现有截断策略处理，保证总高不超过卡片内容区；
4. 保持左竖条、关闭按钮、动作行的既有相对位置规则。

验收：新增绘制测试覆盖「1 行/2 行/+按钮三种内容组合的文本块中心与图标中心重合」「固定高度不随内容变化」。

### 批次 5：预览面板与时长配置（需求 6、8）

落点：`src/ui/settings/pages/preview_cards.rs`、`src/ui/settings/pages/appearance.rs`、`src/ui/preview.rs`、`src/core/config.rs`、`src/app.rs`。

需求 6：
1. `preview_card_rows()` 中性能/电量改为 `expandable: true`，复用 `render_expandable_row`（可见性 + 默认展开双开关）；
2. 序号渲染：每行左侧绘制从 1 起的序号，排序变化后序号随之刷新；
3. 默认展开持久化：内建卡写入应用设置的预览卡片配置表（键 `performance`/`battery`），不再依赖插件实例配置；`ensure_card_state` 合并内建卡默认值；
4. 预览面板中内建卡的展开态渲染更多条目（性能：CPU/内存/磁盘/网络；电量：电量百分比/电源状态/剩余时间），数据来源沿用现有采集。

需求 8：
1. 外观页移除「警告气泡显示时长」滑杆及其 i18n 词条；
2. 设置结构新增 `reminder_seconds`（默认 6，范围 1–10）、`warning_seconds`（默认 12，范围 6–30）两个独立字段，紧急级固定常驻；
3. `auto_dismiss_for` 按级别取对应字段；
4. 预览页每条样例气泡下方增加时间配置条（拖动实时预览），紧急级显示「常驻，需手动关闭」文案；
5. 旧配置 `warning_seconds` 缺省时按新默认 12 生效，兼容旧值区间。

验收：新增测试覆盖「内建卡默认可见性与展开持久化」「三级时长落盘与越界收敛」「预览时间条范围边界」。

### 批次 6：迷你条透明（需求 10）

根因：`platform/win/minibar.rs` 只做样式位与定位补丁，未启用 DWM 透明；同时 `attach()` 先 `set_owner` 再 `SetWindowPos`，owner 切换可能触发窗口重建，叠加层模式下在任务栏上留下底色。

方案：
1. 在 `MiniBarWindow` 首次 attach 成功后调用 `DwmEnableBlurBehindWindow`（启用客户区模糊穿透）与 `DwmExtendFrameIntoClientArea`（四边 -1）；
2. 嵌入模式下仅在首次或 owner 实际变化时设置 `GWLP_HWNDPARENT`，避免每帧切换导致重建；
3. 定位统一在样式设置之后执行，确保扩展样式不被 winit 后续写入覆盖；
4. egui 侧保留 `with_transparent(true)` 与三项 `TRANSPARENT` 设置。

验收：以真实 Win11 环境验证嵌入任务栏后背景透明；无自动化断言（依赖窗口合成），在测试中以样式标志与调用序列断言为主。

### 批次 7：更新通知级别（需求 11）

落点：`src/app.rs::update_notification`、对应测试、i18n 文案。

方案：
1. `UpdatePhase::Available` 与 `Ready` 生成的通知 `severity` 由 `Reminder` 改为 `Urgent`；
2. 同步更新断言提醒级别的测试与说明文案；
3. 声音策略与历史记录行为不变（仍按 Urgent 默认策略）。

## 三、术语与 ADR

1. `GLOSSARY.md` 增补或修订：「边缘安全边距」（任务栏高度）、「三级显示时长」、「凭据明文可见性」、「内建卡片默认展开」。
2. 新增 ADR：`0022-severity-duration-per-level.md`（三级时长独立配置，紧急常驻）。
3. 新增 ADR：`0023-plugin-instance-config-isolation.md`（配置与凭据按实例隔离，含存量迁移）。
4. 新增 ADR：`0024-update-notification-urgent.md`（更新提醒恒为紧急）。
5. 视实施结果决定是否补充「气泡内容垂直居中」与「迷你条 DWM 透明」ADR。

## 四、测试用例清单

| 场景 | 步骤 | 预期 |
|---|---|---|
| 保存提示位置 | 触发任意保存 | 提示条出现在设置内容区顶部中间 |
| 密码可见性 | 聚焦密码字段并新增眼睛按钮 | 默认明文；按住眼睛显示明文、松开恢复掩码 |
| 控件右缘对齐 | 打开含密码与轮询间隔的插件表单 | 两控件右缘与开关按钮右缘齐平 |
| 多实例隔离 | 为首实例保存配置后新增并配置第二实例 | 首实例配置与凭据不变 |
| 多实例存量迁移 | 用旧版本数据启动 | 首实例配置与凭据被迁移到新键，且不重复执行 |
| Jenkins 子路径 | 填 `https://host/jenkins` 后验证 | 命中 `jenkins/api/json`，返回成功 |
| Jenkins 错误地址 | 填不存在地址 | 返回地址不存在提示 |
| 边缘边距 | 分别选右上、右下、左上锚点 | 靠边距等于任务栏高度换算值 |
| 内容居中 | 触发 1 行、2 行、2 行+按钮三类气泡 | 文本块中心与图标中心重合 |
| 内建卡展开 | 预览页开启性能默认展开后重开面板 | 性能卡默认展开且显示详细项 |
| 时长配置 | 修改提醒/警告时长并触发气泡 | 按新时长消失；紧急不自动消失 |
| 迷你条透明 | Win11 嵌入任务栏 | 无可见底色 |
| 更新提醒 | 触发新版本事件 | 气泡常驻，只能手动关闭 |

## 五、预演结果清单

| 场景 | 模拟结果 | 是否符合预期 |
|---|---|---|
| 单测全量回归（`cargo test --all-targets`） | 979 passed; 0 failed（主二进制），另 sign 二进制 8 passed; 0 failed | 符合 |
| 旧配置加载（缺 `reminder_seconds`） | `legacy_appearance_without_new_fields_uses_defaults`、`legacy_warning_seconds_value_is_preserved_not_reset_to_default`、`settings_json_roundtrip_preserves_values`、`save_then_load_roundtrip` 共 4 条通过；旧 `warning_seconds` 值保留、不回落默认 | 符合 |
| 多实例配置往返 | `second_instance_config_is_isolated_from_first`、`legacy_migration_copies_once_and_keeps_old_layout` 通过；第二实例配置不影响首实例，迁移只执行一次且不改写既有键 | 符合 |
| 迷你条透明（Win11 嵌入任务栏） | 测试断言 DWM 四边扩展 -1 与整窗模糊参数正确，未覆盖窗口合成效果 | 待人工验证 |
| 代码格式化（`cargo fmt --check`） | 无差异 | 符合 |
| 静态检查（`cargo clippy --bins --all-targets`） | 0 warning; 0 error | 符合 |

> 说明：以上为实施完成后的实测记录。主二进制用例口径为 `cargo test --bins`（979 条），`--all-targets` 另含 sign 二进制 8 条。批次 6 依赖真实桌面窗口合成，须在 Windows 11 会话中人工确认嵌入任务栏后无可见底色。

## 六、实施顺序与回归策略

已按批次 1→2→3→4→5→6→7 顺序实施完毕，每批完成后均运行受影响模块的无头渲染测试，最终统一执行 `cargo test --all-targets` 通过（主二进制 979 条、sign 二进制 8 条）。批次 2 的迁移幂等性已在 `legacy_migration_copies_once_and_keeps_old_layout` 中固化；批次 6 的真实桌面透明效果仍待人工确认。

遗留事项：

1. 在 Windows 11 真实环境启动应用并嵌入迷你条，确认任务栏上无可见底色；若有残留，需检查 egui 侧 `with_transparent(true)` 与原生层 DWM 调用的先后顺序。
2. 全部改动尚未提交，可按批次或整批一次性提交，提交前建议再跑一次全量回归。

## 七、收尾复核

实施完成后追加一轮静态检查，清除全部告警：

| 告警 | 处理 |
|---|---|
| `empty_line_after_doc_comment`（`view.rs`） | 删除孤立悬空的 doc 注释行 |
| `variant Eye is never constructed`（`icons.rs`） | 密码默认明文后眼睛图标已无独立语义，移除该枚举项及其测试断言 |
| `function card_settings_target is never used`（`preview.rs`） | 仅在测试中使用，加 `#[cfg(test)]` |
| `impl Default can be derived`（`layout.rs`） | 改用 `#[derive(Default)]` |

处理后 `cargo fmt --check` 与 `cargo clippy --bins --all-targets` 均为零差异、零告警，全量测试保持 979 + 8 通过。
