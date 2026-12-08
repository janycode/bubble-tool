//! 集市客户端（issue #29、协议 §9、plan.md §2.10/§5.13）。
//!
//! 索引 `index.json` 由 ed25519 分离签名（`index.json.sig`）保护：先验签再解析，
//! 验签失败拒绝安装。安装包下载后必须匹配索引中的 SHA256；包内 manifest 的
//! id/kind/version 必须与索引一致，避免索引与包被替换。
//!
//! 签名文件格式（供 #32 签名工具对齐）：64 字节签名，可以是二进制、128 位十六
//! 进制文本或 base64 文本；客户端会去掉首尾空白后自动识别。公钥为 32 字节的
//! 十六进制常量。当前内置公钥为占位值，待 #32 生成正式密钥后替换。

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::plugins::install::{InstalledPlugin, InstalledRegistry, PluginStore};
use super::plugins::manifest::{
    self, ConfigFieldType, Manifest, Permissions, PluginCategory, PluginKind, SUPPORTED_API_VERSION,
};

pub mod service;

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod tests;

/// 集市索引的默认地址（`bubble-tool-marketplace` 仓库根目录）。
pub const DEFAULT_INDEX_URL: &str =
    "https://raw.githubusercontent.com/janycode/bubble-tool-marketplace/main/index.json";
/// 覆盖索引地址的环境变量。
pub const INDEX_URL_ENV: &str = "BUBBLETOOL_MARKETPLACE_URL";
/// 当前支持的索引 schema。
pub const INDEX_SCHEMA: u32 = 1;
/// 索引文件大小上限（1MB），避免异常响应拖垮进程。
pub const INDEX_MAX_BYTES: usize = 1024 * 1024;
/// 安装包下载大小上限（32MB），与安装器解压上限一致。
pub const DOWNLOAD_MAX_BYTES: usize = 32 * 1024 * 1024;
/// 集市索引签名公钥（32 字节十六进制）。
///
/// 与 GitHub Actions Secret `MARKETPLACE_SIGNING_KEY` 对应的公钥；
/// 未匹配签名的索引会被拒绝。
pub const MARKETPLACE_PUBLIC_KEY_HEX: &str =
    "a68bbb8ab8b09f911664fc4327a254bf14b9e4b797800a8f9a5ab21c97a5ae0f";

/// 解析索引地址：显式覆盖值优先，否则使用默认地址。
pub fn resolve_index_url(override_value: Option<&str>) -> String {
    override_value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| DEFAULT_INDEX_URL.to_owned())
}

/// 解析索引地址：环境变量优先，否则使用默认地址。
pub fn index_url() -> String {
    resolve_index_url(std::env::var(INDEX_URL_ENV).ok().as_deref())
}

/// 集市客户端错误；`code()` 是稳定的界面文案键。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarketplaceError {
    /// 索引下载失败（离线/网络/HTTP 状态异常）。
    Fetch(String),
    /// 内置公钥缺失或无效。
    PublicKey(String),
    /// 索引签名校验失败。
    Signature(String),
    /// 索引 JSON/schema/字段校验失败。
    Index(String),
    /// 下载内容超过上限。
    TooLarge(String),
    /// 安装包下载失败。
    Download(String),
    /// 安装包大小与索引不一致。
    SizeMismatch { expected: u64, actual: u64 },
    /// 安装包 SHA256 与索引不一致。
    ChecksumMismatch { expected: String, actual: String },
    /// 包内容（zip/manifest/索引一致性）校验失败。
    Package(String),
    /// 写入安装结果失败。
    Install(String),
    /// 卸载失败。
    Uninstall(String),
    /// 插件未安装。
    NotInstalled(String),
    /// 已安装注册表读取失败。
    Registry(String),
}

