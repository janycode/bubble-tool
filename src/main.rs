#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
compile_error!("BubbleTool 仅支持 Windows");

mod core;
mod i18n;
mod platform;
#[cfg(test)]
mod test_support;

use crate::core::config::{AppPaths, LoadOutcome, SettingsStore};
use crate::core::logging;
use crate::platform::win::autostart;
use crate::platform::win::single_instance::{self, InstanceGuard};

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

    let _instance: Option<InstanceGuard> =
        match single_instance::acquire(single_instance::MUTEX_NAME) {
            Ok(Some(guard)) => Some(guard),
            Ok(None) => {
                tracing::info!("已有实例在运行，退出本次启动");
                return;
            }
            Err(error) => {
                tracing::error!(%error, "创建单实例互斥体失败，继续启动");
                None
            }
        };

    let (store, outcome) = SettingsStore::load(&paths.settings_file);
    match outcome {
        LoadOutcome::Loaded => {}
        LoadOutcome::Missing => {
            if let Err(error) = store.save() {
                tracing::warn!(%error, "写入默认设置失败");
            } else {
                tracing::info!(path = %paths.settings_file.display(), "已创建设置文件");
            }
        }
        LoadOutcome::Invalid(reason) => {
            tracing::warn!(%reason, "设置文件无效，使用默认值");
        }
    }

    match std::env::current_exe() {
        Ok(exe) => {
            if let Err(error) = autostart::apply(store.settings().general.autostart, &exe) {
                tracing::error!(
                    %error,
                    autostart = store.settings().general.autostart,
                    "同步开机自启失败"
                );
            }
        }
        Err(error) => {
            tracing::error!(%error, "无法获取当前 exe 路径，跳过同步开机自启");
        }
    }
}
