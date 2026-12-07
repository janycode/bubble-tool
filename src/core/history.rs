//! 通知历史：最近 200 条记录的 JSONL 持久化、环形裁剪与损坏修复
//! （plan.md §2.5、§5.6）。
//!
//! 记录规则：
//! - 气泡真正上屏（直显或队列放行）记为 [`Delivery::Bubble`]；
//! - 冷却抑制记为 [`Delivery::Suppressed`] + [`SuppressReason::Cooldown`]；
//! - 免打扰抑制记为 suppressed + [`SuppressReason::ManualPause`]/[`SuppressReason::Schedule`]/
//!   [`SuppressReason::LockScreen`]/[`SuppressReason::Fullscreen`]；
//! - 队列溢出淘汰/丢弃记为 suppressed + [`SuppressReason::Overflow`]；
//! - 同源合并（[`Outcome::Merged`]）不重复记一条送达；
//! - `droppable` 通知（未来的按键提示等）不入历史。
//!
//! 时间由调用方注入 Unix 秒，测试不依赖真实时钟。

use std::collections::VecDeque;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use crate::core::config::atomic_write;
use crate::core::dnd::DndReason;
use crate::core::notify::channel::Delivery as SystemDelivery;
use crate::core::notify::policy::Outcome;
use crate::core::notify::{Notification, Severity};

/// 历史环形上限（plan.md §2.5）。
pub const HISTORY_LIMIT: usize = 200;

/// 通知的送达通道或抑制状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    /// 气泡通道送达。
    Bubble,
    /// 系统通知通道送达。
    System,
    /// 未送达：策略抑制。
    Suppressed,
}

/// 抑制原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SuppressReason {
    /// 同一去重键仍在冷却期。
    Cooldown,
    /// 等待队列溢出被丢弃或淘汰。
    Overflow,
    /// 手动暂停期间静默。
    #[serde(rename = "manual_pause")]
    ManualPause,
    /// 计划免打扰时段内静默。
    #[serde(rename = "schedule")]
    Schedule,
    /// 锁屏期间静默。
    #[serde(rename = "lock_screen")]
    LockScreen,
    /// 全屏程序运行期间静默（紧急改走系统通道，不算抑制）。
    #[serde(rename = "fullscreen")]
    Fullscreen,
    /// 系统通知通道（Toast 与托盘 balloon）均发送失败。
    #[serde(rename = "system_failed")]
    SystemFailed,
    /// 该提醒项被单独静音（提醒免打扰）。
    #[serde(rename = "reminder_muted")]
    ReminderMuted,
}

impl SuppressReason {
    /// 界面文案 key。
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Cooldown => "history.reason.cooldown",
            Self::Overflow => "history.reason.overflow",
            Self::ManualPause => "history.reason.manual_pause",
            Self::Schedule => "history.reason.schedule",
            Self::LockScreen => "history.reason.lock_screen",
            Self::Fullscreen => "history.reason.fullscreen",
            Self::SystemFailed => "history.reason.system_failed",
            Self::ReminderMuted => "history.reason.reminder_muted",
        }
    }
}

impl Delivery {
    /// 界面文案 key。
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Bubble => "history.channel.bubble",
            Self::System => "history.channel.system",
            Self::Suppressed => "history.channel.suppressed",
        }
    }
}

/// 一条历史记录，对应 `history.jsonl` 的一行。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Unix 秒；显示时转本地时间。
    pub timestamp: i64,
    pub source: String,
    pub severity: Severity,
    pub title: String,
    pub body: String,
    pub delivery: Delivery,
    /// 仅抑制记录带原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<SuppressReason>,
}

impl HistoryEntry {
    /// 气泡通道送达。
    pub fn bubble(notification: &Notification, timestamp: i64) -> Self {
        Self::delivered(notification, Delivery::Bubble, timestamp)
    }

    /// 系统通知通道送达。
    pub fn system(notification: &Notification, timestamp: i64) -> Self {
        Self::delivered(notification, Delivery::System, timestamp)
    }

    fn delivered(notification: &Notification, delivery: Delivery, timestamp: i64) -> Self {
        Self {
            timestamp,
            source: notification.source.clone(),
            severity: notification.severity,
            title: notification.title.clone(),
            body: notification.body.clone(),
            delivery,
            reason: None,
        }
    }

