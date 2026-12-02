// 配置变更/重启 fixture：onStart 累计启动次数，onPoll 回显配置并发卡片。
export function onStart(ctx, config) {
  const boots = (ctx.storage.get("boots") || 0) + 1;
  ctx.storage.set("boots", boots);
  ctx.log("info", "boots=" + boots);
}

export function onPoll(ctx, config) {
  ctx.notify({
    severity: "info",
    title: "config",
    body: "greeting=" + config.greeting + " boots=" + ctx.storage.get("boots"),
    dedupKey: "config-echo"
  });
  ctx.setCard({
    title: "Config",
    status: "ok",
    items: [{ label: "greeting", value: String(config.greeting), tone: "ok" }]
  });
}
