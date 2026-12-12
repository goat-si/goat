//! Bounded content-addressed PNG store for surface tool icons (browser favicons & desktop app
//! icons) under `<cache_base>/cache/surface-icons/<sha256>.png`.
//!
//! Every stored PNG is validated end-to-end through `IEND` (`app_icons::validate_png_dimensions`),
//! capped in bytes and pixel dimensions, written atomically, and evicted by LRU/mtime. Serving
//! always goes through `AssetService::mint` capability URLs (content-addressed, so
//! `Cache-Control: private, max-age=31536000, immutable`; `O_NOFOLLOW`), never an unauthenticated
//! content-hash HTTP endpoint.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use base64::Engine as _;
use sha2::{Digest, Sha256};

use super::app_icons;

const CACHE_SUBDIR_REL: &str = "cache/surface-icons";
const DATA_URL_PREFIX: &str = "data:image/png;base64,";
/// Maximum raw PNG bytes stored for a surface icon (comfortably fits 32x32 favicons and 64x64
/// macOS `.app` icons while keeping cache footprint tiny).
pub const MAX_SURFACE_ICON_BYTES: usize = 65_536;
/// Maximum width or height in pixels accepted for a surface icon PNG.
pub const MAX_SURFACE_ICON_DIM: u32 = 256;
/// Maximum encoded `data:image/png;base64,...` length accepted on ingest.
pub const MAX_SURFACE_ICON_DATA_URL_LEN: usize = 96_000;
const MAX_CACHE_ENTRIES: usize = 512;
const MAX_CACHE_TOTAL_BYTES: u64 = 8 * 1024 * 1024;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub struct SurfaceIconStore {
    cache_dir: PathBuf,
    write_lock: Mutex<()>,
    bundle_to_hash: Mutex<HashMap<String, String>>,
}

impl SurfaceIconStore {
    pub fn new(cache_base: &Path) -> Self {
        Self {
            cache_dir: cache_base.join(CACHE_SUBDIR_REL),
            write_lock: Mutex::new(()),
            bundle_to_hash: Mutex::new(HashMap::new()),
        }
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    pub fn lookup_bundle_hash(&self, bundle_path: &str) -> Option<String> {
        let cached = self
            .bundle_to_hash
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(bundle_path)
            .cloned()?;
        let path = self.cache_dir.join(format!("{cached}.png"));
        if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            Some(cached)
        } else {
            None
        }
    }

    pub fn remember_bundle_hash(&self, bundle_path: String, hash: String) {
        let mut map = self
            .bundle_to_hash
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if map.len() >= MAX_CACHE_ENTRIES && !map.contains_key(&bundle_path) {
            map.clear();
        }
        map.insert(bundle_path, hash);
    }

    /// Validates a `data:image/png;base64,...` payload and stores its decoded PNG by SHA-256 hash.
    pub fn store_data_url(&self, data_url: &str) -> Option<String> {
        let trimmed = data_url.trim();
        if trimmed.len() > MAX_SURFACE_ICON_DATA_URL_LEN {
            return None;
        }
        let b64 = trimmed.strip_prefix(DATA_URL_PREFIX)?;
        if b64.is_empty() {
            return None;
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
        self.store_png(&bytes)
    }

    /// Validates a PNG buffer through `IEND` and stores it atomically under `<sha256>.png`.
    pub fn store_png(&self, png_bytes: &[u8]) -> Option<String> {
        if png_bytes.is_empty() || png_bytes.len() > MAX_SURFACE_ICON_BYTES {
            return None;
        }
        let (width, height) = app_icons::validate_png_dimensions(png_bytes)?;
        if width > MAX_SURFACE_ICON_DIM || height > MAX_SURFACE_ICON_DIM {
            return None;
        }
        let digest = Sha256::digest(png_bytes);
        let hash: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let filename = format!("{hash}.png");
        let dest = self.cache_dir.join(&filename);

        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Ok(meta) = fs::symlink_metadata(&dest)
            && meta.file_type().is_file()
            && meta.len() == png_bytes.len() as u64
        {
            return Some(hash);
        }
        fs::create_dir_all(&self.cache_dir).ok()?;
        if fs::symlink_metadata(&self.cache_dir)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true)
        {
            return None;
        }
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .cache_dir
            .join(format!(".{hash}.tmp.{}.{seq}", std::process::id()));
        let write_res = (|| -> std::io::Result<()> {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            f.write_all(png_bytes)?;
            f.flush()?;
            Ok(())
        })();
        if write_res.is_err() {
            let _ = fs::remove_file(&tmp);
            return None;
        }
        if fs::rename(&tmp, &dest).is_err() {
            let _ = fs::remove_file(&tmp);
            return None;
        }
        evict_if_over_budget(&self.cache_dir);
        Some(hash)
    }
}