    /// 未送达：记录抑制原因。
    pub fn suppressed(notification: &Notification, reason: SuppressReason, timestamp: i64) -> Self {
        Self {
            reason: Some(reason),
            ..Self::delivered(notification, Delivery::Suppressed, timestamp)
        }
    }

    /// 是否为抑制记录。
    pub fn is_suppressed(&self) -> bool {
        self.delivery == Delivery::Suppressed
    }
}

/// 把一次 [`Policy::submit`](crate::core::notify::policy::Policy::submit)
/// 的结果映射为要写入历史的记录。
///
/// - 直显 → 一条气泡送达；
/// - 冷却抑制 → 一条 suppressed（cooldown）；
/// - 系统通知全部失败 → 一条 suppressed（system_failed）；
/// - 入队本身不记录，队列放行时再记送达；
/// - 为腾位被淘汰的旧通知 → 一条 suppressed（overflow）；
/// - 溢出丢弃 → 一条 suppressed（overflow）；
/// - 合并与 droppable 通知 → 不记录。
pub fn entries_for_outcome(
    outcome: &Outcome,
    received: &Notification,
    timestamp: i64,
) -> Vec<HistoryEntry> {
    if received.droppable {
        return Vec::new();
    }
    match outcome {
        Outcome::Shown => vec![HistoryEntry::bubble(received, timestamp)],
        Outcome::SystemDelivered(SystemDelivery::Toast | SystemDelivery::Balloon) => {
            vec![HistoryEntry::system(received, timestamp)]
        }
        Outcome::SystemDelivered(SystemDelivery::Failed) => vec![HistoryEntry::suppressed(
            received,
            SuppressReason::SystemFailed,
            timestamp,
        )],
        Outcome::Merged => Vec::new(),
        Outcome::CooldownSuppressed => vec![HistoryEntry::suppressed(
            received,
            SuppressReason::Cooldown,
            timestamp,
        )],
        Outcome::MutedReminder => vec![HistoryEntry::suppressed(
            received,
            SuppressReason::ReminderMuted,
            timestamp,
        )],
        Outcome::SuppressedDnd { reason } => vec![HistoryEntry::suppressed(
            received,
            match reason {
                DndReason::ManualPause => SuppressReason::ManualPause,
                DndReason::Schedule => SuppressReason::Schedule,
                DndReason::LockScreen => SuppressReason::LockScreen,
                DndReason::Fullscreen => SuppressReason::Fullscreen,
            },
            timestamp,
        )],
        Outcome::Queued { evicted: None } => Vec::new(),
        Outcome::Queued {
            evicted: Some(evicted),
        } => {
            if evicted.droppable {
                Vec::new()
            } else {
                vec![HistoryEntry::suppressed(
                    evicted,
                    SuppressReason::Overflow,
                    timestamp,
                )]
            }
        }
        Outcome::DroppedOverflow => vec![HistoryEntry::suppressed(
            received,
            SuppressReason::Overflow,
            timestamp,
        )],
    }
}

/// 历史文件读取结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryLoadOutcome {
    /// 文件正常或不存在，历史从既有内容继续。
    Loaded,
    /// 首次运行，尚无历史文件。
    Missing,
    /// 有坏行被跳过，文件已按有效记录重建；`skipped` 为坏行数。
    Repaired { skipped: usize },
    /// 文件存在但读不出来；内存历史从空开始，原文件未改动。
    Unreadable(String),
}

/// 历史仓库：内存环形队列 + `history.jsonl`。
#[derive(Debug)]
pub struct HistoryStore {
    path: PathBuf,
    /// 旧 → 新，追加顺序。
    entries: VecDeque<HistoryEntry>,
    outcome: HistoryLoadOutcome,
}

