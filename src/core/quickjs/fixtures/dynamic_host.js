// 动态主机 fixture：请求地址来自 format:"url" 配置字段，POST 不在方法白名单内。
export function onPoll(ctx, config) {
  const get = ctx.http.request({ method: "GET", url: config.server + "/ping" });
  const post = ctx.http.request({
    method: "POST",
    url: config.server + "/ping",
    json: { ping: 1 }
  });
  ctx.notify({
    severity: "info",
    title: "dynamic",
    body: "get=" + get.ok + ";post=" + post.ok + "/" + post.status,
    dedupKey: "dynamic-host"
  });
}
