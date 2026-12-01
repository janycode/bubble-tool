# 工单板（已迁移至 GitHub Issues）

M1 的执行工单已按纵向切片发布到 GitHub Issues：<https://github.com/janycode/bubble-tool/issues>

| 工单 | Issue |
| --- | --- |
| M1-01 托盘常驻外壳与自启 | [#1](https://github.com/janycode/bubble-tool/issues/1) |
| M1-02 第一条气泡（默认右下） | [#2](https://github.com/janycode/bubble-tool/issues/2) |
| M1-03 锚点九宫格与多显示器 | [#3](https://github.com/janycode/bubble-tool/issues/3) |
| M1-04 三条气泡组、动作与透明度 | [#4](https://github.com/janycode/bubble-tool/issues/4) |
| M1-05 通知策略：合并、冷却、排队 | [#5](https://github.com/janycode/bubble-tool/issues/5) |
| M1-06 通知历史页 | [#6](https://github.com/janycode/bubble-tool/issues/6) |
| M1-07 免打扰：手动暂停与计划时段 | [#7](https://github.com/janycode/bubble-tool/issues/7) |
| M1-08 声音 | [#8](https://github.com/janycode/bubble-tool/issues/8) |
| M1-09 系统通知通道与回退 | [#9](https://github.com/janycode/bubble-tool/issues/9) |
| M1-10 锁屏与全屏静默 | [#10](https://github.com/janycode/bubble-tool/issues/10) |
| M1-11 QuickJS 运行时验证 | [#11](https://github.com/janycode/bubble-tool/issues/11) |
| M1-12 M1 集成验收与回归 | [#12](https://github.com/janycode/bubble-tool/issues/12) |

## 归档说明

`m1/` 下按子系统拆分的早期草稿仅作留档，执行以 Issues 为准。对应关系：viewport 验证并入 #2，Toast 验证并入 #9，QuickJS 验证独列为 #11；原"设置窗口骨架"横向工单已拆散进各纵向切片。

阻塞关系使用 GitHub 原生 issue dependencies（"blocked by"），当前可立即开始的只有 [#1](https://github.com/janycode/bubble-tool/issues/1)；[#11](https://github.com/janycode/bubble-tool/issues/11) 在 #1 完成后解锁。