impl HistoryStore {
    /// 读取历史：跳过坏行并自动重建；文件缺失时从空开始。
    pub fn load(path: &Path) -> (Self, HistoryLoadOutcome) {
        let empty = |outcome: HistoryLoadOutcome| {
            let store = Self {
                path: path.to_path_buf(),
                entries: VecDeque::new(),
                outcome: outcome.clone(),
            };
            (store, outcome)
        };
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return empty(HistoryLoadOutcome::Missing)
            }
            Err(error) => {
                warn!(%error, path = %path.display(), "读取通知历史失败，从空历史开始");
                return empty(HistoryLoadOutcome::Unreadable(error.to_string()));
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        let mut entries = VecDeque::new();
        let mut skipped = 0;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match serde_json::from_str::<HistoryEntry>(line) {
                Ok(entry) => entries.push_back(entry),
                Err(error) => {
                    skipped += 1;
                    debug!(%error, "跳过损坏的历史行");
                }
            }
        }
        let trimmed = entries.len() > HISTORY_LIMIT;
        while entries.len() > HISTORY_LIMIT {
            entries.pop_front();
        }

        let mut store = Self {
            path: path.to_path_buf(),
            entries,
            outcome: HistoryLoadOutcome::Loaded,
        };
        let outcome = if skipped > 0 {
            // 有坏行：按有效记录重建，避免每次启动都重复报警。
            if let Err(error) = store.rewrite() {
                warn!(%error, path = %path.display(), "重建通知历史失败");
            }
            HistoryLoadOutcome::Repaired { skipped }
        } else {
            if trimmed {
                if let Err(error) = store.rewrite() {
                    warn!(%error, path = %path.display(), "裁剪超限通知历史失败");
                }
            }
            HistoryLoadOutcome::Loaded
        };
        store.outcome = outcome.clone();
        (store, outcome)
    }

    /// 加载时的修复结果，界面据此提示「文件损坏已重建」。
    pub fn outcome(&self) -> &HistoryLoadOutcome {
        &self.outcome
    }

    /// 记录一条历史；未超过上限时追加，超限时原子重写最近 200 条。
    pub fn record(&mut self, entry: HistoryEntry) -> io::Result<()> {
        let mut next = self.entries.clone();
        next.push_back(entry);
        if next.len() > HISTORY_LIMIT {
            while next.len() > HISTORY_LIMIT {
                next.pop_front();
            }
            self.write_entries(&next)?;
        } else {
            let line = serde_json::to_vec(next.back().expect("刚插入一条"))?;
            if let Err(error) = self.append_line(&line) {
                // 追加可能留下半行；用当前内存重写一遍自愈，再上报错误。
                let _ = self.write_entries(&self.entries);
                return Err(error);
            }
        }
        self.entries = next;
        Ok(())
    }

    /// 清空历史：原子写空文件并重置加载提示。
    pub fn clear(&mut self) -> io::Result<()> {
        self.write_entries(&VecDeque::new())?;
        self.entries.clear();
        self.outcome = HistoryLoadOutcome::Loaded;
        Ok(())
    }

    /// 记录条数（≤ [`HISTORY_LIMIT`]）。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 按级别筛选，返回新 → 旧顺序的记录引用。
    pub fn filtered(&self, severity: Option<Severity>) -> Vec<&HistoryEntry> {
        self.entries
            .iter()
            .rev()
            .filter(|entry| severity.is_none_or(|wanted| entry.severity == wanted))
            .collect()
    }

    fn append_line(&self, line: &[u8]) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(line)?;
        file.write_all(b"\n")?;
        file.sync_data()
    }

    fn rewrite(&self) -> io::Result<()> {
        self.write_entries(&self.entries)
    }

    /// 原子重写整个文件；每行一个 JSON 对象，末尾保留换行。
    fn write_entries(&self, entries: &VecDeque<HistoryEntry>) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut body = Vec::new();
        for entry in entries {
            serde_json::to_writer(&mut body, entry).map_err(io::Error::other)?;
            body.push(b'\n');
        }
        atomic_write(&self.path, &body)
    }
}

/// 进程内最近通知环：预览面板摘要卡展开时直接读取，不读磁盘。
///
/// 与 [`HistoryStore`] 一样按送达顺序保存最近 [`HISTORY_LIMIT`] 条记录，
/// 但只驻留内存，供每秒重绘的预览面板按来源取最近几条。
#[derive(Debug, Default)]
pub struct RecentStore {
    entries: Mutex<VecDeque<HistoryEntry>>,
}

