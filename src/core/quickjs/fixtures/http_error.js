// 宿主 HTTP 代理错误 fixture：错误应以 ok=false、status=0 的响应返回，而不是中断脚本。
export function onPoll(ctx, config) {
  const single = ctx.http.request({ method: "GET", url: "https://api.example.com/x" });
  const batch = ctx.http.batch([
    { method: "GET", url: "https://api.example.com/a" },
    { method: "GET", url: "https://api.example.com/b" }
  ]);
  ctx.notify({
    severity: "info",
    title: "http",
    body:
      "single=" + single.ok + "/" + single.status + "/" + single.text +
      ";batch=" + batch.map((r) => r.ok + ":" + r.status).join(",")
  });
}