fn evict_if_over_budget(cache_dir: &Path) {
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total_bytes: u64 = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !app_icons::valid_icon_cache_filename(name_str) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let size = meta.len();
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        total_bytes = total_bytes.saturating_add(size);
        files.push((entry.path(), size, mtime));
    }
    if files.len() <= MAX_CACHE_ENTRIES && total_bytes <= MAX_CACHE_TOTAL_BYTES {
        return;
    }
    files.sort_by_key(|(_, _, mtime)| *mtime);
    let mut remaining_count = files.len();
    for (path, size, _) in files {
        if remaining_count <= MAX_CACHE_ENTRIES && total_bytes <= MAX_CACHE_TOTAL_BYTES {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            remaining_count = remaining_count.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::app_icons::tests::make_test_png;

    #[test]
    fn stores_valid_png_data_url_by_sha256_and_rejects_invalid_payloads() {
        let dir = tempfile::tempdir().unwrap();
        let store = SurfaceIconStore::new(dir.path());
        let png = make_test_png(32, 32);
        let data_url = format!(
            "{DATA_URL_PREFIX}{}",
            base64::engine::general_purpose::STANDARD.encode(&png)
        );
        let hash = store.store_data_url(&data_url).expect("valid PNG stored");
        assert!(goat2_contracts::tool_output_meta::is_valid_surface_icon_hash(&hash));
        assert!(store.cache_dir().join(format!("{hash}.png")).is_file());

        // Idempotent second write returns identical hash.
        assert_eq!(store.store_png(&png).as_deref(), Some(hash.as_str()));

        // Rejects non-PNG, oversized dimensions, and non-data URLs.
        assert!(
            store
                .store_data_url("https://example.com/favicon.ico")
                .is_none()
        );
        assert!(
            store
                .store_data_url("data:image/svg+xml;base64,PHN2Zz4=")
                .is_none()
        );
        assert!(store.store_png(b"not a png").is_none());
        let huge_dim = make_test_png(512, 512);
        assert!(store.store_png(&huge_dim).is_none());
    }

    #[test]
    fn poisoned_surface_cache_allows_remembering() {
        let dir = tempfile::tempdir().unwrap();
        let store = SurfaceIconStore::new(dir.path());
        std::thread::scope(|scope| {
            let map = &store.bundle_to_hash;
            assert!(
                scope
                    .spawn(move || {
                        let _guard = map.lock().unwrap();
                        panic!("poison surface cache");
                    })
                    .join()
                    .is_err()
            );
        });
        store.remember_bundle_hash("app".into(), "hash".into());
        assert_eq!(
            store
                .bundle_to_hash
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get("app")
                .map(String::as_str),
            Some("hash")
        );
    }

    #[test]
    fn poisoned_surface_write_lock_allows_atomic_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = SurfaceIconStore::new(dir.path());
        std::thread::scope(|scope| {
            let lock = &store.write_lock;
            assert!(
                scope
                    .spawn(move || {
                        let _guard = lock.lock().unwrap();
                        panic!("poison surface write lock");
                    })
                    .join()
                    .is_err()
            );
        });
        assert!(store.store_png(&make_test_png(32, 32)).is_some());
    }
}
