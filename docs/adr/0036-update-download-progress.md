# 应用自更新下载进度可见

Status: accepted

背景：应用自更新下载过程在「关于与更新」页只有状态芯片，用户看不到下载进度，无法判断是在下载还是卡死。同时启动后的首次版本检查有 5 分钟延迟，用户希望启动即检查。

## Considered Options

- **复用既有 `UpdateFetcher::fetch`，下载完成后一次性回报**：拿不到中间进度，无法显示进度条。否决。
- **把下载逻辑搬进 UI 层**：破坏 `UpdateFetcher` 作为可注入下载边界的分层，测试替身失效。否决。
- **在 `UpdateFetcher` 增加流式打开接口，下载侧回调进度（采用）**：保留可注入边界，进度沿既有状态通道上报。

## Consequences

1. `UpdateFetcher` 新增 `fetch_reader`，返回读取器与可选的 `Content-Length`；原 `fetch` 改为默认实现（读满上限并做超限保护），生产实现 `UreqUpdateFetcher` 与测试替身 `FakeFetcher` 都只实现流式接口。
2. 新增 `download_asset`：64KB 分块读取，按 `(downloaded, total)` 回调进度，超限即中止；`verify_and_stage` 负责大小、SHA256 与原子落盘。
3. `UpdatePhase` 新增 `Verifying`：下载 100% 后显示「正在校验…」，与下载中区分；`UpdateStatus.download` 携带 `DownloadProgress { downloaded, total }`。
4. 「关于与更新」页状态卡片内新增进度条与「已下载 / 总量（百分比）」文案；无 `Content-Length` 时退化为不确定动条，只显示已下载量。
5. 首检延迟改为 0（启动即异步检查），此后仍每 6 小时一次；`auto_check` 关闭时不检查。
6. 进度分母优先取清单 `asset.size`，与校验口径一致；清单缺失长度时以实际下载量单调递增显示。