impl MarketplaceError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Fetch(_) => "fetch",
            Self::PublicKey(_) => "public_key",
            Self::Signature(_) => "signature",
            Self::Index(_) => "index",
            Self::TooLarge(_) => "too_large",
            Self::Download(_) => "download",
            Self::SizeMismatch { .. } => "size",
            Self::ChecksumMismatch { .. } => "checksum",
            Self::Package(_) => "package",
            Self::Install(_) => "install",
            Self::Uninstall(_) => "uninstall",
            Self::NotInstalled(_) => "not_installed",
            Self::Registry(_) => "registry",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Fetch(message)
            | Self::PublicKey(message)
            | Self::Signature(message)
            | Self::Index(message)
            | Self::TooLarge(message)
            | Self::Download(message)
            | Self::Package(message)
            | Self::Install(message)
            | Self::Uninstall(message)
            | Self::NotInstalled(message)
            | Self::Registry(message) => message.clone(),
            Self::SizeMismatch { expected, actual } => {
                format!("安装包大小不一致：索引 {expected} 字节，实际 {actual} 字节")
            }
            Self::ChecksumMismatch { expected, actual } => {
                format!("安装包 SHA256 不一致：索引 {expected}，实际 {actual}")
            }
        }
    }
}

impl std::fmt::Display for MarketplaceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message())
    }
}

impl std::error::Error for MarketplaceError {}

/// 集市索引（已验签并校验）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketplaceIndex {
    pub generated_at: Option<String>,
    pub plugins: Vec<MarketplaceEntry>,
}

impl MarketplaceIndex {
    pub fn from_json(bytes: &[u8]) -> Result<Self, MarketplaceError> {
        let raw: RawIndex = serde_json::from_slice(bytes)
            .map_err(|error| MarketplaceError::Index(format!("索引不是合法 JSON：{error}")))?;
        if raw.schema != INDEX_SCHEMA {
            return Err(MarketplaceError::Index(format!(
                "不支持的集市索引版本 {}（当前仅支持 {INDEX_SCHEMA}），请升级应用",
                raw.schema
            )));
        }
        let mut seen = BTreeSet::new();
        let mut plugins = Vec::with_capacity(raw.plugins.len());
        for mut entry in raw.plugins {
            entry.normalize();
            entry.validate()?;
            if !seen.insert(entry.id.clone()) {
                return Err(MarketplaceError::Index(format!(
                    "集市索引包含重复的插件 id：{}",
                    entry.id
                )));
            }
            plugins.push(entry);
        }
        Ok(Self {
            generated_at: raw.generated_at,
            plugins,
        })
    }

    pub fn entry(&self, id: &str) -> Option<&MarketplaceEntry> {
        self.plugins.iter().find(|entry| entry.id == id)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIndex {
    schema: u32,
    #[serde(default)]
    generated_at: Option<String>,
    #[serde(default)]
    plugins: Vec<MarketplaceEntry>,
}

/// 集市中的一条插件记录（协议 §9）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketplaceEntry {
    pub id: String,
    pub kind: PluginKind,
    #[serde(default, deserialize_with = "manifest::deserialize_category")]
    pub category: PluginCategory,
    pub name: String,
    #[serde(default)]
    pub summary: String,
    pub version: String,
    pub api_version: u32,
    #[serde(default)]
    pub min_app_version: Option<String>,
    pub zip: String,
    pub sha256: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub permissions: Permissions,
}

impl MarketplaceEntry {
    fn normalize(&mut self) {
        self.id = self.id.trim().to_owned();
        self.name = self.name.trim().to_owned();
        if self.name.is_empty() {
            self.name = self.id.clone();
        }
        self.version = self.version.trim().to_owned();
        self.zip = self.zip.trim().to_owned();
        self.sha256 = self.sha256.trim().to_ascii_lowercase();
        self.min_app_version = self
            .min_app_version
            .take()
            .map(|version| version.trim().to_owned())
            .filter(|version| !version.is_empty());
        self.permissions.http.hosts = self
            .permissions
            .http
            .hosts
            .iter()
            .map(|host| host.trim().to_owned())
            .filter(|host| !host.is_empty())
            .collect();
        self.permissions.http.methods = self
            .permissions
            .http
            .methods
            .iter()
            .map(|method| method.trim().to_ascii_uppercase())
            .filter(|method| !method.is_empty())
            .collect();
        self.permissions.http.methods.sort();
        self.permissions.http.methods.dedup();
    }

