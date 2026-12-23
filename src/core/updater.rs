//! 应用自更新：更新清单、ed25519 验签、版本/频道比较、下载与安装助手。
//!
//! 清单格式见 `docs/plugin-protocol.md` §10，签名覆盖规范化串
//! `version|sha256|channel`。检查节奏与安装流程见 `docs/plan.md` §2.11/§5.14。
//!
//! 网络与文件都是可注入的边界：[`UpdateFetcher`] 让测试用假清单/假二进制，
//! [`CheckSchedule`] 把「启动后立即首检、此后每 6 小时」变成显式时钟运算。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signature, VerifyingKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{debug, info, warn};

use crate::core::config::atomic_write;

/// 更新清单地址（GitHub Release 的 `latest` 固定别名）。
pub const MANIFEST_URL: &str =
    "https://github.com/janycode/bubble-tool/releases/latest/download/latest.json";
/// 覆盖清单地址的环境变量，供开发镜像与测试使用。
pub const MANIFEST_URL_ENV: &str = "BUBBLETOOL_UPDATE_URL";
/// 内置 ed25519 公钥（hex，64 位）。
///
/// 与 GitHub Actions Secret `APP_SIGNING_KEY` 对应的公钥；开发期可用
/// [`UPDATE_PUBKEY_ENV`] 临时覆盖为自签公钥。未匹配签名的清单会被拒绝。
pub const UPDATE_PUBKEY_HEX: &str =
    "968d530a376ce6b6f616fec9f055468ed347d44ee3d165032cdfd4e1d6c76a2e";
/// 覆盖内置公钥的环境变量（hex），开发期自签清单时使用。
pub const UPDATE_PUBKEY_ENV: &str = "BUBBLETOOL_UPDATE_PUBKEY";
/// 覆盖下载目录的环境变量；默认 `%LOCALAPPDATA%\BubbleTool\update`。
pub const UPDATE_DIR_ENV: &str = "BUBBLETOOL_UPDATE_DIR";
/// 调试构建默认禁止真实替换 exe；置 `1` 放开，供更新助手手工验证。
pub const ALLOW_DEBUG_UPDATE_ENV: &str = "BUBBLETOOL_ALLOW_DEBUG_UPDATE";
/// 启动后首次自动检查的延迟（plan.md §2.11）：0 表示启动即检查。
pub const FIRST_CHECK_DELAY: Duration = Duration::ZERO;
/// 自动检查间隔（plan.md §2.11）。
pub const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// 就绪更新的重新提醒间隔：下载完成立即提醒一次，此后每 24 小时重弹一次。
pub const READY_REMINDER_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// 后台下载限速（字节/秒）：256 KB/s，避免更新包占满带宽。
pub const DOWNLOAD_RATE_BYTES_PER_SEC: u64 = 256 * 1024;
/// 下载请求超时下限；实际超时按限速推算并留两倍余量。
const DOWNLOAD_TIMEOUT_FLOOR: Duration = Duration::from_secs(10 * 60);
/// 清单体积上限，防止异常响应占满内存。
pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
/// 更新二进制体积上限。
pub const MAX_ASSET_BYTES: u64 = 256 * 1024 * 1024;

/// 更新频道：产品只提供稳定通道，清单 `channel` 字段与验签串为兼容保留。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
}

impl<'de> Deserialize<'de> for UpdateChannel {
    /// 历史配置与清单可能写入过 `beta`；beta 通道已移除，统一迁移为稳定通道。
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        match raw.trim().to_ascii_lowercase().as_str() {
            "stable" | "beta" => Ok(Self::Stable),
            other => Err(<D::Error as serde::de::Error>::custom(format!(
                "未知更新通道：{other}"
            ))),
        }
    }
}

impl UpdateChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
        }
    }
}

/// 更新清单里的下载资产。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAsset {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// `latest.json` 模型（docs/plugin-protocol.md §10）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatestManifest {
    pub version: String,
    pub channel: UpdateChannel,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub pub_date: String,
    pub asset: UpdateAsset,
    pub signature: String,
}

impl LatestManifest {
    /// 解析清单；格式错误与必需字段缺失都视为无效清单。
    pub fn from_json(bytes: &[u8]) -> Result<Self, UpdateError> {
        let manifest: Self = serde_json::from_slice(bytes)
            .map_err(|error| UpdateError::InvalidManifest(format!("不是合法 JSON：{error}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    fn validate(&self) -> Result<(), UpdateError> {
        if self.version.trim().is_empty() {
            return Err(UpdateError::InvalidManifest("缺少 version".to_owned()));
        }
        if self.asset.url.trim().is_empty() {
            return Err(UpdateError::InvalidManifest("缺少 asset.url".to_owned()));
        }
        if self.asset.sha256.trim().is_empty() {
            return Err(UpdateError::InvalidManifest("缺少 asset.sha256".to_owned()));
        }
        if self.asset.size == 0 {
            return Err(UpdateError::InvalidManifest(
                "asset.size 必须大于 0".to_owned(),
            ));
        }
        if self.signature.trim().is_empty() {
            return Err(UpdateError::InvalidManifest("缺少 signature".to_owned()));
        }
        Ok(())
    }

    /// 签名覆盖的规范化串：`version|sha256|channel`（协议 §10）。
    pub fn canonical(&self) -> String {
        format!(
            "{}|{}|{}",
            self.version.trim(),
            self.asset.sha256.trim(),
            self.channel.as_str()
        )
    }

    /// 解析并规范化版本号；允许发布标签常见的 `v` 前缀。
    pub fn version(&self) -> Result<Version, UpdateError> {
        parse_version(&self.version)
    }

    /// 用给定公钥验证清单签名；签名为 64 字节 hex（128 个字符）。
    pub fn verify(&self, key: &VerifyingKey) -> Result<(), UpdateError> {
        let signature = Signature::from_slice(&hex_decode(&self.signature)?)
            .map_err(|error| UpdateError::InvalidSignature(format!("签名格式无效：{error}")))?;
        key.verify_strict(self.canonical().as_bytes(), &signature)
            .map_err(|_| UpdateError::InvalidSignature("签名校验失败".to_owned()))
    }
}

/// 解析版本号，去掉可选 `v` 前缀。
pub fn parse_version(text: &str) -> Result<Version, UpdateError> {
    let trimmed = text.trim();
    let normalized = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
    Version::parse(normalized)
        .map_err(|error| UpdateError::InvalidManifest(format!("版本号无效：{error}")))
}

/// 从 hex 构造验签公钥。
pub fn verifying_key_from_hex(text: &str) -> Result<VerifyingKey, UpdateError> {
    let invalid = |reason: String| UpdateError::InvalidPublicKey(reason);
    let bytes = hex_decode(text).map_err(|error| invalid(error.to_string()))?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| invalid("公钥必须是 64 位 hex（32 字节）".to_owned()))?;
    VerifyingKey::from_bytes(&bytes).map_err(|error| invalid(format!("公钥无效：{error}")))
}

/// 解析当前生效的公钥：环境变量优先，便于开发期自签清单。
pub fn signing_key_hex() -> String {
    std::env::var(UPDATE_PUBKEY_ENV)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| UPDATE_PUBKEY_HEX.to_owned())
}

/// 解析清单地址：环境变量覆盖内置 GitHub Release 地址。
pub fn manifest_url() -> String {
    std::env::var(MANIFEST_URL_ENV)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| MANIFEST_URL.to_owned())
}

/// 解析下载 staging 目录：环境变量 > `%LOCALAPPDATA%\BubbleTool\update`。
pub fn resolve_update_dir(local_appdata: Option<PathBuf>) -> PathBuf {
    resolve_update_dir_with(
        local_appdata,
        std::env::var_os(UPDATE_DIR_ENV).map(PathBuf::from),
    )
}

/// 显式传入环境变量值的版本，便于测试默认路径与覆盖规则。
pub fn resolve_update_dir_with(
    local_appdata: Option<PathBuf>,
    env_override: Option<PathBuf>,
) -> PathBuf {
    if let Some(dir) = env_override.filter(|dir| !dir.as_os_str().is_empty()) {
        return dir;
    }
    match local_appdata.filter(|dir| !dir.as_os_str().is_empty()) {
        Some(root) => root.join(crate::core::config::APP_NAME).join("update"),
        None => std::env::temp_dir()
            .join(crate::core::config::APP_NAME)
            .join("update"),
    }
}

/// 版本/频道/跳过版本的比较结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateDecision {
    /// 已是最新（含低版本、同版本与频道不接受）。
    UpToDate,
    /// 用户曾选择跳过该版本。
    Skipped { version: Version },
    /// 有可用更新。
    Available {
        version: Version,
        manifest: LatestManifest,
    },
}

/// 比较当前版本与已验签清单：同版本不提示，跳过版本生效，只接受稳定正式版本。
pub fn decide(
    current: &Version,
    skipped_version: Option<&str>,
    manifest: LatestManifest,
) -> Result<UpdateDecision, UpdateError> {
    let version = manifest.version()?;
    // 稳定通道不接收 semver 预发布版本；channel 字段只为验签兼容保留，
    // 非 stable 签名的清单会在 `verify` 阶段被拒绝，这里无需再比较。
    let prerelease = !version.pre.is_empty();
    if prerelease || version <= *current {
        return Ok(UpdateDecision::UpToDate);
    }
    if skipped_version
        .and_then(|skipped| parse_version(skipped).ok())
        .is_some_and(|skipped| skipped == version)
    {
        return Ok(UpdateDecision::Skipped { version });
    }
    Ok(UpdateDecision::Available { version, manifest })
}

/// 更新流程的错误；面向用户的文案由 UI 层补 i18n 前缀。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    Http(String),
    InvalidManifest(String),
    InvalidSignature(String),
    InvalidPublicKey(String),
    HashMismatch {
        expected: String,
        actual: String,
    },
    SizeMismatch {
        expected: u64,
        actual: u64,
    },
    TooLarge(u64),
    Io(String),
    /// 调试构建未放开真实替换。
    DebugBuildBlocked,
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Http(reason) => write!(formatter, "网络请求失败：{reason}"),
            Self::InvalidManifest(reason) => write!(formatter, "更新清单无效：{reason}"),
            Self::InvalidSignature(reason) => write!(formatter, "签名校验失败：{reason}"),
            Self::InvalidPublicKey(reason) => write!(formatter, "更新公钥无效：{reason}"),
            Self::HashMismatch { expected, actual } => {
                write!(formatter, "SHA256 不匹配（期望 {expected}，实际 {actual}）")
            }
            Self::SizeMismatch { expected, actual } => {
                write!(
                    formatter,
                    "文件大小不匹配（期望 {expected}，实际 {actual}）"
                )
            }
            Self::TooLarge(limit) => write!(formatter, "响应超过上限 {limit} 字节"),
            Self::Io(reason) => write!(formatter, "文件操作失败：{reason}"),
            Self::DebugBuildBlocked => write!(formatter, "调试构建禁止替换正在运行的 exe"),
        }
    }
}

