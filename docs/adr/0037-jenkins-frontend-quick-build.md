# Jenkins 前端快捷构建：同一快捷区、两条触发路径

Status: accepted

背景：快捷构建此前只有后端一条路径（`server-builder-image`）。前端项目需要同样在控制台与监控预览中触发与中止，但前端测试与生产的 Job 形态不同：测试环境每个项目是同名独立 Job，生产环境所有项目共享 `client-prod` 并按 `PROJECT_NAME` 区分。需求是把前端与后端并列展示，且交互与后端一致。

## Considered Options

- 复用后端 Job 与参数：前端构建参数、Job 路径与宿主都不同，复用会触发错误 Job 或漏参数。否决。
- 在插件内为前端单独暴露一套 action 操作名（如 `triggerWeb`）：宿主需要维护两套动作与在途语义，交互无法对齐。否决。
- 扩展现有 action 协议，用 `kind` 区分类型，插件按类型选择 Job 路径与表单（采用）：宿主只多一个类型维度，在途键加前缀，两条路径共用同一触发/中止流程。

## Consequences

1. 动作请求新增 `kind`（`backend` / `frontend`，缺省后端），在途键由 `项目:分支` 改为 `类型:项目:分支`，前后端同名项目互不覆盖；旧格式键在宿主侧按后端解析，升级不丢在途。
2. 插件配置新增 `quickWebServices`（前端快捷服务名，逐行），`quickServices` 明确为后端清单；宿主按 manifest 版本不低于 1.3.0 gate 前端组，旧插件不展示前端区，避免误触发后端 Job。
3. 触发路径：后端不变（`server-builder-image`，参数 `PROJECT`/`BRANCH_NAME`/`TAG`/`DEPLOY_TEST`/`SERVER_HOST`）；前端测试为 `job/<项目>`，参数 `BRANCH_NAME=test`、`SERVER_HOST=http://10.10.0.215`、`MAIL` 留空；前端生产固定 `view/prod/job/client-prod`，仅传 `PROJECT_NAME`。
4. 在途匹配按类型选字段：后端按 `project`；前端测试 Job 无项目名参数，按 Job 短名 `name` 匹配；前端生产的 `PROJECT_NAME` 已进入 `project` 字段，精确匹配。
5. 中止定位：先按记录中的队列项取消，再按构建号中止，最后按 Job 与参数回查（前端测试用 `BRANCH_NAME=test`，前端生产用 `PROJECT_NAME`）；前端生产共享 Job 查不到时提示“无法确定对应构建”，其余提示“构建尚未开始”。
6. 展示：控制台与预览均按“后端组在上、前端组在下”各渲染标题行、测试行、生产行，两组独立换行；折叠态同样可见。
7. 插件版本提升到 1.3.0，集市模板同步；协议变更不引入新的 HTTP 方法。
