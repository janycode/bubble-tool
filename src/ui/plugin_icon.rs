//! 插件图标缓存：把包内 PNG 解码成 egui 纹理，供设置页与预览面板复用。
//!
//! 图标缺失或解码失败时调用方回退到分类图标；失败结果会被记住，避免每帧重试。

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use eframe::egui::{ColorImage, Context, ImageData, TextureHandle, TextureOptions};

fn textures() -> &'static Mutex<HashMap<String, TextureHandle>> {
    static TEXTURES: OnceLock<Mutex<HashMap<String, TextureHandle>>> = OnceLock::new();
    TEXTURES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn failed() -> &'static Mutex<BTreeSet<String>> {
    static FAILED: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    FAILED.get_or_init(|| Mutex::new(BTreeSet::new()))
}

/// 注册插件图标；幂等，失败只尝试一次。
pub fn register(context: &Context, id: &str, path: &Path) {
    if id.is_empty() || !path.is_file() {
        return;
    }
    if textures()
        .lock()
        .map(|cache| cache.contains_key(id))
        .unwrap_or(false)
    {
        return;
    }
    if failed().lock().map(|set| set.contains(id)).unwrap_or(false) {
        return;
    }
    match decode(path) {
        Ok(image) => {
            let texture = context.load_texture(
                format!("plugin-icon:{id}"),
                image,
                TextureOptions::default(),
            );
            if let Ok(mut cache) = textures().lock() {
                cache.insert(id.to_owned(), texture);
            }
        }
        Err(error) => {
            tracing::debug!(
                plugin = id,
                path = %path.display(),
                %error,
                "插件图标加载失败，回退分类图标"
            );
            if let Ok(mut set) = failed().lock() {
                set.insert(id.to_owned());
            }
        }
    }
}

/// 读取已加载的插件图标纹理。
pub fn get(id: &str) -> Option<TextureHandle> {
    textures()
        .lock()
        .ok()
        .and_then(|cache| cache.get(id).cloned())
}

/// 忘记某个插件的图标（卸载/更新后下次注册重新加载）。
pub fn forget(id: &str) {
    if let Ok(mut cache) = textures().lock() {
        cache.remove(id);
    }
    if let Ok(mut set) = failed().lock() {
        set.remove(id);
    }
}

/// 测试用：清空缓存。
#[cfg(test)]
pub(crate) fn clear_for_test() {
    if let Ok(mut cache) = textures().lock() {
        cache.clear();
    }
    if let Ok(mut set) = failed().lock() {
        set.clear();
    }
}

fn decode(path: &Path) -> Result<ImageData, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let image = image::load_from_memory(&bytes)
        .map_err(|error| error.to_string())?
        .to_rgba8();
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Err("图标尺寸为 0".to_owned());
    }
    let size = [width as usize, height as usize];
    Ok(ImageData::Color(std::sync::Arc::new(
        ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Color32;

    fn sample_png(name: &str) -> (crate::test_support::TempDir, std::path::PathBuf) {
        let dir = crate::test_support::TempDir::new(name);
        let path = dir.path().join("icon.png");
        let image = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]));
        image.save(&path).expect("保存测试 PNG");
        (dir, path)
    }

    #[test]
    fn decodes_png_into_rgba_color_image() {
        let (_dir, path) = sample_png("plugin-icon-decode");
        let decoded = decode(&path).expect("解码");
        match decoded {
            ImageData::Color(color) => {
                assert_eq!(color.size, [8, 8]);
                assert_eq!(
                    color.pixels[0],
                    Color32::from_rgba_unmultiplied(255, 0, 0, 255)
                );
            }
            _ => panic!("应为颜色纹理"),
        }
    }

    fn collect_pngs(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_pngs(&path, out);
            } else if path.file_name().is_some_and(|name| name == "icon.png") {
                out.push(path);
            }
        }
    }

    #[test]
    fn official_plugin_icons_decode() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("plugins")
            .join("official");
        let mut icons = Vec::new();
        collect_pngs(&root, &mut icons);
        assert_eq!(icons.len(), 10, "官方插件图标数量：{icons:?}");
        for icon in icons {
            assert!(decode(&icon).is_ok(), "{} 应可解码", icon.display());
        }
    }

    #[test]
    fn register_get_and_forget_roundtrip() {
        clear_for_test();
        let (_dir, path) = sample_png("plugin-icon-register");
        let ctx = Context::default();
        register(&ctx, "demo", &path);
        assert!(get("demo").is_some(), "注册后应能取到纹理");
        assert!(get("missing").is_none());
        forget("demo");
        assert!(get("demo").is_none(), "忘记后应重新回退");
        clear_for_test();
    }
}