impl std::error::Error for UpdateError {}

/// 下载边界：清单与二进制都从公开 Release 拉取；测试注入假实现。
pub trait UpdateFetcher: Send + Sync {
    /// 打开响应体：返回读取器与可选的 HTTP `Content-Length`。
    fn fetch_reader(
        &self,
        url: &str,
        limit: u64,
        timeout: Duration,
    ) -> Result<(Box<dyn Read + Send>, Option<u64>), UpdateError>;

    /// 一次性读取（清单等小文件）；默认实现复用 [`Self::fetch_reader`]。
    fn fetch(&self, url: &str, limit: u64, timeout: Duration) -> Result<Vec<u8>, UpdateError> {
        let (reader, _) = self.fetch_reader(url, limit, timeout)?;
        let mut body = Vec::new();
        reader
            .take(limit + 1)
            .read_to_end(&mut body)
            .map_err(|error| UpdateError::Http(error.to_string()))?;
        if body.len() as u64 > limit {
            return Err(UpdateError::TooLarge(limit));
        }
        Ok(body)
    }
}

/// 生产实现：ureq，自动跟随 GitHub Release 的跳转。
pub struct UreqUpdateFetcher {
    agent: ureq::Agent,
}

impl UreqUpdateFetcher {
    pub fn new() -> Self {
        Self {
            agent: ureq::AgentBuilder::new()
                .redirects(5)
                .timeout_connect(Duration::from_secs(15))
                .tls_connector(std::sync::Arc::new(
                    ureq::native_tls::TlsConnector::new().expect("初始化 Windows 原生 TLS 失败"),
                ))
                .build(),
        }
    }
}

impl Default for UreqUpdateFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateFetcher for UreqUpdateFetcher {
    fn fetch_reader(
        &self,
        url: &str,
        limit: u64,
        timeout: Duration,
    ) -> Result<(Box<dyn Read + Send>, Option<u64>), UpdateError> {
        let _ = limit;
        let response = self
            .agent
            .get(url)
            .timeout(timeout)
            .call()
            .map_err(|error| UpdateError::Http(error.to_string()))?;
        let content_length = response
            .header("Content-Length")
            .and_then(|value| value.parse::<u64>().ok());
        let reader: Box<dyn Read + Send> = Box::new(response.into_reader());
        Ok((reader, content_length))
    }
}

/// 下载并校验更新二进制；成功后返回 staging 中的 exe 路径。
///
/// 顺序固定为「大小 → SHA256 → 落盘」，任一失败都不产生可安装文件。
/// 生产路径走 [`download_asset`] + [`verify_and_stage`]（需要进度与校验阶段）。
#[cfg(test)]
pub fn download_and_stage(
    fetcher: &dyn UpdateFetcher,
    manifest: &LatestManifest,
    staging_dir: &Path,
) -> Result<PathBuf, UpdateError> {
    let bytes = download_asset(fetcher, manifest, |_, _| {})?;
    verify_and_stage(&bytes, manifest, staging_dir)
}

/// 流式下载资产到内存；每读入一块回调一次进度（已下载字节、期望总字节）。
///
/// 平均速率按 [`DOWNLOAD_RATE_BYTES_PER_SEC`] 限速：每块读入后按目标耗时补齐等待。
pub fn download_asset(
    fetcher: &dyn UpdateFetcher,
    manifest: &LatestManifest,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<Vec<u8>, UpdateError> {
    if manifest.asset.size > MAX_ASSET_BYTES {
        return Err(UpdateError::TooLarge(MAX_ASSET_BYTES));
    }
    let limit = manifest.asset.size;
    let rate = DOWNLOAD_RATE_BYTES_PER_SEC;
    let (mut reader, _content_length) =
        fetcher.fetch_reader(&manifest.asset.url, limit, download_timeout(limit, rate))?;
    let mut body = Vec::with_capacity(limit as usize);
    let mut buf = [0_u8; 64 * 1024];
    let started = Instant::now();
    loop {
        let read = reader
            .read(&mut buf)
            .map_err(|error| UpdateError::Http(error.to_string()))?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&buf[..read]);
        if body.len() as u64 > limit {
            return Err(UpdateError::TooLarge(limit));
        }
        // 1. 已读字节数换算目标耗时，落后再多等一会，把平均速率压到限速以内。
        let wait = throttle_delay(body.len() as u64, started.elapsed(), rate);
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        on_progress(body.len() as u64, limit);
    }
    Ok(body)
}

/// 按限速目标计算读完 `downloaded` 字节后还需等待的时长。
///
/// 已耗时超过目标耗时返回 0，不追赶也不惩罚网络慢的读块。
fn throttle_delay(downloaded: u64, elapsed: Duration, rate: u64) -> Duration {
    if rate == 0 {
        return Duration::ZERO;
    }
    let target_nanos = u128::from(downloaded).saturating_mul(1_000_000_000) / u128::from(rate);
    let remaining = target_nanos.saturating_sub(elapsed.as_nanos());
    Duration::from_nanos(remaining as u64)
}

/// 按限速与包大小推算下载请求超时：限速走完全包的两倍时间，且不低于 10 分钟。
fn download_timeout(size: u64, rate: u64) -> Duration {
    if rate == 0 {
        return DOWNLOAD_TIMEOUT_FLOOR;
    }
    let full_seconds = size / rate + 1;
    DOWNLOAD_TIMEOUT_FLOOR.max(Duration::from_secs(full_seconds.saturating_mul(2)))
}

/// 大小与 SHA256 校验，通过后原子落盘到 staging。
pub fn verify_and_stage(
    bytes: &[u8],
    manifest: &LatestManifest,
    staging_dir: &Path,
) -> Result<PathBuf, UpdateError> {
    let version = manifest.version()?;
    if bytes.len() as u64 != manifest.asset.size {
        return Err(UpdateError::SizeMismatch {
            expected: manifest.asset.size,
            actual: bytes.len() as u64,
        });
    }
    let actual = sha256_hex(bytes);
    let expected = manifest.asset.sha256.trim().to_ascii_lowercase();
    if actual != expected {
        return Err(UpdateError::HashMismatch { expected, actual });
    }
    std::fs::create_dir_all(staging_dir).map_err(|error| UpdateError::Io(error.to_string()))?;
    let staged = staging_dir.join(format!("BubbleTool-{version}.exe"));
    atomic_write(&staged, bytes).map_err(|error| UpdateError::Io(error.to_string()))?;
    info!(version = %version, path = %staged.display(), "更新包已下载并通过校验");
    Ok(staged)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex_encode(&digest)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn hex_decode(text: &str) -> Result<Vec<u8>, UpdateError> {
    let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
    if !compact.len().is_multiple_of(2) {
        return Err(UpdateError::InvalidSignature(format!(
            "hex 长度必须为偶数：{}",
            compact.len()
        )));
    }
    let mut bytes = Vec::with_capacity(compact.len() / 2);
    let chars: Vec<char> = compact.chars().collect();
    for index in (0..chars.len()).step_by(2) {
        let high = chars[index]
            .to_digit(16)
            .ok_or_else(|| UpdateError::InvalidSignature("hex 含非法字符".to_owned()))?;
        let low = chars[index + 1]
            .to_digit(16)
            .ok_or_else(|| UpdateError::InvalidSignature("hex 含非法字符".to_owned()))?;
        bytes.push((high * 16 + low) as u8);
    }
    Ok(bytes)
}

// ---------------------------------------------------------------------------
// 检查节奏
// ---------------------------------------------------------------------------

/// 自动检查节奏：启动后立即首检，此后每 6 小时；可禁用。
#[derive(Debug, Clone)]
pub struct CheckSchedule {
    first_delay: Duration,
    interval: Duration,
    next_at: Option<Instant>,
}

impl CheckSchedule {
    pub fn started(now: Instant) -> Self {
        Self {
            first_delay: FIRST_CHECK_DELAY,
            interval: CHECK_INTERVAL,
            next_at: Some(now + FIRST_CHECK_DELAY),
        }
    }

    pub fn disabled() -> Self {
        Self {
            first_delay: FIRST_CHECK_DELAY,
            interval: CHECK_INTERVAL,
            next_at: None,
        }
    }

    /// 测试用短节奏：首检与间隔显式给出。
    #[cfg(test)]
    pub fn with_timing(now: Instant, first_delay: Duration, interval: Duration) -> Self {
        Self {
            first_delay,
            interval,
            next_at: Some(now + first_delay),
        }
    }

    pub fn enabled(&self) -> bool {
        self.next_at.is_some()
    }

    #[cfg(test)]
    pub fn next_check(&self) -> Option<Instant> {
        self.next_at
    }

    /// 开启自动检查：从当前时刻重新计首检延迟。
    pub fn enable(&mut self, now: Instant) {
        if self.next_at.is_none() {
            self.next_at = Some(now + self.first_delay);
        }
    }

    pub fn disable(&mut self) {
        self.next_at = None;
    }

    pub fn is_due(&self, now: Instant) -> bool {
        self.next_at.is_some_and(|next| now >= next)
    }

    /// 距离下次自动检查的等待时长；已到期为 0，禁用为 `None`。
    pub fn wait_duration(&self, now: Instant) -> Option<Duration> {
        self.next_at.map(|next| next.saturating_duration_since(now))
    }

    /// 一次检查（自动或手动）完成后重排；手动检查同样推迟下一次自动检查。
    pub fn note_checked(&mut self, now: Instant) {
        if self.next_at.is_some() {
            self.next_at = Some(now + self.interval);
        }
    }
}

// ---------------------------------------------------------------------------
// 后台检查与下载服务
// ---------------------------------------------------------------------------

/// 更新设置的服务侧快照（由 `Settings.update` 生成）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateConfig {
    pub channel: UpdateChannel,
    pub skipped_version: Option<String>,
    pub auto_check: bool,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            channel: UpdateChannel::Stable,
            skipped_version: None,
            auto_check: true,
        }
    }
}

impl UpdateConfig {
    /// 从设置文件的 `update` 段生成服务配置。
    pub fn from_settings(settings: &crate::core::config::UpdateSettings) -> Self {
        Self {
            channel: settings.channel,
            skipped_version: settings.skipped_version.clone(),
            auto_check: settings.auto_check,
        }
    }
}

/// 更新流程所处阶段，供「关于与更新」页展示。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UpdatePhase {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Downloading,
    /// 下载完成、正在做大小与 SHA256 校验。
    Verifying,
    Ready,
    Skipped,
    Failed,
}

