//! 发布签名（issue #32）：应用更新清单（`latest.json`）与集市索引（`index.json.sig`）
//! 共用的 ed25519 签名逻辑。
//!
//! 主程序只做验签（[`crate::core::updater`]、`core::marketplace` 在二进制内），
//! 本模块负责发布侧：解析私钥、产生签名、导出公钥，供 `bubble-sign` 命令行与
//! 构建脚本使用。密钥格式与验签契约见 `docs/release-keys.md`：
//!
//! - 私钥：32 字节种子或 64 字节 keypair（seed‖pub），hex 或 base64 文本；
//! - 签名：hex（128 位，用于 `latest.json` 的 `signature` 字段）或 base64
//!   （用于 `index.json.sig` 文本），也可输出 64 字节原始二进制；
//! - 更新清单签名覆盖规范化串 `version|sha256|channel`（协议 §10）。

use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

/// 读取私钥的环境变量名（`bubble-sign` 未显式传 `--key` 时使用）。
pub const SIGNING_KEY_ENV: &str = "BUBBLETOOL_SIGNING_KEY";
/// 读取公钥的环境变量名（`verify-*` 未显式传公钥时使用）。
pub const PUBLIC_KEY_ENV: &str = "BUBBLETOOL_PUBLIC_KEY";

/// 密钥/签名格式错误；消息面向命令行用户，绝不含密钥内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyError(pub String);

impl std::fmt::Display for KeyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for KeyError {}

/// 签名输出格式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SignatureFormat {
    /// 128 位小写十六进制；`latest.json` 验签按 hex 解析。
    #[default]
    Hex,
    /// 标准 base64 文本；集市客户端可识别。
    Base64,
    /// 64 字节原始二进制；集市客户端同样识别。
    Raw,
}

impl SignatureFormat {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "hex" => Some(Self::Hex),
            "base64" | "b64" => Some(Self::Base64),
            "raw" | "binary" => Some(Self::Raw),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hex => "hex",
            Self::Base64 => "base64",
            Self::Raw => "raw",
        }
    }
}

/// 从 hex/base64 文本构造签名私钥。
///
/// 接受 32 字节种子（hex 64 位 / base64）或 64 字节 keypair（seed‖pub）。
/// 可加 `hex:` / `base64:` 前缀强制指定编码。
pub fn parse_signing_key(text: &str) -> Result<SigningKey, KeyError> {
    let bytes = decode_key_text(text, "签名私钥")?;
    match bytes.len() {
        32 => {
            let seed: [u8; 32] = bytes.try_into().expect("长度已检查");
            Ok(SigningKey::from_bytes(&seed))
        }
        64 => {
            let keypair: [u8; 64] = bytes.try_into().expect("长度已检查");
            SigningKey::from_keypair_bytes(&keypair)
                .map_err(|_| KeyError("签名私钥 keypair 无效：公钥部分与种子不匹配".to_owned()))
        }
        length => Err(KeyError(format!(
            "签名私钥必须是 32 字节种子或 64 字节 keypair（hex 64/128 位），实际 {length} 字节"
        ))),
    }
}

/// 从 hex/base64 文本构造验签公钥（32 字节）。
pub fn parse_public_key(text: &str) -> Result<VerifyingKey, KeyError> {
    let bytes = decode_key_text(text, "公钥")?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| KeyError("公钥必须是 32 字节（hex 64 位或 base64）".to_owned()))?;
    VerifyingKey::from_bytes(&bytes).map_err(|error| KeyError(format!("公钥无效：{error}")))
}

/// 私钥对应的公钥（hex，64 位小写），即嵌入 `UPDATE_PUBKEY_HEX` /
/// `MARKETPLACE_PUBLIC_KEY_HEX` 的值。
pub fn public_key_hex(key: &SigningKey) -> String {
    hex_encode(key.verifying_key().as_bytes())
}

/// 私钥对应的公钥（标准 base64）。
pub fn public_key_base64(key: &SigningKey) -> String {
    BASE64.encode(key.verifying_key().as_bytes())
}

/// 对任意字节签名。
pub fn sign_bytes(key: &SigningKey, bytes: &[u8]) -> Signature {
    key.sign(bytes)
}

/// 签名编码为小写 hex（`latest.json` 的 `signature` 字段格式）。
pub fn signature_hex(signature: &Signature) -> String {
    hex_encode(&signature.to_bytes())
}

/// 签名编码为标准 base64 文本。
pub fn signature_base64(signature: &Signature) -> String {
    BASE64.encode(signature.to_bytes())
}

