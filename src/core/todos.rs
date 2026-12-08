//! 本地待办：`todos.json` 持久化、完成状态与到期提醒（plan.md §2.9、§5.10、§6）。
//!
//! 纯逻辑：到期判定由调用方注入 Unix 秒，便于测试到期边界、停机错过与
//! 「只提醒一次」；文件写入复用 [`atomic_write`](crate::core::config::atomic_write)。

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::core::config::atomic_write;
use crate::core::history;

/// 待办文件结构版本。
pub const TODO_SCHEMA_VERSION: u32 = 1;

/// 到期提醒气泡的通知源 id（plan.md §2.9）。
pub const TODO_SOURCE: &str = "todo";

/// 到期提醒的冷却去重键：按待办 id 唯一，避免不同待办共用同一冷却。
pub fn reminder_dedup_key(id: u64) -> String {
    format!("todo.remind.{id}")
}

/// 从到期提醒去重键解析待办 id；不是本会话键时返回 `None`。
pub fn id_from_reminder_dedup_key(key: &str) -> Option<u64> {
    key.strip_prefix("todo.remind.")?.parse().ok()
}

/// 待办通知类型：提醒 / 警告 / 紧急 / 强烈（鬼畜）。
///
/// 「强烈」= 紧急级别 + 强制爆发，不受全局鬼畜开关限制。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TodoAlert {
    #[default]
    Reminder,
    Warning,
    Urgent,
    Intense,
}

impl TodoAlert {
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Reminder => "settings.todos.alert.reminder",
            Self::Warning => "settings.todos.alert.warning",
            Self::Urgent => "settings.todos.alert.urgent",
            Self::Intense => "settings.todos.alert.intense",
        }
    }
}

/// 一条本地待办。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Todo {
    /// 持久化内唯一 id；到期提醒的去重键按它生成。
    pub id: u64,
    pub title: String,
    /// 到期时间（Unix 秒）。
    pub due: i64,
    /// 已完成：不再提醒；到期提醒认领后自动置真。
    pub done: bool,
    /// 已提醒过：保证每条待办只提醒一次；认领时与 `done` 同置，保留以兼容旧数据。
    pub reminded: bool,
    /// 到期提醒的通知类型，默认「提醒」。
    pub alert: TodoAlert,
}

impl Todo {
    /// 是否应在 `now` 触发到期提醒（未完成、未提醒、已到点）。
    pub fn is_due(&self, now: i64) -> bool {
        !self.done && !self.reminded && self.due <= now
    }
}

/// `todos.json` 的顶层结构；缺字段时按默认值读取，便于手工编辑与向后兼容。
#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
struct TodoFile {
    schema_version: u32,
    next_id: u64,
    items: Vec<Todo>,
}

impl Default for TodoFile {
    fn default() -> Self {
        Self {
            schema_version: TODO_SCHEMA_VERSION,
            next_id: 1,
            items: Vec::new(),
        }
    }
}

/// 待办文件读取结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TodoLoadOutcome {
    Loaded,
    /// 首次运行，尚无待办文件。
    Missing,
    /// 文件不是合法 JSON，已用空清单重建；`reason` 记录解析错误。
    Rebuilt {
        reason: String,
    },
    /// 文件存在但读不出来；内存从空清单开始，原文件未改动。
    Unreadable(String),
}

/// 待办仓库：内存清单 + `todos.json`，所有修改立即原子落盘。
#[derive(Debug)]
pub struct TodoStore {
    path: PathBuf,
    next_id: u64,
    todos: Vec<Todo>,
    outcome: TodoLoadOutcome,
}