/// 下载进度快照；分母固定为清单里的 `asset.size`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: u64,
}

impl DownloadProgress {
    /// 已完成比例（0–1）；总大小为 0 时返回 0。
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.downloaded as f32 / self.total as f32).clamp(0.0, 1.0)
        }
    }
}

/// 已下载并校验完成的更新。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadyUpdate {
    pub version: String,
    pub notes: String,
    pub staged_exe: PathBuf,
}

/// 更新状态快照；后台线程写入，UI 每帧读取。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateStatus {
    pub phase: UpdatePhase,
    pub channel: UpdateChannel,
    pub latest_version: Option<String>,
    pub notes: String,
    /// 最近一次检查（无论成功或失败）的 Unix 秒。
    pub last_checked_unix: Option<i64>,
    pub error: Option<String>,
    pub ready: Option<ReadyUpdate>,
    /// 下载进度；仅 `Downloading` 阶段有值。
    pub download: Option<DownloadProgress>,
}

impl UpdateStatus {
    pub fn is_ready(&self) -> bool {
        self.ready.is_some()
    }
}

/// 后台线程投递给 UI 的更新事件（用于通知与状态提示）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateEvent {
    Checking,
    UpToDate {
        latest: Option<String>,
    },
    Downloading {
        version: String,
    },
    Ready {
        version: String,
        notes: String,
        staged_exe: PathBuf,
    },
    Skipped {
        version: String,
    },
    Failed {
        message: String,
    },
}

enum Command {
    Configure(UpdateConfig),
    CheckNow,
    Stop,
}

/// 更新服务句柄：Drop 时通知线程退出（不阻塞等待进行中的下载）。
pub struct UpdateService {
    commands: crossbeam_channel::Sender<Command>,
    events: crossbeam_channel::Receiver<UpdateEvent>,
    status: Arc<std::sync::Mutex<UpdateStatus>>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl UpdateService {
    /// 生产入口：ureq + GitHub Release + 内置（或环境变量覆盖的）公钥。
    pub fn spawn(update_dir: PathBuf, current: Version, config: UpdateConfig) -> Self {
        Self::spawn_with(
            update_dir,
            current,
            config,
            Arc::new(UreqUpdateFetcher::new()),
            manifest_url(),
            signing_key_hex(),
        )
    }

    /// 测试入口：注入假下载器、清单地址与公钥。
    pub fn spawn_with(
        update_dir: PathBuf,
        current: Version,
        config: UpdateConfig,
        fetcher: Arc<dyn UpdateFetcher>,
        manifest_url: String,
        pubkey_hex: String,
    ) -> Self {
        let schedule = if config.auto_check {
            CheckSchedule::started(Instant::now())
        } else {
            CheckSchedule::disabled()
        };
        Self::spawn_with_schedule(
            update_dir,
            current,
            config,
            fetcher,
            manifest_url,
            pubkey_hex,
            schedule,
        )
    }

    fn spawn_with_schedule(
        update_dir: PathBuf,
        current: Version,
        config: UpdateConfig,
        fetcher: Arc<dyn UpdateFetcher>,
        manifest_url: String,
        pubkey_hex: String,
        schedule: CheckSchedule,
    ) -> Self {
        Self::spawn_with_timing(
            update_dir,
            current,
            config,
            fetcher,
            manifest_url,
            pubkey_hex,
            schedule,
            READY_REMINDER_INTERVAL,
        )
    }

    /// 测试入口：显式注入检查节奏与就绪重弹间隔。
    #[allow(clippy::too_many_arguments)]
    fn spawn_with_timing(
        update_dir: PathBuf,
        current: Version,
        config: UpdateConfig,
        fetcher: Arc<dyn UpdateFetcher>,
        manifest_url: String,
        pubkey_hex: String,
        schedule: CheckSchedule,
        remind_interval: Duration,
    ) -> Self {
        let (command_tx, command_rx) = crossbeam_channel::unbounded();
        let (event_tx, event_rx) = crossbeam_channel::unbounded();
        info!(
            dir = %update_dir.display(),
            channel = config.channel.as_str(),
            auto_check = config.auto_check,
            "应用更新服务已启动"
        );
        let status = Arc::new(std::sync::Mutex::new(UpdateStatus {
            channel: config.channel,
            ..UpdateStatus::default()
        }));
        let thread_status = status.clone();
        let join = std::thread::Builder::new()
            .name("app-updater".to_owned())
            .spawn(move || {
                let mut worker = Worker {
                    update_dir,
                    current,
                    config,
                    fetcher,
                    manifest_url,
                    pubkey_hex,
                    status: thread_status,
                    events: event_tx,
                    schedule,
                    remind_interval,
                    next_reminder_at: None,
                };
                worker.run(command_rx);
            })
            .ok();
        Self {
            commands: command_tx,
            events: event_rx,
            status,
            join,
        }
    }

    pub fn poll_events(&self) -> Vec<UpdateEvent> {
        self.events.try_iter().collect()
    }

    pub fn status(&self) -> UpdateStatus {
        self.status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_default()
    }

    /// 设置变化后下发；自动检查开关变化时重排首检延迟。
    pub fn configure(&self, config: UpdateConfig) {
        let _ = self.commands.send(Command::Configure(config));
    }

    pub fn check_now(&self) {
        let _ = self.commands.send(Command::CheckNow);
    }

    /// 通知线程退出；进行中的下载不会被中断，进程退出时由系统回收。
    pub fn shutdown(&mut self) {
        let _ = self.commands.send(Command::Stop);
        let _ = self.join.take();
    }
}

impl Drop for UpdateService {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
    }
}

struct Worker {
    update_dir: PathBuf,
    current: Version,
    config: UpdateConfig,
    fetcher: Arc<dyn UpdateFetcher>,
    manifest_url: String,
    pubkey_hex: String,
    status: Arc<std::sync::Mutex<UpdateStatus>>,
    events: crossbeam_channel::Sender<UpdateEvent>,
    schedule: CheckSchedule,
    /// 就绪更新重新提醒间隔；生产为 24 小时，测试可注入短间隔。
    remind_interval: Duration,
    /// 下一次重弹就绪提醒的时刻；没有就绪更新时为 `None`。
    next_reminder_at: Option<Instant>,
}

