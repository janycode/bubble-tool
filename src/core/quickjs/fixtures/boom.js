// 错误隔离 fixture：第一轮抛异常，之后恢复正常。
let calls = 0;

export function onPoll(ctx, config) {
  calls += 1;
  if (calls === 1) throw new Error("boom on first poll");
  ctx.notify({
    severity: "info",
    title: "recovered",
    body: "call=" + calls
  });
}