    fn validate(&self) -> Result<(), MarketplaceError> {
        marketplace_validate_id(&self.id)?;
        if self.api_version == 0 || self.api_version > SUPPORTED_API_VERSION {
            return Err(MarketplaceError::Index(format!(
                "插件 {} 需要 apiVersion {}，当前宿主仅支持 {SUPPORTED_API_VERSION}",
                self.id, self.api_version
            )));
        }
        if parse_version(&self.version).is_none() {
            return Err(MarketplaceError::Index(format!(
                "插件 {} 的 version 不是合法的版本号：{}",
                self.id, self.version
            )));
        }
        if let Some(min) = &self.min_app_version {
            if parse_version(min).is_none() {
                return Err(MarketplaceError::Index(format!(
                    "插件 {} 的 minAppVersion 不是合法的版本号：{min}",
                    self.id
                )));
            }
        }
        if !(self.zip.starts_with("https://") || self.zip.starts_with("http://")) {
            return Err(MarketplaceError::Index(format!(
                "插件 {} 的下载地址必须是 http(s) URL：{}",
                self.id, self.zip
            )));
        }
        if !is_sha256_hex(&self.sha256) {
            return Err(MarketplaceError::Index(format!(
                "插件 {} 的 sha256 必须是 64 位十六进制：{}",
                self.id, self.sha256
            )));
        }
        // 与清单校验保持一致（manifest.rs）：索引允许声明 QuickJS 写操作所需的 PUT，
        // 实际授权仍受包内 manifest 约束——安装前会比对两者方法集合必须一致。
        for method in self.permissions.http.effective_methods() {
            if !matches!(method.as_str(), "GET" | "POST" | "PUT") {
                return Err(MarketplaceError::Index(format!(
                    "插件 {} 的 permissions.http.methods 仅支持 GET/POST/PUT：{method}",
                    self.id
                )));
            }
        }
        Ok(())
    }

    /// 安装前展示的权限概要（静态域名/配置派生域名/方法）。
    pub fn permission_summary(&self) -> PermissionSummary {
        permission_summary(&self.permissions)
    }
}

fn marketplace_validate_id(id: &str) -> Result<(), MarketplaceError> {
    manifest::validate_id(id).map_err(|error| MarketplaceError::Index(error.0))
}

/// 权限确认页展示的数据。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PermissionSummary {
    /// 字面量域名。
    pub hosts: Vec<String>,
    /// `{{config.<field>}}` 形式的配置派生域名。
    pub dynamic_hosts: Vec<String>,
    /// 有效 HTTP 方法（空声明时按协议默认 GET/POST）。
    pub methods: Vec<String>,
}

pub fn permission_summary(permissions: &Permissions) -> PermissionSummary {
    let mut hosts = Vec::new();
    let mut dynamic_hosts = Vec::new();
    for host in &permissions.http.hosts {
        if host.contains("{{") {
            dynamic_hosts.push(host.clone());
        } else {
            hosts.push(host.clone());
        }
    }
    PermissionSummary {
        hosts,
        dynamic_hosts,
        methods: permissions.http.effective_methods(),
    }
}

/// 已安装状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallState {
    NotInstalled,
    Installed,
    UpdateAvailable { installed_version: String },
}

/// 集市列表项：索引记录 + 与已安装注册表合并后的状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketplaceListing {
    pub entry: MarketplaceEntry,
    pub state: InstallState,
}

impl MarketplaceListing {
    pub fn can_install(&self) -> bool {
        matches!(self.state, InstallState::NotInstalled)
    }

    pub fn can_update(&self) -> bool {
        matches!(self.state, InstallState::UpdateAvailable { .. })
    }

    pub fn can_uninstall(&self) -> bool {
        !matches!(self.state, InstallState::NotInstalled)
    }
}

/// 与已安装注册表合并状态；索引顺序保持不变。
pub fn merge_listings(
    index: &MarketplaceIndex,
    registry: &InstalledRegistry,
) -> Vec<MarketplaceListing> {
    index
        .plugins
        .iter()
        .map(|entry| {
            // 多实例：取该插件所有实例中的最高版本作为已安装版本。
            let installed = registry
                .instances_of(&entry.id)
                .into_iter()
                .max_by_key(|plugin| parse_version(&plugin.version))
                .map(|plugin| plugin.id.clone());
            let state = match installed.and_then(|id| registry.get(&id)) {
                None => InstallState::NotInstalled,
                Some(installed) => match compare_versions(&entry.version, &installed.version) {
                    Some(Ordering::Greater) => InstallState::UpdateAvailable {
                        installed_version: installed.version.clone(),
                    },
                    _ => InstallState::Installed,
                },
            };
            MarketplaceListing {
                entry: entry.clone(),
                state,
            }
        })
        .collect()
}

