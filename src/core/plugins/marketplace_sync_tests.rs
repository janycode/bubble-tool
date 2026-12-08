//! 集市模板与官方插件清单的同步守卫。
//!
//! 直接读取仓库内 `plugins/official/**/manifest.json` 与 `marketplace/index.json` 模板，
//! 断言模板中每个条目都能在官方目录找到对应包，且 `version` 与 HTTP 方法一致。
//! 防止「改了官方清单忘了改模板」让发布产物与随包内容脱节——正是 nacos.monitor
//! 1.1.1 未发布事故的离线可捕获形态。在线侧由 `scripts/check-marketplace-sync.ps1`
//! 补充（模板 → 远程索引）。测试不触网。

use std::path::PathBuf;

use serde_json::Value;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// 官方包发现规则与 [`super::seed`] 的 `discover_package_dirs` 保持一致：
/// 直接含 manifest.json 的目录，或一层子目录下的包（如 weather/open-meteo）。
fn official_manifests() -> Vec<(String, String, Vec<String>, PathBuf)> {
    let root = repo_root().join("plugins").join("official");
    let mut manifests = Vec::new();
    let entries: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("读取 plugins/official")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    for dir in entries {
        if dir.join("manifest.json").is_file() {
            manifests.push(read_manifest(&dir));
            continue;
        }
        let nested: Vec<PathBuf> = std::fs::read_dir(&dir)
            .expect("读取官方分类目录")
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir() && path.join("manifest.json").is_file())
            .collect();
        for dir in nested {
            manifests.push(read_manifest(&dir));
        }
    }
    manifests.sort_by(|a, b| a.0.cmp(&b.0));
    manifests
}

fn read_manifest(dir: &std::path::Path) -> (String, String, Vec<String>, PathBuf) {
    let bytes = std::fs::read(dir.join("manifest.json")).expect("读取 manifest.json");
    let manifest: Value = serde_json::from_slice(&bytes).expect("manifest.json 应为合法 JSON");
    let id = manifest["id"].as_str().expect("manifest id").to_owned();
    let version = manifest["version"]
        .as_str()
        .expect("manifest version")
        .to_owned();
    let mut methods: Vec<String> = manifest["permissions"]["http"]["methods"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .map(|method| method.to_ascii_uppercase())
                .filter(|method| matches!(method.as_str(), "GET" | "POST" | "PUT"))
                .collect()
        })
        .unwrap_or_default();
    methods.sort();
    methods.dedup();
    (id, version, methods, dir.to_path_buf())
}

fn template_entries() -> Vec<(String, String, Vec<String>)> {
    let bytes = std::fs::read(repo_root().join("marketplace").join("index.json"))
        .expect("读取 marketplace/index.json 模板");
    let index: Value = serde_json::from_slice(&bytes).expect("模板应为合法 JSON");
    let mut entries: Vec<(String, String, Vec<String>)> = index["plugins"]
        .as_array()
        .expect("模板 plugins 数组")
        .iter()
        .map(|entry| {
            let mut methods: Vec<String> = entry["permissions"]["http"]["methods"]
                .as_array()
                .map(|values| {
                    values
                        .iter()
                        .filter_map(|value| value.as_str())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            methods.sort();
            (
                entry["id"].as_str().expect("条目 id").to_owned(),
                entry["version"].as_str().expect("条目 version").to_owned(),
                methods,
            )
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

#[test]
fn marketplace_template_matches_official_manifests() {
    let official = official_manifests();
    let template = template_entries();
    assert!(!template.is_empty(), "集市模板不应为空");

    for (id, version, methods) in &template {
        let Some((_, official_version, official_methods, dir)) = official
            .iter()
            .find(|(official_id, _, _, _)| official_id == id)
        else {
            panic!("集市模板条目 {id} 在 plugins/official 下没有对应官方包");
        };
        assert_eq!(
            version,
            official_version,
            "集市模板 {id} 的版本 {version} 与官方清单 {official_version} 不一致（{}）",
            dir.display()
        );
        assert_eq!(
            methods, official_methods,
            "集市模板 {id} 的 HTTP 方法与官方清单不一致",
        );
    }
}
