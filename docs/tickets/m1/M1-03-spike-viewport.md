# M1-03 Spike：透明置顶无激活多窗口与命中测试

状态：待开始 · 估算：1.5d · 依赖：M1-01

## 目标

验证"用 egui viewport 承载单条气泡窗口"是否可行，结论决定 M1-07/M1-08 的实现路径。若不可行，给出备选（独立 Win32 窗口 + egui 渲染封装）并评估改动量。

## 需要验证

1. 透明、无边框、置顶（AlwaysOnTop）、不进任务栏、不抢焦点（点击气泡不夺走当前前台窗口）
2. 窗口尺寸 = 卡片 + 阴影留白；留白区点击穿透（Win32 子类化 `WM_NCHITTEST` 返回 `HTTRANSPARENT`）
3. 多视口并发：同时显示 3 个以上 viewport 的稳定性与重绘行为
4. 多屏与 DPI：在 100%/150% 缩放、不同显示器上按物理像素精确定位
5. 事件驱动重绘下动画流畅性（弹簧动画需要连续 repaint）

## 产出

- 实验代码（`src/bin/spike_bubble.rs` 或临时模块，验收后保留可运行示例）
- 结论文档 `docs/spikes/viewport.md`：逐项结论、发现的问题、最终实现建议与风险

## 验收标准

- [ ] 透明圆角卡片窗口按指定坐标显示，不抢焦点
- [ ] 阴影留白区点击穿透到桌面/其他窗口
- [ ] 3 个窗口同时动画无明显卡顿（目测 60fps 下无明显掉帧）
- [ ] 双屏不同 DPI 下定位误差 ≤ 1px（物理像素）
- [ ] 结论文档给出"采用 egui viewport / 改用独立 Win32 窗口"的明确建议

## 实现要点

- eframe 0.31 的 ViewportBuilder：`transparent`、`decorations(false)`、`window_level`、`with_taskbar(false)`、`with_active(false)`
- windows crate 子类化：`SetWindowSubclass` 或 `SetWindowLongPtr` 处理 `WM_NCHITTEST`
- 参考参考项目 [src/native.rs](file:///D:/code/xiaotang-daozai/src/native.rs) 的窗口样式与命中测试做法
- 结论会影响 M1-07/08 与后续迷你条（M3），第 5 项尤其重要