impl Worker {
    fn run(&mut self, commands: crossbeam_channel::Receiver<Command>) {
        loop {
            let now = Instant::now();
            // 1. 先处理到期的就绪重弹，再看自动检查，两者互不吞掉。
            if self.reminder_due(now) {
                self.emit_ready_reminder(now);
                continue;
            }
            if self.schedule.is_due(now) {
                self.run_check();
                self.schedule.note_checked(Instant::now());
                continue;
            }
            let wait = self.next_wait(now);
            let command = match wait {
                Some(duration) => commands.recv_timeout(duration),
                None => commands
                    .recv()
                    .map_err(|_| crossbeam_channel::RecvTimeoutError::Disconnected),
            };
            match command {
                Ok(Command::Configure(config)) => self.apply_config(config),
                Ok(Command::CheckNow) => {
                    self.run_check();
                    self.schedule.note_checked(Instant::now());
                }
                Ok(Command::Stop) | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                    debug!("更新服务线程退出");
                    return;
                }
                // 超时表示某个等待点到期，回到循环顶部按到期项分发。
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// 下一次需要唤醒的等待时长：自动检查与就绪重弹取较小值。
    fn next_wait(&self, now: Instant) -> Option<Duration> {
        let check_wait = self.schedule.wait_duration(now);
        let reminder_wait = self
            .next_reminder_at
            .map(|due| due.saturating_duration_since(now));
        match (check_wait, reminder_wait) {
            (Some(check), Some(reminder)) => Some(check.min(reminder)),
            (check, reminder) => check.or(reminder),
        }
    }

    /// 就绪重弹是否到期；就绪更新已消失（被跳过或清空）时清掉定时器。
    fn reminder_due(&mut self, now: Instant) -> bool {
        let Some(due) = self.next_reminder_at else {
            return false;
        };
        if now < due {
            return false;
        }
        if self.status().is_some_and(|status| status.ready.is_some()) {
            return true;
        }
        self.next_reminder_at = None;
        false
    }

    /// 重发一次就绪事件，复用原气泡链路提醒用户重启，并预约下一次重弹。
    fn emit_ready_reminder(&mut self, now: Instant) {
        let Some(ready) = self.status().and_then(|status| status.ready) else {
            self.next_reminder_at = None;
            return;
        };
        info!(version = %ready.version, "就绪更新仍未重启，再次提醒");
        self.next_reminder_at = Some(now + self.remind_interval);
        let _ = self.events.send(UpdateEvent::Ready {
            version: ready.version,
            notes: ready.notes,
            staged_exe: ready.staged_exe,
        });
    }

    fn apply_config(&mut self, config: UpdateConfig) {
        let was_enabled = self.schedule.enabled();
        self.config = config;
        if self.config.auto_check && !was_enabled {
            self.schedule.enable(Instant::now());
        } else if !self.config.auto_check {
            self.schedule.disable();
        }
        // 用户跳过刚下载好的版本时，先删 staging 文件再发布「已跳过」状态，
        // 保证界面看到状态时文件已经不在。
        let skipped = self.config.skipped_version.clone();
        let discard = self
            .status()
            .and_then(|status| status.ready)
            .filter(|ready| skipped.as_deref() == Some(ready.version.as_str()));
        let discarded = discard.is_some();
        if let Some(ready) = &discard {
            let _ = std::fs::remove_file(&ready.staged_exe);
            info!(version = %ready.version, "已丢弃被跳过版本的下载文件");
        }
        self.set_status(|status| {
            status.channel = self.config.channel;
            status.download = None;
            if discarded {
                status.ready = None;
                status.phase = UpdatePhase::Skipped;
            } else if !status.is_ready() && status.phase != UpdatePhase::Failed {
                status.phase = UpdatePhase::Idle;
            }
        });
        if discarded {
            self.next_reminder_at = None;
        }
    }

    fn run_check(&mut self) {
        let ready_before = self.status().and_then(|status| status.ready);
        if ready_before.is_none() {
            self.set_status(|status| {
                status.phase = UpdatePhase::Checking;
                status.error = None;
                status.channel = self.config.channel;
                status.download = None;
            });
            let _ = self.events.send(UpdateEvent::Checking);
        }

        match self.check_once() {
            Ok(UpdateDecision::UpToDate) => {
                if ready_before.is_some() {
                    // 1. 已有就绪更新时只刷新检查时间，不推翻可安装状态。
                    self.mark_checked_ok();
                } else {
                    self.set_status(|status| {
                        status.phase = UpdatePhase::UpToDate;
                        status.last_checked_unix = Some(now_unix());
                        status.error = None;
                        status.download = None;
                    });
                    let _ = self.events.send(UpdateEvent::UpToDate {
                        latest: self.status().and_then(|status| status.latest_version),
                    });
                }
            }
            Ok(UpdateDecision::Skipped { version }) => {
                let skipped_ready = ready_before
                    .as_ref()
                    .is_some_and(|ready| ready.version == version.to_string());
                if ready_before.is_some() && !skipped_ready {
                    // 1. 跳过的是别的版本，已就绪更新保持可安装与每日提醒。
                    self.mark_checked_ok();
                } else {
                    if let Some(ready) = ready_before.as_ref() {
                        let _ = std::fs::remove_file(&ready.staged_exe);
                    }
                    self.set_status(|status| {
                        status.phase = UpdatePhase::Skipped;
                        status.ready = None;
                        status.latest_version = Some(version.to_string());
                        status.last_checked_unix = Some(now_unix());
                        status.error = None;
                        status.download = None;
                    });
                    self.next_reminder_at = None;
                    let _ = self.events.send(UpdateEvent::Skipped {
                        version: version.to_string(),
                    });
                }
            }
            Ok(UpdateDecision::Available { version, manifest }) => {
                let same_ready = ready_before
                    .as_ref()
                    .is_some_and(|ready| ready.version == version.to_string());
                if same_ready {
                    // 1. 同一版本已就绪：不重复下载，保留原有提醒节奏。
                    self.mark_checked_ok();
                } else {
                    // 2. 强制更新：发现新版本直接后台限速下载，不再等待用户确认。
                    self.download(manifest);
                }
            }
            Err(error) => {
                if ready_before.is_some() {
                    // 1. 已有就绪更新时检查失败不推翻可安装状态，记录错误等下次检查。
                    warn!(%error, "应用更新检查失败，保留已就绪更新");
                    self.set_status(|status| {
                        status.error = Some(error.to_string());
                        status.last_checked_unix = Some(now_unix());
                        status.download = None;
                    });
                } else {
                    self.fail(error);
                }
            }
        }
    }

    /// 检查成功但没有新动作（同版本已就绪等）：只刷新检查时间并清空错误。
    fn mark_checked_ok(&self) {
        self.set_status(|status| {
            status.last_checked_unix = Some(now_unix());
            status.error = None;
            status.download = None;
        });
    }

    fn check_once(&self) -> Result<UpdateDecision, UpdateError> {
        let key = verifying_key_from_hex(&self.pubkey_hex)?;
        let bytes = self.fetcher.fetch(
            &self.manifest_url,
            MAX_MANIFEST_BYTES,
            Duration::from_secs(30),
        )?;
        let manifest = LatestManifest::from_json(&bytes)?;
        manifest.verify(&key)?;
        let manifest_version = manifest.version()?;
        let decision = decide(
            &self.current,
            self.config.skipped_version.as_deref(),
            manifest,
        )?;
        if let Ok(mut status) = self.status.lock() {
            status.latest_version = Some(manifest_version.to_string());
        }
        Ok(decision)
    }

    fn download(&mut self, manifest: LatestManifest) {
        let version = match manifest.version() {
            Ok(version) => version.to_string(),
            Err(error) => {
                self.fail(error);
                return;
            }
        };
        let total = manifest.asset.size;
        self.set_status(|status| {
            status.phase = UpdatePhase::Downloading;
            status.latest_version = Some(version.clone());
            status.notes = manifest.notes.clone();
            status.error = None;
            status.download = Some(DownloadProgress {
                downloaded: 0,
                total,
            });
        });
        let _ = self.events.send(UpdateEvent::Downloading {
            version: version.clone(),
        });

        let downloaded = download_asset(self.fetcher.as_ref(), &manifest, |downloaded, total| {
            self.set_status(|status| {
                if status.phase == UpdatePhase::Downloading {
                    status.download = Some(DownloadProgress { downloaded, total });
                }
            });
        });
        match downloaded {
            Ok(bytes) => {
                self.set_status(|status| {
                    status.phase = UpdatePhase::Verifying;
                    status.download = None;
                });
                match verify_and_stage(&bytes, &manifest, &self.update_dir) {
                    Ok(staged_exe) => {
                        let ready = ReadyUpdate {
                            version,
                            notes: manifest.notes.clone(),
                            staged_exe,
                        };
                        self.set_status(|status| {
                            status.phase = UpdatePhase::Ready;
                            status.last_checked_unix = Some(now_unix());
                            status.ready = Some(ready.clone());
                            status.error = None;
                        });
                        // 1. 下载完成立即提醒一次，并预约 interval 后的下一次重弹。
                        self.next_reminder_at = Some(Instant::now() + self.remind_interval);
                        let _ = self.events.send(UpdateEvent::Ready {
                            version: ready.version,
                            notes: ready.notes,
                            staged_exe: ready.staged_exe,
                        });
                    }
                    Err(error) => self.fail(error),
                }
            }
            Err(error) => self.fail(error),
        }
    }

    fn fail(&self, error: UpdateError) {
        warn!(%error, "应用更新检查/下载失败");
        let message = error.to_string();
        self.set_status(|status| {
            // 1. 已有就绪更新时保留可安装状态与版本信息，只记录错误。
            if let Some(ready) = status.ready.clone() {
                status.phase = UpdatePhase::Ready;
                status.latest_version = Some(ready.version);
                status.notes = ready.notes;
            } else {
                status.phase = UpdatePhase::Failed;
            }
            status.error = Some(message.clone());
            status.last_checked_unix = Some(now_unix());
            status.download = None;
        });
        let _ = self.events.send(UpdateEvent::Failed { message });
    }

    fn status(&self) -> Option<UpdateStatus> {
        self.status.lock().ok().map(|status| status.clone())
    }

    fn set_status(&self, update: impl FnOnce(&mut UpdateStatus)) {
        if let Ok(mut status) = self.status.lock() {
            update(&mut status);
        }
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// 更新助手（进程退出后替换 exe）
// ---------------------------------------------------------------------------

/// 调试构建是否允许真实替换 exe：发布构建始终允许，调试构建需显式开关。
pub fn install_allowed(debug_build: bool, env_flag: Option<&str>) -> bool {
    !debug_build || env_flag.is_some_and(|value| value.trim() == "1")
}

/// 当前构建是否被调试防护拦住。
pub fn debug_install_blocked() -> bool {
    !install_allowed(
        cfg!(debug_assertions),
        std::env::var(ALLOW_DEBUG_UPDATE_ENV).ok().as_deref(),
    )
}

/// 更新助手的生成结果；脚本已在 [`prepare_install`] 中落盘。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPlan {
    pub script_path: PathBuf,
    pub target_exe: PathBuf,
    pub staged_exe: PathBuf,
    pub backup_exe: PathBuf,
    pub log_path: PathBuf,
    pub wait_pid: u32,
    pub script: String,
}

/// 生成 PowerShell 更新助手：等待进程退出 → 备份 → 替换 → 失败回滚 → 重启。
///
/// 脚本保持纯 ASCII（Windows PowerShell 5.1 对无 BOM 的 UTF-8 会按 ANSI 读取），
/// 路径一律用单引号字面量，单引号自身双写转义。
pub fn install_script(
    wait_pid: u32,
    target_exe: &Path,
    staged_exe: &Path,
    backup_exe: &Path,
    log_path: &Path,
) -> String {
    let target = ps_quote(&target_exe.to_string_lossy());
    let staged = ps_quote(&staged_exe.to_string_lossy());
    let backup = ps_quote(&backup_exe.to_string_lossy());
    let log = ps_quote(&log_path.to_string_lossy());
    format!(
        r#"# BubbleTool update helper: wait for the app to exit, replace the exe and restart it.
# The previous executable is kept as a backup and restored when replacement fails.
$ErrorActionPreference = 'Stop'
$target = {target}
$staged = {staged}
$backup = {backup}
$logPath = {log}
$waitPid = {wait_pid}

function Write-UpdateLog([string]$message) {{
    $stamp = (Get-Date).ToString('yyyy-MM-dd HH:mm:ss')
    Add-Content -LiteralPath $logPath -Value ('[' + $stamp + '] ' + $message) -Encoding UTF8
}}

Write-UpdateLog 'update helper started'
for ($i = 0; $i -lt 240; $i++) {{
    if (-not (Get-Process -Id $waitPid -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 500
}}
if (Get-Process -Id $waitPid -ErrorAction SilentlyContinue) {{
    Write-UpdateLog 'timed out waiting for BubbleTool to exit; update aborted'
    exit 1
}}

try {{
    Copy-Item -LiteralPath $target -Destination $backup -Force
    Copy-Item -LiteralPath $staged -Destination $target -Force
    Write-UpdateLog 'replaced BubbleTool.exe'
}}
catch {{
    Write-UpdateLog ('replace failed: ' + $_.Exception.Message)
    if (Test-Path -LiteralPath $backup) {{
        Copy-Item -LiteralPath $backup -Destination $target -Force
        Write-UpdateLog 'restored the previous executable'
    }}
    exit 1
}}

try {{
    Start-Process -FilePath $target
    Write-UpdateLog 'restarted BubbleTool'
}}
catch {{
    Write-UpdateLog ('restart failed: ' + $_.Exception.Message)
    exit 1
}}
exit 0
"#
    )
}

/// 生成并落盘更新助手脚本（不启动）。
pub fn prepare_install(
    ready: &ReadyUpdate,
    target_exe: &Path,
    wait_pid: u32,
) -> Result<InstallPlan, UpdateError> {
    if !target_exe.is_file() {
        return Err(UpdateError::Io(format!(
            "找不到当前 exe：{}",
            target_exe.display()
        )));
    }
    if !ready.staged_exe.is_file() {
        return Err(UpdateError::Io(format!(
            "找不到已下载的更新：{}",
            ready.staged_exe.display()
        )));
    }
    let update_dir = ready
        .staged_exe
        .parent()
        .ok_or_else(|| UpdateError::Io("更新文件缺少所在目录".to_owned()))?;
    std::fs::create_dir_all(update_dir).map_err(|error| UpdateError::Io(error.to_string()))?;
    let script_path = update_dir.join("apply-update.ps1");
    let backup_exe = target_exe.with_extension("exe.bak");
    let log_path = update_dir.join("update-helper.log");
    let script = install_script(
        wait_pid,
        target_exe,
        &ready.staged_exe,
        &backup_exe,
        &log_path,
    );
    atomic_write(&script_path, script.as_bytes())
        .map_err(|error| UpdateError::Io(error.to_string()))?;
    Ok(InstallPlan {
        script_path,
        target_exe: target_exe.to_path_buf(),
        staged_exe: ready.staged_exe.clone(),
        backup_exe,
        log_path,
        wait_pid,
        script,
    })
}

/// 启动更新助手（隐藏窗口）；调用方应立即退出让脚本完成替换。
pub fn launch_install_helper(plan: &InstallPlan) -> Result<(), UpdateError> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
            ])
            .arg(&plan.script_path)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|error| UpdateError::Io(format!("启动更新助手失败：{error}")))?;
        info!(
            script = %plan.script_path.display(),
            pid = plan.wait_pid,
            "更新助手已启动，等待应用退出后替换 exe"
        );
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = plan;
        Err(UpdateError::Io("更新助手仅支持 Windows".to_owned()))
    }
}

