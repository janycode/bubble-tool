// 缺少必需 onPoll 的 fixture：运行时应在加载阶段拒绝。
export function onStart(ctx, config) {
  ctx.log("info", "should never run");
}
