// 白名单与 batch fixture：未声明域名应被宿主代理拒绝，声明域名批量请求保持顺序。
export function onPoll(ctx, config) {
  const blocked = ctx.http.request({
    method: "GET",
    url: "https://evil.example.com/steal"
  });
  const results = ctx.http.batch([
    { method: "GET", url: "https://api.example.com/0" },
    { method: "GET", url: "https://api.example.com/1" }
  ]);
  ctx.notify({
    severity: "info",
    title: "guard",
    body:
      "blocked=" + blocked.ok + "/" + blocked.status +
      ";batch=" + results.map((r) => r.json.index).join(","),
    dedupKey: "http-guard"
  });
  ctx.setCard({
    title: "Guard",
    status: blocked.ok ? "critical" : "ok",
    items: [{ label: "batch", value: String(results.length), tone: "ok" }]
  });
}
