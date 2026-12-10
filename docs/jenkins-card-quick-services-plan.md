# 监控预览 Jenkins 卡片快捷服务名方案

状态：已实现

## 一、现状

1. 快捷服务名只在应用内 Jenkins 控制台窗口的快捷区展示（`src/ui/jenkins_console.rs` 的 `quick_area`），折叠态的预览卡片看不到。
2. 预览面板的插件卡片明细（`card.services`）只在展开态渲染（`src/ui/preview.rs` 的 `show_services = !card.services.is_empty() && expanded`），折叠态只显示 `card.items` 摘要行。
3. Jenkins 插件卡片只上报 `items`（Job/构建中/失败/最近结果）、`builds` 与 `link`，不含快捷服务名。
4. 预览面板已具备完整的写操作链路：`PreviewAction` → `BubbleApp` → `quickjs.invoke_action(插件id, payload)` → 插件 `onAction` → `ctx.actionResult` / `ctx.notify` → 宿主气泡。Nacos 的上下线即走这条路，且已做乐观更新与「操作中…」反馈。
5. 应用侧已有 Jenkins 触发/中止的完整实现（`trigger_jenkins_build` / `stop_jenkins_build`，含 `allowTrigger` 开关与 `jenkins_inflight` 在途集合），控制台动作直接复用。

## 二、目标

1. 监控预览的 Jenkins 卡片在折叠态即显示快捷服务名，无需展开。
2. 点击服务名可触发构建、在途时变为中止，交互口径与 Nacos 控制台一致：点击即执行，结果由气泡提示。
3. 沿用既有开关：插件配置 `allowTrigger=false` 时快捷区整体禁用；未配置 `quickServices` 时不显示。

## 三、方案

### 1. 数据来源（不改插件协议）

快捷服务名与开关由宿主从插件配置读取（与 Jenkins 控制台同一来源）：`app.jenkins_quick_config()` 已返回 `(allow_trigger, quick_services)`，直接注入 `PreviewView`。

在途状态取 `app.jenkins_inflight` 的键集合（`project:branch`），同样注入 `PreviewView`。

### 2. 预览面板渲染

1. `PreviewView` 新增三个只读字段：`jenkins_allow_trigger: bool`、`jenkins_quick_services: &[String]`、`jenkins_inflight: &BTreeSet<String>`。
2. `card_widget` 中 Jenkins 卡片在摘要行之后追加快捷区（折叠与展开都渲染）：结构复用 `jenkins_console::quick_area` 的口径，即左「后端」标签 + 测试组 + 分隔线 + 生产组，服务名过多时自动换行。
3. 为复用而非复制，把 `jenkins_console.rs` 的 `quick_group` / `JenkinsQuickAction` 提取为公共小模块（或让 preview 引用 `JenkinsQuickAction` 结构，渲染函数仍按面板配色重写一份精简版），避免两处逻辑漂移。
4. 卡片高度估算 `card_height_pts` 计入快捷行高度，避免展开/折叠时面板跳动。

### 3. 动作派发

1. `PreviewAction` 新增 `JenkinsQuick { project, branch }`。
2. `handle_preview_action` 增加分支：在途则调 `stop_jenkins_build`，否则调 `trigger_jenkins_build`。两者已处理 `allowTrigger` 开关、在途记录与触发后立即补拉卡片。
3. 气泡由插件既有 `ctx.notify` / `ctx.actionResult` 驱动，无需新增通知代码。

### 4. 生产分支的确认口径（已确认）

卡片内采用行内二次确认：首次点击生产服务名，按钮变为「确认生产 <服务名>」并出现「取消」；再次点击才真正触发。口径与 Jenkins 控制台的二次确认一致，但更轻量，不弹窗。

## 四、测试用例清单

| 编号 | 场景 | 预期 |
| --- | --- | --- |
| C-1 | 折叠态渲染 Jenkins 卡片（已配置服务名） | 卡片内出现「后端」标签与测试/生产服务名按钮 |
| C-2 | 点击测试组服务名 | 产出 `PreviewAction::JenkinsQuick{project, branch:"test"}` |
| C-3 | 在途时点击同名服务 | 产出 `branch` 相同的中止动作（由 app 侧按在途判定走 stop） |
| C-4 | `allowTrigger=false` | 快捷区禁用，点击不产出动作 |
| C-5 | 未配置 quickServices | 不渲染快捷区 |
| C-6 | 服务名过多 | 自动换行且不撑破卡片 |
| C-7 | 面板高度估算 | 含快捷行高度，折叠/展开切换不跳动 |
| C-8 | 触发后气泡 | 插件通知正常出现（走既有链路，回归即可） |

## 五、预演结果清单

| 编号 | 操作 | 结果 | 是否符合预期 |
| --- | --- | --- | --- |
| Q-1 | 折叠态直接点「测试 om」 | 产出 `PreviewAction::JenkinsQuick{project:"om", branch:"test"}`，由 app 触发构建 | 是 |
| Q-2 | 在途点同一服务 | 按钮显示「构建中」，点击产出同一 `JenkinsQuick`，app 按在途判定走中止 | 是 |
| Q-3 | 关闭 allowTrigger 后点击 | 快捷区禁用并提示「未开启快捷触发」，点击不产出动作 | 是 |
| Q-4 | 点「生产 om」 | 首次只进入确认态，按钮变「确认生产 om」并出现「取消」；再次点击才触发 | 是 |
| Q-5 | 确认态点「取消」 | 不产出动作，恢复测试/生产两个初始按钮 | 是 |

## 六、待确认项（已确认）

1. 每个服务名在卡片上放几个按钮：与 Jenkins 控制台一致（测试 + 生产两组）。
2. 生产分支需要二次确认，形式为行内二次确认（首次点击变为「确认生产 <服务名>」，再点一次才触发）。

## 七、实施结果

1. 改动文件：`src/ui/preview.rs`（`PreviewView` 注入 Jenkins 快捷数据、卡片渲染快捷区与行内确认、高度估算、动作派发）、`src/app.rs`（注入配置与在途集合、`handle_preview_action` 分支、触发/中止/结果后主动重绘预览）、`src/i18n/mod.rs`（新增 `jenkins_console.confirm_inline`）。
2. 未改插件协议：快捷服务名与开关仍由宿主从插件配置读取，与 Jenkins 控制台同一来源。
3. 测试：新增 9 项预览用例（对应 C-1~C-7 与行内确认/取消），`cargo test --all-targets` 全绿（主二进制 1061 + sign 8 + 集成 8），`cargo fmt --check` 无差异，`cargo clippy --bins --all-targets` 零告警。
4. 气泡提示沿用插件既有 `ctx.notify` / `ctx.actionResult` 链路（C-8 回归通过），未新增通知代码。
5. 待办：应用版本号尚未提升，发布与上架需用户确认后再执行。
