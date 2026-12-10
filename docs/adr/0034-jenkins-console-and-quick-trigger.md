# Jenkins 控制台与快捷构建：独立窗口、构建明细与受控写操作

Status: accepted

背景：Jenkins 插件此前只输出摘要卡与构建事件气泡，用户要在控制台与预览面板之间来回切换才能看清各 Job 的构建明细，也无法在不打开浏览器的前提下触发或中止构建。需求是在不改动预览面板信息密度的前提下，提供构建明细视图与受控的快捷触发、中止能力。

## Considered Options

- 在预览面板内嵌构建明细列表：面板是托盘内的轻量视图，明细会挤压插件卡片，且无法长时间驻留。否决。
- 复用 `services` 字段承载构建明细：`services` 的语义是「服务 → 实例」两层结构，构建明细是「Job → 构建」扁平列表，复用会污染协议语义并限制排序与截断。否决。
- 独立 viewport 加专用 `builds` 字段（采用）：控制台结构对齐 Nacos 控制台，明细走卡片新增的 `builds` 字段。

## Consequences

1. 控制台是 deferred viewport，与 Nacos 控制台同范式，宽度取设置窗口宽度、下限 560，Esc 与关闭按钮均可关闭；窗口高度按内容自适应。
2. 卡片新增 `builds` 字段（§7）：`job`、`name`、`folder`、`number`、`building`、`result`、`branch`、`project`、`timestamp`、`duration`、`url`；插件侧按开始时间倒序、未构建最后排序并截断至 100 条，宿主侧再统一排序一次。
3. 快捷触发开关默认开启（`allowTrigger`），main 环境在宿主侧二次确认；写权限需清单显式声明 `POST`，与 Nacos 写操作口径一致。
4. 触发经 `onAction` 投递 `POST /job/server-builder-image/buildWithParameters`，表单字段 `PROJECT`、`BRANCH_NAME`、`TAG`、`DEPLOY_TEST`、`SERVER_HOST`；结果经 `actionResult` 回传，失败不自动重试。
5. 在途状态存于内存（键 `项目:分支`，含触发时基线号数）；收到新卡片且构建号超过基线并完成时结束，中止成功立即结束；应用重启后在途丢失，不误判正在进行的构建。
6. 控制台打开且存在在途构建时启用 5 秒加速轮询，在途清空即停止，回到常规 30 秒节奏。
7. 触发到构建真正开始之间存在队列窗口，此时无构建号，中止会提示失败并保持置灰；这是已接受的边界。
