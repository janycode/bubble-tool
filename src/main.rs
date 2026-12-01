#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
compile_error!("BubbleTool 仅支持 Windows");

mod core;
#[cfg(test)]
mod test_support;

use crate::core::config::AppPaths;
use crate::core::logging;

fn main() {
    let paths = AppPaths::discover();
    if let Err(error) = paths.ensure() {
        eprintln!("无法创建数据目录 {}：{error}", paths.data_dir.display());
        return;
    }
    let _log_guard = logging::init(&paths.logs_dir);
    match logging::cleanup_old_logs(&paths.logs_dir) {
        Ok(removed) if removed > 0 => {
            tracing::info!(removed, "已清理过期日志");
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(%error, "清理过期日志失败");
        }
    }
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        data_dir = %paths.data_dir.display(),
        "BubbleTool 启动"
    );
}
