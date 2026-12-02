// 并发 batch fixture：8 个请求应并发执行且返回顺序与入参一致。
export function onPoll(ctx, config) {
  const reqs = [];
  for (let i = 0; i < 8; i += 1) {
    reqs.push({ method: "GET", url: "https://api.example.com/" + i });
  }
  const results = ctx.http.batch(reqs);
  ctx.notify({
    severity: "info",
    title: "batch",
    body: results.map((r) => r.json.index).join(",")
  });
}
