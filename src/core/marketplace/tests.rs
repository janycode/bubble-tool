//! 集市模块测试：版本比较、索引解析、签名校验、状态合并、安装/卸载流程。

use std::cmp::Ordering;

use ed25519_dalek::Signer;
use serde_json::json;

use super::fixtures::{
    client_with, encode_hex, entry_for_zip, entry_value, fake_with_index, index_bytes, package_zip,
    signing_key, temp_package_files, write_package_dir, zip_bytes, FakeTransport, TEST_INDEX_URL,
};
use super::*;
use crate::test_support::TempDir;

#[test]
fn compares_simple_semver_numerically() {
    assert_eq!(compare_versions("1.0.0", "1.0.1"), Some(Ordering::Less));
    assert_eq!(
        compare_versions("1.2.0", "1.10.0"),
        Some(Ordering::Less),
        "按数字比较而不是字典序"
    );
    assert_eq!(compare_versions("1.0", "1.0.0"), Some(Ordering::Equal));
    assert_eq!(
        compare_versions("1.0.0-beta", "1.0.0"),
        Some(Ordering::Equal),
        "简单 semver 忽略预发布后缀"
    );
    assert_eq!(compare_versions("2.0.0", "1.9.9"), Some(Ordering::Greater));
    assert_eq!(compare_versions("dev", "1.0.0"), None);
    assert_eq!(compare_versions("1.0.0", ""), None);
}

#[test]
fn sha256_matches_known_vector() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert!(is_sha256_hex(&"a".repeat(64)));
    assert!(is_sha256_hex(&"A".repeat(64)));
    assert!(!is_sha256_hex(&"a".repeat(63)));
    assert!(!is_sha256_hex(&"g".repeat(64)));
}

#[test]
fn resolves_index_url_from_override_or_default() {
    assert_eq!(
        resolve_index_url(Some("https://mirror.example/index.json")),
        "https://mirror.example/index.json"
    );
    assert_eq!(
        resolve_index_url(Some("  https://mirror.example/index.json  ")),
        "https://mirror.example/index.json"
    );
    assert_eq!(resolve_index_url(Some("   ")), DEFAULT_INDEX_URL);
    assert_eq!(resolve_index_url(None), DEFAULT_INDEX_URL);
}

#[test]
fn index_parses_entries_and_normalizes_fields() {
    let sha = "A".repeat(64);
    let bytes = index_bytes(&[entry_value(
        "demo.one",
        "1.0.0",
        "https://market.example/one.zip",
        &sha,
        123,
    )]);
    let index = MarketplaceIndex::from_json(&bytes).expect("解析索引");
    assert_eq!(index.generated_at.as_deref(), Some("2026-12-01T00:00:00Z"));
    let entry = index.entry("demo.one").expect("条目");
    assert_eq!(entry.kind, PluginKind::Declarative);
    assert_eq!(entry.sha256, sha.to_lowercase());
    assert_eq!(entry.permissions.http.methods, vec!["GET", "POST"]);
    let summary = entry.permission_summary();
    assert_eq!(summary.hosts, vec!["api.example.com"]);
    assert_eq!(summary.dynamic_hosts, vec!["{{config.server}}"]);
    assert_eq!(summary.methods, vec!["GET", "POST"]);
}

#[test]
fn index_rejects_unsupported_schema_duplicates_and_bad_fields() {
    let sha = "a".repeat(64);
    let schema_two = json!({"schema": 2, "plugins": []}).to_string().into_bytes();
    let error = MarketplaceIndex::from_json(&schema_two).expect_err("schema 2 应拒绝");
    assert_eq!(error.code(), "index");
    assert!(error.message().contains("版本"), "{error}");

    let entry = entry_value("demo.one", "1.0.0", "https://x.example/one.zip", &sha, 1);
    let duplicate = index_bytes(&[entry.clone(), entry]);
    assert!(MarketplaceIndex::from_json(&duplicate)
        .expect_err("重复 id 应拒绝")
        .message()
        .contains("重复"));

    let bad_sha = index_bytes(&[entry_value(
        "demo.one",
        "1.0.0",
        "https://x.example/one.zip",
        "xyz",
        1,
    )]);
    assert!(MarketplaceIndex::from_json(&bad_sha)
        .expect_err("坏 sha 应拒绝")
        .message()
        .contains("sha256"));

    let bad_url = index_bytes(&[entry_value(
        "demo.one",
        "1.0.0",
        "ftp://x.example/one.zip",
        &sha,
        1,
    )]);
    assert!(MarketplaceIndex::from_json(&bad_url)
        .expect_err("非 http 地址应拒绝")
        .message()
        .contains("http"));

    let bad_id = index_bytes(&[entry_value(
        "Demo.One",
        "1.0.0",
        "https://x.example/one.zip",
        &sha,
        1,
    )]);
    assert_eq!(
        MarketplaceIndex::from_json(&bad_id)
            .expect_err("大写 id 应拒绝")
            .code(),
        "index"
    );

    let bad_version = index_bytes(&[entry_value(
        "demo.one",
        "1.0.x",
        "https://x.example/one.zip",
        &sha,
        1,
    )]);
    assert!(MarketplaceIndex::from_json(&bad_version)
        .expect_err("坏版本号应拒绝")
        .message()
        .contains("version"));
}

