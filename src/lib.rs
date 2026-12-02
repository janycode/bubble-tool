//! 发布工具共享库（#32）。
//!
//! 主程序仍是独立的 `BubbleTool` 二进制；这里只暴露与 UI 无关、需要被
//! [`bubble-sign`](../bin/sign.rs) 命令行和主程序测试同时复用的纯逻辑。

pub mod signing;
