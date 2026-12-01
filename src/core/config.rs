//! 数据目录、设置模型与原子持久化。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 产品目录名与可执行文件名一致。
pub const APP_NAME: &str = "BubbleTool";
/// 覆盖数据目录的环境变量，供测试、便携运行与后续工单使用。
pub const DATA_DIR_ENV: &str = "BUBBLETOOL_DATA_DIR";
/// 当前设置文件结构版本。
pub const SCHEMA_VERSION: u32 = 1;

/// 解析数据目录：环境变量优先，其次 `%APPDATA%\BubbleTool`。
///
/// 参数显式传入而不是直接读环境，便于单元测试与后续便携模式复用。
pub fn resolve_data_dir(override_dir: Option<PathBuf>, appdata: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = override_dir.filter(|dir| !dir.as_os_str().is_empty()) {
        return dir;
    }
    match appdata.filter(|dir| !dir.as_os_str().is_empty()) {
        Some(root) => root.join(APP_NAME),
        None => PathBuf::from(".").join(APP_NAME),
    }
}

/// 当前进程的数据目录。
pub fn data_dir() -> PathBuf {
    resolve_data_dir(
        std::env::var_os(DATA_DIR_ENV).map(PathBuf::from),
        std::env::var_os("APPDATA").map(PathBuf::from),
    )
}

/// 应用运行期用到的固定路径集合。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub settings_file: PathBuf,
    pub logs_dir: PathBuf,
}

impl AppPaths {
    pub fn discover() -> Self {
        Self::from_data_dir(data_dir())
    }

    pub fn from_data_dir(data_dir: PathBuf) -> Self {
        Self {
            settings_file: data_dir.join("settings.json"),
            logs_dir: data_dir.join("logs"),
            data_dir,
        }
    }

    /// 创建数据目录与日志目录；已存在视为成功。
    pub fn ensure(&self) -> io::Result<()> {
        fs::create_dir_all(&self.data_dir)?;
        fs::create_dir_all(&self.logs_dir)
    }
}

/// 全局设置。新增字段时依赖 `#[serde(default)]` 保证旧文件仍可读取。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema_version: u32,
    pub general: GeneralSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            general: GeneralSettings::default(),
        }
    }
}

/// 通用页设置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSettings {
    /// 开机自启默认开启（plan.md §2.1）。
    pub autostart: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self { autostart: true }
    }
}

/// 设置文件的读取结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadOutcome {
    Loaded,
    Missing,
    /// 文件不可读或不是合法 JSON，调用方应记录原因并继续使用默认值。
    Invalid(String),
}

/// 设置仓库：持有文件路径与内存中的设置，所有修改立即原子落盘。
#[derive(Debug)]
pub struct SettingsStore {
    path: PathBuf,
    settings: Settings,
}

