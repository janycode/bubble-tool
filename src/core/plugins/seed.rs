//! 官方声明式插件首次播种（#21）。
//!
//! 应用启动时把随包分发的官方插件安装到用户插件目录；已安装的保留用户启停选择，
//! 新安装的仅默认启用免 Key 的 Open-Meteo 天气包，其余等用户在设置页配置后再开。
//! 播种失败只记日志，不影响应用启动。

use std::path::{Path, PathBuf};

use tracing::{info, warn};

use crate::core::plugins::install::PluginStore;
use crate::core::plugins::manifest::Manifest;

/// 新安装时默认启用的官方插件。
pub const DEFAULT_ENABLED: &[&str] = &["official.weather-open-meteo"];

/// 官方包目录环境变量（便携/安装器可用它指向捆绑目录）。
pub const OFFICIAL_DIR_ENV: &str = "BUBBLETOOL_OFFICIAL_PLUGINS_DIR";

/// 播种官方插件，返回本次新安装的插件 id。
pub fn seed_official_packages(store: &PluginStore) -> Vec<String> {
    let Some(source) = discover_source_dir() else {
        return Vec::new();
    };
    seed_from_with_defaults(store, &source, DEFAULT_ENABLED)
}

/// 实际播种逻辑：来源目录 + 默认启用清单（测试可注入）。
pub fn seed_from_with_defaults(
    store: &PluginStore,
    source: &Path,
    default_enabled: &[&str],
) -> Vec<String> {
    let registry = store.load_registry().unwrap_or_default();
    let installed_version = |id: &str| {
        registry
            .plugins
            .iter()
            .find(|plugin| plugin.id == id)
            .map(|plugin| plugin.version.clone())
    };

    let mut installed = Vec::new();
    for package in discover_package_dirs(source) {
        let manifest = match Manifest::from_package_dir(&package) {
            Ok(manifest) => manifest,
            Err(error) => {
                warn!(package = %package.display(), error = %error.0, "官方插件解析失败");
                continue;
            }
        };
        if let Some(current) = installed_version(&manifest.id) {
            // 已安装的官方包仅在随包版本更新时覆盖（保留配置、状态与启停）；
            // 用户经集市升级到更新版本时不被随包降级。
            if !is_newer_version(&manifest.version, &current) {
                continue;
            }
            info!(
                plugin = %manifest.id,
                from = %current,
                to = %manifest.version,
                "官方插件随应用包更新"
            );
        }
        match store.install_from_dir(&package) {
            Ok(entry) => {
                let enable = default_enabled.contains(&entry.id.as_str());
                if entry.enabled != enable {
                    if let Err(error) = store.set_enabled(&entry.id, enable) {
                        warn!(plugin = %entry.id, %error, "设置官方插件默认启停失败");
                    }
                }
                info!(plugin = %entry.id, enabled = enable, "官方插件已安装");
                installed.push(entry.id);
            }
            Err(error) => {
                warn!(package = %package.display(), error = %error.0, "官方插件安装失败");
            }
        }
    }
    installed
}

/// 随包版本是否比已安装版本更新；无法按 semver 解析时退化为字符串不同。
fn is_newer_version(bundled: &str, installed: &str) -> bool {
    match (
        semver::Version::parse(bundled),
        semver::Version::parse(installed),
    ) {
        (Ok(bundled), Ok(installed)) => bundled > installed,
        _ => bundled != installed,
    }
}

/// 查找官方包来源目录：环境变量 > exe 同级 plugins/official > 源码树（开发期）。
pub fn discover_source_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(OFFICIAL_DIR_ENV).map(PathBuf::from) {
        if dir.is_dir() {
            return Some(dir);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let dir = parent.join("plugins").join("official");
            if dir.is_dir() {
                return Some(dir);
            }
        }
    }
    let dev = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("plugins")
        .join("official");
    dev.is_dir().then_some(dev)
}

