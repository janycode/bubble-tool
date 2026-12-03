//! 系统字体枚举与字体文件定位（#45）。
//!
//! 设置页的字体下拉需要「已安装字体」的真实列表：用 GDI
//! `EnumFontFamiliesExW` 枚举字族名（含本地化名称），再用注册表
//! `HKLM/HKCU\...\Fonts` 的「字体名 → 文件名」映射找到可加载的字体文件。
//! 任何一步失败都返回空/`None`，由调用方回退 egui 内置字体，不 panic。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, LPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumFontFamiliesExW, GetDC, ReleaseDC, DEFAULT_CHARSET, HDC, LOGFONTW, TEXTMETRICW,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_READ,
};

use crate::platform::win::win_util::wide;

/// 字体注册表键（系统级与当前用户级）。
const FONTS_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts";

/// 系统已安装字族名（缓存：GDI 枚举较重，进程内只做一次）。
pub fn system_font_families() -> &'static [String] {
    static FAMILIES: OnceLock<Vec<String>> = OnceLock::new();
    FAMILIES.get_or_init(enumerate_font_families)
}

/// 读取指定字族的字体文件；找不到或读取失败返回 `None`。
pub fn load_font_family(family: &str) -> Option<Vec<u8>> {
    let path = font_family_path(family)?;
    std::fs::read(path).ok()
}

/// 指定字族对应的字体文件路径。
pub fn font_family_path(family: &str) -> Option<PathBuf> {
    let entries = registry_entries();
    if let Some((_, value)) = entries
        .iter()
        .find(|(name, _)| font_value_matches_family(name, family))
    {
        return Some(resolve_font_path(value));
    }
    // 注册表值名可能是英文，而 GDI 枚举返回本地化名（如「微软雅黑」）；
    // 回退到字体文件内部的 family name 索引。
    localized_font_index().get(&family_key(family)).cloned()
}

/// 系统与当前用户的字体注册表条目（进程内只读一次）。
fn registry_entries() -> &'static [(String, String)] {
    static ENTRIES: OnceLock<Vec<(String, String)>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let mut entries = read_font_registry(HKEY_LOCAL_MACHINE);
        entries.extend(read_font_registry(HKEY_CURRENT_USER));
        entries
    })
}

/// 本地化字体名 → 字体文件；仅在注册表值名匹配失败时按需构建并缓存。
fn localized_font_index() -> &'static HashMap<String, PathBuf> {
    static INDEX: OnceLock<HashMap<String, PathBuf>> = OnceLock::new();
    INDEX.get_or_init(|| build_font_name_index(registry_entries(), font_family_names))
}

fn family_key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// 用注册表条目与「文件 → 内部字族名」读取器构建本地化名索引。
///
/// 读取器作为参数注入，便于用合成数据测试，避免依赖真实注册表与字体文件。
fn build_font_name_index<F>(
    entries: &[(String, String)],
    mut names_of: F,
) -> HashMap<String, PathBuf>
where
    F: FnMut(&Path) -> Vec<String>,
{
    let mut index = HashMap::new();
    for (_, value) in entries {
        let path = resolve_font_path(value);
        for name in names_of(&path) {
            index
                .entry(family_key(&name))
                .or_insert_with(|| path.clone());
        }
    }
    index
}

/// 读取字体文件内部的 family / typographic family 名称（含本地化名称）。
fn font_family_names(path: &Path) -> Vec<String> {
    let Ok(data) = std::fs::read(path) else {
        return Vec::new();
    };
    let count = ttf_parser::fonts_in_collection(&data).unwrap_or(1);
    let mut names = Vec::new();
    for index in 0..count {
        let Some(face) = ttf_parser::Face::parse(&data, index).ok() else {
            continue;
        };
        for name in face.names() {
            if matches!(
                name.name_id,
                ttf_parser::name_id::FAMILY | ttf_parser::name_id::TYPOGRAPHIC_FAMILY
            ) {
                if let Some(text) = name.to_string() {
                    names.push(text);
                }
            }
        }
    }
    names
}