impl SettingsStore {
    /// 读取设置；文件缺失或损坏时返回默认值，不在这里写盘。
    pub fn load(path: &Path) -> (Self, LoadOutcome) {
        let fallback = |outcome| {
            (
                Self {
                    path: path.to_path_buf(),
                    settings: Settings::default(),
                },
                outcome,
            )
        };
        match fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<Settings>(&bytes) {
                Ok(settings) => (
                    Self {
                        path: path.to_path_buf(),
                        settings,
                    },
                    LoadOutcome::Loaded,
                ),
                Err(error) => fallback(LoadOutcome::Invalid(error.to_string())),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => fallback(LoadOutcome::Missing),
            Err(error) => fallback(LoadOutcome::Invalid(error.to_string())),
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// 修改开机自启并立即落盘；落盘失败时回滚内存值，保证界面与磁盘一致。
    pub fn set_autostart(&mut self, enabled: bool) -> io::Result<()> {
        let previous = self.settings.general.autostart;
        self.settings.general.autostart = enabled;
        match self.save() {
            Ok(()) => Ok(()),
            Err(error) => {
                self.settings.general.autostart = previous;
                Err(error)
            }
        }
    }

    pub fn save(&self) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut body = serde_json::to_vec_pretty(&self.settings).map_err(io::Error::other)?;
        body.push(b'\n');
        atomic_write(&self.path, &body)
    }
}

/// 先写同目录唯一临时文件并 `sync_all`，再原子替换目标文件。
///
/// 临时文件名带 pid 与进程内自增序号，`create_new` 防止踩到别人的临时文件。
pub fn atomic_write(path: &Path, body: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::other("atomic_write 需要带文件名的路径"))?;
    let (tmp, mut file) = loop {
        let mut name = file_name.to_os_string();
        name.push(format!(
            ".{}-{}.tmp",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let tmp = path.with_file_name(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
        {
            Ok(file) => break (tmp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = file.write_all(body).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| replace_file(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn replace_file(tmp: &Path, path: &Path) -> io::Result<()> {
    let result = fs::rename(tmp, path);
    #[cfg(windows)]
    if result
        .as_ref()
        .is_err_and(|error| error.kind() == io::ErrorKind::CrossesDevices)
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_COPY_ALLOWED, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        // Windows 目录映射可能把同目录替换报告为跨卷，交给系统复制并替换。
        let source: Vec<u16> = tmp.as_os_str().encode_wide().chain(Some(0)).collect();
        let target: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        return unsafe {
            MoveFileExW(
                PCWSTR(source.as_ptr()),
                PCWSTR(target.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_COPY_ALLOWED | MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(io::Error::other);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::fs;
    use std::path::{Path, PathBuf};

    #[test]
    fn defaults_enable_autostart_and_schema_version_one() {
        let settings = Settings::default();
        assert_eq!(settings.schema_version, 1);
        assert!(settings.general.autostart);
    }

    #[test]
    fn settings_json_roundtrip_preserves_values() {
        let settings = Settings {
            general: GeneralSettings { autostart: false },
            ..Settings::default()
        };
        let json = serde_json::to_string(&settings).expect("序列化设置");
        let parsed: Settings = serde_json::from_str(&json).expect("反序列化设置");
        assert_eq!(parsed, settings);
    }

    #[test]
    fn serialized_settings_embed_schema_version() {
        let json = serde_json::to_value(Settings::default()).expect("序列化设置");
        assert_eq!(json["schema_version"], 1);
        assert_eq!(json["general"]["autostart"], true);
    }

    #[test]
    fn partial_json_falls_back_to_defaults() {
        let parsed: Settings = serde_json::from_str(r#"{"general":{"autostart":false}}"#)
            .expect("部分字段应能反序列化");
        assert_eq!(parsed.schema_version, 1);
        assert!(!parsed.general.autostart);

        let empty: Settings = serde_json::from_str("{}").expect("空对象应能反序列化");
        assert_eq!(empty, Settings::default());
    }

    #[test]
    fn missing_settings_file_loads_defaults() {
        let dir = TempDir::new("missing-settings");
        let path = dir.path().join("settings.json");
        let (store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Missing);
        assert_eq!(store.settings(), &Settings::default());
    }

    #[test]
    fn invalid_settings_file_loads_defaults() {
        let dir = TempDir::new("invalid-settings");
        let path = dir.path().join("settings.json");
        fs::write(&path, b"{ not json").expect("写入损坏的设置");
        let (store, outcome) = SettingsStore::load(&path);
        assert!(matches!(outcome, LoadOutcome::Invalid(_)));
        assert_eq!(store.settings(), &Settings::default());
    }

    #[test]
    fn save_then_load_roundtrip() {
        let dir = TempDir::new("save-roundtrip");
        let path = dir.path().join("settings.json");
        let (mut store, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Missing);
        store.set_autostart(false).expect("保存关闭自启的设置");
        assert!(path.is_file(), "保存后应生成 settings.json");

        let (reloaded, outcome) = SettingsStore::load(&path);
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert!(!reloaded.settings().general.autostart);
        assert_eq!(reloaded.settings().schema_version, 1);
    }

    #[test]
    fn failed_save_rolls_back_autostart_value() {
        let dir = TempDir::new("autostart-rollback");
        let blocker = dir.path().join("blocked");
        fs::write(&blocker, b"file").expect("放置占位文件");
        let path = blocker.join("settings.json");
        let (mut store, _) = SettingsStore::load(&path);
        assert!(store.settings().general.autostart);
        assert!(
            store.set_autostart(false).is_err(),
            "父路径是文件时应保存失败"
        );
        assert!(store.settings().general.autostart, "保存失败后内存值应回滚");
    }

    #[test]
    fn atomic_write_replaces_existing_file() {
        let dir = TempDir::new("atomic-replace");
        let path = dir.path().join("settings.json");
        fs::write(&path, b"old contents").expect("写入旧内容");
        atomic_write(&path, b"new contents").expect("原子写替换");
        assert_eq!(fs::read(&path).expect("读取替换后内容"), b"new contents");
    }

    #[test]
    fn atomic_write_leaves_no_temporary_files() {
        let dir = TempDir::new("atomic-clean");
        let path = dir.path().join("settings.json");
        atomic_write(&path, b"payload").expect("原子写");
        let names: Vec<String> = fs::read_dir(dir.path())
            .expect("列目录")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["settings.json".to_string()]);
    }

    #[test]
    fn atomic_write_fails_without_parent_directory() {
        let dir = TempDir::new("atomic-missing-parent");
        let path = dir.path().join("nested").join("settings.json");
        assert!(atomic_write(&path, b"payload").is_err());
        assert!(!path.exists());
    }

    #[test]
    fn data_dir_override_wins_over_appdata() {
        let resolved = resolve_data_dir(
            Some(PathBuf::from(r"D:\tmp\bubble")),
            Some(PathBuf::from(r"C:\Users\me\AppData\Roaming")),
        );
        assert_eq!(resolved, Path::new(r"D:\tmp\bubble"));
    }

    #[test]
    fn data_dir_uses_appdata_subdirectory() {
        let resolved = resolve_data_dir(None, Some(PathBuf::from(r"C:\Users\me\AppData\Roaming")));
        assert_eq!(
            resolved,
            Path::new(r"C:\Users\me\AppData\Roaming").join("BubbleTool")
        );
    }

    #[test]
    fn data_dir_falls_back_without_appdata() {
        let resolved = resolve_data_dir(None, None);
        assert_eq!(resolved, Path::new(".").join("BubbleTool"));
    }

    #[test]
    fn app_paths_place_settings_and_logs_under_data_dir() {
        let paths = AppPaths::from_data_dir(PathBuf::from(r"D:\data\BubbleTool"));
        assert_eq!(paths.data_dir, Path::new(r"D:\data\BubbleTool"));
        assert_eq!(
            paths.settings_file,
            Path::new(r"D:\data\BubbleTool").join("settings.json")
        );
        assert_eq!(
            paths.logs_dir,
            Path::new(r"D:\data\BubbleTool").join("logs")
        );
    }
}