/// 按指定格式编码签名；文本格式不带结尾换行。
pub fn encode_signature(signature: &Signature, format: SignatureFormat) -> Vec<u8> {
    match format {
        SignatureFormat::Hex => signature_hex(signature).into_bytes(),
        SignatureFormat::Base64 => signature_base64(signature).into_bytes(),
        SignatureFormat::Raw => signature.to_bytes().to_vec(),
    }
}

/// 用公钥校验签名（hex 或 base64 文本）。
pub fn verify_bytes(
    key: &VerifyingKey,
    bytes: &[u8],
    signature_text: &str,
) -> Result<(), KeyError> {
    let text = signature_text.trim();
    if text.is_empty() {
        return Err(KeyError("签名为空".to_owned()));
    }
    let decoded = if text.len() == 128 && text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        decode_hex(text)
    } else {
        decode_base64(text).or_else(|| decode_hex(text))
    }
    .ok_or_else(|| KeyError("签名不是合法的十六进制或 base64".to_owned()))?;
    let signature = Signature::from_slice(&decoded)
        .map_err(|error| KeyError(format!("签名格式无效：{error}")))?;
    key.verify_strict(bytes, &signature)
        .map_err(|_| KeyError("签名校验失败".to_owned()))
}

/// 更新清单签名覆盖的规范串：`version|sha256|channel`（协议 §10）。
///
/// 与 [`crate::core::updater`] 的 `LatestManifest::canonical` 规则一致：
/// 三段各自去掉首尾空白后用 `|` 连接，版本号保留发布标签原样（可带 `v`）。
pub fn latest_canonical(version: &str, sha256: &str, channel: &str) -> String {
    format!("{}|{}|{}", version.trim(), sha256.trim(), channel.trim())
}

use base64::engine::general_purpose::{STANDARD as BASE64, STANDARD_NO_PAD as BASE64_NO_PAD};