/// 简单 semver 比较：按点分数字段比较，缺失段补 0，忽略 `-pre`/`+build` 后缀。
///
/// 无法解析（例如 `dev`）返回 `None`，调用方应按"不升级"处理，避免误装。
pub fn compare_versions(left: &str, right: &str) -> Option<Ordering> {
    let left = parse_version(left)?;
    let right = parse_version(right)?;
    let len = left.len().max(right.len());
    for position in 0..len {
        let a = left.get(position).copied().unwrap_or(0);
        let b = right.get(position).copied().unwrap_or(0);
        match a.cmp(&b) {
            Ordering::Equal => {}
            other => return Some(other),
        }
    }
    Some(Ordering::Equal)
}

fn parse_version(version: &str) -> Option<Vec<u64>> {
    let core = version.trim().split(['-', '+']).next().unwrap_or_default();
    if core.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for segment in core.split('.') {
        let digits: String = segment.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() || digits.len() != segment.len() {
            return None;
        }
        parts.push(digits.parse().ok()?);
    }
    Some(parts)
}

/// 校验 SHA256 十六进制（64 位，大小写不敏感）。
pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// 计算内容的 SHA256 十六进制串。
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let (pairs, remainder) = text.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let mut bytes = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let pair = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(pair, 16).ok()?);
    }
    Some(bytes)
}

/// 解析 32 字节十六进制公钥；占位/非法值返回 [`MarketplaceError::PublicKey`]。
pub fn parse_public_key(hex: &str) -> Result<VerifyingKey, MarketplaceError> {
    let trimmed = hex.trim();
    if trimmed.chars().all(|character| character == '0') {
        return Err(MarketplaceError::PublicKey(
            "集市公钥尚未配置（占位值），待 #32 生成正式密钥后启用集市".to_owned(),
        ));
    }
    let bytes = decode_hex(trimmed)
        .ok_or_else(|| MarketplaceError::PublicKey("内置集市公钥不是合法的十六进制".to_owned()))?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| MarketplaceError::PublicKey("内置集市公钥必须是 32 字节".to_owned()))?;
    VerifyingKey::from_bytes(&bytes)
        .map_err(|error| MarketplaceError::PublicKey(format!("内置集市公钥无效：{error}")))
}

/// 解码签名文件：二进制 64 字节、128 位十六进制或 base64 文本。
pub fn decode_signature(bytes: &[u8]) -> Result<Signature, MarketplaceError> {
    if bytes.len() == 64 {
        let signature: [u8; 64] = bytes
            .try_into()
            .map_err(|_| MarketplaceError::Signature("签名长度必须是 64 字节".to_owned()))?;
        return Ok(Signature::from_bytes(&signature));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| {
            MarketplaceError::Signature("签名文件不是合法的文本或 64 字节二进制".to_owned())
        })?
        .trim();
    if text.is_empty() {
        return Err(MarketplaceError::Signature("签名文件为空".to_owned()));
    }
    if text.len() == 128 {
        if let Some(decoded) = decode_hex(text) {
            let signature: [u8; 64] = decoded
                .try_into()
                .map_err(|_| MarketplaceError::Signature("签名长度必须是 64 字节".to_owned()))?;
            return Ok(Signature::from_bytes(&signature));
        }
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|_| MarketplaceError::Signature("签名不是十六进制或 base64".to_owned()))?;
    let signature: [u8; 64] = decoded
        .try_into()
        .map_err(|_| MarketplaceError::Signature("签名长度必须是 64 字节".to_owned()))?;
    Ok(Signature::from_bytes(&signature))
}

/// 用公钥校验索引字节的分离签名。
pub fn verify_index_signature(
    index_bytes: &[u8],
    signature_bytes: &[u8],
    key: &VerifyingKey,
) -> Result<(), MarketplaceError> {
    let signature = decode_signature(signature_bytes)?;
    key.verify_strict(index_bytes, &signature)
        .map_err(|_| MarketplaceError::Signature("集市索引签名校验失败，已拒绝加载".to_owned()))
}

/// 下载传输层抽象：生产走 ureq，测试注入假实现，不触网。
pub trait MarketplaceTransport: Send + Sync {
    fn fetch(&self, url: &str) -> Result<Vec<u8>, String>;
}