impl TodoStore {
    /// 读取待办；文件缺失或损坏时从空清单开始，损坏文件会被重建。
    pub fn load(path: &Path) -> (Self, TodoLoadOutcome) {
        let empty = |outcome: TodoLoadOutcome| {
            let store = Self {
                path: path.to_path_buf(),
                next_id: 1,
                todos: Vec::new(),
                outcome: outcome.clone(),
            };
            (store, outcome)
        };
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return empty(TodoLoadOutcome::Missing)
            }
            Err(error) => {
                warn!(%error, path = %path.display(), "读取待办文件失败，从空清单开始");
                return empty(TodoLoadOutcome::Unreadable(error.to_string()));
            }
        };
        let file = match serde_json::from_slice::<TodoFile>(&bytes) {
            Ok(file) => file,
            Err(error) => {
                // 整个文件不是合法 JSON：按空清单重建，避免每次启动都报警。
                warn!(%error, path = %path.display(), "待办文件损坏，已重建为空清单");
                let (store, outcome) = empty(TodoLoadOutcome::Rebuilt {
                    reason: error.to_string(),
                });
                if let Err(write_error) = store.save() {
                    warn!(%write_error, path = %path.display(), "重建待办文件失败");
                }
                return (store, outcome);
            }
        };

        // 手工编辑可能留下重复或缺失的 id：补齐后再统一从最大 id 之后发号。
        let mut todos = file.items;
        let max_id = todos.iter().map(|todo| todo.id).max().unwrap_or(0);
        let mut next_id = file.next_id.max(max_id.saturating_add(1)).max(1);
        let mut seen = HashSet::new();
        let mut normalized = false;
        for todo in &mut todos {
            if todo.id == 0 || !seen.insert(todo.id) {
                todo.id = next_id;
                next_id = next_id.saturating_add(1);
                seen.insert(todo.id);
                normalized = true;
            }
        }
        let store = Self {
            path: path.to_path_buf(),
            next_id,
            todos,
            outcome: TodoLoadOutcome::Loaded,
        };
        if normalized {
            if let Err(error) = store.save() {
                warn!(%error, path = %path.display(), "规范化待办 id 后写盘失败");
            }
        }
        (store, TodoLoadOutcome::Loaded)
    }

    /// 加载时的修复结果，界面据此提示「文件损坏已重建」。
    pub fn outcome(&self) -> &TodoLoadOutcome {
        &self.outcome
    }

    pub fn todos(&self) -> &[Todo] {
        &self.todos
    }

    /// 展示用排序：未完成在前、已完成在后；同组按到期时间降序（晚→早）。
    ///
    /// 无创建时间字段，时间维度即到期时间；到期时间相同保持插入顺序（稳定排序）。
    pub fn sorted_todos(&self) -> Vec<&Todo> {
        let mut sorted: Vec<&Todo> = self.todos.iter().collect();
        sorted.sort_by(|a, b| a.done.cmp(&b.done).then_with(|| b.due.cmp(&a.due)));
        sorted
    }

    pub fn len(&self) -> usize {
        self.todos.len()
    }

    pub fn is_empty(&self) -> bool {
        self.todos.is_empty()
    }

    /// 未完成待办数（迷你条 #27 的「待办」显示项）；完成状态与删除都会影响。
    pub fn pending_count(&self) -> usize {
        self.todos.iter().filter(|todo| !todo.done).count()
    }

    /// 新增待办并立即落盘；标题裁剪后为空视为无效输入。
    pub fn add(&mut self, title: &str, due: i64, alert: TodoAlert) -> io::Result<u64> {
        let title = title.trim();
        if title.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "待办标题不能为空",
            ));
        }
        let id = self.next_id;
        let mut todos = self.todos.clone();
        todos.push(Todo {
            id,
            title: title.to_owned(),
            due,
            done: false,
            reminded: false,
            alert,
        });
        self.commit(todos, id.saturating_add(1))?;
        Ok(id)
    }

    /// 修改标题、到期时间与通知类型并立即落盘；返回是否找到该待办。
    pub fn update(&mut self, id: u64, title: &str, due: i64, alert: TodoAlert) -> io::Result<bool> {
        let title = title.trim();
        if title.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "待办标题不能为空",
            ));
        }
        let Some(index) = self.todos.iter().position(|todo| todo.id == id) else {
            return Ok(false);
        };
        let mut todos = self.todos.clone();
        todos[index].title = title.to_owned();
        todos[index].due = due;
        todos[index].alert = alert;
        self.commit(todos, self.next_id)?;
        Ok(true)
    }

    /// 修改完成状态并立即落盘；返回是否找到该待办。
    pub fn set_done(&mut self, id: u64, done: bool) -> io::Result<bool> {
        let Some(index) = self.todos.iter().position(|todo| todo.id == id) else {
            return Ok(false);
        };
        let mut todos = self.todos.clone();
        todos[index].done = done;
        self.commit(todos, self.next_id)?;
        Ok(true)
    }

    /// 稍后处理：恢复未完成、推迟到 `due` 并清除已提醒标记（Q5/Q15）。
    ///
    /// 已自动完成的待办点「稍后」会因 `done = false` 重新变为未完成。
    pub fn later(&mut self, id: u64, due: i64) -> io::Result<bool> {
        let Some(index) = self.todos.iter().position(|todo| todo.id == id) else {
            return Ok(false);
        };
        let mut todos = self.todos.clone();
        todos[index].done = false;
        todos[index].due = due;
        todos[index].reminded = false;
        self.commit(todos, self.next_id)?;
        Ok(true)
    }

    /// 删除待办并立即落盘；返回是否找到并删除。
    pub fn remove(&mut self, id: u64) -> io::Result<bool> {
        let Some(index) = self.todos.iter().position(|todo| todo.id == id) else {
            return Ok(false);
        };
        let mut todos = self.todos.clone();
        todos.remove(index);
        self.commit(todos, self.next_id)?;
        Ok(true)
    }

    /// 认领 `now` 时已到期的提醒：自动标记完成并保留已提醒标记，落盘后返回被认领的待办。
    ///
    /// 到期提醒发出即视为已完成，避免待办常驻到期高亮；`reminded` 继续写入以兼容旧数据。
    /// 落盘成功后才返回；失败时内存值回滚，下一次轮询会重试。
    pub fn claim_due(&mut self, now: i64) -> io::Result<Vec<Todo>> {
        let claimed: Vec<Todo> = self
            .todos
            .iter()
            .filter(|todo| todo.is_due(now))
            .cloned()
            .collect();
        if claimed.is_empty() {
            return Ok(Vec::new());
        }
        let mut todos = self.todos.clone();
        for todo in &mut todos {
            if todo.is_due(now) {
                todo.done = true;
                todo.reminded = true;
            }
        }
        self.commit(todos, self.next_id)?;
        Ok(claimed)
    }

    /// 改内存 → 落盘；失败时恢复原值，避免界面显示未保存的状态。
    fn commit(&mut self, todos: Vec<Todo>, next_id: u64) -> io::Result<()> {
        let previous_todos = std::mem::replace(&mut self.todos, todos);
        let previous_next_id = std::mem::replace(&mut self.next_id, next_id);
        match self.save() {
            Ok(()) => Ok(()),
            Err(error) => {
                self.todos = previous_todos;
                self.next_id = previous_next_id;
                Err(error)
            }
        }
    }

    fn save(&self) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = TodoFile {
            schema_version: TODO_SCHEMA_VERSION,
            next_id: self.next_id,
            items: self.todos.clone(),
        };
        let mut body = serde_json::to_vec_pretty(&file).map_err(io::Error::other)?;
        body.push(b'\n');
        atomic_write(&self.path, &body)
    }
}

