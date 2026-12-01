# M1-05 Spike：rquickjs 宿主函数与中断超时

状态：待开始 · 估算：1d · 依赖：M1-01

## 目标

验证 QuickJS 插件运行时底座：模块加载、宿主函数绑定、poll 超时中断、内存限额、错误与日志回传、每插件独立线程模型。

## 需要验证

1. rquickjs 加载 ES Module（`main.js`），调用 `onPoll(ctx, config)`
2. 宿主函数绑定：`http.request/batch`（先用 mock）、`storage`、`notify`、`setCard`、`openUrl`、`log` 的同步调用与返回值/异常传递
3. 30 秒中断：死循环/阻塞脚本被强制终止且宿主不崩溃
4. 内存限额（64MB）触发时的行为与报错
5. 每插件独立线程 + 独立运行时；一个插件异常不影响其他插件
6. 日志回传与敏感字段打码挂钩点

## 产出

- `core/quickjs/` 原型 + 结论文档 `docs/spikes/quickjs.md`
- 宿主 API 绑定方式（Rust 闭包/对象布局）与后续正式实现的接口草图

## 验收标准

- [ ] 示例脚本完成一轮 poll 并成功回调 notify/setCard
- [ ] 死循环被 30s 中断，错误信息可读
- [ ] 超过内存限额被终止且可观测
- [ ] 两个插件实例并行运行互不影响
- [ ] 结论文档给出正式实现的线程/错误处理建议

## 实现要点

- 参考参考项目 [spike/](file:///D:/code/xiaotang-daozai/spike) 的 rquickjs 集成方式
- 中断用 rquickjs 的 interrupt handler；跑在专用线程，宿主用 channel 收事件
- 先不实现真实 HTTP，白名单与 `http.batch` 并发在 M3 实现