#[test]
fn verifies_raw_hex_and_base64_signatures() {
    let key = signing_key(7);
    let payload = index_bytes(&[]);
    let signature = key.sign(&payload);
    let raw = signature.to_bytes().to_vec();
    assert!(
        verify_index_signature(&payload, &raw, &key.verifying_key()).is_ok(),
        "64 字节二进制签名"
    );

    let hex_text = encode_hex(&raw).into_bytes();
    assert!(
        verify_index_signature(&payload, &hex_text, &key.verifying_key()).is_ok(),
        "十六进制文本签名"
    );

    let base64_text = base64::engine::general_purpose::STANDARD
        .encode(&raw)
        .into_bytes();
    assert!(
        verify_index_signature(&payload, &base64_text, &key.verifying_key()).is_ok(),
        "base64 文本签名"
    );

    // 带首尾空白的签名文件也接受。
    let padded = format!("\n  {}\n", encode_hex(&raw)).into_bytes();
    assert!(verify_index_signature(&payload, &padded, &key.verifying_key()).is_ok());
}

#[test]
fn signer_tool_output_is_accepted_by_the_index_verifier() {
    let key = signing_key(7);
    let payload = index_bytes(&[]);
    let signature = bubble_tool::signing::sign_bytes(&key, &payload);
    for (label, text) in [
        ("hex", bubble_tool::signing::signature_hex(&signature)),
        ("base64", bubble_tool::signing::signature_base64(&signature)),
    ] {
        verify_index_signature(&payload, text.as_bytes(), &key.verifying_key()).unwrap_or_else(
            |error| panic!("bubble-sign 的 {label} 签名应被集市客户端接受：{error}"),
        );
    }
    verify_index_signature(&payload, &signature.to_bytes(), &key.verifying_key())
        .expect("bubble-sign 的 raw 签名应被集市客户端接受");
}

#[test]
fn rejects_tampered_payload_foreign_signature_and_garbage() {
    let key = signing_key(7);
    let payload = index_bytes(&[]);
    let signature = key.sign(&payload).to_bytes().to_vec();

    let mut tampered = payload.clone();
    tampered[0] ^= 0x01;
    let error = verify_index_signature(&tampered, &signature, &key.verifying_key())
        .expect_err("篡改索引应拒绝");
    assert_eq!(error.code(), "signature");

    let foreign = signing_key(9);
    assert!(
        verify_index_signature(&payload, &signature, &foreign.verifying_key()).is_err(),
        "别的密钥签名应拒绝"
    );
    assert!(decode_signature(b"not-a-signature").is_err());
    assert!(decode_signature(b"").is_err());
}

#[test]
fn embedded_public_key_is_valid() {
    assert!(
        parse_public_key(MARKETPLACE_PUBLIC_KEY_HEX).is_ok(),
        "内嵌公钥应可解析"
    );
}

