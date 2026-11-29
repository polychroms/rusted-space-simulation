use std::path::PathBuf;

#[cfg(not(target_arch = "wasm32"))]
pub use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_arch = "wasm32")]
pub use web_time::{Instant, SystemTime, UNIX_EPOCH};

#[cfg(not(target_arch = "wasm32"))]
pub fn storage_dir(subfolder: &str) -> PathBuf {
    #[cfg(windows)]
    let root = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
        })
        .join("rssim");
    #[cfg(not(windows))]
    let root = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local/share/rssim");
    let base = root.join(subfolder);
    let _ = std::fs::create_dir_all(&base);
    base
}

pub fn save_text_item(subfolder: &str, file_name: &str, text: &str) -> Result<PathBuf, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let path = storage_dir(subfolder).join(file_name);
        std::fs::write(&path, text).map_err(|e| e.to_string())?;
        Ok(path)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let storage = web_sys::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .ok_or_else(|| "Browser localStorage unavailable".to_string())?;
        let key = format!("rssim:{subfolder}:{file_name}");
        storage
            .set_item(&key, text)
            .map_err(|e| format!("localStorage write failed: {e:?}"))?;
        Ok(PathBuf::from(file_name))
    }
}

pub fn list_text_items(subfolder: &str, ext_dot: &str) -> Vec<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let ext = ext_dot.trim_start_matches('.');
        let dir = storage_dir(subfolder);
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if entry.path().extension().is_some_and(|e| e == ext) {
                    if let Ok(txt) = std::fs::read_to_string(entry.path()) {
                        out.push(txt);
                    }
                }
            }
        }
        out
    }
    #[cfg(target_arch = "wasm32")]
    {
        let mut out = Vec::new();
        let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) else {
            return out;
        };
        let prefix = format!("rssim:{subfolder}:");
        let len = storage.length().unwrap_or(0);
        for idx in 0..len {
            if let Ok(Some(k)) = storage.key(idx) {
                if k.starts_with(&prefix) && k.ends_with(ext_dot) {
                    if let Ok(Some(val)) = storage.get_item(&k) {
                        out.push(val);
                    }
                }
            }
        }
        out
    }
}

pub fn export_binary_asset(
    subfolder: &str,
    file_name: &str,
    mime: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = mime;
        let path = storage_dir(subfolder).join(file_name);
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        Ok(path)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = subfolder;
        use wasm_bindgen::JsCast;
        let window = web_sys::window().ok_or("No browser window")?;
        let document = window.document().ok_or("No browser document")?;
        let arr = js_sys::Uint8Array::from(bytes);
        let parts = js_sys::Array::new();
        parts.push(&arr.buffer());
        let opts = web_sys::BlobPropertyBag::new();
        opts.set_type(mime);
        let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &opts)
            .map_err(|e| format!("Blob error: {e:?}"))?;
        let url = web_sys::Url::create_object_url_with_blob(&blob)
            .map_err(|e| format!("ObjectURL error: {e:?}"))?;
        let anchor: web_sys::HtmlAnchorElement = document
            .create_element("a")
            .map_err(|e| format!("Anchor create failed: {e:?}"))?
            .dyn_into()
            .map_err(|_| "Anchor cast failed".to_string())?;
        anchor.set_href(&url);
        anchor.set_download(file_name);
        anchor.click();
        let _ = web_sys::Url::revoke_object_url(&url);
        Ok(PathBuf::from(file_name))
    }
}

pub fn list_binary_files(subfolder: &str, ext_dot: &str) -> Vec<(String, PathBuf)> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let ext = ext_dot.trim_start_matches('.');
        let dir = storage_dir(subfolder);
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().is_some_and(|e| e == ext) {
                    if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                        out.push((stem.to_string(), p));
                    }
                }
            }
        }
        out.sort_by(|a, b| b.0.cmp(&a.0));
        out
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (subfolder, ext_dot);
        Vec::new()
    }
}