/// 本地日期时间分量 `(年, 月, 日, 时, 分)` 换算为 Unix 秒。
///
/// 无效日期（2 月 30 日、13 月等）返回 `None`；按当前时区处理。
pub fn local_datetime_to_unix(
    year: u16,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
) -> Option<i64> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};

    /// 1601-01-01 到 1970-01-01 的秒数。
    const FILETIME_UNIX_EPOCH_SECS: i64 = 11_644_473_600;

    if !(1970..=3000).contains(&year)
        || month == 0
        || month > 12
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
    {
        return None;
    }
    let local = SYSTEMTIME {
        wYear: year,
        wMonth: month,
        wDay: day,
        wHour: hour,
        wMinute: minute,
        ..Default::default()
    };
    let mut utc = SYSTEMTIME::default();
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
    }
    let mut file_time = FILETIME::default();
    unsafe {
        SystemTimeToFileTime(&utc, &mut file_time).ok()?;
    }
    let ticks = (u64::from(file_time.dwHighDateTime) << 32) | u64::from(file_time.dwLowDateTime);
    Some((ticks / 10_000_000) as i64 - FILETIME_UNIX_EPOCH_SECS)
}

/// 添加表单的默认到期时间：当前时刻的下一整点。
pub fn default_due_components(now: i64) -> Option<(u16, u16, u16, u16, u16)> {
    let next_full_hour = now - now.rem_euclid(3_600) + 3_600;
    let (year, month, day, hour, _) = history::local_datetime_components(next_full_hour)?;
    Some((year, month, day, hour, 0))
}

