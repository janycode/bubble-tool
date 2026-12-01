// 正常场景 fixture：完成一轮 poll 并发通知、卡片、外链与日志。
let round = 0;

export function onStart(ctx, config) {
  ctx.storage.set("greeting", config.greeting);
  ctx.log("info", "started:" + config.name);
}

export function onPoll(ctx, config) {
  round += 1;

  const res = ctx.http.request({ method: "GET", url: config.url });
  if (!res.ok) throw new Error("request failed: " + res.status);

  const previous = ctx.storage.get("lastValue");
  ctx.storage.set("lastValue", res.json.value);

  ctx.notify({
    severity: "info",
    title: config.name,
    body:
      "value=" + res.json.value +
      " previous=" + previous +
      " greeting=" + ctx.storage.get("greeting") +
      " round=" + round,
    dedupKey: "normal-poll",
    actions: [{ label: "详情", actionId: "show-details" }]
  });

  ctx.setCard({
    title: config.name,
    status: "ok",
    items: [{ label: "当前值", value: String(res.json.value), tone: "ok" }]
  });

  ctx.openUrl("https://example.test/details");
  ctx.log("warn", "polled round " + round);
}

export function onAction(ctx, actionId, config) {
  ctx.notify({
    severity: "warn",
    title: config.name,
    body: "action: " + actionId
  });
}