/// 生产传输层：ureq，超时 20 秒，响应上限 [`DOWNLOAD_MAX_BYTES`]。
pub struct UreqMarketplaceTransport {
    agent: ureq::Agent,
}

impl Default for UreqMarketplaceTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqMarketplaceTransport {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(20))
            .redirects(3)
            .tls_connector(std::sync::Arc::new(
                ureq::native_tls::TlsConnector::new().expect("初始化 Windows 原生 TLS 失败"),
            ))
            .build();
        Self { agent }
    }
}

impl MarketplaceTransport for UreqMarketplaceTransport {
    fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        let response = self
            .agent
            .get(url)
            .call()
            .map_err(|error| format!("请求 {url} 失败：{error}"))?;
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(DOWNLOAD_MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("读取 {url} 响应失败：{error}"))?;
        if bytes.len() > DOWNLOAD_MAX_BYTES {
            return Err(format!("{url} 响应超过 32MB 上限"));
        }
        Ok(bytes)
    }
}

/// 下载并校验后的待确认安装包；确认安装前保留临时 zip，Drop 时清理。
pub struct PreparedInstall {
    entry: MarketplaceEntry,
    manifest: Manifest,
    zip_path: PathBuf,
}

impl PreparedInstall {
    /// 权限确认页数据：manifest 的域名/方法 + 所有 password 字段。
    pub fn permission_view(&self) -> InstallPermissionView {
        let summary = permission_summary(&self.manifest.permissions);
        let password_fields: Vec<String> = self
            .manifest
            .config
            .fields
            .iter()
            .filter(|field| field.field_type == ConfigFieldType::Password)
            .map(|field| field.display_label().to_owned())
            .collect();
        InstallPermissionView {
            id: self.entry.id.clone(),
            name: self.manifest.name.clone(),
            version: self.manifest.version.clone(),
            hosts: summary.hosts,
            dynamic_hosts: summary.dynamic_hosts,
            methods: summary.methods,
            password_fields,
        }
    }
}

impl Drop for PreparedInstall {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.zip_path);
    }
}

impl std::fmt::Debug for PreparedInstall {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedInstall")
            .field("id", &self.entry.id)
            .field("version", &self.entry.version)
            .field("zip_path", &self.zip_path)
            .finish()
    }
}

/// 权限确认页数据（可跨线程传给 UI）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPermissionView {
    pub id: String,
    pub name: String,
    pub version: String,
    pub hosts: Vec<String>,
    pub dynamic_hosts: Vec<String>,
    pub methods: Vec<String>,
    pub password_fields: Vec<String>,
}

/// 集市客户端：索引拉取/验签、安装包准备与落盘、卸载。
pub struct MarketplaceClient {
    store: PluginStore,
    transport: Arc<dyn MarketplaceTransport>,
    index_url: String,
    public_key: Option<VerifyingKey>,
}

impl MarketplaceClient {
    /// 生产入口：默认索引地址与内置公钥。
    pub fn new(store: PluginStore) -> Self {
        let public_key = parse_public_key(MARKETPLACE_PUBLIC_KEY_HEX).ok();
        Self {
            store,
            transport: Arc::new(UreqMarketplaceTransport::new()),
            index_url: index_url(),
            public_key,
        }
    }

    /// 测试入口：注入传输层、索引地址与验签公钥。
    #[cfg(test)]
    pub fn with_parts(
        store: PluginStore,
        transport: Arc<dyn MarketplaceTransport>,
        index_url: impl Into<String>,
        public_key: Option<VerifyingKey>,
    ) -> Self {
        Self {
            store,
            transport,
            index_url: index_url.into(),
            public_key,
        }
    }

    pub fn store(&self) -> &PluginStore {
        &self.store
    }

