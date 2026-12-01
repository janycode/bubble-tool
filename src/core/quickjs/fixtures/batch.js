// http.batch fixture：返回顺序应与入参一致。
export function onPoll(ctx, config) {
  const results = ctx.http.batch([
    { method: "GET", url: "mock://a" },
    { method: "GET", url: "mock://b" }
  ]);
  ctx.notify({
    severity: "info",
    title: "batch",
    body: results.map((r) => r.json.url).join(","),
    dedupKey: "batch"
  });
}
