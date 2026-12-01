//! 日志初始化、每日滚动与过期文件清理。

use std::fs;
use std::io;
use std::path::Path;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;

/// tracing-appender 每日滚动文件的前缀，文件名形如 `bubble-tool.log.2026-12-01`。
pub const LOG_PREFIX: &str = "bubble-tool.log";
/// 日志保留天数（含今天）。
pub const RETENTION_DAYS: i64 = 7;

/// 初始化日志：按天滚动写入 `logs_dir`，默认 info 级别，可用 `RUST_LOG` 覆盖。
///
/// 返回的 `WorkerGuard` 必须在进程存活期间持有，否则非阻塞写入器会丢日志。
pub fn init(logs_dir: &Path) -> Option<WorkerGuard> {
    fs::create_dir_all(logs_dir).ok()?;
    let appender = RollingFileAppender::new(Rotation::DAILY, logs_dir, LOG_PREFIX);
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_ansi(false)
        .try_init();
    Some(guard)
}

/// 删除超过保留天数的按天日志；目录不存在视为没有日志。
pub fn cleanup_old_logs(dir: &Path) -> io::Result<usize> {
    cleanup_old_logs_at(dir, RETENTION_DAYS, today_days())
}

fn cleanup_old_logs_at(dir: &Path, retain_days: i64, today: i64) -> io::Result<usize> {
    let retain_days = retain_days.max(1);
    let cutoff = today - (retain_days - 1);
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(day) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(parse_log_date)
        else {
            continue;
        };
        if day < cutoff {
            fs::remove_file(&path)?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// 从 `bubble-tool.log.YYYY-MM-DD` 解析出「1970-01-01 起的天数」，其他文件名返回 `None`。
fn parse_log_date(name: &str) -> Option<i64> {
    let date = name.strip_prefix(LOG_PREFIX)?.strip_prefix('.')?;
    let mut parts = date.split('-');
    let year = parts.next()?.parse::<i64>().ok()?;
    let month = parts.next()?.parse::<u32>().ok()?;
    let day = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days_from_civil(year, month, day))
}

/// 本地日期（UTC+8 等时区下与日志文件名一致），以「1970-01-01 起的天数」表示。
fn today_days() -> i64 {
    let local = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    days_from_civil(local.wYear as i64, local.wMonth as u32, local.wDay as u32)
}

/// Howard Hinnant 的 `days_from_civil`，纯整数运算，无时区/浮点误差。
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::fs;

    #[test]
    fn days_from_civil_matches_known_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10957);
        assert_eq!(days_from_civil(2024, 2, 29), 19782);
        assert_eq!(days_from_civil(2026, 12, 1), 20788);
    }

    #[test]
    fn parse_log_date_only_accepts_daily_log_names() {
        assert_eq!(parse_log_date("bubble-tool.log.2026-12-01"), Some(20788));
        assert_eq!(parse_log_date("bubble-tool.log"), None);
        assert_eq!(parse_log_date("bubble-tool.log.2026-12-01.gz"), None);
        assert_eq!(parse_log_date("other.log.2026-12-01"), None);
        assert_eq!(parse_log_date("bubble-tool.log.not-a-date"), None);
        assert_eq!(parse_log_date("bubble-tool.log.2026-13-01"), None);
    }

    #[test]
    fn cleanup_keeps_last_seven_days_and_removes_older_files() {
        let dir = TempDir::new("log-cleanup");
        for name in [
            "bubble-tool.log.2026-12-01",
            "bubble-tool.log.2026-11-30",
            "bubble-tool.log.2026-11-25",
            "bubble-tool.log.2026-11-24",
            "bubble-tool.log.2026-01-01",
            "bubble-tool.log.2025-12-31",
            "other.txt",
            "bubble-tool.log.2026-11-24.gz",
        ] {
            fs::write(dir.path().join(name), b"log").expect("写入日志样本");
        }
        fs::create_dir(dir.path().join("bubble-tool.log.2026-01-02")).expect("创建同名目录");

        let removed =
            cleanup_old_logs_at(dir.path(), 7, days_from_civil(2026, 12, 1)).expect("清理日志");
        assert_eq!(removed, 3, "只删除严格早于保留窗口的日志");
        for kept in [
            "bubble-tool.log.2026-12-01",
            "bubble-tool.log.2026-11-30",
            "bubble-tool.log.2026-11-25",
            "other.txt",
            "bubble-tool.log.2026-11-24.gz",
            "bubble-tool.log.2026-01-02",
        ] {
            assert!(dir.path().join(kept).exists(), "{kept} 应保留");
        }
        for removed_name in [
            "bubble-tool.log.2026-11-24",
            "bubble-tool.log.2026-01-01",
            "bubble-tool.log.2025-12-31",
        ] {
            assert!(
                !dir.path().join(removed_name).exists(),
                "{removed_name} 应删除"
            );
        }
    }

    #[test]
    fn cleanup_tolerates_missing_directory() {
        let dir = TempDir::new("log-missing-dir");
        let missing = dir.path().join("logs");
        assert_eq!(
            cleanup_old_logs_at(&missing, 7, days_from_civil(2026, 12, 1))
                .expect("缺失目录视为无日志"),
            0
        );
        assert!(!missing.exists());
    }
}
