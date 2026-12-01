# M1-01 项目脚手架与运行骨架

状态：待开始 · 估算：0.5d · 依赖：无

## 目标

建立可编译运行、可测试的 Rust 应用骨架，作为全部后续工单的基础。

## 范围

- `Cargo.toml`：包名 `bubble-tool`，产物 `BubbleTool.exe`；锁定 egui/eframe 0.31、winit 0.30、windows 0.58、serde、tracing、crossbeam-channel、ureq、rodio、rquickjs、ed25519-dalek（按需启用）
- 按方案第 7 节创建 `src/` 模块树（空实现即可，编译通过）
- 应用入口：eframe 启动一个占位设置窗口（可关闭，进程常驻策略暂不处理）
- 日志：tracing 输出到 `%APPDATA%\BubbleTool\logs\`，按天滚动，保留 7 天
- 数据目录约定与路径工具（`core/config.rs` 里先放路径函数）
- i18n 占位：zh-CN 文案表结构（key → 文案），代码只用 key 引用
- 基础质量：`cargo fmt`、`cargo clippy` 无警告（允许少量 allow 并注释原因）

## 不在范围

托盘、单实例、气泡、策略引擎、Toast、设置页真实内容。

## 验收标准

- [ ] `cargo build`、`cargo test` 通过
- [ ] `cargo run` 打开占位窗口，退出后进程结束
- [ ] 日志文件落在 `%APPDATA%\BubbleTool\logs\`
- [ ] `cargo clippy -- -D warnings` 通过（或记录例外）
- [ ] 模块树与方案第 7 节一致

## 实现要点

- 参考项目 [Cargo.toml](file:///D:/code/xiaotang-daozai/Cargo.toml) 的版本组合
- `main.rs` 保持薄，应用状态与 eframe App 放 `app.rs`
- 依赖先只引入 M1 必需的，rquickjs/ed25519 可在对应 spike/里程碑再加

## 涉及模块

`Cargo.toml`、`src/main.rs`、`src/app.rs`、`src/core/config.rs`、`src/i18n/`