/// 把到期时间格式化为本地 `YYYY-MM-DD HH:MM`。
pub fn format_due(unix: i64) -> String {
    history::format_timestamp_minutes(unix)
}

fn days_in_month(year: u16, month: u16) -> u16 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn is_leap_year(year: u16) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn todo(id: u64, title: &str, due: i64) -> Todo {
        Todo {
            id,
            title: title.to_owned(),
            due,
            done: false,
            reminded: false,
            alert: TodoAlert::Reminder,
        }
    }

    #[test]
    fn pending_count_ignores_done_todos_and_follows_mutations() {
        let dir = TempDir::new("todos-pending-count");
        let path = dir.path().join("todos.json");
        let (mut store, _) = TodoStore::load(&path);
        assert_eq!(store.pending_count(), 0);

        let first = store
            .add("写周报", 1_000, TodoAlert::Reminder)
            .expect("添加待办");
        store
            .add("交房租", 2_000, TodoAlert::Reminder)
            .expect("添加第二条");
        assert_eq!(store.pending_count(), 2);

        store.set_done(first, true).expect("标记完成");
        assert_eq!(store.pending_count(), 1);
        store.set_done(first, false).expect("取消完成");
        assert_eq!(store.pending_count(), 2);

        // 到期提醒认领后自动标记完成，未完成数随之归零。
        store.claim_due(3_000).expect("认领到期提醒");
        assert_eq!(store.pending_count(), 0);
        assert!(
            store.todos().iter().all(|todo| todo.done && todo.reminded),
            "认领后应同时置为完成与已提醒"
        );

        let second = store.todos()[1].id;
        store.remove(second).expect("删除待办");
        assert_eq!(store.pending_count(), 0, "删除已完成待办不影响未完成数");
    }

    #[test]
    fn sorted_todos_puts_pending_first_then_done_and_orders_by_due_desc() {
        let dir = TempDir::new("todos-sorted");
        let path = dir.path().join("todos.json");
        let (mut store, _) = TodoStore::load(&path);
        // 插入顺序故意打乱，验证排序与原始顺序无关。
        store
            .add("已完成晚", 5_000, TodoAlert::Reminder)
            .expect("添加");
        store
            .add("未完成早", 1_000, TodoAlert::Reminder)
            .expect("添加");
        store
            .add("未完成晚", 3_000, TodoAlert::Reminder)
            .expect("添加");
        store
            .add("已完成早", 2_000, TodoAlert::Reminder)
            .expect("添加");
        store.set_done(store.todos()[0].id, true).expect("标记完成");
        store.set_done(store.todos()[3].id, true).expect("标记完成");

        let titles: Vec<&str> = store
            .sorted_todos()
            .iter()
            .map(|todo| todo.title.as_str())
            .collect();
        assert_eq!(
            titles,
            ["未完成晚", "未完成早", "已完成晚", "已完成早"],
            "未完成在前、已完成在后；同组按到期时间降序"
        );
    }

    #[test]
    fn sorted_todos_keeps_insertion_order_when_due_ties() {
        let dir = TempDir::new("todos-sorted-tie");
        let path = dir.path().join("todos.json");
        let (mut store, _) = TodoStore::load(&path);
        store.add("先加", 1_000, TodoAlert::Reminder).expect("添加");
        store.add("后加", 1_000, TodoAlert::Reminder).expect("添加");

        let titles: Vec<&str> = store
            .sorted_todos()
            .iter()
            .map(|todo| todo.title.as_str())
            .collect();
        assert_eq!(titles, ["先加", "后加"], "到期时间相同应保持稳定顺序");
    }

    #[test]
    fn sorted_todos_of_empty_store_is_empty() {
        let dir = TempDir::new("todos-sorted-empty");
        let path = dir.path().join("todos.json");
        let (store, _) = TodoStore::load(&path);
        assert!(store.sorted_todos().is_empty());
    }

    #[test]
    fn due_boundary_is_inclusive_and_needs_pending_todo() {
        let pending = todo(1, "写周报", 1_000);
        assert!(!pending.is_due(999), "未到点不提醒");
        assert!(pending.is_due(1_000), "到期瞬间应提醒");

        let done = Todo {
            done: true,
            ..pending.clone()
        };
        assert!(!done.is_due(2_000), "已完成不提醒");

        let reminded = Todo {
            reminded: true,
            ..pending
        };
        assert!(!reminded.is_due(2_000), "已提醒不重复");
    }

    #[test]
    fn add_trims_title_assigns_increasing_ids_and_persists() {
        let dir = TempDir::new("todos-add");
        let path = dir.path().join("todos.json");
        let (mut store, outcome) = TodoStore::load(&path);
        assert_eq!(outcome, TodoLoadOutcome::Missing);
        assert!(store.is_empty());

        let first = store
            .add("  写周报  ", 1_000, TodoAlert::Reminder)
            .expect("添加待办");
        let second = store
            .add("交房租", 2_000, TodoAlert::Reminder)
            .expect("添加第二条");
        assert!(second > first);
        assert_eq!(store.todos()[0].title, "写周报", "标题应裁剪前后空白");
        assert_eq!(store.todos()[1].due, 2_000);
        assert!(path.is_file(), "添加后应立即落盘");

        let (reloaded, outcome) = TodoStore::load(&path);
        assert_eq!(outcome, TodoLoadOutcome::Loaded);
        assert_eq!(reloaded.todos(), store.todos());
    }

    #[test]
    fn add_rejects_blank_titles_without_writing() {
        let dir = TempDir::new("todos-blank");
        let path = dir.path().join("todos.json");
        let (mut store, _) = TodoStore::load(&path);
        let error = store
            .add("   ", 1_000, TodoAlert::Reminder)
            .expect_err("空标题应被拒绝");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(store.is_empty());
        assert!(!path.exists(), "无效输入不应写盘");
    }

    #[test]
    fn done_state_and_removal_persist_across_restart() {
        let dir = TempDir::new("todos-mutate");
        let path = dir.path().join("todos.json");
        let (mut store, _) = TodoStore::load(&path);
        let id = store
            .add("写周报", 1_000, TodoAlert::Reminder)
            .expect("添加待办");
        store
            .add("交房租", 2_000, TodoAlert::Reminder)
            .expect("添加第二条");

        assert!(store.set_done(id, true).expect("标记完成"));
        assert!(!store.set_done(99, true).expect("不存在的 id"), "未找到");
        assert!(store.remove(99).is_err_or_false());

        let (reloaded, _) = TodoStore::load(&path);
        assert!(reloaded.todos()[0].done, "完成状态应持久化");
        assert_eq!(reloaded.len(), 2);
    }

    #[test]
    fn claim_due_marks_todos_done_once_and_persists_completion() {
        let dir = TempDir::new("todos-claim-once");
        let path = dir.path().join("todos.json");
        let (mut store, _) = TodoStore::load(&path);
        store
            .add("过期", 1_000, TodoAlert::Reminder)
            .expect("添加过期待办");
        store
            .add("将来", 5_000, TodoAlert::Reminder)
            .expect("添加未来待办");

        let claimed = store.claim_due(2_000).expect("认领到期提醒");
        assert_eq!(
            claimed
                .iter()
                .map(|todo| todo.title.as_str())
                .collect::<Vec<_>>(),
            ["过期"]
        );
        assert!(store.todos()[0].done, "认领后应自动标记完成");
        assert!(
            store.todos()[0].reminded,
            "保留已提醒标记以兼容旧数据"
        );
        assert_eq!(store.pending_count(), 1, "只剩未到期的一条未完成");
        assert!(
            store.claim_due(2_001).expect("再次认领").is_empty(),
            "只提醒一次"
        );

        let (mut reloaded, outcome) = TodoStore::load(&path);
        assert_eq!(outcome, TodoLoadOutcome::Loaded);
        assert!(reloaded.todos()[0].done, "完成状态应持久化");
        assert!(reloaded.todos()[0].reminded, "已提醒标记应持久化");
        assert_eq!(reloaded.pending_count(), 1);
        assert!(reloaded
            .claim_due(2_002)
            .expect("重启后不再提醒")
            .is_empty());

        let later = reloaded.claim_due(9_999).expect("到点后提醒第二条");
        assert_eq!(later[0].title, "将来");
        assert!(reloaded.todos()[1].done, "第二条认领后同样自动完成");
        assert_eq!(reloaded.pending_count(), 0);
    }

    #[test]
    fn missed_reminder_is_caught_up_once_after_restart() {
        // 停机期间错过：文件里 due 早已过去、reminded 仍为 false。
        let dir = TempDir::new("todos-catch-up");
        let path = dir.path().join("todos.json");
        let (mut store, _) = TodoStore::load(&path);
        store
            .add("停机期间到期", 1_000, TodoAlert::Reminder)
            .expect("添加待办");
        // 直接构造「尚未提醒」的旧文件，模拟上次运行没有认领过。
        let legacy = r#"{
            "schema_version": 1,
            "next_id": 2,
            "items": [
                {"id": 1, "title": "停机期间到期", "due": 1000, "done": false, "reminded": false}
            ]
        }"#;
        fs::write(&path, legacy).expect("写入旧文件");

        let (mut store, outcome) = TodoStore::load(&path);
        assert_eq!(outcome, TodoLoadOutcome::Loaded);
        let claimed = store.claim_due(2_000).expect("启动补提醒");
        assert_eq!(claimed.len(), 1);
        assert!(store.todos()[0].done, "补提醒同样自动完成");
        assert_eq!(store.pending_count(), 0);
        assert!(store.claim_due(2_001).expect("补提醒只一次").is_empty());
    }

    #[test]
    fn completed_todo_is_not_claimed() {
        let dir = TempDir::new("todos-done-claim");
        let path = dir.path().join("todos.json");
        let (mut store, _) = TodoStore::load(&path);
        let id = store
            .add("已完成", 1_000, TodoAlert::Reminder)
            .expect("添加待办");
        store.set_done(id, true).expect("标记完成");
        assert!(store.claim_due(2_000).expect("认领").is_empty());
    }

    #[test]
    fn reminder_dedup_key_round_trips_the_id() {
        assert_eq!(id_from_reminder_dedup_key(&reminder_dedup_key(7)), Some(7));
        assert_eq!(id_from_reminder_dedup_key("todo.remind.0"), Some(0));
        assert_eq!(id_from_reminder_dedup_key("todo.remind.not-a-number"), None);
        assert_eq!(id_from_reminder_dedup_key("todo.remind.1.extra"), None);
        assert_eq!(id_from_reminder_dedup_key("perf.cpu"), None);
    }

    #[test]
    fn later_postpones_pending_todo_and_allows_reminder_again() {
        let dir = TempDir::new("todos-later");
        let path = dir.path().join("todos.json");
        let (mut store, _) = TodoStore::load(&path);
        let id = store
            .add("写周报", 1_000, TodoAlert::Reminder)
            .expect("添加待办");
        assert!(!store.claim_due(2_000).expect("认领到期").is_empty());
        assert!(store.todos()[0].reminded);

        assert!(store.later(id, 2_300).expect("稍后处理"));
        let todo = &store.todos()[0];
        assert!(!todo.done);
        assert!(!todo.reminded, "稍后应清除已提醒，允许再次提醒");
        assert_eq!(todo.due, 2_300);

        let claimed = store.claim_due(2_300).expect("到点后再提醒");
        assert_eq!(claimed.len(), 1, "推迟后应在新到期时间再次提醒");
    }

    #[test]
    fn later_reopens_auto_completed_todo() {
        let dir = TempDir::new("todos-later-reopen");
        let path = dir.path().join("todos.json");
        let (mut store, _) = TodoStore::load(&path);
        let id = store
            .add("写周报", 1_000, TodoAlert::Reminder)
            .expect("添加待办");
        store.set_done(id, true).expect("自动完成");

        assert!(store.later(id, 5_000).expect("稍后处理"));
        let todo = &store.todos()[0];
        assert!(!todo.done, "已自动完成的待办点稍后应恢复未完成");
        assert_eq!(todo.due, 5_000);
        assert!(!todo.reminded);
    }

    #[test]
    fn later_unknown_id_returns_false_and_persists() {
        let dir = TempDir::new("todos-later-unknown");
        let path = dir.path().join("todos.json");
        let (mut store, _) = TodoStore::load(&path);
        assert!(!store.later(99, 5_000).expect("未知 id"));

        store
            .add("写周报", 1_000, TodoAlert::Reminder)
            .expect("添加待办");
        store.later(store.todos()[0].id, 2_300).expect("稍后处理");
        let (reloaded, outcome) = TodoStore::load(&path);
        assert_eq!(outcome, TodoLoadOutcome::Loaded);
        assert_eq!(reloaded.todos()[0].due, 2_300);
        assert!(!reloaded.todos()[0].reminded, "稍后结果应持久化");
    }

    #[test]
    fn corrupt_file_is_rebuilt_and_reported() {
        let dir = TempDir::new("todos-corrupt");
        let path = dir.path().join("todos.json");
        fs::write(&path, b"{ not json").expect("写入损坏文件");

        let (store, outcome) = TodoStore::load(&path);
        assert!(matches!(outcome, TodoLoadOutcome::Rebuilt { .. }));
        assert_eq!(store.outcome(), &outcome);
        assert!(store.is_empty());

        let raw = fs::read_to_string(&path).expect("读取重建后的文件");
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("重建后应为合法 JSON");
        assert_eq!(parsed["items"], serde_json::json!([]));

        let (_, outcome) = TodoStore::load(&path);
        assert_eq!(outcome, TodoLoadOutcome::Loaded, "重建后再次加载无需修复");
    }

    #[test]
    fn unreadable_file_starts_empty_without_touching_it() {
        let dir = TempDir::new("todos-unreadable");
        let path = dir.path().join("todos.json");
        fs::create_dir(&path).expect("用目录占住待办文件路径");

        let (store, outcome) = TodoStore::load(&path);
        assert!(matches!(outcome, TodoLoadOutcome::Unreadable(_)));
        assert!(store.is_empty());
        assert!(path.is_dir(), "读失败时不应重写/删除原路径");
    }

    #[test]
    fn failed_save_rolls_back_in_memory_changes() {
        let dir = TempDir::new("todos-rollback");
        let blocker = dir.path().join("blocked");
        fs::write(&blocker, b"file").expect("放置占位文件");
        let path = blocker.join("todos.json");
        let (mut store, _) = TodoStore::load(&path);

        assert!(store.add("写周报", 1_000, TodoAlert::Reminder).is_err());
        assert!(store.is_empty(), "保存失败不应留下内存记录");

        let dir = TempDir::new("todos-rollback-claim");
        let path = dir.path().join("todos.json");
        let (mut store, _) = TodoStore::load(&path);
        store
            .add("过期", 1_000, TodoAlert::Reminder)
            .expect("添加待办");
        // 用同名目录阻止原子写的临时文件创建。
        let blocker = dir.path().join("blocked");
        fs::write(&blocker, b"file").expect("放置占位文件");
        fs::remove_file(&path).expect("删除待办文件");
        fs::create_dir(&path).expect("用目录占住待办文件路径");
        assert!(store.claim_due(2_000).is_err());
        assert!(!store.todos()[0].reminded, "落盘失败应回滚已提醒标记");
        assert!(!store.todos()[0].done, "落盘失败应回滚完成标记");
    }

    #[test]
    fn hand_edited_file_without_ids_or_optional_fields_is_normalized() {
        let dir = TempDir::new("todos-legacy");
        let path = dir.path().join("todos.json");
        fs::write(
            &path,
            r#"{"items":[{"title":"旧格式","due":10},{"id":0,"title":"空 id","due":20}]}"#,
        )
        .expect("写入旧文件");

        let (mut store, outcome) = TodoStore::load(&path);
        assert_eq!(outcome, TodoLoadOutcome::Loaded);
        assert_eq!(store.len(), 2);
        assert!(!store.todos()[0].done);
        assert!(!store.todos()[0].reminded);
        let ids: Vec<u64> = store.todos().iter().map(|todo| todo.id).collect();
        assert!(ids.iter().all(|id| *id > 0), "缺失 id 应补齐：{ids:?}");
        assert_ne!(ids[0], ids[1], "补齐的 id 必须唯一");

        let added = store
            .add("新待办", 30, TodoAlert::Reminder)
            .expect("添加待办");
        assert!(ids.iter().all(|id| *id < added), "新 id 应大于已有 id");

        let raw = fs::read_to_string(&path).expect("读取归一化后的文件");
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("合法 JSON");
        assert_eq!(parsed["schema_version"], TODO_SCHEMA_VERSION);
    }

    #[test]
    fn local_datetime_roundtrip_and_invalid_dates() {
        let epoch = 1_767_000_000;
        let components = history::local_datetime_components(epoch).expect("本地时间分量");
        let back = local_datetime_to_unix(
            components.0,
            components.1,
            components.2,
            components.3,
            components.4,
        )
        .expect("分量换回 Unix 秒");
        assert_eq!(back, epoch, "同一时区往返应还原整分钟时刻");

        assert_eq!(
            local_datetime_to_unix(2026, 2, 30, 9, 0),
            None,
            "2 月 30 日无效"
        );
        assert_eq!(local_datetime_to_unix(2026, 13, 1, 9, 0), None, "13 月无效");
        assert_eq!(local_datetime_to_unix(2026, 1, 1, 24, 0), None, "24 时无效");
        assert_eq!(
            local_datetime_to_unix(2026, 4, 31, 9, 0),
            None,
            "4 月 31 日无效"
        );
        assert!(
            local_datetime_to_unix(2024, 2, 29, 9, 0).is_some(),
            "闰年 2 月 29 日有效"
        );
        assert_eq!(
            local_datetime_to_unix(2025, 2, 29, 9, 0),
            None,
            "平年无 2 月 29 日"
        );
    }

    #[test]
    fn default_due_is_the_next_full_hour() {
        let now = 1_767_000_000; // 10:40:00 UTC，取决于时区但分钟为 0 的输入应保留。
        let components = default_due_components(now).expect("默认到期时间");
        assert_eq!(components.4, 0, "默认到期时间取整点");
        let due = local_datetime_to_unix(
            components.0,
            components.1,
            components.2,
            components.3,
            components.4,
        )
        .expect("默认到期时间应合法");
        assert!(due > now, "默认应晚于当前时刻");
        assert!(due - now <= 2 * 3_600, "默认不应超过两小时");
    }

    #[test]
    fn due_format_is_minute_precision() {
        let text = format_due(1_767_000_000);
        assert_eq!(text.len(), 16, "YYYY-MM-DD HH:MM：{text}");
        assert_eq!(&text[10..11], " ");
        assert_eq!(&text[13..14], ":");
    }

    /// 便于 `expect_err` 之后继续断言：`Result<bool>` 的 `false` 与错误都算未删除。
    trait IsErrOrFalse {
        fn is_err_or_false(&self) -> bool;
    }

    impl IsErrOrFalse for io::Result<bool> {
        fn is_err_or_false(&self) -> bool {
            match self {
                Ok(deleted) => !deleted,
                Err(_) => true,
            }
        }
    }

    #[test]
    fn alert_defaults_to_reminder_and_update_persists() {
        let dir = TempDir::new("todos-alert");
        let path = dir.path().join("todos.json");
        let (mut store, _) = TodoStore::load(&path);
        let id = store
            .add("写周报", 1_000, TodoAlert::Intense)
            .expect("添加待办");
        assert_eq!(store.todos()[0].alert, TodoAlert::Intense);

        assert!(store
            .update(id, "周报", 2_000, TodoAlert::Urgent)
            .expect("更新"));
        assert_eq!(store.todos()[0].title, "周报");
        assert_eq!(store.todos()[0].due, 2_000);
        assert_eq!(store.todos()[0].alert, TodoAlert::Urgent);

        let (reloaded, _) = TodoStore::load(&path);
        assert_eq!(reloaded.todos()[0].alert, TodoAlert::Urgent);

        // 旧文件缺少 alert 字段时默认「提醒」。
        fs::write(&path, r#"{"items":[{"id":1,"title":"旧","due":10}]}"#).expect("写入旧文件");
        let (legacy, _) = TodoStore::load(&path);
        assert_eq!(legacy.todos()[0].alert, TodoAlert::Reminder);
    }
}
