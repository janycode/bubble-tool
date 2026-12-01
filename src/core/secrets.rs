//! 敏感凭据：Windows DPAPI 加密与 `secrets.bin` 持久化（plan.md §2.12、§6）。
//!
//! 插件配置中的 `password` 字段不进入 `config.json`，而是加密后存进数据目录根下的
//! `secrets.bin`；运行时在内存中解密，任何日志与明文配置文件都接触不到值。

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::config::atomic_write;

/// `secrets.bin` 的结构版本。
pub const SECRETS_VERSION: u32 = 1;

/// 加密/持久化失败的统一错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretError {
    /// DPAPI 调用失败。
    Crypt(String),
    /// 文件读写失败。
    Io(String),
}

impl std::fmt::Display for SecretError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Crypt(reason) => write!(formatter, "DPAPI 加密失败：{reason}"),
            Self::Io(reason) => write!(formatter, "凭据文件读写失败：{reason}"),
        }
    }
}

impl std::error::Error for SecretError {}

impl From<io::Error> for SecretError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

/// 磁盘格式：版本 + 键到密文的映射（JSON 中的字节数组）。
#[derive(Debug, Serialize, Deserialize)]
struct SecretsFile {
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, Vec<u8>>,
}

/// `secrets.bin` 的内存视图；`entries` 始终保存 DPAPI 密文。
#[derive(Debug)]
pub struct SecretStore {
    path: PathBuf,
    entries: BTreeMap<String, Vec<u8>>,
}

impl SecretStore {
    /// 读取凭据文件；文件不存在视为空存储。
    pub fn load(path: &Path) -> io::Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self {
                    path: path.to_path_buf(),
                    entries: BTreeMap::new(),
                })
            }
            Err(error) => return Err(error),
        };
        let file: SecretsFile = serde_json::from_slice(&bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        Ok(Self {
            path: path.to_path_buf(),
            entries: file.entries,
        })
    }

    /// 某个键是否存在（不触发解密）。
    pub fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    /// 解密并返回明文；密文损坏或 DPAPI 失败时返回 `None` 并记录警告。
    pub fn get(&self, key: &str) -> Option<String> {
        let ciphertext = self.entries.get(key)?;
        match unprotect(ciphertext) {
            Ok(plaintext) => match String::from_utf8(plaintext) {
                Ok(text) => Some(text),
                Err(error) => {
                    tracing::warn!(%error, key, "凭据解密结果不是 UTF-8");
                    None
                }
            },
            Err(error) => {
                tracing::warn!(%error, key, "凭据解密失败");
                None
            }
        }
    }

    /// 加密并写入内存；需调用 [`SecretStore::save`] 落盘。
    pub fn set(&mut self, key: impl Into<String>, plaintext: &str) -> Result<(), SecretError> {
        let ciphertext = protect(plaintext.as_bytes())?;
        self.entries.insert(key.into(), ciphertext);
        Ok(())
    }

    /// 删除一个键；返回是否原本存在。
    pub fn remove(&mut self, key: &str) -> bool {
        self.entries.remove(key).is_some()
    }

    /// 原子写入 `secrets.bin`。
    pub fn save(&self) -> Result<(), SecretError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_vec_pretty(&SecretsFile {
            version: SECRETS_VERSION,
            entries: self.entries.clone(),
        })
        .map_err(|error| SecretError::Io(error.to_string()))?;
        atomic_write(&self.path, &body)?;
        Ok(())
    }
}

/// DPAPI 加密（当前 Windows 用户作用域，禁止 UI 提示）。
#[cfg(windows)]
pub fn protect(plaintext: &[u8]) -> Result<Vec<u8>, SecretError> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: plaintext.len() as u32,
        pbData: plaintext.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .map_err(|error| SecretError::Crypt(error.to_string()))?;
    }
    let ciphertext = unsafe {
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(output.pbData as *mut core::ffi::c_void));
        bytes
    };
    Ok(ciphertext)
}

/// DPAPI 解密；密文必须由当前 Windows 用户在同一台机器上加密。
#[cfg(windows)]
pub fn unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, SecretError> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: ciphertext.len() as u32,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .map_err(|error| SecretError::Crypt(error.to_string()))?;
    }
    let plaintext = unsafe {
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(output.pbData as *mut core::ffi::c_void));
        bytes
    };
    Ok(plaintext)
}

#[cfg(not(windows))]
compile_error!("BubbleTool 仅支持 Windows，DPAPI 依赖 Windows 平台");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn dpapi_roundtrip_preserves_arbitrary_bytes() {
        for payload in [
            b"simple".as_slice(),
            b"",
            "密钥 with unicode 🔑".as_bytes(),
            &[0u8, 1, 2, 255, 254][..],
        ] {
            let ciphertext = protect(payload).expect("DPAPI 加密");
            assert_ne!(ciphertext, payload, "密文不应与明文相同");
            let plaintext = unprotect(&ciphertext).expect("DPAPI 解密");
            assert_eq!(plaintext, payload);
        }
    }

    #[test]
    fn secret_store_roundtrips_through_disk_without_plaintext() {
        let dir = TempDir::new("secrets-roundtrip");
        let path = dir.path().join("secrets.bin");
        let mut store = SecretStore::load(&path).expect("空存储");
        assert!(!store.contains("plugin.demo.apiKey"));
        store
            .set("plugin.demo.apiKey", "sk-super-secret")
            .expect("加密写入");
        store
            .set("plugin.demo.password", "hunter2")
            .expect("加密写入");
        store.save().expect("落盘");

        let raw = fs::read(&path).expect("读取凭据文件");
        let text = String::from_utf8_lossy(&raw);
        assert!(
            !text.contains("sk-super-secret") && !text.contains("hunter2"),
            "凭据文件不得包含明文"
        );

        let reloaded = SecretStore::load(&path).expect("重新加载");
        assert_eq!(
            reloaded.get("plugin.demo.apiKey").as_deref(),
            Some("sk-super-secret")
        );
        assert_eq!(
            reloaded.get("plugin.demo.password").as_deref(),
            Some("hunter2")
        );
        assert!(!reloaded.contains("missing"));
        assert_eq!(reloaded.get("missing"), None);
    }

    #[test]
    fn removing_a_secret_persists_after_reload() {
        let dir = TempDir::new("secrets-remove");
        let path = dir.path().join("secrets.bin");
        let mut store = SecretStore::load(&path).expect("空存储");
        store.set("k", "v").expect("写入");
        store.save().expect("落盘");
        assert!(store.remove("k"));
        assert!(!store.remove("k"));
        store.save().expect("再次落盘");

        let reloaded = SecretStore::load(&path).expect("重新加载");
        assert!(!reloaded.contains("k"));
    }

    #[test]
    fn missing_file_loads_as_empty_store() {
        let dir = TempDir::new("secrets-missing");
        let store = SecretStore::load(&dir.path().join("nested").join("secrets.bin"))
            .expect("缺失文件应视为空");
        assert!(!store.contains("anything"));
    }
}