fn decode_key_text(text: &str, what: &str) -> Result<Vec<u8>, KeyError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(KeyError(format!("{what}为空")));
    }
    if let Some(rest) = trimmed.strip_prefix("hex:") {
        return decode_hex(rest.trim())
            .ok_or_else(|| KeyError(format!("{what}不是合法的十六进制")));
    }
    if let Some(rest) = trimmed.strip_prefix("base64:") {
        return decode_base64(rest.trim())
            .ok_or_else(|| KeyError(format!("{what}不是合法的 base64")));
    }
    // 32/64 字节密钥的 hex 长度固定为 64/128；优先按 hex 解释，避免
    // 恰好由十六进制字符组成的 base64 文本被误读。
    if matches!(trimmed.len(), 64 | 128) && trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        if let Some(bytes) = decode_hex(trimmed) {
            return Ok(bytes);
        }
    }
    if let Some(bytes) = decode_base64(trimmed) {
        return Ok(bytes);
    }
    if trimmed.len().is_multiple_of(2) {
        if let Some(bytes) = decode_hex(trimmed) {
            return Ok(bytes);
        }
    }
    Err(KeyError(format!("{what}不是合法的十六进制或 base64")))
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    let (pairs, remainder) = text.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    for pair in pairs {
        let pair = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(pair, 16).ok()?);
    }
    Some(bytes)
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    BASE64
        .decode(text)
        .or_else(|_| BASE64_NO_PAD.decode(text))
        .ok()
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use ed25519_dalek::Verifier;

    /// RFC 8032 §7.1 TEST 1 的种子与公钥（只用于测试）。
    const TEST_SEED_HEX: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
    const TEST_PUBKEY_HEX: &str =
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

    fn test_key() -> SigningKey {
        parse_signing_key(TEST_SEED_HEX).expect("RFC 8032 种子")
    }

    #[test]
    fn rfc8032_public_key_is_derived_from_the_seed() {
        let key = test_key();
        assert_eq!(public_key_hex(&key), TEST_PUBKEY_HEX);
        assert_eq!(
            public_key_base64(&key),
            BASE64.encode(
                (0..32)
                    .map(|index| {
                        u8::from_str_radix(&TEST_PUBKEY_HEX[index * 2..index * 2 + 2], 16)
                            .expect("hex")
                    })
                    .collect::<Vec<_>>()
            )
        );
    }

    #[test]
    fn sign_and_verify_roundtrip_accepts_hex_and_base64() {
        let key = test_key();
        let public = key.verifying_key();
        let message = b"1.0.1|abababab|stable";

        let signature = sign_bytes(&key, message);
        verify_bytes(&public, message, &signature_hex(&signature)).expect("hex 签名应通过");
        verify_bytes(&public, message, &signature_base64(&signature)).expect("base64 签名应通过");

        assert!(verify_bytes(&public, b"tampered", &signature_hex(&signature)).is_err());
        let foreign = parse_signing_key(&"11".repeat(32)).expect("另一把私钥");
        assert!(verify_bytes(
            &foreign.verifying_key(),
            message,
            &signature_hex(&signature)
        )
        .is_err());
    }

    #[test]
    fn signature_encodings_match_the_client_formats() {
        let key = test_key();
        let signature = sign_bytes(&key, b"payload");

        let hex = signature_hex(&signature);
        assert_eq!(hex.len(), 128, "更新清单要求 128 位 hex");
        assert!(hex
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));

        let base64 = signature_base64(&signature);
        assert_eq!(
            BASE64.decode(&base64).expect("base64"),
            signature.to_bytes()
        );

        assert_eq!(
            encode_signature(&signature, SignatureFormat::Hex),
            hex.as_bytes()
        );
        assert_eq!(
            encode_signature(&signature, SignatureFormat::Base64),
            base64.as_bytes()
        );
        assert_eq!(
            encode_signature(&signature, SignatureFormat::Raw),
            signature.to_bytes()
        );
    }

    #[test]
    fn signing_key_accepts_hex_base64_and_keypair_forms() {
        let key = test_key();
        let seed = (0..32)
            .map(|index| {
                u8::from_str_radix(&TEST_SEED_HEX[index * 2..index * 2 + 2], 16).expect("hex")
            })
            .collect::<Vec<_>>();

        for text in [
            TEST_SEED_HEX.to_owned(),
            format!("hex:{TEST_SEED_HEX}"),
            format!("  {TEST_SEED_HEX}  "),
            BASE64.encode(&seed),
            format!("base64:{}", BASE64.encode(&seed)),
        ] {
            let parsed = parse_signing_key(&text).expect("合法私钥");
            assert_eq!(public_key_hex(&parsed), TEST_PUBKEY_HEX, "{text}");
        }

        let keypair = key.to_keypair_bytes();
        let parsed = parse_signing_key(
            &(0..64)
                .map(|index| format!("{:02x}", keypair[index]))
                .collect::<String>(),
        )
        .expect("64 字节 keypair");
        assert_eq!(public_key_hex(&parsed), TEST_PUBKEY_HEX);
        let parsed = parse_signing_key(&BASE64.encode(keypair)).expect("base64 keypair");
        assert_eq!(public_key_hex(&parsed), TEST_PUBKEY_HEX);
    }

    #[test]
    fn signing_key_rejects_invalid_material_without_echoing_it() {
        for text in ["", "   ", "hex:", "base64:"] {
            assert!(parse_signing_key(text).is_err(), "{text:?}");
        }
        assert!(parse_signing_key(&"a".repeat(63)).is_err(), "奇数 hex");
        assert!(parse_signing_key(&"zz".repeat(32)).is_err(), "非法 hex");
        assert!(
            parse_signing_key(&BASE64.encode([7u8; 31])).is_err(),
            "31 字节"
        );
        assert!(
            parse_signing_key(&BASE64.encode([7u8; 65])).is_err(),
            "65 字节"
        );

        let mut mismatched = test_key().to_keypair_bytes();
        mismatched[32] ^= 0xff;
        let error = parse_signing_key(&BASE64.encode(mismatched)).expect_err("公钥不匹配");
        assert!(!error.0.contains("9d61"), "错误消息不得回显密钥内容");
    }

    #[test]
    fn public_key_accepts_hex_and_base64() {
        let expected = test_key().verifying_key();
        for text in [
            TEST_PUBKEY_HEX.to_owned(),
            format!("hex:{TEST_PUBKEY_HEX}"),
            public_key_base64(&test_key()),
        ] {
            assert_eq!(
                parse_public_key(&text).expect("公钥").to_bytes(),
                expected.to_bytes(),
                "{text}"
            );
        }
        assert!(parse_public_key(&"00".repeat(31)).is_err());
        assert!(parse_public_key("").is_err());
    }

    #[test]
    fn verify_accepts_a_signature_made_by_the_verifier_contract() {
        let key = test_key();
        let message = b"index bytes";
        let signature = key.sign(message);
        key.verifying_key()
            .verify(message, &signature)
            .expect("dalek 自身验签");
        verify_bytes(&key.verifying_key(), message, &signature_hex(&signature))
            .expect("本模块验签");
    }

    #[test]
    fn canonical_form_matches_the_documented_contract() {
        assert_eq!(
            latest_canonical(" 1.0.1 ", " ABcd ", " stable "),
            "1.0.1|ABcd|stable"
        );
        assert_eq!(
            latest_canonical("v1.0.1", &"ab".repeat(32), "beta"),
            format!("v1.0.1|{}|beta", "ab".repeat(32))
        );
    }
}
