//! 插件包安装与已安装注册表（plan.md §6、§5.13）。
//!
//! 目录布局：`<data>/plugins/<id>/package` 存包内容，`config.json` / `state.json`
//! 与 package 平级；`plugins/installed.json` 记录启停与版本。重装只替换 package，
//! 保留配置与状态。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::manifest::{Manifest, ManifestError};
use crate::core::config::atomic_write;

pub const REGISTRY_FILE: &str = "installed.json";
pub const PACKAGE_DIR: &str = "package";
pub const CONFIG_FILE: &str = "config.json";
pub const STATE_FILE: &str = "state.json";
/// 安装包文件数与解压体积上限，避免 zip 炸弹拖垮进程。
#[allow(dead_code)]
const MAX_PACKAGE_FILES: usize = 512;
#[allow(dead_code)]
const MAX_PACKAGE_BYTES: u64 = 32 * 1024 * 1024;

/// 已安装插件条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPlugin {
    pub id: String,
    pub version: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub installed_at_unix: Option<i64>,
    #[serde(default)]
    pub source: Option<String>,
}

fn default_enabled() -> bool {
    true
}

/// `installed.json` 的内容。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledRegistry {
    #[serde(default)]
    pub plugins: Vec<InstalledPlugin>,
}

impl InstalledRegistry {
    #[allow(dead_code)]
    pub fn get(&self, id: &str) -> Option<&InstalledPlugin> {
        self.plugins.iter().find(|plugin| plugin.id == id)
    }

    #[allow(dead_code)]
    fn upsert(&mut self, plugin: InstalledPlugin) {
        match self.plugins.iter_mut().find(|entry| entry.id == plugin.id) {
            Some(entry) => *entry = plugin,
            None => self.plugins.push(plugin),
        }
    }
}

/// 安装/加载失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallError(pub String);

impl std::fmt::Display for InstallError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for InstallError {}

impl From<io::Error> for InstallError {
    fn from(error: io::Error) -> Self {
        Self(format!("文件操作失败：{error}"))
    }
}

impl From<ManifestError> for InstallError {
    fn from(error: ManifestError) -> Self {
        Self(error.0)
    }
}

/// 插件数据目录的路径助手。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginStore {
    root: PathBuf,
}

