// 存储限额 fixture：单次写入超过配置的 KV 上限。
export function onPoll(ctx, config) {
  ctx.storage.set("payload", "x".repeat(2048));
}