#[test]
fn merges_registry_state_into_index_order() {
    let sha = "a".repeat(64);
    let bytes = index_bytes(&[
        entry_value("demo.new", "1.0.0", "https://x.example/a.zip", &sha, 1),
        entry_value("demo.old", "1.0.0", "https://x.example/b.zip", &sha, 1),
        entry_value("demo.same", "2.0.0", "https://x.example/c.zip", &sha, 1),
    ]);
    let index = MarketplaceIndex::from_json(&bytes).expect("解析索引");
    let mut registry = InstalledRegistry::default();
    registry.plugins.push(InstalledPlugin {
        id: "demo.old".to_owned(),
        version: "0.9.0".to_owned(),
        enabled: true,
        installed_at_unix: None,
        source: Some("marketplace".to_owned()),
        name: None,
    });
    registry.plugins.push(InstalledPlugin {
        id: "demo.same".to_owned(),
        version: "2.0.0".to_owned(),
        enabled: false,
        installed_at_unix: None,
        source: None,
        name: None,
    });

    let listings = merge_listings(&index, &registry);
    assert_eq!(listings.len(), 3);
    assert_eq!(listings[0].entry.id, "demo.new");
    assert_eq!(listings[0].state, InstallState::NotInstalled);
    assert!(listings[0].can_install() && !listings[0].can_uninstall());
    assert_eq!(
        listings[1].state,
        InstallState::UpdateAvailable {
            installed_version: "0.9.0".to_owned()
        }
    );
    assert!(listings[1].can_update());
    assert_eq!(listings[2].state, InstallState::Installed);
    assert!(listings[2].can_uninstall());
    assert!(!listings[2].can_install());
    assert_eq!(
        listings[2].entry.id, "demo.same",
        "列表保持索引顺序而不是注册表顺序"
    );
}

#[test]
fn uninstall_removes_package_and_registry_but_keeps_config_and_state() {
    let dir = TempDir::new("market-uninstall");
    let source = dir.path().join("source");
    write_package_dir(&source, "demo.uninstall", "1.0.0");
    let store = PluginStore::new(dir.path().join("plugins"));
    store.install_from_dir(&source).expect("安装");
    std::fs::write(store.config_file("demo.uninstall"), b"{}").expect("写配置");
    std::fs::write(store.state_file("demo.uninstall"), b"{}").expect("写状态");

    uninstall_plugin(&store, "demo.uninstall").expect("卸载");
    assert!(!store.package_dir("demo.uninstall").exists(), "包应删除");
    assert!(
        store
            .load_registry()
            .expect("注册表")
            .get("demo.uninstall")
            .is_none(),
        "注册表项应删除"
    );
    assert!(store.config_file("demo.uninstall").is_file(), "配置应保留");
    assert!(store.state_file("demo.uninstall").is_file(), "状态应保留");

    let error = uninstall_plugin(&store, "demo.uninstall").expect_err("重复卸载应失败");
    assert_eq!(error.code(), "not_installed");
}

#[test]
fn fetch_index_verifies_signature_and_parses_entries() {
    let key = signing_key(3);
    let zip = package_zip("demo.client", "1.0.0", json!([]));
    let zip_url = "https://market.example/demo.client-1.0.0.zip";
    let entry = entry_for_zip("demo.client", "1.0.0", zip_url, &zip);
    let fake = fake_with_index(&key, &[entry], vec![(zip_url, zip)]);
    let dir = TempDir::new("market-fetch");
    let store = PluginStore::new(dir.path().join("plugins"));
    let client = client_with(store, fake, Some(&key));

    let index = client.fetch_index().expect("拉取并验签");
    assert_eq!(index.plugins.len(), 1);
    assert_eq!(index.plugins[0].id, "demo.client");
}

#[test]
fn fetch_index_rejects_tampered_index_before_parsing() {
    let key = signing_key(3);
    let signed = index_bytes(&[entry_value(
        "demo.one",
        "1.0.0",
        "https://market.example/one.zip",
        &"a".repeat(64),
        1,
    )]);
    let mut tampered = signed.clone();
    let position = signed
        .windows(b"demo.one".len())
        .position(|window| window == b"demo.one")
        .expect("找到 id");
    tampered[position] = b'D';
    let signature = key.sign(&signed).to_bytes().to_vec();
    let fake = FakeTransport::default()
        .with(TEST_INDEX_URL, tampered)
        .with(
            &format!("{TEST_INDEX_URL}.sig"),
            encode_hex(&signature).into_bytes(),
        );
    let dir = TempDir::new("market-tampered");
    let store = PluginStore::new(dir.path().join("plugins"));
    let client = client_with(store, fake, Some(&key));

    let error = client.fetch_index().expect_err("篡改索引应拒绝");
    assert_eq!(error.code(), "signature");
}