/// 准备并启动更新助手；调试构建默认拒绝（见 [`debug_install_blocked`]）。
pub fn install_ready_update(
    ready: &ReadyUpdate,
    target_exe: &Path,
    debug_build: bool,
) -> Result<InstallPlan, UpdateError> {
    install_ready_update_with(
        ready,
        target_exe,
        debug_build,
        std::env::var(ALLOW_DEBUG_UPDATE_ENV).ok().as_deref(),
        std::process::id(),
    )
}

fn install_ready_update_with(
    ready: &ReadyUpdate,
    target_exe: &Path,
    debug_build: bool,
    env_flag: Option<&str>,
    wait_pid: u32,
) -> Result<InstallPlan, UpdateError> {
    if !install_allowed(debug_build, env_flag) {
        return Err(UpdateError::DebugBuildBlocked);
    }
    let plan = prepare_install(ready, target_exe, wait_pid)?;
    launch_install_helper(&plan)?;
    Ok(plan)
}

fn ps_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    /// RFC 8032 测试密钥对：只用于测试自签清单。
    const TEST_SEED_HEX: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
    const TEST_PUBKEY_HEX: &str =
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

    fn test_key() -> SigningKey {
        let bytes: [u8; 32] = hex_decode(TEST_SEED_HEX)
            .expect("seed hex")
            .try_into()
            .expect("32 bytes");
        SigningKey::from_bytes(&bytes)
    }

    fn manifest_json(version: &str, channel: &str, sha256: &str, size: u64) -> String {
        format!(
            r#"{{
                "version": "{version}",
                "channel": "{channel}",
                "notes": "修复若干问题",
                "pubDate": "2026-12-01T00:00:00Z",
                "asset": {{
                    "url": "https://github.com/janycode/bubble-tool/releases/download/v{version}/BubbleTool.exe",
                    "sha256": "{sha256}",
                    "size": {size}
                }},
                "signature": "placeholder"
            }}"#
        )
    }

    fn manifest(version: &str, channel: UpdateChannel) -> LatestManifest {
        let sha = "ab".repeat(32);
        let mut manifest =
            LatestManifest::from_json(manifest_json(version, channel.as_str(), &sha, 3).as_bytes())
                .expect("manifest");
        let key = test_key();
        manifest.signature = hex_encode(&key.sign(manifest.canonical().as_bytes()).to_bytes());
        manifest
    }

    #[test]
    fn parses_the_documented_latest_manifest() {
        let json = manifest_json("1.0.1", "stable", &"ab".repeat(32), 12_345_678);
        let parsed = LatestManifest::from_json(json.as_bytes()).expect("合法清单");
        assert_eq!(parsed.version, "1.0.1");
        assert_eq!(parsed.channel, UpdateChannel::Stable);
        assert_eq!(parsed.notes, "修复若干问题");
        assert_eq!(parsed.pub_date, "2026-12-01T00:00:00Z");
        assert_eq!(parsed.asset.size, 12_345_678);
        assert_eq!(
            parsed.canonical(),
            format!("1.0.1|{}|stable", "ab".repeat(32))
        );
    }

    #[test]
    fn channel_field_stays_stable_and_keeps_the_signed_string_format() {
        let manifest = LatestManifest::from_json(
            manifest_json("1.0.1", "stable", &"ab".repeat(32), 1).as_bytes(),
        )
        .expect("合法清单");
        let json = serde_json::to_value(&manifest).expect("序列化清单");
        assert_eq!(json["channel"], "stable", "channel 字段必须保留且为 stable");
        assert_eq!(
            manifest.canonical(),
            format!("1.0.1|{}|stable", "ab".repeat(32)),
            "验签串仍是 version|sha256|channel"
        );
        assert_eq!(
            serde_json::to_value(UpdateChannel::Stable).expect("序列化通道"),
            "stable"
        );
    }

    #[test]
    fn legacy_beta_channel_migrates_to_stable() {
        let manifest = LatestManifest::from_json(
            manifest_json("1.0.1", "beta", &"ab".repeat(32), 1).as_bytes(),
        )
        .expect("历史清单仍可解析");
        assert_eq!(manifest.channel, UpdateChannel::Stable);
        assert_eq!(
            serde_json::from_str::<UpdateChannel>("\"beta\"").expect("历史 beta 值"),
            UpdateChannel::Stable,
            "beta 通道已移除，读取时迁移为稳定通道"
        );
    }

    #[test]
    fn rejects_manifest_missing_asset_or_signature() {
        let missing_asset = r#"{"version":"1.0.1","channel":"stable","signature":"00"}"#;
        assert!(LatestManifest::from_json(missing_asset.as_bytes()).is_err());

        let zero_size = manifest_json("1.0.1", "stable", &"ab".repeat(32), 0);
        assert!(LatestManifest::from_json(zero_size.as_bytes()).is_err());

        let no_signature = manifest_json("1.0.1", "stable", &"ab".repeat(32), 1)
            .replace(r#""signature": "placeholder""#, r#""signature": """#);
        assert!(LatestManifest::from_json(no_signature.as_bytes()).is_err());
    }

    #[test]
    fn accepts_a_valid_signature_and_rejects_tampering() {
        let key = test_key();
        let public = verifying_key_from_hex(TEST_PUBKEY_HEX).expect("公钥");
        let manifest = manifest("1.0.1", UpdateChannel::Stable);
        manifest.verify(&public).expect("原始清单应通过验签");

        let mut tampered_version = manifest.clone();
        tampered_version.version = "1.0.2".to_owned();
        assert!(tampered_version.verify(&public).is_err(), "改版本必须失败");

        let mut tampered_hash = manifest.clone();
        tampered_hash.asset.sha256 = "cd".repeat(32);
        assert!(tampered_hash.verify(&public).is_err(), "改哈希必须失败");

        let mut tampered_channel = manifest.clone();
        // 清单频道固定 stable：用 beta 规范串签名，按 stable 验签必须失败。
        let beta_message = format!("1.0.1|{}|beta", tampered_channel.asset.sha256);
        tampered_channel.signature = hex_encode(&key.sign(beta_message.as_bytes()).to_bytes());
        assert!(
            tampered_channel.verify(&public).is_err(),
            "验签串频道必须固定 stable"
        );

        let other_key = verifying_key_from_hex(&"11".repeat(32)).expect("另一把公钥");
        assert!(manifest.verify(&other_key).is_err(), "错误公钥必须拒绝");
        let _ = key;
    }

    #[test]
    fn signer_tool_output_is_accepted_by_the_manifest_verifier() {
        let key = bubble_tool::signing::parse_signing_key(TEST_SEED_HEX).expect("签名私钥");
        let public = verifying_key_from_hex(TEST_PUBKEY_HEX).expect("公钥");
        let mut manifest = manifest("1.0.1", UpdateChannel::Stable);
        assert_eq!(
            bubble_tool::signing::latest_canonical("1.0.1", &manifest.asset.sha256, "stable"),
            manifest.canonical(),
            "发布工具与客户端必须使用同一个规范化串"
        );
        let signature = bubble_tool::signing::sign_bytes(&key, manifest.canonical().as_bytes());
        manifest.signature = bubble_tool::signing::signature_hex(&signature);
        manifest
            .verify(&public)
            .expect("bubble-sign 生成的 hex 签名必须被应用更新验签接受");
    }

    #[test]
    fn invalid_public_key_hex_is_an_error() {
        assert!(verifying_key_from_hex("zz").is_err());
        assert!(verifying_key_from_hex(&"11".repeat(31)).is_err());
    }

    #[test]
    fn newer_stable_version_is_available() {
        let current = parse_version("1.0.0").expect("当前版本");
        let decision =
            decide(&current, None, manifest("1.0.1", UpdateChannel::Stable)).expect("比较");
        match decision {
            UpdateDecision::Available { version, .. } => {
                assert_eq!(version, Version::new(1, 0, 1));
            }
            other => panic!("应发现新版本：{other:?}"),
        }
    }

    #[test]
    fn same_or_older_version_does_not_prompt() {
        let current = parse_version("1.2.0").expect("当前版本");
        for version in ["1.2.0", "1.1.9"] {
            let decision =
                decide(&current, None, manifest(version, UpdateChannel::Stable)).expect("比较");
            assert_eq!(decision, UpdateDecision::UpToDate, "{version}");
        }
    }

    #[test]
    fn semver_prereleases_are_ignored_on_the_stable_channel() {
        let current = parse_version("1.0.0").expect("当前版本");
        let decision = decide(
            &current,
            None,
            manifest("1.1.0-beta.1", UpdateChannel::Stable),
        )
        .expect("比较");
        assert_eq!(decision, UpdateDecision::UpToDate);
    }

    #[test]
    fn skipped_version_is_not_offered_but_other_versions_are() {
        let current = parse_version("1.0.0").expect("当前版本");
        let decision = decide(
            &current,
            Some("1.0.1"),
            manifest("1.0.1", UpdateChannel::Stable),
        )
        .expect("比较");
        assert_eq!(
            decision,
            UpdateDecision::Skipped {
                version: Version::new(1, 0, 1)
            }
        );

        let decision = decide(
            &current,
            Some("v1.0.1"),
            manifest("1.0.2", UpdateChannel::Stable),
        )
        .expect("比较");
        assert!(matches!(decision, UpdateDecision::Available { .. }));
    }

    #[test]
    fn versions_allow_a_release_tag_prefix() {
        assert_eq!(
            parse_version("v1.2.3").expect("版本"),
            Version::new(1, 2, 3)
        );
        let current = parse_version("1.0.0").expect("当前版本");
        let decision =
            decide(&current, None, manifest("v1.0.1", UpdateChannel::Stable)).expect("比较");
        assert!(matches!(decision, UpdateDecision::Available { .. }));
    }

    #[test]
    fn schedule_checks_immediately_then_every_six_hours() {
        let start = Instant::now();
        let mut schedule = CheckSchedule::started(start);
        assert_eq!(schedule.next_check(), Some(start + FIRST_CHECK_DELAY));
        assert!(schedule.is_due(start), "启动后应立即首检");
        assert_eq!(schedule.wait_duration(start), Some(Duration::ZERO));

        let checked_at = start + FIRST_CHECK_DELAY;
        schedule.note_checked(checked_at);
        assert_eq!(schedule.next_check(), Some(checked_at + CHECK_INTERVAL));
        assert_eq!(
            schedule.wait_duration(checked_at + Duration::from_secs(3600)),
            Some(Duration::from_secs(5 * 3600))
        );
    }

    #[test]
    fn disabling_and_reenabling_auto_check_resets_the_first_delay() {
        let start = Instant::now();
        let mut schedule = CheckSchedule::started(start);
        schedule.disable();
        assert!(!schedule.enabled());
        assert_eq!(schedule.wait_duration(start), None);
        assert!(!schedule.is_due(start + Duration::from_secs(24 * 3600)));

        let later = start + Duration::from_secs(3600);
        schedule.enable(later);
        assert_eq!(schedule.next_check(), Some(later + FIRST_CHECK_DELAY));
    }

    /// 假下载器：按 URL 返回预置字节，并记录请求。
    struct FakeFetcher {
        routes: std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>,
        requests: std::sync::Mutex<Vec<String>>,
    }

    impl FakeFetcher {
        fn new(url: &str, body: &[u8]) -> Self {
            Self::from_routes([(url.to_owned(), body.to_vec())])
        }

        fn from_routes(routes: impl IntoIterator<Item = (String, Vec<u8>)>) -> Self {
            Self {
                routes: std::sync::Mutex::new(routes.into_iter().collect()),
                requests: std::sync::Mutex::new(Vec::new()),
            }
        }

        /// 测试中途替换某个 URL 的响应，模拟新版本发布或清单损坏。
        fn set_route(&self, url: &str, body: impl Into<Vec<u8>>) {
            self.routes
                .lock()
                .unwrap()
                .insert(url.to_owned(), body.into());
        }

        fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl UpdateFetcher for FakeFetcher {
        fn fetch_reader(
            &self,
            url: &str,
            _limit: u64,
            _timeout: Duration,
        ) -> Result<(Box<dyn Read + Send>, Option<u64>), UpdateError> {
            self.requests.lock().unwrap().push(url.to_owned());
            let bytes = self
                .routes
                .lock()
                .unwrap()
                .get(url)
                .cloned()
                .ok_or_else(|| UpdateError::Http(format!("404：{url}")))?;
            let length = bytes.len() as u64;
            Ok((Box::new(std::io::Cursor::new(bytes)), Some(length)))
        }
    }

    fn manifest_for_bytes(version: &str, bytes: &[u8]) -> LatestManifest {
        let mut manifest = manifest(version, UpdateChannel::Stable);
        manifest.asset.url = "https://example.invalid/BubbleTool.exe".to_owned();
        manifest.asset.sha256 = sha256_hex(bytes);
        manifest.asset.size = bytes.len() as u64;
        let key = test_key();
        manifest.signature = hex_encode(&key.sign(manifest.canonical().as_bytes()).to_bytes());
        manifest
    }

    #[test]
    fn downloads_to_staging_after_size_and_sha256_checks() {
        let dir = crate::test_support::TempDir::new("update-download");
        let body = b"MZ fake executable".to_vec();
        let manifest = manifest_for_bytes("1.0.1", &body);
        let fetcher = FakeFetcher::new(&manifest.asset.url, &body);

        let staged = download_and_stage(&fetcher, &manifest, dir.path()).expect("下载成功");
        assert_eq!(staged, dir.path().join("BubbleTool-1.0.1.exe"));
        assert_eq!(std::fs::read(&staged).expect("读取 staging"), body);
        assert_eq!(fetcher.requests(), vec![manifest.asset.url.clone()]);
    }

    #[test]
    fn download_asset_reports_monotonic_progress() {
        let body = vec![7_u8; 48_000];
        let manifest = manifest_for_bytes("1.0.1", &body);
        let fetcher = FakeFetcher::new(&manifest.asset.url, &body);
        let total = body.len() as u64;
        let mut samples = Vec::new();
        let bytes = download_asset(&fetcher, &manifest, |downloaded, expected| {
            samples.push((downloaded, expected));
        })
        .expect("下载成功");
        assert_eq!(bytes, body);
        assert_eq!(samples.last(), Some(&(total, total)));
        assert!(samples.iter().all(|(_, expected)| *expected == total));
        for pair in samples.windows(2) {
            assert!(pair[1].0 >= pair[0].0, "进度应单调不减：{pair:?}");
        }
    }

    #[test]
    fn throttle_delay_spreads_bytes_over_the_target_rate() {
        let rate = DOWNLOAD_RATE_BYTES_PER_SEC;
        assert_eq!(rate, 256 * 1024);
        // 1. 64 KB 在 256 KB/s 下应占 250ms，刚开始读则还需等满 250ms。
        assert_eq!(
            throttle_delay(64 * 1024, Duration::ZERO, rate),
            Duration::from_millis(250)
        );
        // 2. 已耗时超过目标耗时不补等待，不惩罚网络慢的读块。
        assert_eq!(
            throttle_delay(64 * 1024, Duration::from_millis(300), rate),
            Duration::ZERO
        );
        // 3. 已耗时不足目标耗时只补差额。
        assert_eq!(
            throttle_delay(64 * 1024, Duration::from_millis(100), rate),
            Duration::from_millis(150)
        );
        // 4. 限速为 0 表示关闭限速，不等待。
        assert_eq!(
            throttle_delay(1024 * 1024, Duration::ZERO, 0),
            Duration::ZERO
        );
    }

    #[test]
    fn download_timeout_keeps_headroom_for_the_rate_limit() {
        // 1. 常规包体约 12MB，按 256 KB/s 约 47 秒，仍走 10 分钟超时下限。
        assert_eq!(
            download_timeout(12 * 1024 * 1024, DOWNLOAD_RATE_BYTES_PER_SEC),
            DOWNLOAD_TIMEOUT_FLOOR
        );
        // 2. 上限 256MB 的包按限速需约 1025 秒，超时放宽到两倍。
        let timeout = download_timeout(MAX_ASSET_BYTES, DOWNLOAD_RATE_BYTES_PER_SEC);
        assert_eq!(timeout, Duration::from_secs(2050));
    }

    #[test]
    fn download_asset_throttles_to_the_configured_rate() {
        let body = vec![3_u8; 64 * 1024];
        let manifest = manifest_for_bytes("1.0.1", &body);
        let fetcher = FakeFetcher::new(&manifest.asset.url, &body);
        let started = Instant::now();
        let bytes = download_asset(&fetcher, &manifest, |_, _| {}).expect("下载成功");
        let elapsed = started.elapsed();
        assert_eq!(bytes.len(), body.len());
        // 1. 64 KB 在 256 KB/s 下约 250ms；留出调度抖动余量只卡下限。
        assert!(
            elapsed >= Duration::from_millis(180),
            "限速未生效：{elapsed:?}"
        );
    }

    #[test]
    fn rejects_download_with_wrong_hash_without_leaving_an_installer() {
        let dir = crate::test_support::TempDir::new("update-hash-mismatch");
        let body = b"MZ fake executable".to_vec();
        let mut manifest = manifest_for_bytes("1.0.1", &body);
        manifest.asset.sha256 = "cd".repeat(32);
        let fetcher = FakeFetcher::new(&manifest.asset.url, &body);

        let error = download_and_stage(&fetcher, &manifest, dir.path()).expect_err("哈希不符");
        assert!(matches!(error, UpdateError::HashMismatch { .. }));
        assert!(!dir.path().join("BubbleTool-1.0.1.exe").exists());
        assert_eq!(
            std::fs::read_dir(dir.path()).expect("目录").count(),
            0,
            "校验失败不应留下临时文件"
        );
    }

    #[test]
    fn rejects_download_with_wrong_size() {
        let dir = crate::test_support::TempDir::new("update-size-mismatch");
        let body = b"MZ fake executable".to_vec();
        let mut manifest = manifest_for_bytes("1.0.1", &body);
        manifest.asset.size += 1;
        let fetcher = FakeFetcher::new(&manifest.asset.url, &body);

        let error = download_and_stage(&fetcher, &manifest, dir.path()).expect_err("大小不符");
        assert!(matches!(error, UpdateError::SizeMismatch { .. }));
        assert!(!dir.path().join("BubbleTool-1.0.1.exe").exists());
    }

    const TEST_MANIFEST_URL: &str = "https://update.test/latest.json";

    fn service_fetcher(manifest: &LatestManifest, body: &[u8]) -> FakeFetcher {
        FakeFetcher::from_routes([
            (
                TEST_MANIFEST_URL.to_owned(),
                serde_json::to_vec(manifest).expect("序列化清单"),
            ),
            (manifest.asset.url.clone(), body.to_vec()),
        ])
    }

    fn service(
        dir: &crate::test_support::TempDir,
        current: &str,
        config: UpdateConfig,
        fetcher: FakeFetcher,
    ) -> UpdateService {
        UpdateService::spawn_with(
            dir.path().to_path_buf(),
            parse_version(current).expect("当前版本"),
            config,
            Arc::new(fetcher),
            TEST_MANIFEST_URL.to_owned(),
            TEST_PUBKEY_HEX.to_owned(),
        )
    }

    fn wait_for(
        service: &UpdateService,
        timeout: Duration,
        done: impl Fn(&[UpdateEvent]) -> bool,
    ) -> Vec<UpdateEvent> {
        let deadline = Instant::now() + timeout;
        let mut events = Vec::new();
        loop {
            events.extend(service.poll_events());
            if done(&events) {
                return events;
            }
            if Instant::now() >= deadline {
                panic!(
                    "等待更新事件超时：{events:?}，当前状态 {:?}",
                    service.status()
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn manual_check_downloads_and_reports_ready() {
        let dir = crate::test_support::TempDir::new("update-service-ready");
        let body = b"MZ new version".to_vec();
        let manifest = manifest_for_bytes("1.0.1", &body);
        let fetcher = service_fetcher(&manifest, &body);
        let mut service = service(
            &dir,
            "1.0.0",
            UpdateConfig {
                auto_check: false,
                ..UpdateConfig::default()
            },
            fetcher,
        );

        service.check_now();
        let events = wait_for(&service, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|event| matches!(event, UpdateEvent::Ready { .. }))
        });
        assert!(events
            .iter()
            .any(|event| matches!(event, UpdateEvent::Checking)));
        assert!(events.iter().any(
            |event| matches!(event, UpdateEvent::Downloading { version } if version == "1.0.1")
        ));

        let status = service.status();
        assert_eq!(status.phase, UpdatePhase::Ready);
        assert_eq!(status.latest_version.as_deref(), Some("1.0.1"));
        assert!(status.last_checked_unix.is_some());
        let ready = status.ready.expect("就绪更新");
        assert_eq!(ready.version, "1.0.1");
        assert_eq!(std::fs::read(&ready.staged_exe).expect("staged exe"), body);
        service.shutdown();
    }

    #[test]
    fn discovered_version_is_force_downloaded_without_confirmation() {
        let dir = crate::test_support::TempDir::new("update-service-forced");
        let body = b"MZ new version".to_vec();
        let manifest = manifest_for_bytes("2.0.0", &body);
        let fetcher = service_fetcher(&manifest, &body);
        let mut service = service(
            &dir,
            "1.9.9",
            UpdateConfig {
                auto_check: false,
                ..UpdateConfig::default()
            },
            fetcher,
        );

        // 1. 只发检查命令：不点下载也会直接进入后台下载并最终就绪。
        service.check_now();
        let events = wait_for(&service, Duration::from_secs(5), |events| {
            events.iter().any(
                |event| matches!(event, UpdateEvent::Ready { version, .. } if version == "2.0.0"),
            )
        });
        assert!(events.iter().any(
            |event| matches!(event, UpdateEvent::Downloading { version } if version == "2.0.0")
        ));
        assert_eq!(service.status().phase, UpdatePhase::Ready);
        assert!(dir.path().join("BubbleTool-2.0.0.exe").exists());
        service.shutdown();
    }

    #[test]
    fn tampered_manifest_fails_before_downloading_the_asset() {
        let dir = crate::test_support::TempDir::new("update-service-signature");
        let body = b"MZ new version".to_vec();
        let manifest = manifest_for_bytes("1.0.1", &body);
        let mut json: serde_json::Value =
            serde_json::from_slice(&serde_json::to_vec(&manifest).expect("清单 JSON"))
                .expect("解析");
        json["version"] = serde_json::Value::String("9.9.9".to_owned());
        let fetcher = FakeFetcher::from_routes([(
            TEST_MANIFEST_URL.to_owned(),
            serde_json::to_vec(&json).expect("篡改清单"),
        )]);
        let mut service = service(
            &dir,
            "1.0.0",
            UpdateConfig {
                auto_check: false,
                ..UpdateConfig::default()
            },
            fetcher,
        );

        service.check_now();
        wait_for(&service, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|event| matches!(event, UpdateEvent::Failed { .. }))
        });
        let status = service.status();
        assert_eq!(status.phase, UpdatePhase::Failed);
        assert!(status.ready.is_none());
        assert!(status
            .error
            .as_deref()
            .is_some_and(|error| error.contains("签名")));
        service.shutdown();
    }

    #[test]
    fn same_version_reports_up_to_date_without_download() {
        let dir = crate::test_support::TempDir::new("update-service-uptodate");
        let body = b"MZ same version".to_vec();
        let manifest = manifest_for_bytes("1.0.0", &body);
        let fetcher = service_fetcher(&manifest, &body);
        let mut service = service(
            &dir,
            "1.0.0",
            UpdateConfig {
                auto_check: false,
                ..UpdateConfig::default()
            },
            fetcher,
        );

        service.check_now();
        wait_for(&service, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|event| matches!(event, UpdateEvent::UpToDate { .. }))
        });
        let status = service.status();
        assert_eq!(status.phase, UpdatePhase::UpToDate);
        assert_eq!(status.latest_version.as_deref(), Some("1.0.0"));
        assert!(status.ready.is_none());
        service.shutdown();
    }

    #[test]
    fn skipped_version_reports_skipped_without_downloading() {
        let dir = crate::test_support::TempDir::new("update-service-skipped");
        let body = b"MZ skipped version".to_vec();
        let manifest = manifest_for_bytes("1.0.1", &body);
        let fetcher = service_fetcher(&manifest, &body);
        let mut service = service(
            &dir,
            "1.0.0",
            UpdateConfig {
                auto_check: false,
                skipped_version: Some("1.0.1".to_owned()),
                ..UpdateConfig::default()
            },
            fetcher,
        );

        service.check_now();
        wait_for(&service, Duration::from_secs(5), |events| {
            events.iter().any(
                |event| matches!(event, UpdateEvent::Skipped { version } if version == "1.0.1"),
            )
        });
        assert_eq!(service.status().phase, UpdatePhase::Skipped);
        assert!(!dir.path().join("BubbleTool-1.0.1.exe").exists());
        service.shutdown();
    }

    #[test]
    fn automatic_check_fires_when_the_injected_schedule_is_due() {
        let dir = crate::test_support::TempDir::new("update-service-auto");
        let body = b"MZ auto version".to_vec();
        let manifest = manifest_for_bytes("1.0.1", &body);
        let fetcher = service_fetcher(&manifest, &body);
        let config = UpdateConfig::default();
        let schedule =
            CheckSchedule::with_timing(Instant::now(), Duration::from_millis(50), CHECK_INTERVAL);
        let mut service = UpdateService::spawn_with_schedule(
            dir.path().to_path_buf(),
            parse_version("1.0.0").expect("当前版本"),
            config,
            Arc::new(fetcher),
            TEST_MANIFEST_URL.to_owned(),
            TEST_PUBKEY_HEX.to_owned(),
            schedule,
        );

        wait_for(&service, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|event| matches!(event, UpdateEvent::Ready { .. }))
        });
        assert_eq!(service.status().phase, UpdatePhase::Ready);
        service.shutdown();
    }

    #[test]
    fn update_config_mirrors_the_settings_section() {
        let settings = crate::core::config::UpdateSettings {
            skipped_version: Some("1.2.3".to_owned()),
            channel: UpdateChannel::Stable,
            auto_check: false,
        };
        let config = UpdateConfig::from_settings(&settings);
        assert_eq!(config.channel, UpdateChannel::Stable);
        assert_eq!(config.skipped_version.as_deref(), Some("1.2.3"));
        assert!(!config.auto_check);
    }

    #[test]
    fn skipping_the_ready_version_discards_the_download() {
        let dir = crate::test_support::TempDir::new("update-service-skip-ready");
        let body = b"MZ ready then skipped".to_vec();
        let manifest = manifest_for_bytes("1.0.1", &body);
        let fetcher = service_fetcher(&manifest, &body);
        let mut service = service(
            &dir,
            "1.0.0",
            UpdateConfig {
                auto_check: false,
                ..UpdateConfig::default()
            },
            fetcher,
        );

        service.check_now();
        wait_for(&service, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|event| matches!(event, UpdateEvent::Ready { .. }))
        });
        let staged = service.status().ready.expect("就绪更新").staged_exe;
        assert!(staged.exists());

        service.configure(UpdateConfig {
            auto_check: false,
            skipped_version: Some("1.0.1".to_owned()),
            ..UpdateConfig::default()
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let status = service.status();
            if status.ready.is_none() && status.phase == UpdatePhase::Skipped {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "等待跳过版本生效超时：{:?}",
                service.status()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!staged.exists(), "跳过版本后应删除 staging 文件");
        service.shutdown();
    }

    /// 手动检查 + 可注入重弹间隔的服务；返回共享假下载器便于断言请求次数。
    fn service_with_reminder(
        dir: &crate::test_support::TempDir,
        current: &str,
        config: UpdateConfig,
        manifest: &LatestManifest,
        body: &[u8],
        remind_interval: Duration,
    ) -> (UpdateService, Arc<FakeFetcher>) {
        let fetcher = Arc::new(service_fetcher(manifest, body));
        let shared: Arc<dyn UpdateFetcher> = fetcher.clone();
        let service = UpdateService::spawn_with_timing(
            dir.path().to_path_buf(),
            parse_version(current).expect("当前版本"),
            config,
            shared,
            TEST_MANIFEST_URL.to_owned(),
            TEST_PUBKEY_HEX.to_owned(),
            CheckSchedule::disabled(),
            remind_interval,
        );
        (service, fetcher)
    }

    #[test]
    fn ready_update_reminds_again_after_the_interval() {
        let dir = crate::test_support::TempDir::new("update-remind-daily");
        let body = b"MZ ready reminder".to_vec();
        let manifest = manifest_for_bytes("1.0.1", &body);
        let (mut service, _) = service_with_reminder(
            &dir,
            "1.0.0",
            UpdateConfig {
                auto_check: false,
                ..UpdateConfig::default()
            },
            &manifest,
            &body,
            Duration::from_millis(80),
        );

        service.check_now();
        // 1. 下载完成立即发第一次就绪事件。
        wait_for(&service, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|event| matches!(event, UpdateEvent::Ready { .. }))
        });
        // 2. 间隔到期后再次重发就绪事件，状态保持就绪。
        wait_for(&service, Duration::from_secs(5), |events| {
            events.iter().any(
                |event| matches!(event, UpdateEvent::Ready { version, .. } if version == "1.0.1"),
            )
        });
        let status = service.status();
        assert_eq!(status.phase, UpdatePhase::Ready);
        assert_eq!(status.ready.expect("就绪更新").version, "1.0.1");
        service.shutdown();
    }

    #[test]
    fn skipping_ready_version_stops_daily_reminders() {
        let dir = crate::test_support::TempDir::new("update-skip-stops-reminder");
        let body = b"MZ ready skipped".to_vec();
        let manifest = manifest_for_bytes("1.0.1", &body);
        let (mut service, _) = service_with_reminder(
            &dir,
            "1.0.0",
            UpdateConfig {
                auto_check: false,
                ..UpdateConfig::default()
            },
            &manifest,
            &body,
            Duration::from_millis(100),
        );

        service.check_now();
        wait_for(&service, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|event| matches!(event, UpdateEvent::Ready { .. }))
        });
        service.configure(UpdateConfig {
            auto_check: false,
            skipped_version: Some("1.0.1".to_owned()),
            ..UpdateConfig::default()
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let status = service.status();
            if status.phase == UpdatePhase::Skipped && status.ready.is_none() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "等待跳过版本生效超时：{status:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        // 1. 清掉存量事件后等待多个提醒间隔，确认不再重发就绪事件。
        let _ = service.poll_events();
        std::thread::sleep(Duration::from_millis(320));
        let events = service.poll_events();
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, UpdateEvent::Ready { .. })),
            "跳过版本后不应再重弹就绪提醒：{events:?}"
        );
        assert_eq!(service.status().phase, UpdatePhase::Skipped);
        service.shutdown();
    }

    #[test]
    fn repeated_check_for_same_ready_version_does_not_redownload() {
        let dir = crate::test_support::TempDir::new("update-same-ready");
        let body = b"MZ same ready".to_vec();
        let manifest = manifest_for_bytes("1.0.1", &body);
        let (mut service, fetcher) = service_with_reminder(
            &dir,
            "1.0.0",
            UpdateConfig {
                auto_check: false,
                ..UpdateConfig::default()
            },
            &manifest,
            &body,
            Duration::from_secs(3600),
        );

        service.check_now();
        wait_for(&service, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|event| matches!(event, UpdateEvent::Ready { .. }))
        });
        assert_eq!(
            fetcher
                .requests()
                .iter()
                .filter(|url| *url == &manifest.asset.url)
                .count(),
            1
        );

        service.check_now();
        let deadline = Instant::now() + Duration::from_secs(5);
        while fetcher
            .requests()
            .iter()
            .filter(|url| *url == TEST_MANIFEST_URL)
            .count()
            < 2
        {
            assert!(Instant::now() < deadline, "等待第二次检查超时");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(100));
        // 1. 同一版本已就绪：不重复请求资产、不重复弹就绪提示。
        assert_eq!(
            fetcher
                .requests()
                .iter()
                .filter(|url| *url == &manifest.asset.url)
                .count(),
            1,
            "同版本不应重复下载"
        );
        let events = service.poll_events();
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, UpdateEvent::Ready { .. })),
            "同版本重复检查不应再次发就绪事件：{events:?}"
        );
        assert_eq!(service.status().phase, UpdatePhase::Ready);
        service.shutdown();
    }

    #[test]
    fn newer_release_replaces_ready_update_on_next_check() {
        let dir = crate::test_support::TempDir::new("update-newer-ready");
        let body1 = b"MZ version 1.0.1".to_vec();
        let manifest1 = manifest_for_bytes("1.0.1", &body1);
        let (mut service, fetcher) = service_with_reminder(
            &dir,
            "1.0.0",
            UpdateConfig {
                auto_check: false,
                ..UpdateConfig::default()
            },
            &manifest1,
            &body1,
            Duration::from_secs(3600),
        );

        service.check_now();
        wait_for(&service, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|event| matches!(event, UpdateEvent::Ready { .. }))
        });

        // 1. 发布 1.0.2：替换清单与资产响应后再次检查，应下载并替换就绪更新。
        let body2 = b"MZ version 1.0.2".to_vec();
        let manifest2 = manifest_for_bytes("1.0.2", &body2);
        fetcher.set_route(
            TEST_MANIFEST_URL,
            serde_json::to_vec(&manifest2).expect("序列化新清单"),
        );
        fetcher.set_route(&manifest1.asset.url, body2.clone());
        service.check_now();
        wait_for(&service, Duration::from_secs(5), |events| {
            events.iter().any(
                |event| matches!(event, UpdateEvent::Ready { version, .. } if version == "1.0.2"),
            )
        });
        let status = service.status();
        assert_eq!(status.phase, UpdatePhase::Ready);
        let ready = status.ready.expect("就绪更新");
        assert_eq!(ready.version, "1.0.2");
        assert_eq!(std::fs::read(&ready.staged_exe).expect("新版本文件"), body2);
        assert!(dir.path().join("BubbleTool-1.0.2.exe").exists());
        service.shutdown();
    }

    #[test]
    fn failed_check_keeps_a_ready_update_installable() {
        let dir = crate::test_support::TempDir::new("update-failed-keeps-ready");
        let body = b"MZ keep ready".to_vec();
        let manifest = manifest_for_bytes("1.0.1", &body);
        let (mut service, fetcher) = service_with_reminder(
            &dir,
            "1.0.0",
            UpdateConfig {
                auto_check: false,
                ..UpdateConfig::default()
            },
            &manifest,
            &body,
            Duration::from_secs(3600),
        );

        service.check_now();
        wait_for(&service, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|event| matches!(event, UpdateEvent::Ready { .. }))
        });

        // 1. 清单损坏后再次检查：记录错误，但就绪状态与阶段不被推翻。
        fetcher.set_route(TEST_MANIFEST_URL, b"not json".to_vec());
        service.check_now();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if service.status().error.is_some() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "等待错误记录超时：{:?}",
                service.status()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let status = service.status();
        assert_eq!(status.phase, UpdatePhase::Ready);
        assert_eq!(status.ready.expect("就绪更新仍在").version, "1.0.1");
        assert!(dir.path().join("BubbleTool-1.0.1.exe").exists());
        service.shutdown();
    }

    #[test]
    fn failed_newer_download_keeps_the_previous_ready_update() {
        let dir = crate::test_support::TempDir::new("update-newer-fail-keeps-ready");
        let body1 = b"MZ version 1.0.1".to_vec();
        let manifest1 = manifest_for_bytes("1.0.1", &body1);
        let (mut service, fetcher) = service_with_reminder(
            &dir,
            "1.0.0",
            UpdateConfig {
                auto_check: false,
                ..UpdateConfig::default()
            },
            &manifest1,
            &body1,
            Duration::from_secs(3600),
        );

        service.check_now();
        wait_for(&service, Duration::from_secs(5), |events| {
            events
                .iter()
                .any(|event| matches!(event, UpdateEvent::Ready { .. }))
        });

        // 1. 新版本清单可验签但资产下载失败：保留原就绪更新与可安装状态。
        let body2 = b"MZ version 1.0.2".to_vec();
        let manifest2 = manifest_for_bytes("1.0.2", &body2);
        fetcher.set_route(
            TEST_MANIFEST_URL,
            serde_json::to_vec(&manifest2).expect("序列化新清单"),
        );
        fetcher.routes.lock().unwrap().remove(&manifest1.asset.url);
        service.check_now();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if service.status().error.is_some() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "等待下载失败超时：{:?}",
                service.status()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let status = service.status();
        assert_eq!(status.phase, UpdatePhase::Ready);
        assert_eq!(status.ready.expect("原就绪更新仍在").version, "1.0.1");
        assert_eq!(status.latest_version.as_deref(), Some("1.0.1"));
        assert!(dir.path().join("BubbleTool-1.0.1.exe").exists());
        service.shutdown();
    }

    #[test]
    fn update_dir_defaults_to_local_appdata_and_honors_the_override() {
        let local = Some(PathBuf::from(r"C:\Users\me\AppData\Local"));
        assert_eq!(
            resolve_update_dir_with(local.clone(), None),
            PathBuf::from(r"C:\Users\me\AppData\Local\BubbleTool\update")
        );
        assert_eq!(
            resolve_update_dir_with(local, Some(PathBuf::from(r"D:\staging"))),
            PathBuf::from(r"D:\staging")
        );
        assert_eq!(
            resolve_update_dir_with(Some(PathBuf::from(r"C:\Local")), Some(PathBuf::new())),
            PathBuf::from(r"C:\Local\BubbleTool\update"),
            "空环境变量视为未设置"
        );
    }

    #[test]
    fn debug_builds_need_an_explicit_opt_in_to_replace_the_exe() {
        assert!(install_allowed(false, None));
        assert!(install_allowed(false, Some("0")));
        assert!(!install_allowed(true, None));
        assert!(!install_allowed(true, Some("")));
        assert!(!install_allowed(true, Some("true")));
        assert!(install_allowed(true, Some("1")));
    }

    #[test]
    fn install_script_waits_backs_up_replaces_rolls_back_and_restarts() {
        let script = install_script(
            4321,
            Path::new(r"C:\Apps\Bubble Tool\BubbleTool.exe"),
            Path::new(r"C:\Users\me\AppData\Local\BubbleTool\update\BubbleTool-1.0.1.exe"),
            Path::new(r"C:\Apps\Bubble Tool\BubbleTool.exe.bak"),
            Path::new(r"C:\Users\me\AppData\Local\BubbleTool\update\update-helper.log"),
        );
        assert!(script.contains("$waitPid = 4321"), "必须等待指定进程退出");
        assert!(script.contains("Get-Process -Id $waitPid"), "轮询旧进程");
        assert!(
            script.contains("Copy-Item -LiteralPath $target -Destination $backup"),
            "替换前备份旧 exe"
        );
        assert!(
            script.contains("Copy-Item -LiteralPath $staged -Destination $target"),
            "用下载文件替换 exe"
        );
        assert!(
            script.contains("restored the previous executable"),
            "失败时回滚旧版"
        );
        assert!(
            script.contains("Start-Process -FilePath $target"),
            "重启应用"
        );
        assert!(script.contains("'C:\\Apps\\Bubble Tool\\BubbleTool.exe'"));
    }

    #[test]
    fn install_script_escapes_single_quotes_in_paths() {
        let script = install_script(
            1,
            Path::new(r"C:\O'Brien\BubbleTool.exe"),
            Path::new(r"C:\staged\new.exe"),
            Path::new(r"C:\O'Brien\BubbleTool.exe.bak"),
            Path::new(r"C:\logs\update.log"),
        );
        assert!(script.contains(r"'C:\O''Brien\BubbleTool.exe'"));
    }

    #[test]
    fn prepare_install_writes_the_helper_next_to_the_staged_exe() {
        let dir = crate::test_support::TempDir::new("update-prepare-install");
        let target = dir.path().join("BubbleTool.exe");
        let staged = dir.path().join("BubbleTool-1.0.1.exe");
        std::fs::write(&target, b"old").expect("旧 exe");
        std::fs::write(&staged, b"new").expect("新 exe");
        let ready = ReadyUpdate {
            version: "1.0.1".to_owned(),
            notes: String::new(),
            staged_exe: staged.clone(),
        };

        let plan = prepare_install(&ready, &target, 99).expect("生成助手");
        assert_eq!(plan.script_path, dir.path().join("apply-update.ps1"));
        assert_eq!(plan.backup_exe, dir.path().join("BubbleTool.exe.bak"));
        assert_eq!(
            std::fs::read_to_string(&plan.script_path).expect("读取脚本"),
            plan.script
        );
    }

    #[test]
    fn prepare_install_rejects_missing_files() {
        let dir = crate::test_support::TempDir::new("update-missing-install");
        let target = dir.path().join("BubbleTool.exe");
        let ready = ReadyUpdate {
            version: "1.0.1".to_owned(),
            notes: String::new(),
            staged_exe: dir.path().join("missing.exe"),
        };
        assert!(prepare_install(&ready, &target, 1).is_err());
        std::fs::write(&target, b"old").expect("旧 exe");
        assert!(prepare_install(&ready, &target, 1).is_err());
    }

    #[test]
    fn debug_build_guard_blocks_install_before_touching_files() {
        let dir = crate::test_support::TempDir::new("update-debug-guard");
        let target = dir.path().join("BubbleTool.exe");
        let staged = dir.path().join("BubbleTool-1.0.1.exe");
        std::fs::write(&target, b"old").expect("旧 exe");
        std::fs::write(&staged, b"new").expect("新 exe");
        let ready = ReadyUpdate {
            version: "1.0.1".to_owned(),
            notes: String::new(),
            staged_exe: staged,
        };
        let error = install_ready_update_with(&ready, &target, true, None, 1)
            .expect_err("调试构建必须拒绝");
        assert_eq!(error, UpdateError::DebugBuildBlocked);
        assert!(!dir.path().join("apply-update.ps1").exists());
    }
}