impl PluginStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    #[allow(dead_code)] // 本地安装入口由 #20 集市与夹具测试使用
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn plugin_dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    pub fn package_dir(&self, id: &str) -> PathBuf {
        self.plugin_dir(id).join(PACKAGE_DIR)
    }

    pub fn config_file(&self, id: &str) -> PathBuf {
        self.plugin_dir(id).join(CONFIG_FILE)
    }

    pub fn state_file(&self, id: &str) -> PathBuf {
        self.plugin_dir(id).join(STATE_FILE)
    }

    pub fn registry_file(&self) -> PathBuf {
        self.root.join(REGISTRY_FILE)
    }

    pub fn ensure(&self) -> io::Result<()> {
        fs::create_dir_all(&self.root)
    }

    /// 读取注册表；文件缺失视为空表，损坏返回错误由调用方记录。
    pub fn load_registry(&self) -> io::Result<InstalledRegistry> {
        let path = self.registry_file();
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Ok(InstalledRegistry::default())
            }
            Err(error) => Err(error),
        }
    }

    pub fn save_registry(&self, registry: &InstalledRegistry) -> io::Result<()> {
        self.ensure()?;
        let mut body = serde_json::to_vec_pretty(registry).map_err(io::Error::other)?;
        body.push(b'\n');
        atomic_write(&self.registry_file(), &body)
    }

    /// 启用/停用已安装插件。
    pub fn set_enabled(&self, id: &str, enabled: bool) -> io::Result<()> {
        let mut registry = self.load_registry()?;
        let Some(entry) = registry.plugins.iter_mut().find(|entry| entry.id == id) else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("插件未安装：{id}"),
            ));
        };
        entry.enabled = enabled;
        self.save_registry(&registry)
    }

    pub fn load_manifest(&self, id: &str) -> Result<Manifest, InstallError> {
        Ok(Manifest::from_package_dir(&self.package_dir(id))?)
    }

    /// 从目录安装/更新：校验 manifest，复制包内容，保留配置与状态。
    #[allow(dead_code)] // 本地安装入口由 #20 集市与夹具测试使用
    pub fn install_from_dir(&self, source: &Path) -> Result<InstalledPlugin, InstallError> {
        let manifest = Manifest::from_package_dir(source)?;
        self.ensure()?;
        let staging = self.new_staging_dir("dir")?;
        let result = copy_package(source, &staging)
            .map_err(InstallError::from)
            .and_then(|()| self.finish_install(&manifest, &staging, "directory"));
        if result.is_err() {
            let _ = fs::remove_dir_all(&staging);
        }
        result
    }

    /// 从 zip 安装：安全解压到暂存目录后走与目录安装相同的流程。
    #[allow(dead_code)] // 本地安装入口由 #20 集市与夹具测试使用
    pub fn install_from_zip(&self, zip_path: &Path) -> Result<InstalledPlugin, InstallError> {
        self.ensure()?;
        let staging = self.new_staging_dir("zip")?;
        let result = (|| {
            extract_zip(zip_path, &staging)?;
            let manifest = Manifest::from_package_dir(&staging)?;
            self.finish_install(&manifest, &staging, "zip")
        })();
        if result.is_err() || staging.exists() {
            let _ = fs::remove_dir_all(&staging);
        }
        result
    }

    #[allow(dead_code)] // 本地安装入口由 #20 集市与夹具测试使用
    fn finish_install(
        &self,
        manifest: &Manifest,
        staged: &Path,
        source: &str,
    ) -> Result<InstalledPlugin, InstallError> {
        let plugin_dir = self.plugin_dir(&manifest.id);
        fs::create_dir_all(&plugin_dir)?;
        let package = self.package_dir(&manifest.id);
        if package.exists() {
            fs::remove_dir_all(&package)?;
        }
        fs::rename(staged, &package)?;

        let mut registry = self
            .load_registry()
            .map_err(|error| InstallError(format!("读取 installed.json 失败：{error}")))?;
        let installed_at_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|duration| duration.as_secs() as i64);
        let previous = registry.get(&manifest.id).cloned();
        let entry = InstalledPlugin {
            id: manifest.id.clone(),
            version: manifest.version.clone(),
            enabled: previous.as_ref().map(|entry| entry.enabled).unwrap_or(true),
            installed_at_unix,
            source: Some(source.to_owned()),
        };
        registry.upsert(entry.clone());
        self.save_registry(&registry)?;
        Ok(entry)
    }

    #[allow(dead_code)] // 本地安装入口由 #20 集市与夹具测试使用
    fn new_staging_dir(&self, tag: &str) -> io::Result<PathBuf> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = self.root.join(format!(
            ".staging-{tag}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path)?;
        Ok(path)
    }
}

/// 复制插件包目录；拒绝符号链接与超限。
#[allow(dead_code)]
fn copy_package(source: &Path, target: &Path) -> io::Result<()> {
    let mut budget = CopyBudget { files: 0, bytes: 0 };
    copy_dir_inner(source, target, &mut budget)
}

#[allow(dead_code)]
struct CopyBudget {
    files: usize,
    bytes: u64,
}

#[allow(dead_code)]
fn copy_dir_inner(source: &Path, target: &Path, budget: &mut CopyBudget) -> io::Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            return Err(io::Error::other(format!(
                "插件包不允许符号链接：{}",
                entry.path().display()
            )));
        }
        let destination = target.join(entry.file_name());
        if file_type.is_dir() {
            fs::create_dir_all(&destination)?;
            copy_dir_inner(&entry.path(), &destination, budget)?;
        } else {
            let bytes = fs::metadata(entry.path())?.len();
            budget.files += 1;
            budget.bytes = budget.bytes.saturating_add(bytes);
            if budget.files > MAX_PACKAGE_FILES || budget.bytes > MAX_PACKAGE_BYTES {
                return Err(io::Error::other("插件包超出文件数或体积上限"));
            }
            fs::copy(entry.path(), &destination)?;
        }
    }
    Ok(())
}