#[test]
fn fetch_index_reports_offline_and_placeholder_key() {
    let key = signing_key(3);
    let offline = FakeTransport::default().with_error(TEST_INDEX_URL, "网络不可达");
    let dir = TempDir::new("market-offline");
    let store = PluginStore::new(dir.path().join("plugins"));
    let client = client_with(store.clone(), offline, Some(&key));
    let error = client.fetch_index().expect_err("离线应报错");
    assert_eq!(error.code(), "fetch");

    let pending = FakeTransport::default();
    let client = client_with(store, pending, None);
    let error = client.fetch_index().expect_err("占位公钥应拒绝");
    assert_eq!(error.code(), "public_key");
    assert!(
        client_with(
            PluginStore::new(dir.path().join("plugins2")),
            FakeTransport::default(),
            None
        )
        .fetch_index()
        .is_err(),
        "无公钥不应触网"
    );
}

#[test]
fn prepare_install_exposes_permissions_and_installs_after_confirmation() {
    let key = signing_key(3);
    let zip = package_zip(
        "demo.client",
        "1.0.0",
        json!([
            {"key": "apiKey", "label": "API Key", "type": "password", "required": true}
        ]),
    );
    let zip_url = "https://market.example/demo.client-1.0.0.zip";
    let entry = entry_for_zip("demo.client", "1.0.0", zip_url, &zip);
    let fake = fake_with_index(&key, &[entry], vec![(zip_url, zip)]);
    let dir = TempDir::new("market-install");
    let store = PluginStore::new(dir.path().join("plugins"));
    let client = client_with(store.clone(), fake, Some(&key));

    let index = client.fetch_index().expect("拉取索引");
    let entry = index.entry("demo.client").expect("条目").clone();
    let prepared = client.prepare_install(&entry).expect("下载并校验");
    let view = prepared.permission_view();
    assert_eq!(view.id, "demo.client");
    assert_eq!(view.version, "1.0.0");
    assert_eq!(view.hosts, vec!["api.example.com"]);
    assert_eq!(view.dynamic_hosts, vec!["{{config.server}}"]);
    assert_eq!(view.methods, vec!["GET", "POST"]);
    assert_eq!(view.password_fields, vec!["API Key"], "应展示密码字段标签");
    assert_eq!(
        temp_package_files(store.root()).len(),
        1,
        "确认前保留一个临时安装包"
    );

    let installed = client.complete_install(prepared).expect("确认后安装");
    assert_eq!(installed.id, "demo.client");
    assert_eq!(installed.version, "1.0.0");
    assert!(installed.enabled, "集市新安装插件默认启用");
    assert!(
        store
            .package_dir("demo.client")
            .join("manifest.json")
            .is_file(),
        "包内容应落盘"
    );
    let registry = store.load_registry().expect("注册表");
    assert_eq!(
        registry
            .get("demo.client")
            .expect("注册表项")
            .source
            .as_deref(),
        Some("zip")
    );
    assert!(
        temp_package_files(store.root()).is_empty(),
        "安装完成应清理临时包"
    );
}

#[test]
fn prepared_install_is_cleaned_up_when_cancelled() {
    let key = signing_key(3);
    let zip = package_zip("demo.cancel", "1.0.0", json!([]));
    let zip_url = "https://market.example/demo.cancel-1.0.0.zip";
    let entry = entry_for_zip("demo.cancel", "1.0.0", zip_url, &zip);
    let fake = fake_with_index(&key, &[entry], vec![(zip_url, zip)]);
    let dir = TempDir::new("market-cancel");
    let store = PluginStore::new(dir.path().join("plugins"));
    let client = client_with(store.clone(), fake, Some(&key));
    let index = client.fetch_index().expect("拉取索引");
    let prepared = client
        .prepare_install(index.entry("demo.cancel").expect("条目"))
        .expect("准备安装");
    assert_eq!(temp_package_files(store.root()).len(), 1);
    drop(prepared);
    assert!(
        temp_package_files(store.root()).is_empty(),
        "取消确认应清理临时包"
    );
    assert!(store.load_registry().expect("注册表").plugins.is_empty());
}

