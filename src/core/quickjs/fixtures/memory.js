// 内存限额 fixture：持续分配字符串直到触发 QuickJS OOM。
export function onPoll(ctx, config) {
  const chunks = [];
  while (true) {
    chunks.push("x".repeat(1024));
  }
}
