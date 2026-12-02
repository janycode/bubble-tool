// 日志脱敏 fixture：URL 的 userinfo/查询串/片段不应进入宿主日志与事件。
export function onPoll(ctx, config) {
  ctx.log("info", "see https://user:pass@api.example.com/x?token=SECRET#frag");
  ctx.notify({ severity: "info", title: "log", body: "done" });
}