/// 包目录：目录下直接有 manifest.json，或一层子目录（如 weather/open-meteo）。
fn discover_package_dirs(source: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(source) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    let mut packages = Vec::new();
    for dir in dirs {
        if dir.join("manifest.json").is_file() {
            packages.push(dir);
            continue;
        }
        if let Ok(children) = std::fs::read_dir(&dir) {
            let mut nested: Vec<PathBuf> = children
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir() && path.join("manifest.json").is_file())
                .collect();
            nested.sort();
            packages.extend(nested);
        }
    }
    packages
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn write_package(root: &Path, id: &str) {
        let dir = root.join(id.split('.').next_back().unwrap_or(id));
        std::fs::create_dir_all(&dir).expect("创建包目录");
        let manifest = format!(
            concat!(
                "{{",
                "\"id\":\"{id}\",\"kind\":\"declarative\",\"apiVersion\":1,",
                "\"name\":\"{id}\",\"version\":\"1.0.0\",\"interval\":60,",
                "\"permissions\":{{\"http\":{{\"hosts\":[\"api.example.com\"],",
                "\"methods\":[\"GET\"]}}}},",
                "\"config\":{{\"fields\":[]}},",
                "\"pipeline\":{{\"steps\":[{{\"request\":{{\"url\":\"https://api.example.com/x\"}},",
                "\"capture\":{{}}}}],\"triggers\":[]}}",
                "}}"
            ),
            id = id
        );
        std::fs::write(dir.join("manifest.json"), manifest).expect("写入 manifest");
    }

    #[test]
    fn seeds_packages_and_only_enables_the_default_weather_pack() {
        let source = TempDir::new("official-source");
        write_package(source.path(), "official.weather-open-meteo");
        write_package(source.path(), "ai.deepseek-balance");
        let store = PluginStore::new(TempDir::new("official-store").path().to_path_buf());

        let installed =
            seed_from_with_defaults(&store, source.path(), &["official.weather-open-meteo"]);
        assert_eq!(installed.len(), 2);

        let registry = store.load_registry().expect("读取注册表");
        let weather = registry
            .plugins
            .iter()
            .find(|plugin| plugin.id == "official.weather-open-meteo")
            .expect("天气包");
        assert!(weather.enabled, "免 Key 天气包默认启用");
        let ai = registry
            .plugins
            .iter()
            .find(|plugin| plugin.id == "ai.deepseek-balance")
            .expect("AI 包");
        assert!(!ai.enabled, "需要 Key 的包默认停用");

        let again =
            seed_from_with_defaults(&store, source.path(), &["official.weather-open-meteo"]);
        assert!(again.is_empty(), "已安装的包不应重复报告");
        assert!(
            !store
                .load_registry()
                .expect("读取注册表")
                .plugins
                .iter()
                .find(|plugin| plugin.id == "ai.deepseek-balance")
                .expect("AI 包")
                .enabled,
            "重复播种不改变用户启停选择"
        );

        let mut registry = store.load_registry().expect("读取注册表");
        if let Some(weather) = registry
            .plugins
            .iter_mut()
            .find(|plugin| plugin.id == "official.weather-open-meteo")
        {
            weather.version = "9.0.0".to_owned();
        }
        store.save_registry(&registry).expect("保存注册表");
        let _ = seed_from_with_defaults(&store, source.path(), &["official.weather-open-meteo"]);
        assert_eq!(
            store
                .load_registry()
                .expect("读取注册表")
                .plugins
                .iter()
                .find(|plugin| plugin.id == "official.weather-open-meteo")
                .expect("天气包")
                .version,
            "9.0.0",
            "随包播种不应覆盖已安装版本"
        );
    }

    fn write_quickjs_package(root: &Path, id: &str) {
        let dir = root.join(id.split('.').next_back().unwrap_or(id));
        std::fs::create_dir_all(&dir).expect("创建包目录");
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"id":"{id}","kind":"quickjs","apiVersion":1,
                    "name":"{id}","version":"1.0.0","interval":30,
                    "permissions":{{"http":{{"hosts":["api.example.com"]}}}}}}"#
            ),
        )
        .expect("写入 manifest");
        std::fs::write(dir.join("main.js"), "export function onPoll() {}\n").expect("写入入口");
    }

    #[test]
    fn newer_bundled_version_updates_an_installed_official_package() {
        let source = TempDir::new("official-update-source");
        write_package(source.path(), "official.demo");
        let store = PluginStore::new(TempDir::new("official-update-store").path().to_path_buf());
        seed_from_with_defaults(&store, source.path(), &[]);
        assert_eq!(
            store
                .load_registry()
                .expect("注册表")
                .get("official.demo")
                .expect("已安装")
                .version,
            "1.0.0"
        );

        // 随包版本升级后再次播种：应覆盖包内容并更新注册表版本。
        let package = source.path().join("demo");
        let manifest = std::fs::read_to_string(package.join("manifest.json")).expect("manifest");
        std::fs::write(
            package.join("manifest.json"),
            manifest.replace("\"version\":\"1.0.0\"", "\"version\":\"2.0.0\""),
        )
        .expect("改版本");
        std::fs::write(package.join("main.txt"), "updated").expect("写包文件");

        let installed = seed_from_with_defaults(&store, source.path(), &[]);
        assert_eq!(installed, vec!["official.demo".to_owned()], "更新也应报告");
        let registry = store.load_registry().expect("注册表");
        assert_eq!(
            registry.get("official.demo").expect("已安装").version,
            "2.0.0"
        );
        assert_eq!(
            std::fs::read_to_string(store.package_dir("official.demo").join("main.txt"))
                .expect("包文件"),
            "updated",
            "包内容应随新版本刷新"
        );
    }

    #[test]
    fn seeds_quickjs_packages_with_main_js() {
        let source = TempDir::new("official-quickjs-source");
        write_quickjs_package(source.path(), "official.quickjs-demo");
        let store = PluginStore::new(TempDir::new("official-quickjs-store").path().to_path_buf());

        let installed = seed_from_with_defaults(&store, source.path(), &["official.quickjs-demo"]);
        assert_eq!(installed, vec!["official.quickjs-demo".to_owned()]);
        let registry = store.load_registry().expect("读取注册表");
        let entry = registry
            .plugins
            .iter()
            .find(|plugin| plugin.id == "official.quickjs-demo")
            .expect("QuickJS 包");
        assert!(entry.enabled, "默认启用清单应兼容 quickjs 包");
        assert!(store
            .package_dir("official.quickjs-demo")
            .join("main.js")
            .is_file());
    }

    #[test]
    fn nested_package_directories_are_discovered() {
        let source = TempDir::new("official-nested");
        let weather = source.path().join("weather");
        std::fs::create_dir_all(weather.join("open-meteo")).expect("创建嵌套目录");
        write_package(&weather, "official.weather-open-meteo");
        let packages = discover_package_dirs(source.path());
        assert_eq!(packages.len(), 1);
        assert!(packages[0].ends_with("weather-open-meteo"));
    }
}