    /// 拉取索引与签名：先验签，通过后才解析。
    pub fn fetch_index(&self) -> Result<MarketplaceIndex, MarketplaceError> {
        let key = self.public_key.as_ref().ok_or_else(|| {
            parse_public_key(MARKETPLACE_PUBLIC_KEY_HEX)
                .err()
                .unwrap_or_else(|| MarketplaceError::PublicKey("集市公钥不可用".to_owned()))
        })?;
        let index_bytes = self
            .transport
            .fetch(&self.index_url)
            .map_err(MarketplaceError::Fetch)?;
        if index_bytes.len() > INDEX_MAX_BYTES {
            return Err(MarketplaceError::TooLarge(format!(
                "集市索引超过 {}KB 上限",
                INDEX_MAX_BYTES / 1024
            )));
        }
        let signature_url = format!("{}.sig", self.index_url);
        let signature_bytes = self
            .transport
            .fetch(&signature_url)
            .map_err(MarketplaceError::Fetch)?;
        verify_index_signature(&index_bytes, &signature_bytes, key)?;
        MarketplaceIndex::from_json(&index_bytes)
    }

    /// 下载安装包并校验 SHA256/大小，读取包内 manifest 与索引核对后暂存待确认。
    ///
    /// `entry` 必须来自验签通过的 [`MarketplaceIndex`]；调用方不得用任意构造的
    /// 条目绕过签名校验。
    pub fn prepare_install(
        &self,
        entry: &MarketplaceEntry,
    ) -> Result<PreparedInstall, MarketplaceError> {
        let bytes = self
            .transport
            .fetch(&entry.zip)
            .map_err(MarketplaceError::Download)?;
        if bytes.len() > DOWNLOAD_MAX_BYTES {
            return Err(MarketplaceError::TooLarge(format!(
                "安装包 {} 超过 {}MB 上限",
                entry.id,
                DOWNLOAD_MAX_BYTES / (1024 * 1024)
            )));
        }
        if let Some(expected) = entry.size {
            if bytes.len() as u64 != expected {
                return Err(MarketplaceError::SizeMismatch {
                    expected,
                    actual: bytes.len() as u64,
                });
            }
        }
        let actual = sha256_hex(&bytes);
        if actual != entry.sha256 {
            return Err(MarketplaceError::ChecksumMismatch {
                expected: entry.sha256.clone(),
                actual,
            });
        }
        let manifest = read_manifest_from_zip(&bytes)?;
        verify_entry_matches_manifest(entry, &manifest)?;
        let zip_path = self.write_temp_zip(&bytes)?;
        Ok(PreparedInstall {
            entry: entry.clone(),
            manifest,
            zip_path,
        })
    }

    /// 用户确认后安装：解压到插件目录并写入注册表（配置/状态保留）。
    /// 更新时同步刷新该插件的全部实例包内容。
    pub fn complete_install(
        &self,
        prepared: PreparedInstall,
    ) -> Result<InstalledPlugin, MarketplaceError> {
        let installed = self
            .store
            .install_from_zip(&prepared.zip_path)
            .map_err(|error| MarketplaceError::Install(error.to_string()))?;
        let extra_instances: Vec<String> = self
            .store
            .load_registry()
            .map_err(|error| {
                MarketplaceError::Registry(format!("读取 installed.json 失败：{error}"))
            })?
            .instances_of(&prepared.entry.id)
            .into_iter()
            .filter(|plugin| plugin.id != installed.id)
            .map(|plugin| plugin.id.clone())
            .collect();
        for id in extra_instances {
            self.store
                .install_zip_as(&prepared.zip_path, Some(id), None, None)
                .map_err(|error| MarketplaceError::Install(error.to_string()))?;
        }
        Ok(installed)
    }

    /// 卸载：删除该插件全部实例的包与注册表项，保留 config.json/state.json。
    pub fn uninstall(&self, id: &str) -> Result<(), MarketplaceError> {
        let instances: Vec<String> = self
            .store
            .load_registry()
            .map_err(|error| {
                MarketplaceError::Registry(format!("读取 installed.json 失败：{error}"))
            })?
            .instances_of(id)
            .into_iter()
            .map(|plugin| plugin.id.clone())
            .collect();
        if instances.is_empty() {
            return Err(MarketplaceError::NotInstalled(format!("插件未安装：{id}")));
        }
        for instance in instances {
            uninstall_plugin(&self.store, &instance)?;
        }
        Ok(())
    }