impl RecentStore {
    /// 追加一条记录；超过上限时淘汰最旧的。
    pub fn record(&self, entry: HistoryEntry) {
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        entries.push_back(entry);
        while entries.len() > HISTORY_LIMIT {
            entries.pop_front();
        }
    }

    /// 按来源取最近 `limit` 条，返回新 → 旧。
    pub fn recent_for(&self, source: &str, limit: usize) -> Vec<HistoryEntry> {
        let Ok(entries) = self.entries.lock() else {
            return Vec::new();
        };
        entries
            .iter()
            .rev()
            .filter(|entry| entry.source == source)
            .take(limit)
            .cloned()
            .collect()
    }
}

/// 进程级最近通知环：通知送达时写入，预览面板读取。
pub fn shared_recent() -> &'static RecentStore {
    static STORE: OnceLock<RecentStore> = OnceLock::new();
    STORE.get_or_init(RecentStore::default)
}

/// 当前 Unix 秒，作为记录时间的默认来源。
pub fn now_unix_seconds() -> i64 {
    unix_seconds(SystemTime::now())
}

/// 把 `SystemTime` 转成 Unix 秒；1970 年之前返回负数。
pub fn unix_seconds(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_secs() as i64,
        Err(error) => -(error.duration().as_secs() as i64),
    }
}

/// Unix 秒 → 本地时间 `YYYY-MM-DD HH:MM:SS`；转换失败时退回原始秒数。
pub fn format_timestamp(unix: i64) -> String {
    match local_system_time(unix) {
        Some(time) => format_datetime(&time),
        None => unix.to_string(),
    }
}

/// Unix 秒 → 本地时间 `YYYY-MM-DD HH:MM`（分钟精度，供待办等界面复用）。
pub fn format_timestamp_minutes(unix: i64) -> String {
    match local_system_time(unix) {
        Some(time) => format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute
        ),
        None => unix.to_string(),
    }
}

/// Unix 秒 → 本地日期时间分量 `(年, 月, 日, 时, 分)`。
///
/// 供待办等需要编辑本地日期时间的模块复用；转换失败返回 `None`。
pub fn local_datetime_components(unix: i64) -> Option<(u16, u16, u16, u16, u16)> {
    let time = local_system_time(unix)?;
    Some((time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute))
}

/// 纯格式化：补零到 `YYYY-MM-DD HH:MM:SS`，便于单元测试。
pub fn format_datetime(time: &windows::Win32::Foundation::SYSTEMTIME) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
    )
}