/// 字体注册表值名是否对应某个字族，例如 `Segoe UI (TrueType)` 对应 `Segoe UI`。
fn font_value_matches_family(value_name: &str, family: &str) -> bool {
    let base = strip_value_suffix(value_name);
    base.split('&')
        .any(|part| part.trim().eq_ignore_ascii_case(family.trim()))
}

/// 去掉注册表值名末尾的 `(TrueType)` / `(OpenType)` 等标注。
fn strip_value_suffix(value_name: &str) -> &str {
    let trimmed = value_name.trim();
    match trimmed.rfind('(') {
        Some(index) if trimmed.ends_with(')') => trimmed[..index].trim(),
        _ => trimmed,
    }
}

/// 注册表里的相对文件名落在 `%WINDIR%\Fonts`，绝对路径原样使用。
fn resolve_font_path(value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        windows_fonts_dir().join(path)
    }
}

fn windows_fonts_dir() -> PathBuf {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_owned());
    Path::new(&windir).join("Fonts")
}

/// GDI 枚举回调：收集非空、非纵向（`@` 前缀）的字族名。
unsafe extern "system" fn collect_family(
    logfont: *const LOGFONTW,
    _metric: *const TEXTMETRICW,
    _font_type: u32,
    lparam: LPARAM,
) -> i32 {
    if logfont.is_null() {
        return 1;
    }
    // SAFETY: Windows 在回调期间提供有效 LOGFONTW 指针。
    let face = unsafe { &(*logfont).lfFaceName };
    let len = face
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(face.len());
    if len > 0 {
        let name = String::from_utf16_lossy(&face[..len]);
        let name = name.trim_start_matches('@').trim();
        if !name.is_empty() {
            // SAFETY: lparam 指向调用栈上的 BTreeSet，生命周期覆盖枚举调用。
            unsafe { &mut *(lparam.0 as *mut BTreeSet<String>) }.insert(name.to_owned());
        }
    }
    1
}

fn enumerate_font_families() -> Vec<String> {
    let mut names = BTreeSet::new();
    // SAFETY: 使用屏幕 DC 枚举字体；回调只写栈上集合，DC 用完立即释放。
    unsafe {
        let hdc: HDC = GetDC(None);
        if hdc.0.is_null() {
            return Vec::new();
        }
        let logfont = LOGFONTW {
            lfCharSet: DEFAULT_CHARSET,
            ..Default::default()
        };
        EnumFontFamiliesExW(
            hdc,
            &logfont,
            Some(collect_family),
            LPARAM(&mut names as *mut BTreeSet<String> as isize),
            0,
        );
        ReleaseDC(None, hdc);
    }
    names.into_iter().collect()
}