    fn write_temp_zip(&self, bytes: &[u8]) -> Result<PathBuf, MarketplaceError> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        self.store
            .ensure()
            .map_err(|error| MarketplaceError::Install(format!("创建插件目录失败：{error}")))?;
        for _ in 0..8 {
            let path = self.store.root().join(format!(
                ".marketplace-{}-{}.zip",
                std::process::id(),
                SERIAL.fetch_add(1, AtomicOrdering::Relaxed)
            ));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    use std::io::Write;
                    file.write_all(bytes).map_err(|error| {
                        MarketplaceError::Install(format!("写入临时包失败：{error}"))
                    })?;
                    return Ok(path);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(MarketplaceError::Install(format!(
                        "创建临时包失败：{error}"
                    )))
                }
            }
        }
        Err(MarketplaceError::Install(
            "无法创建唯一的临时包文件".to_owned(),
        ))
    }
}

fn read_manifest_from_zip(bytes: &[u8]) -> Result<Manifest, MarketplaceError> {
    let cursor = std::io::Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(cursor)
        .map_err(|error| MarketplaceError::Package(format!("安装包不是合法 zip：{error}")))?;
    let mut manifest_file = archive
        .by_name("manifest.json")
        .map_err(|error| MarketplaceError::Package(format!("安装包缺少 manifest.json：{error}")))?;
    let mut manifest_bytes = Vec::new();
    manifest_file
        .read_to_end(&mut manifest_bytes)
        .map_err(|error| MarketplaceError::Package(format!("读取 manifest.json 失败：{error}")))?;
    Manifest::from_json(&manifest_bytes).map_err(|error| MarketplaceError::Package(error.0))
}

fn verify_entry_matches_manifest(
    entry: &MarketplaceEntry,
    manifest: &Manifest,
) -> Result<(), MarketplaceError> {
    if entry.id != manifest.id {
        return Err(MarketplaceError::Package(format!(
            "索引插件 id 与包内 manifest 不一致：{} ≠ {}",
            entry.id, manifest.id
        )));
    }
    if entry.kind != manifest.kind {
        return Err(MarketplaceError::Package(format!(
            "索引插件类型与包内 manifest 不一致：{}",
            entry.id
        )));
    }
    if entry.version != manifest.version {
        return Err(MarketplaceError::Package(format!(
            "索引版本 {} 与包内 manifest 版本 {} 不一致",
            entry.version, manifest.version
        )));
    }
    let mut entry_hosts = entry.permissions.http.hosts.clone();
    entry_hosts.sort();
    let mut manifest_hosts = manifest.permissions.http.hosts.clone();
    manifest_hosts.sort();
    let mut entry_methods = entry.permissions.http.methods.clone();
    entry_methods.sort();
    let mut manifest_methods = manifest.permissions.http.methods.clone();
    manifest_methods.sort();
    if entry_hosts != manifest_hosts || entry_methods != manifest_methods {
        return Err(MarketplaceError::Package(format!(
            "索引权限与包内 manifest 不一致：{}",
            entry.id
        )));
    }
    let current = env!("CARGO_PKG_VERSION");
    for required in [
        entry.min_app_version.as_deref(),
        manifest.min_app_version.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(Ordering::Greater) = compare_versions(required, current) {
            return Err(MarketplaceError::Package(format!(
                "插件 {} 需要应用版本 ≥ {required}，当前为 {current}",
                entry.id
            )));
        }
    }
    Ok(())
}

/// 卸载插件：删除 `package/` 与注册表项，保留配置与状态（plan.md §6）。
pub fn uninstall_plugin(store: &PluginStore, id: &str) -> Result<(), MarketplaceError> {
    let mut registry = store.load_registry().map_err(|error| {
        MarketplaceError::Registry(format!("读取 installed.json 失败：{error}"))
    })?;
    let Some(position) = registry.plugins.iter().position(|plugin| plugin.id == id) else {
        return Err(MarketplaceError::NotInstalled(format!("插件未安装：{id}")));
    };
    registry.plugins.remove(position);
    store.save_registry(&registry).map_err(|error| {
        MarketplaceError::Uninstall(format!("保存 installed.json 失败：{error}"))
    })?;
    let package = store.package_dir(id);
    if package.exists() {
        fs::remove_dir_all(&package)
            .map_err(|error| MarketplaceError::Uninstall(format!("删除插件包失败：{error}")))?;
    }
    // 没有配置/状态时把空目录一并清掉；有用户数据则保留。
    let _ = fs::remove_dir(store.plugin_dir(id));
    Ok(())
}
