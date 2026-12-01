// 超时 fixture：永不返回的 onPoll，用于验证 interrupt handler。
export function onPoll(ctx, config) {
  while (true) {
    // busy loop，不会主动让出
  }
}