/// Unix 秒 → 本地 `SYSTEMTIME`（经 UTC + 当前时区，含夏令时）。
fn local_system_time(unix: i64) -> Option<windows::Win32::Foundation::SYSTEMTIME> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

    /// 1601-01-01 到 1970-01-01 的秒数。
    const FILETIME_UNIX_EPOCH_SECS: i64 = 11_644_473_600;
    let seconds = unix.checked_add(FILETIME_UNIX_EPOCH_SECS)?;
    if seconds < 0 {
        return None;
    }
    let ticks = (seconds as u64).checked_mul(10_000_000)?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        FileTimeToSystemTime(&file_time, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(local)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::time::Duration;

    use crate::core::notify::policy::Outcome;
    use crate::core::notify::{Notification, Severity};
    use crate::test_support::TempDir;

    fn notification(severity: Severity, source: &str, title: &str) -> Notification {
        Notification::new(severity, title, "正文").with_source(source)
    }

    fn entry(timestamp: i64, severity: Severity, source: &str, title: &str) -> HistoryEntry {
        HistoryEntry::bubble(&notification(severity, source, title), timestamp)
    }

    fn write_lines(path: &Path, lines: &[String]) {
        let mut body = lines.join("\n");
        if !lines.is_empty() {
            body.push('\n');
        }
        fs::write(path, body).expect("写入历史文件");
    }

    fn json_line(entry: &HistoryEntry) -> String {
        serde_json::to_string(entry).expect("序列化历史记录")
    }

    #[test]
    fn unix_seconds_supports_pre_epoch_times() {
        let after = UNIX_EPOCH + Duration::from_secs(1_767_000_000);
        assert_eq!(unix_seconds(after), 1_767_000_000);
        let before = UNIX_EPOCH - Duration::from_secs(5);
        assert_eq!(unix_seconds(before), -5);
    }

    #[test]
    fn datetime_format_is_padded() {
        let time = windows::Win32::Foundation::SYSTEMTIME {
            wYear: 2026,
            wMonth: 3,
            wDay: 7,
            wHour: 9,
            wMinute: 5,
            wSecond: 2,
            ..Default::default()
        };
        assert_eq!(format_datetime(&time), "2026-03-07 09:05:02");
    }

    #[test]
    fn timestamp_formatting_produces_local_datetime() {
        let text = format_timestamp(1_767_000_000);
        assert_eq!(text.len(), 19, "应格式化为 YYYY-MM-DD HH:MM:SS：{text}");
        assert_eq!(&text[4..5], "-");
        assert_eq!(&text[10..11], " ");
        assert_eq!(&text[13..14], ":");
    }

    #[test]
    fn minute_precision_timestamp_matches_the_seconds_version() {
        let unix = 1_767_000_000;
        let seconds = format_timestamp(unix);
        let minutes = format_timestamp_minutes(unix);
        assert_eq!(minutes.len(), 16, "应格式化为 YYYY-MM-DD HH:MM：{minutes}");
        assert_eq!(&seconds[..16], minutes);
        assert_eq!(
            local_datetime_components(unix),
            Some((
                seconds[0..4].parse().expect("年"),
                seconds[5..7].parse().expect("月"),
                seconds[8..10].parse().expect("日"),
                seconds[11..13].parse().expect("时"),
                seconds[14..16].parse().expect("分"),
            ))
        );
    }

    #[test]
    fn history_entries_roundtrip_through_jsonl() {
        let dir = TempDir::new("history-roundtrip");
        let path = dir.path().join("history.jsonl");
        let (mut store, outcome) = HistoryStore::load(&path);
        assert_eq!(outcome, HistoryLoadOutcome::Missing);

        let delivered = entry(1_767_000_000, Severity::Warning, "perf", "CPU 过高");
        let suppressed = HistoryEntry::suppressed(
            &notification(Severity::Reminder, "demo", "冷却演示"),
            SuppressReason::Cooldown,
            1_767_000_001,
        );
        store.record(delivered.clone()).expect("记录送达");
        store.record(suppressed.clone()).expect("记录抑制");

        let (reloaded, outcome) = HistoryStore::load(&path);
        assert_eq!(outcome, HistoryLoadOutcome::Loaded);
        assert_eq!(reloaded.len(), 2);
        assert_eq!(reloaded.filtered(None), vec![&suppressed, &delivered]);

        let raw = fs::read_to_string(&path).expect("读取历史文件");
        assert_eq!(raw.lines().count(), 2, "每行一条记录");
        assert!(raw.contains(r#""delivery":"bubble""#), "{raw}");
        assert!(raw.contains(r#""reason":"cooldown""#), "{raw}");
        assert!(raw.contains(r#""severity":"warning""#), "{raw}");
    }

    #[test]
    fn ring_buffer_keeps_the_latest_two_hundred_entries() {
        let dir = TempDir::new("history-ring");
        let path = dir.path().join("history.jsonl");
        let (mut store, _) = HistoryStore::load(&path);
        for index in 0..=HISTORY_LIMIT {
            store
                .record(entry(
                    index as i64,
                    Severity::Reminder,
                    "ring",
                    &format!("第 {index} 条"),
                ))
                .expect("记录历史");
        }
        assert_eq!(store.len(), HISTORY_LIMIT);
        let newest_first = store.filtered(None);
        assert_eq!(newest_first[0].timestamp, HISTORY_LIMIT as i64);
        assert_eq!(
            newest_first[HISTORY_LIMIT - 1].timestamp,
            1,
            "最旧的 0 号被裁掉"
        );

        let (reloaded, outcome) = HistoryStore::load(&path);
        assert_eq!(outcome, HistoryLoadOutcome::Loaded);
        assert_eq!(reloaded.len(), HISTORY_LIMIT);
        assert_eq!(
            fs::read_to_string(&path)
                .expect("读取历史文件")
                .lines()
                .count(),
            HISTORY_LIMIT,
            "超限后整文件重写为 200 行"
        );
        assert_eq!(
            reloaded.filtered(None).first().map(|entry| entry.timestamp),
            Some(HISTORY_LIMIT as i64)
        );
    }

    #[test]
    fn load_skips_bad_lines_and_rebuilds_the_file() {
        let dir = TempDir::new("history-corrupt");
        let path = dir.path().join("history.jsonl");
        let valid = entry(10, Severity::Reminder, "perf", "有效");
        write_lines(
            &path,
            &[
                json_line(&valid),
                "{ 这不是 JSON".to_owned(),
                "".to_owned(),
                json_line(&entry(20, Severity::Warning, "battery", "第二")),
                r#"{"timestamp":"错误的字段类型"}"#.to_owned(),
            ],
        );

        let (store, outcome) = HistoryStore::load(&path);
        assert_eq!(outcome, HistoryLoadOutcome::Repaired { skipped: 2 });
        assert_eq!(
            store.outcome(),
            &HistoryLoadOutcome::Repaired { skipped: 2 }
        );
        assert_eq!(store.len(), 2, "坏行被跳过，有效行保留");

        let raw = fs::read_to_string(&path).expect("读取重建后的文件");
        assert_eq!(raw.lines().count(), 2, "重建后只剩有效行");
        assert!(!raw.contains("这不是 JSON"));

        let (reloaded, outcome) = HistoryStore::load(&path);
        assert_eq!(
            outcome,
            HistoryLoadOutcome::Loaded,
            "重建后再次加载无需修复"
        );
        assert_eq!(reloaded.len(), 2);
    }

    #[test]
    fn load_trims_an_overflowing_file_to_the_ring_limit() {
        let dir = TempDir::new("history-trim");
        let path = dir.path().join("history.jsonl");
        let lines: Vec<String> = (1..=HISTORY_LIMIT as i64 + 5)
            .map(|index| json_line(&entry(index, Severity::Reminder, "trim", "溢出")))
            .collect();
        write_lines(&path, &lines);

        let (store, outcome) = HistoryStore::load(&path);
        assert_eq!(outcome, HistoryLoadOutcome::Loaded);
        assert_eq!(store.len(), HISTORY_LIMIT);
        assert_eq!(
            store.filtered(None).last().map(|entry| entry.timestamp),
            Some(6),
            "保留最近 200 条"
        );
        assert_eq!(
            fs::read_to_string(&path)
                .expect("读取裁剪后的文件")
                .lines()
                .count(),
            HISTORY_LIMIT
        );
    }

    #[test]
    fn missing_history_file_is_an_empty_store() {
        let dir = TempDir::new("history-missing");
        let path = dir.path().join("history.jsonl");
        let (store, outcome) = HistoryStore::load(&path);
        assert_eq!(outcome, HistoryLoadOutcome::Missing);
        assert!(store.is_empty());
        assert!(store.filtered(None).is_empty());
        assert!(!path.exists(), "加载不写盘");
    }

    #[test]
    fn clear_empties_memory_and_file() {
        let dir = TempDir::new("history-clear");
        let path = dir.path().join("history.jsonl");
        let (mut store, _) = HistoryStore::load(&path);
        store
            .record(entry(1, Severity::Reminder, "perf", "待清空"))
            .expect("记录历史");
        store.clear().expect("清空历史");
        assert!(store.is_empty());
        assert_eq!(store.outcome(), &HistoryLoadOutcome::Loaded);
        assert_eq!(fs::read(&path).expect("读取清空后的文件"), b"");
        let (reloaded, outcome) = HistoryStore::load(&path);
        assert_eq!(outcome, HistoryLoadOutcome::Loaded);
        assert!(reloaded.is_empty());
    }

    #[test]
    fn filter_returns_newest_first_and_matches_severity() {
        let dir = TempDir::new("history-filter");
        let path = dir.path().join("history.jsonl");
        let (mut store, _) = HistoryStore::load(&path);
        store
            .record(entry(1, Severity::Reminder, "a", "提醒"))
            .expect("记录");
        store
            .record(entry(2, Severity::Urgent, "b", "紧急"))
            .expect("记录");
        store
            .record(entry(3, Severity::Reminder, "c", "提醒二"))
            .expect("记录");

        let reminders = store.filtered(Some(Severity::Reminder));
        assert_eq!(reminders.len(), 2);
        assert_eq!(
            reminders
                .iter()
                .map(|entry| entry.title.as_str())
                .collect::<Vec<_>>(),
            ["提醒二", "提醒"],
            "筛选结果保持新 → 旧"
        );
        assert_eq!(store.filtered(Some(Severity::Urgent)).len(), 1);
        assert!(store.filtered(Some(Severity::Warning)).is_empty());
        assert_eq!(store.filtered(None).len(), 3);
    }

    #[test]
    fn outcome_mapping_records_delivery_and_cooldown_suppression() {
        let received = notification(Severity::Reminder, "perf", "CPU 过高");

        let shown = entries_for_outcome(&Outcome::Shown, &received, 100);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0], HistoryEntry::bubble(&received, 100));

        assert!(entries_for_outcome(&Outcome::Merged, &received, 100).is_empty());

        let suppressed = entries_for_outcome(&Outcome::CooldownSuppressed, &received, 100);
        assert_eq!(suppressed.len(), 1);
        assert_eq!(suppressed[0].delivery, Delivery::Suppressed);
        assert_eq!(suppressed[0].reason, Some(SuppressReason::Cooldown));
        assert_eq!(suppressed[0].source, "perf");

        assert!(
            entries_for_outcome(&Outcome::Queued { evicted: None }, &received, 100).is_empty(),
            "入队本身还不算送达"
        );
    }

    #[test]
    fn outcome_mapping_records_reminder_mute_as_suppressed() {
        let received = notification(Severity::Warning, "todo", "待办到期");
        let entries = entries_for_outcome(&Outcome::MutedReminder, &received, 100);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].delivery, Delivery::Suppressed);
        assert_eq!(entries[0].reason, Some(SuppressReason::ReminderMuted));
        assert_eq!(entries[0].title, "待办到期");

        // 可丢弃通知（按键提示）即使被静音也不入历史。
        let key_hint = notification(Severity::Reminder, "keyhint", "复制成功").with_droppable(true);
        assert!(entries_for_outcome(&Outcome::MutedReminder, &key_hint, 100).is_empty());
    }

    #[test]
    fn outcome_mapping_records_overflow_eviction_and_drop() {
        let received = notification(Severity::Reminder, "new", "新提醒");
        let evicted = notification(Severity::Warning, "old", "旧警告");
        let entries = entries_for_outcome(
            &Outcome::Queued {
                evicted: Some(evicted.clone()),
            },
            &received,
            100,
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "旧警告");
        assert_eq!(entries[0].delivery, Delivery::Suppressed);
        assert_eq!(entries[0].reason, Some(SuppressReason::Overflow));

        let dropped = entries_for_outcome(&Outcome::DroppedOverflow, &received, 100);
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped[0].title, "新提醒");
        assert_eq!(dropped[0].reason, Some(SuppressReason::Overflow));
    }

    #[test]
    fn outcome_mapping_records_dnd_suppression_with_reason() {
        let received = notification(Severity::Reminder, "perf", "CPU 过高");

        let manual = entries_for_outcome(
            &Outcome::SuppressedDnd {
                reason: DndReason::ManualPause,
            },
            &received,
            100,
        );
        assert_eq!(manual.len(), 1, "手动暂停也照记历史");
        assert_eq!(manual[0].delivery, Delivery::Suppressed);
        assert_eq!(manual[0].reason, Some(SuppressReason::ManualPause));

        let scheduled = entries_for_outcome(
            &Outcome::SuppressedDnd {
                reason: DndReason::Schedule,
            },
            &received,
            100,
        );
        assert_eq!(scheduled.len(), 1);
        assert_eq!(scheduled[0].reason, Some(SuppressReason::Schedule));
    }

    #[test]
    fn outcome_mapping_records_lock_screen_and_fullscreen_suppression() {
        let received = notification(Severity::Reminder, "perf", "CPU 过高");

        let locked = entries_for_outcome(
            &Outcome::SuppressedDnd {
                reason: DndReason::LockScreen,
            },
            &received,
            100,
        );
        assert_eq!(locked.len(), 1);
        assert_eq!(locked[0].delivery, Delivery::Suppressed);
        assert_eq!(locked[0].reason, Some(SuppressReason::LockScreen));

        let fullscreen = entries_for_outcome(
            &Outcome::SuppressedDnd {
                reason: DndReason::Fullscreen,
            },
            &received,
            100,
        );
        assert_eq!(fullscreen.len(), 1);
        assert_eq!(fullscreen[0].reason, Some(SuppressReason::Fullscreen));
    }

    #[test]
    fn new_suppression_reasons_use_stable_serde_names() {
        for (reason, name) in [
            (SuppressReason::LockScreen, "lock_screen"),
            (SuppressReason::Fullscreen, "fullscreen"),
        ] {
            assert_eq!(
                serde_json::to_value(reason).expect("序列化抑制原因"),
                serde_json::Value::String(name.to_owned()),
                "{reason:?}"
            );
            assert_eq!(
                serde_json::from_value::<SuppressReason>(serde_json::Value::String(
                    name.to_owned()
                ))
                .expect("反序列化抑制原因"),
                reason
            );
        }
    }

    #[test]
    fn droppable_notifications_never_enter_history() {
        let key_hint = Notification::urgent("按键提示", "正文")
            .with_source("key-hint")
            .with_droppable(true);
        let evicted_droppable = Notification::reminder("按键提示", "正文")
            .with_source("key-hint")
            .with_droppable(true);

        assert!(entries_for_outcome(&Outcome::Shown, &key_hint, 1).is_empty());
        assert!(entries_for_outcome(&Outcome::CooldownSuppressed, &key_hint, 1).is_empty());
        assert!(entries_for_outcome(&Outcome::DroppedOverflow, &key_hint, 1).is_empty());
        assert!(entries_for_outcome(
            &Outcome::Queued {
                evicted: Some(evicted_droppable),
            },
            &notification(Severity::Reminder, "new", "新"),
            1,
        )
        .is_empty());
    }

    #[test]
    fn delivery_and_reason_keys_are_unique_and_stable() {
        let keys: HashSet<&str> = [
            Delivery::Bubble.label_key(),
            Delivery::System.label_key(),
            Delivery::Suppressed.label_key(),
            SuppressReason::Cooldown.label_key(),
            SuppressReason::Overflow.label_key(),
            SuppressReason::ManualPause.label_key(),
            SuppressReason::Schedule.label_key(),
            SuppressReason::LockScreen.label_key(),
            SuppressReason::Fullscreen.label_key(),
            SuppressReason::SystemFailed.label_key(),
            SuppressReason::ReminderMuted.label_key(),
        ]
        .into_iter()
        .collect();
        assert_eq!(keys.len(), 11);
        assert!(Delivery::Suppressed.label_key().starts_with("history."));
    }

    #[test]
    fn failed_system_delivery_is_recorded_as_suppressed() {
        let notification = notification(Severity::Reminder, "system", "正文");
        let entries = entries_for_outcome(
            &Outcome::SystemDelivered(SystemDelivery::Failed),
            &notification,
            7,
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].delivery, Delivery::Suppressed);
        assert_eq!(entries[0].reason, Some(SuppressReason::SystemFailed));
    }

    #[test]
    fn recent_store_returns_newest_per_source_and_caps_entries() {
        let recent = RecentStore::default();
        for index in 0..(HISTORY_LIMIT + 5) {
            recent.record(entry(index as i64, Severity::Reminder, "perf", "旧"));
        }
        recent.record(entry(9, Severity::Warning, "weather", "天气"));
        recent.record(entry(10, Severity::Urgent, "perf", "最新"));

        let perf = recent.recent_for("perf", 5);
        assert_eq!(perf.len(), 5, "最多取 limit 条");
        assert_eq!(perf[0].title, "最新", "新 → 旧");
        assert_eq!(recent.recent_for("weather", 5).len(), 1);
        assert!(recent.recent_for("missing", 5).is_empty());
    }
}