/// 读取一个字体注册表键下的「值名 → 文件路径」条目。
fn read_font_registry(root: HKEY) -> Vec<(String, String)> {
    let subkey = wide(FONTS_KEY);
    let mut key = HKEY::default();
    // SAFETY: subkey 以 NUL 结尾且生命周期覆盖调用；key 指向栈上有效内存。
    let status = unsafe { RegOpenKeyExW(root, PCWSTR(subkey.as_ptr()), 0, KEY_READ, &mut key) };
    if status != ERROR_SUCCESS {
        return Vec::new();
    }
    let mut entries = Vec::new();
    let mut index = 0;
    loop {
        let mut name_buffer = [0u16; 512];
        let mut name_len = name_buffer.len() as u32;
        let mut data_buffer = [0u8; 2048];
        let mut data_len = data_buffer.len() as u32;
        // SAFETY: 两个缓冲区与长度均指向栈上有效内存，大小由操作系统回填。
        let status = unsafe {
            RegEnumValueW(
                key,
                index,
                PWSTR(name_buffer.as_mut_ptr()),
                &mut name_len,
                None,
                None,
                Some(data_buffer.as_mut_ptr()),
                Some(&mut data_len),
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status != ERROR_SUCCESS {
            break;
        }
        index += 1;
        let name = String::from_utf16_lossy(&name_buffer[..name_len as usize]);
        let value = decode_registry_string(&data_buffer[..data_len as usize]);
        if !name.is_empty() && !value.is_empty() {
            entries.push((name, value));
        }
    }
    // SAFETY: key 由 RegOpenKeyExW 打开且只关闭一次。
    unsafe {
        let _ = RegCloseKey(key);
    }
    entries
}

/// REG_SZ 数据按 UTF-16LE 解码，去掉末尾 NUL 与多余空白。
fn decode_registry_string(bytes: &[u8]) -> String {
    let (chunks, _) = bytes.as_chunks::<2>();
    let units: Vec<u16> = chunks
        .iter()
        .map(|chunk| u16::from_le_bytes(*chunk))
        .take_while(|unit| *unit != 0)
        .collect();
    String::from_utf16_lossy(&units).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_names_strip_style_suffixes_and_split_multi_family_entries() {
        assert!(font_value_matches_family("Segoe UI (TrueType)", "Segoe UI"));
        assert!(font_value_matches_family(
            "Microsoft YaHei & Microsoft YaHei UI (TrueType)",
            "Microsoft YaHei"
        ));
        assert!(font_value_matches_family("segoe ui (OpenType)", "Segoe UI"));
        assert!(!font_value_matches_family(
            "Segoe UI Bold (TrueType)",
            "Segoe UI"
        ));
        assert!(!font_value_matches_family("Arial (TrueType)", "Segoe UI"));
    }

    #[test]
    fn relative_font_files_resolve_under_the_windows_fonts_directory() {
        let relative = resolve_font_path("segoeui.ttf");
        assert_eq!(
            relative,
            windows_fonts_dir().join("segoeui.ttf"),
            "注册表通常只存文件名"
        );
        let absolute = resolve_font_path(r"D:\Fonts\custom.ttf");
        assert_eq!(absolute, PathBuf::from(r"D:\Fonts\custom.ttf"));
    }

    #[test]
    fn localized_family_names_resolve_via_font_file_internal_names() {
        // 合成注册表条目与字体内部名：注册表值名是英文，GDI 枚举可能给出本地化名。
        let entries = vec![
            ("Segoe UI (TrueType)".to_owned(), "segoeui.ttf".to_owned()),
            (
                "Microsoft YaHei & Microsoft YaHei UI (TrueType)".to_owned(),
                "msyh.ttc".to_owned(),
            ),
        ];
        let index = build_font_name_index(&entries, |path| {
            if path.ends_with("msyh.ttc") {
                vec!["Microsoft YaHei".to_owned(), "微软雅黑".to_owned()]
            } else {
                vec!["Segoe UI".to_owned()]
            }
        });
        let fonts = windows_fonts_dir();
        assert_eq!(
            index.get("微软雅黑"),
            Some(&fonts.join("msyh.ttc")),
            "本地化字体名应解析到对应字体文件"
        );
        assert_eq!(
            index.get("microsoft yahei"),
            Some(&fonts.join("msyh.ttc")),
            "英文内部名同样可解析（大小写不敏感）"
        );
        assert_eq!(index.get("segoe ui"), Some(&fonts.join("segoeui.ttf")));
        assert!(!index.contains_key("not a font"));
    }

    #[test]
    fn installed_font_enumeration_contains_the_default_family() {
        let families = system_font_families();
        assert!(!families.is_empty(), "系统应至少枚举出一个字体");
        assert!(
            families.iter().any(|family| family == "Segoe UI"),
            "Windows 应包含默认字体 Segoe UI：{families:?}"
        );
        let data = load_font_family("Segoe UI");
        assert!(
            data.is_some_and(|bytes| !bytes.is_empty()),
            "应能读取字体文件"
        );
    }

    #[test]
    fn unknown_font_family_falls_back_without_panicking() {
        assert!(font_family_path("BubbleTool Not A Real Font").is_none());
        assert!(load_font_family("BubbleTool Not A Real Font").is_none());
    }
}