/// 安全解压 zip：拒绝绝对路径/`..`、符号链接与超限。
#[allow(dead_code)]
fn extract_zip(zip_path: &Path, target: &Path) -> Result<(), InstallError> {
    let file = fs::File::open(zip_path)
        .map_err(|error| InstallError(format!("打开 zip 失败：{error}")))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|error| InstallError(format!("读取 zip 失败：{error}")))?;
    let mut files = 0usize;
    let mut bytes = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| InstallError(format!("读取 zip 条目失败：{error}")))?;
        let Some(relative) = entry.enclosed_name() else {
            return Err(InstallError(format!(
                "zip 条目路径不安全：{}",
                entry.name()
            )));
        };
        let destination = target.join(&relative);
        if entry.is_dir() {
            fs::create_dir_all(&destination)?;
            continue;
        }
        files += 1;
        bytes = bytes.saturating_add(entry.size());
        if files > MAX_PACKAGE_FILES || bytes > MAX_PACKAGE_BYTES {
            return Err(InstallError("插件包超出文件数或体积上限".to_owned()));
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = fs::File::create(&destination)?;
        io::copy(&mut entry, &mut output)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::io::Write;

    fn write_manifest(dir: &Path, id: &str, version: &str) {
        fs::create_dir_all(dir).expect("创建包目录");
        fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"id":"{id}","kind":"declarative","apiVersion":1,
                    "name":"演示插件","version":"{version}","interval":30,
                    "permissions":{{"http":{{"hosts":["api.example.com"]}}}},
                    "pipeline":{{"steps":[]}}}}"#
            ),
        )
        .expect("写 manifest");
        fs::write(dir.join("icon.png"), b"fake-png").expect("写图标");
    }

    #[test]
    fn installs_from_directory_and_lists_in_registry() {
        let dir = TempDir::new("plugin-install-dir");
        let source = dir.path().join("source");
        write_manifest(&source, "demo.install", "1.0.0");
        let store = PluginStore::new(dir.path().join("plugins"));

        let installed = store.install_from_dir(&source).expect("安装");
        assert_eq!(installed.id, "demo.install");
        assert_eq!(installed.version, "1.0.0");
        assert!(installed.enabled);
        assert!(store.package_dir("demo.install").join("icon.png").is_file());
        assert_eq!(
            store
                .load_manifest("demo.install")
                .expect("读取 manifest")
                .version,
            "1.0.0"
        );

        let registry = store.load_registry().expect("注册表");
        assert_eq!(registry.plugins.len(), 1);
        assert_eq!(registry.plugins[0].id, "demo.install");

        // 不存在临时目录残留。
        let names: Vec<String> = fs::read_dir(store.root())
            .expect("列目录")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names.iter().all(|name| !name.starts_with(".staging-")),
            "{names:?}"
        );
    }

    #[test]
    fn reinstall_replaces_package_but_preserves_enabled_and_config() {
        let dir = TempDir::new("plugin-reinstall");
        let source = dir.path().join("source");
        write_manifest(&source, "demo.reinstall", "1.0.0");
        let store = PluginStore::new(dir.path().join("plugins"));
        store.install_from_dir(&source).expect("首次安装");
        store.set_enabled("demo.reinstall", false).expect("停用");
        fs::write(store.config_file("demo.reinstall"), b"{\"values\":{}}").expect("写配置");

        write_manifest(&source, "demo.reinstall", "1.1.0");
        store.install_from_dir(&source).expect("更新");
        let registry = store.load_registry().expect("注册表");
        let entry = registry.get("demo.reinstall").expect("条目");
        assert_eq!(entry.version, "1.1.0");
        assert!(!entry.enabled, "更新不应改变启停状态");
        assert!(store.config_file("demo.reinstall").is_file(), "配置应保留");
    }

    fn write_quickjs_manifest(dir: &Path, id: &str, with_main: bool) {
        fs::create_dir_all(dir).expect("创建包目录");
        fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"id":"{id}","kind":"quickjs","apiVersion":1,
                    "name":"QuickJS 插件","version":"1.0.0","interval":30,
                    "permissions":{{"http":{{"hosts":["api.example.com"]}}}}}}"#
            ),
        )
        .expect("写 manifest");
        if with_main {
            fs::write(
                dir.join("main.js"),
                "export function onPoll(ctx, config) {}\n",
            )
            .expect("写入口");
        }
    }

    #[test]
    fn quickjs_packages_install_only_with_the_entry_file() {
        let dir = TempDir::new("plugin-install-quickjs");
        let store = PluginStore::new(dir.path().join("plugins"));

        let missing = dir.path().join("missing");
        write_quickjs_manifest(&missing, "demo.quickjs-missing", false);
        let error = store
            .install_from_dir(&missing)
            .expect_err("缺 main.js 应拒绝");
        assert!(error.0.contains("main.js"), "{error}");
        assert!(!store.plugin_dir("demo.quickjs-missing").exists());

        let source = dir.path().join("source");
        write_quickjs_manifest(&source, "demo.quickjs", true);
        let installed = store.install_from_dir(&source).expect("安装 QuickJS 包");
        assert_eq!(installed.id, "demo.quickjs");
        assert!(store.package_dir("demo.quickjs").join("main.js").is_file());
        assert_eq!(
            store
                .load_manifest("demo.quickjs")
                .expect("读取 manifest")
                .kind,
            crate::core::plugins::manifest::PluginKind::Quickjs
        );
    }

    #[test]
    fn quickjs_zip_without_main_js_is_rejected() {
        let dir = TempDir::new("plugin-install-quickjs-zip");
        let zip_path = dir.path().join("quickjs.zip");
        {
            let file = fs::File::create(&zip_path).expect("创建 zip");
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("manifest.json", options).expect("写条目");
            writer
                .write_all(br#"{"id":"demo.quickjs-zip","kind":"quickjs","apiVersion":1}"#)
                .expect("写 manifest");
            writer.finish().expect("完成 zip");
        }
        let store = PluginStore::new(dir.path().join("plugins"));
        let error = store.install_from_zip(&zip_path).expect_err("缺入口应拒绝");
        assert!(error.0.contains("main.js"), "{error}");
        assert!(!store.plugin_dir("demo.quickjs-zip").exists());
    }

    #[test]
    fn installs_from_zip_and_rejects_missing_manifest() {
        let dir = TempDir::new("plugin-install-zip");
        let zip_path = dir.path().join("plugin.zip");
        {
            let file = fs::File::create(&zip_path).expect("创建 zip");
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer.start_file("manifest.json", options).expect("写条目");
            writer
                .write_all(
                    r#"{"id":"demo.zip","kind":"declarative","apiVersion":1,
                        "name":"Zip 演示","version":"2.0.0","interval":30,
                        "permissions":{"http":{"hosts":["api.example.com"]}},
                        "pipeline":{"steps":[]}}"#
                        .as_bytes(),
                )
                .expect("写 manifest");
            writer.start_file("icon.png", options).expect("写图标");
            writer.write_all(b"png").expect("写图标内容");
            writer.finish().expect("完成 zip");
        }
        let store = PluginStore::new(dir.path().join("plugins"));
        let installed = store.install_from_zip(&zip_path).expect("zip 安装");
        assert_eq!(installed.id, "demo.zip");
        assert!(store
            .package_dir("demo.zip")
            .join("manifest.json")
            .is_file());

        let bad_zip = dir.path().join("bad.zip");
        {
            let file = fs::File::create(&bad_zip).expect("创建 zip");
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("readme.txt", options).expect("写条目");
            writer.write_all(b"no manifest").expect("写内容");
            writer.finish().expect("完成 zip");
        }
        assert!(store.install_from_zip(&bad_zip).is_err());
    }

    #[test]
    fn zip_entries_escaping_the_package_are_rejected() {
        let dir = TempDir::new("plugin-zip-slip");
        let zip_path = dir.path().join("evil.zip");
        {
            let file = fs::File::create(&zip_path).expect("创建 zip");
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("../evil.txt", options).expect("写条目");
            writer.write_all(b"evil").expect("写内容");
            writer.finish().expect("完成 zip");
        }
        let store = PluginStore::new(dir.path().join("plugins"));
        let error = store.install_from_zip(&zip_path).expect_err("应拒绝");
        assert!(error.0.contains("不安全"), "{error}");
        assert!(!dir.path().join("evil.txt").exists());
    }

    #[test]
    fn missing_or_invalid_registry_is_reported() {
        let dir = TempDir::new("plugin-registry");
        let store = PluginStore::new(dir.path().join("plugins"));
        assert!(store
            .load_registry()
            .expect("缺失视为空")
            .plugins
            .is_empty());
        fs::create_dir_all(store.root()).expect("创建插件目录");
        fs::write(store.registry_file(), b"{bad").expect("写坏注册表");
        assert!(store.load_registry().is_err());
        assert!(store.set_enabled("demo.missing", true).is_err());
    }

    #[test]
    fn invalid_manifest_is_rejected_without_leaving_staging_dirs() {
        let dir = TempDir::new("plugin-bad-manifest");
        let source = dir.path().join("source");
        fs::create_dir_all(&source).expect("创建包目录");
        fs::write(
            source.join("manifest.json"),
            br#"{"id":"demo.bad","kind":"declarative","apiVersion":99}"#,
        )
        .expect("写 manifest");
        let store = PluginStore::new(dir.path().join("plugins"));
        assert!(store.install_from_dir(&source).is_err());
        let leftovers: Vec<String> = fs::read_dir(store.root())
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }
}