#[test]
fn prepare_install_rejects_checksum_and_size_mismatch() {
    let key = signing_key(3);
    let zip = package_zip("demo.bad", "1.0.0", json!([]));
    let zip_url = "https://market.example/demo.bad-1.0.0.zip";
    let dir = TempDir::new("market-bad-hash");
    let store = PluginStore::new(dir.path().join("plugins"));

    // 长度正确但内容错误的 sha 与错误大小。
    let bad_sha = entry_value(
        "demo.bad",
        "1.0.0",
        zip_url,
        &"b".repeat(64),
        zip.len() as u64,
    );
    let fake = fake_with_index(&key, &[bad_sha], vec![(zip_url, zip.clone())]);
    let client = client_with(store.clone(), fake, Some(&key));
    let index = client.fetch_index().expect("拉取索引");
    let error = client
        .prepare_install(index.entry("demo.bad").expect("条目"))
        .expect_err("错误 sha 应拒绝");
    assert_eq!(error.code(), "checksum");
    assert!(temp_package_files(store.root()).is_empty());

    let bad_size = entry_value(
        "demo.bad",
        "1.0.0",
        zip_url,
        &sha256_hex(&zip),
        zip.len() as u64 + 1,
    );
    let fake = fake_with_index(&key, &[bad_size], vec![(zip_url, zip)]);
    let client = client_with(store.clone(), fake, Some(&key));
    let index = client.fetch_index().expect("拉取索引");
    let error = client
        .prepare_install(index.entry("demo.bad").expect("条目"))
        .expect_err("大小不一致应拒绝");
    assert_eq!(error.code(), "size");
}

#[test]
fn prepare_install_rejects_mismatched_package_identity() {
    let key = signing_key(3);
    let zip = package_zip("demo.real", "1.0.0", json!([]));
    let zip_url = "https://market.example/demo.real-1.0.0.zip";
    let dir = TempDir::new("market-mismatch");
    let store = PluginStore::new(dir.path().join("plugins"));
    let entry = entry_value(
        "demo.claimed",
        "1.0.0",
        zip_url,
        &sha256_hex(&zip),
        zip.len() as u64,
    );
    let fake = fake_with_index(&key, &[entry], vec![(zip_url, zip.clone())]);
    let client = client_with(store.clone(), fake, Some(&key));
    let index = client.fetch_index().expect("拉取索引");
    let error = client
        .prepare_install(index.entry("demo.claimed").expect("条目"))
        .expect_err("id 不一致应拒绝");
    assert_eq!(error.code(), "package");
    assert!(error.message().contains("不一致"), "{error}");

    // 版本不一致。
    let version_entry = entry_value(
        "demo.real",
        "1.1.0",
        zip_url,
        &sha256_hex(&zip),
        zip.len() as u64,
    );
    let fake = fake_with_index(&key, &[version_entry], vec![(zip_url, zip.clone())]);
    let client = client_with(store.clone(), fake, Some(&key));
    let index = client.fetch_index().expect("拉取索引");
    let error = client
        .prepare_install(index.entry("demo.real").expect("条目"))
        .expect_err("版本不一致应拒绝");
    assert_eq!(error.code(), "package");

    // 需要更高版本的应用。
    let mut requiring = entry_value(
        "demo.real",
        "1.0.0",
        zip_url,
        &sha256_hex(&zip),
        zip.len() as u64,
    );
    requiring["minAppVersion"] = json!("99.0.0");
    let fake = fake_with_index(&key, &[requiring], vec![(zip_url, zip)]);
    let client = client_with(store, fake, Some(&key));
    let index = client.fetch_index().expect("拉取索引");
    let error = client
        .prepare_install(index.entry("demo.real").expect("条目"))
        .expect_err("应用版本不足应拒绝");
    assert_eq!(error.code(), "package");
    assert!(error.message().contains("需要应用版本"), "{error}");
}

#[test]
fn index_accepts_put_methods_declared_by_quickjs_packages() {
    let sha = "b".repeat(64);
    let mut entry = entry_value(
        "demo.write",
        "1.1.1",
        "https://x.example/write.zip",
        &sha,
        1,
    );
    entry["kind"] = json!("quickjs");
    entry["permissions"]["http"]["methods"] = json!(["GET", "POST", "PUT"]);
    let index = MarketplaceIndex::from_json(&index_bytes(&[entry])).expect("索引应接受 PUT");
    let entry = index.entry("demo.write").expect("条目");
    assert_eq!(entry.permissions.http.methods, vec!["GET", "POST", "PUT"]);
    assert_eq!(
        entry.permission_summary().methods,
        vec!["GET", "POST", "PUT"],
        "权限确认页应展示写方法"
    );

    let mut bad = entry_value("demo.bad", "1.0.0", "https://x.example/bad.zip", &sha, 1);
    bad["permissions"]["http"]["methods"] = json!(["DELETE"]);
    let error = MarketplaceIndex::from_json(&index_bytes(&[bad])).expect_err("DELETE 应拒绝");
    assert!(error.message().contains("GET/POST/PUT"), "{error}");
}

