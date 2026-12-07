//! 集市测试夹具：签名密钥、索引、插件包与假传输层。仅 `cfg(test)` 编译。

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;

use super::{sha256_hex, MarketplaceClient, MarketplaceTransport};
use crate::core::plugins::install::PluginStore;

pub(crate) const TEST_INDEX_URL: &str = "https://market.example/index.json";

pub(crate) fn signing_key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

pub(crate) fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn entry_value(
    id: &str,
    version: &str,
    zip: &str,
    sha: &str,
    size: u64,
) -> serde_json::Value {
    json!({
        "id": id,
        "kind": "declarative",
        "category": "other",
        "name": format!("{id} 名称"),
        "summary": "测试插件",
        "version": version,
        "apiVersion": 1,
        "minAppVersion": "0.1.0",
        "zip": zip,
        "sha256": sha,
        "size": size,
        "permissions": {
            "http": {
                "hosts": ["api.example.com", "{{config.server}}"],
                "methods": ["get", "POST"]
            }
        }
    })
}

pub(crate) fn entry_for_zip(
    id: &str,
    version: &str,
    zip_url: &str,
    zip: &[u8],
) -> serde_json::Value {
    entry_value(id, version, zip_url, &sha256_hex(zip), zip.len() as u64)
}

pub(crate) fn index_bytes(entries: &[serde_json::Value]) -> Vec<u8> {
    json!({
        "schema": 1,
        "generatedAt": "2026-12-01T00:00:00Z",
        "plugins": entries
    })
    .to_string()
    .into_bytes()
}

pub(crate) fn write_package_dir(dir: &Path, id: &str, version: &str) {
    std::fs::create_dir_all(dir).expect("创建包目录");
    std::fs::write(
        dir.join("manifest.json"),
        json!({
            "id": id,
            "kind": "declarative",
            "apiVersion": 1,
            "name": id,
            "version": version,
            "interval": 30,
            "permissions": {"http": {"hosts": ["api.example.com"]}},
            "pipeline": {"steps": []}
        })
        .to_string(),
    )
    .expect("写入 manifest");
}

pub(crate) fn zip_bytes(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, contents) in files {
        writer.start_file(*name, options).expect("写 zip 条目");
        writer.write_all(contents).expect("写 zip 内容");
    }
    writer.finish().expect("完成 zip").into_inner()
}

pub(crate) fn package_zip(id: &str, version: &str, config_fields: serde_json::Value) -> Vec<u8> {
    let manifest = package_manifest(id, version, config_fields);
    zip_bytes(&[
        ("manifest.json", manifest.to_string().into_bytes()),
        ("icon.png", b"png".to_vec()),
    ])
}

fn package_manifest(
    id: &str,
    version: &str,
    config_fields: serde_json::Value,
) -> serde_json::Value {
    let mut fields = vec![json!({
        "key": "server",
        "label": "服务器",
        "type": "text",
        "format": "url"
    })];
    if let Some(extra) = config_fields.as_array() {
        fields.extend(extra.iter().cloned());
    }
    json!({
        "id": id,
        "kind": "declarative",
        "category": "other",
        "apiVersion": 1,
        "name": format!("{id} 名称"),
        "version": version,
        "minAppVersion": "0.1.0",
        "interval": 30,
        "permissions": {
            "http": {
                "hosts": ["api.example.com", "{{config.server}}"],
                "methods": ["GET", "POST"]
            }
        },
        "config": {"fields": fields},
        "pipeline": {"steps": []}
    })
}

/// 写入与 [`package_zip`] 权限一致的包目录，用于模拟"已安装旧版"。
pub(crate) fn write_market_package_dir(dir: &Path, id: &str, version: &str) {
    std::fs::create_dir_all(dir).expect("创建包目录");
    std::fs::write(
        dir.join("manifest.json"),
        package_manifest(id, version, json!([])).to_string(),
    )
    .expect("写入 manifest");
}

#[derive(Default)]
pub(crate) struct FakeTransport {
    responses: Mutex<BTreeMap<String, Result<Vec<u8>, String>>>,
}

impl FakeTransport {
    pub(crate) fn with(self, url: &str, body: Vec<u8>) -> Self {
        self.responses
            .lock()
            .expect("锁")
            .insert(url.to_owned(), Ok(body));
        self
    }

    pub(crate) fn with_error(self, url: &str, message: &str) -> Self {
        self.responses
            .lock()
            .expect("锁")
            .insert(url.to_owned(), Err(message.to_owned()));
        self
    }
}

impl MarketplaceTransport for FakeTransport {
    fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        match self.responses.lock().expect("锁").get(url) {
            Some(Ok(bytes)) => Ok(bytes.clone()),
            Some(Err(message)) => Err(message.clone()),
            None => Err(format!("测试未准备 URL：{url}")),
        }
    }
}

pub(crate) fn fake_with_index(
    key: &SigningKey,
    entries: &[serde_json::Value],
    extra: Vec<(&str, Vec<u8>)>,
) -> FakeTransport {
    let body = index_bytes(entries);
    let signature = key.sign(&body).to_bytes().to_vec();
    let mut fake = FakeTransport::default().with(TEST_INDEX_URL, body).with(
        &format!("{TEST_INDEX_URL}.sig"),
        encode_hex(&signature).into_bytes(),
    );
    for (url, bytes) in extra {
        fake = fake.with(url, bytes);
    }
    fake
}

pub(crate) fn client_with(
    store: PluginStore,
    fake: FakeTransport,
    key: Option<&SigningKey>,
) -> MarketplaceClient {
    MarketplaceClient::with_parts(
        store,
        Arc::new(fake),
        TEST_INDEX_URL,
        key.map(SigningKey::verifying_key),
    )
}

pub(crate) fn temp_package_files(root: &Path) -> Vec<String> {
    std::fs::read_dir(root)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with(".marketplace-"))
                .collect()
        })
        .unwrap_or_default()
}
