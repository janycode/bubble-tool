// KV 持久化 fixture：每轮把 round 加一并发通知，宿主重启后应继续累计。
export function onPoll(ctx, config) {
  const round = (ctx.storage.get("round") || 0) + 1;
  ctx.storage.set("round", round);
  ctx.notify({
    severity: "info",
    title: "kv",
    body: "round=" + round,
    dedupKey: "kv"
  });
}