#[test]
fn prepare_install_accepts_put_parity_between_index_and_manifest() {
    let key = signing_key(3);
    let manifest = json!({
        "id": "demo.write",
        "kind": "quickjs",
        "apiVersion": 1,
        "name": "写插件",
        "version": "1.1.1",
        "interval": 30,
        "entry": "main.js",
        "config": {"fields": [{"key": "server", "label": "服务器", "type": "text", "format": "url"}]},
        "permissions": {
            "http": {
                "hosts": ["api.example.com", "{{config.server}}"],
                "methods": ["GET", "POST", "PUT"]
            }
        }
    });
    let zip = zip_bytes(&[
        ("manifest.json", manifest.to_string().into_bytes()),
        ("main.js", b"export function onPoll() {}".to_vec()),
    ]);
    let zip_url = "https://market.example/demo.write-1.1.1.zip";
    let mut entry = entry_for_zip("demo.write", "1.1.1", zip_url, &zip);
    entry["kind"] = json!("quickjs");
    entry["permissions"]["http"]["methods"] = json!(["GET", "POST", "PUT"]);
    let fake = fake_with_index(&key, &[entry], vec![(zip_url, zip)]);
    let dir = TempDir::new("market-put-parity");
    let store = PluginStore::new(dir.path().join("plugins"));
    let client = client_with(store, fake, Some(&key));
    let index = client.fetch_index().expect("拉取索引");
    let prepared = client
        .prepare_install(index.entry("demo.write").expect("条目"))
        .expect("索引与清单方法一致时应通过");
    assert_eq!(prepared.permission_view().version, "1.1.1");
    assert_eq!(
        prepared.permission_view().methods,
        vec!["GET", "POST", "PUT"]
    );
}

#[test]
fn prepare_install_reports_download_failure() {
    let key = signing_key(3);
    let zip = package_zip("demo.download", "1.0.0", json!([]));
    let zip_url = "https://market.example/demo.download-1.0.0.zip";
    let entry = entry_for_zip("demo.download", "1.0.0", zip_url, &zip);
    let fake = fake_with_index(&key, &[entry], vec![]).with_error(zip_url, "连接超时");
    let dir = TempDir::new("market-download");
    let store = PluginStore::new(dir.path().join("plugins"));
    let client = client_with(store, fake, Some(&key));
    let index = client.fetch_index().expect("拉取索引");
    let error = client
        .prepare_install(index.entry("demo.download").expect("条目"))
        .expect_err("下载失败应报错");
    assert_eq!(error.code(), "download");
}

#[test]
fn update_replaces_package_but_preserves_config_and_enabled() {
    let dir = TempDir::new("market-update");
    let source = dir.path().join("source");
    write_package_dir(&source, "demo.update", "1.0.0");
    let store = PluginStore::new(dir.path().join("plugins"));
    store.install_from_dir(&source).expect("安装旧版");
    store.set_enabled("demo.update", false).expect("停用");
    std::fs::write(store.config_file("demo.update"), b"{\"values\":{}}").expect("写配置");

    let key = signing_key(3);
    let zip = package_zip("demo.update", "2.0.0", json!([]));
    let zip_url = "https://market.example/demo.update-2.0.0.zip";
    let entry = entry_for_zip("demo.update", "2.0.0", zip_url, &zip);
    let fake = fake_with_index(&key, &[entry], vec![(zip_url, zip)]);
    let client = client_with(store.clone(), fake, Some(&key));
    let index = client.fetch_index().expect("拉取索引");
    let prepared = client
        .prepare_install(index.entry("demo.update").expect("条目"))
        .expect("准备更新");
    let installed = client.complete_install(prepared).expect("更新");
    assert_eq!(installed.version, "2.0.0");
    assert!(!installed.enabled, "更新不应改变启停状态");
    assert!(store.config_file("demo.update").is_file(), "配置应保留");
}
