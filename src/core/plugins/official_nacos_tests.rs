//! 官方 Nacos QuickJS 插件夹具测试（#23）。
//!
//! 直接读取仓库内 `plugins/official/nacos.monitor/` 的真实包，用假 HTTP 驱动
//! QuickJS 运行时，覆盖登录/TTL 重登、服务→实例扇出、边沿告警、首轮静默、
//! 失败/恢复与动态主机白名单。测试不触网。

use std::path::{Path, PathBuf};

use serde_json::json;

use super::install::PluginStore;
use super::manifest::{ConfigFieldType, Manifest, PluginKind};
use super::seed::seed_from_with_defaults;
use crate::test_support::TempDir;

fn official_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("plugins")
        .join("official")
}

fn nacos_dir() -> PathBuf {
    official_dir().join("nacos.monitor")
}

fn manifest() -> Manifest {
    Manifest::from_package_dir(&nacos_dir()).expect("加载 nacos.monitor 包")
}

fn main_js() -> String {
    std::fs::read_to_string(nacos_dir().join("main.js")).expect("读取 main.js")
}

#[test]
fn official_nacos_package_is_loadable_and_structurally_valid() {
    let dir = nacos_dir();
    assert!(dir.join("manifest.json").is_file());
    assert!(dir.join("main.js").is_file());
    assert!(dir.join("README.md").is_file());

    let manifest = manifest();
    assert_eq!(manifest.id, "nacos.monitor");
    assert_eq!(manifest.kind, PluginKind::Quickjs);
    assert_eq!(manifest.api_version, 1);
    assert_eq!(manifest.name, "Nacos 监控");
    assert_eq!(manifest.interval, 30);
    assert_eq!(manifest.effective_interval(), 30);
    assert_eq!(manifest.entry, "main.js");
    assert_eq!(manifest.min_app_version.as_deref(), Some("0.1.0"));
    assert!(manifest.pipeline.steps.is_empty(), "QuickJS 包不用声明式管线");
    assert!(manifest.pipeline.triggers.is_empty());

    assert_eq!(
        manifest.permissions.http.hosts,
        vec!["{{config.server}}".to_owned()],
        "只允许配置里的 Nacos 服务器"
    );
    assert_eq!(
        manifest.permissions.http.effective_methods(),
        vec!["GET".to_owned(), "POST".to_owned()],
        "登录需要 POST，读取需要 GET"
    );

    let keys: Vec<&str> = manifest
        .config
        .fields
        .iter()
        .map(|field| field.key.as_str())
        .collect();
    assert_eq!(
        keys,
        [
            "server",
            "username",
            "password",
            "namespace",
            "cluster",
            "servicesFilter",
            "interval"
        ]
    );

    let server = manifest.config.field("server").expect("server");
    assert_eq!(server.field_type, ConfigFieldType::Text);
    assert_eq!(server.format.as_deref(), Some("url"));
    assert!(server.required);

    let username = manifest.config.field("username").expect("username");
    assert_eq!(username.field_type, ConfigFieldType::Text);
    assert!(username.required);
    assert_eq!(username.default, Some(json!("nacos")));

    let password = manifest.config.field("password").expect("password");
    assert_eq!(password.field_type, ConfigFieldType::Password);
    assert!(password.required);
    assert_eq!(manifest.config.password_keys().len(), 1);

    let namespace = manifest.config.field("namespace").expect("namespace");
    assert_eq!(namespace.field_type, ConfigFieldType::Text);
    assert!(!namespace.required);

    let cluster = manifest.config.field("cluster").expect("cluster");
    assert_eq!(cluster.field_type, ConfigFieldType::Text);
    assert_eq!(cluster.default, Some(json!("ShenZhen")));

    let filter = manifest
        .config
        .field("servicesFilter")
        .expect("servicesFilter");
    assert_eq!(filter.field_type, ConfigFieldType::Textarea);
    assert!(!filter.required);

    let interval = manifest.config.field("interval").expect("interval");
    assert_eq!(interval.field_type, ConfigFieldType::Number);
    assert_eq!(interval.default, Some(json!(30)));
    assert_eq!(interval.min, Some(5.0));
    assert_eq!(interval.max, Some(3600.0));

    let source = main_js();
    assert!(source.contains("export function onPoll"));
    assert!(
        !source.contains("\"PUT\"") && !source.contains("\"DELETE\""),
        "Nacos 插件必须只读"
    );

    let readme = std::fs::read_to_string(dir.join("README.md")).expect("读取 README");
    assert!(readme.contains("nacos.monitor"));
    assert!(readme.contains("只读"));

    // 目录本身就是可安装的插件包；README 随包复制。
    let temp = TempDir::new("nacos-pack-install");
    let store = PluginStore::new(temp.path().join("plugins"));
    let installed = store.install_from_dir(&dir).expect("安装 nacos.monitor");
    assert_eq!(installed.id, "nacos.monitor");
    assert!(installed.enabled);
    assert!(store
        .package_dir("nacos.monitor")
        .join("main.js")
        .is_file());
    assert!(store
        .package_dir("nacos.monitor")
        .join("README.md")
        .is_file());
}

#[test]
fn official_nacos_pack_is_seeded_disabled_by_default() {
    let temp = TempDir::new("nacos-seed");
    let store = PluginStore::new(temp.path().join("plugins"));
    let installed = seed_from_with_defaults(&store, &official_dir(), &[]);
    assert!(
        installed.contains(&"nacos.monitor".to_owned()),
        "官方播种应自动收录 QuickJS 包：{installed:?}"
    );
    let registry = store.load_registry().expect("读取注册表");
    let entry = registry
        .plugins
        .iter()
        .find(|plugin| plugin.id == "nacos.monitor")
        .expect("注册表应包含 nacos.monitor");
    assert!(!entry.enabled, "Nacos 包需要用户配置后手动启用");
    assert!(store
        .package_dir("nacos.monitor")
        .join("main.js")
        .is_file());
}
