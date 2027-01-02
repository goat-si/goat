//! Streaming content-addressed disk blob store for GOAT apps (`<dataDir>/apps/assets/`).
//! Bypasses the KV size caps with a 2 GiB default per-app quota, atomic temp-write + rename,
//! no-symlink confined access, SHA-256 integrity verification, and per-app deletion/GC.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use goat2_contracts::ARTIFACT_MIN_FREE_DISK_BYTES;
use goat2_host_kit::anchored::{EntryKind, HeldFolder};
use goat2_host_kit::durable_fs::{rename_durable, sync_file_durable, sync_parent_dir};
use goat2_host_kit::primitives::{hex_encode, is_sha256_lower_hex, sha256_reader};
use sha2::{Digest, Sha256};

use crate::artifacts::disk;

/// Folder of per-app asset blobs under `<dataDir>/apps/`.
pub const ASSETS_DIR: &str = "assets";
/// Default per-app asset quota: 2 GiB.
pub const DEFAULT_APP_ASSET_QUOTA_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const STREAM_CHUNK_BYTES: usize = 64 * 1024;
const MAX_APP_ID_LEN: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppAssetLimits {
    /// Maximum total bytes stored across all blobs for a single app.
    pub quota_bytes: u64,
    /// Minimum free bytes required on the volume before accepting a write (fail-closed).
    pub min_free_disk_bytes: u64,
}

impl Default for AppAssetLimits {
    fn default() -> Self {
        Self {
            quota_bytes: DEFAULT_APP_ASSET_QUOTA_BYTES,
            min_free_disk_bytes: ARTIFACT_MIN_FREE_DISK_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppAssetMeta {
    pub sha256: String,
    pub size_bytes: u64,
    pub deduplicated: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AppAssetUsage {
    pub blob_count: u64,
    pub total_bytes: u64,
    pub quota_bytes: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AppAssetGcReport {
    pub removed_blobs: u64,
    pub freed_bytes: u64,
    pub retained_blobs: u64,
    pub retained_bytes: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum AppAssetError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("app asset not found")]
    NotFound,
    #[error(
        "app asset quota exceeded: used {used_bytes} + attempted {attempted_bytes} > quota {quota_bytes}"
    )]
    QuotaExceeded {
        used_bytes: u64,
        attempted_bytes: u64,
        quota_bytes: u64,
    },
    #[error("volume free space is below the required floor")]
    DiskSpaceLow,
    #[error("app asset path refused because a symbolic link or reparse point was encountered")]
    SymlinkRefused,
    #[error("app asset integrity check failed (expected {expected}, got {actual})")]
    Corrupt { expected: String, actual: String },
    #[error("app asset storage I/O failed: {0}")]
    Io(#[from] io::Error),
}

struct TempGuard {
    path: Option<PathBuf>,
}

impl TempGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

#[derive(Clone)]
pub struct AppAssetStore {
    root: PathBuf,
    limits: AppAssetLimits,
    locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

impl AppAssetStore {
    pub fn open(dir: impl AsRef<Path>, limits: AppAssetLimits) -> Result<Self, AppAssetError> {
        let root = resolve_root_ancestors(dir.as_ref());
        ensure_real_dir(&root)?;
        let store = Self {
            root,
            limits,
            locks: Arc::new(Mutex::new(HashMap::new())),
        };
        store.sweep_tmp()?;
        Ok(store)
    }

    pub fn limits(&self) -> &AppAssetLimits {
        &self.limits
    }

    /// Streams `reader` into an exclusive temp file while computing SHA-256, enforces the per-app
    /// quota and volume free-space floor, and atomically publishes under `sha256/<ab>/<cd>/<sha>.blob`.
    pub fn put<R: Read>(&self, app_id: &str, mut reader: R) -> Result<AppAssetMeta, AppAssetError> {
        let app_dir_name = validate_app_id(app_id)?;
        self.check_free_space()?;
        let lock = self.app_lock(app_id);
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());

        ensure_real_dir(&self.root)?;
        let app_path = self.root.join(&app_dir_name);
        let tmp_dir = app_path.join("tmp");
        let sha_dir = app_path.join("sha256");
        ensure_real_dir(&app_path)?;
        ensure_real_dir(&tmp_dir)?;
        ensure_real_dir(&sha_dir)?;

        let root_held = self.open_root_held()?;
        let scan = scan_app_blobs(&root_held, &app_dir_name)?;
        let remaining = self.limits.quota_bytes.saturating_sub(scan.total_bytes);
        let stream_cap = remaining
            .max(scan.max_blob_bytes)
            .min(self.limits.quota_bytes);

        let app_held = require_child_dir(&root_held, &app_dir_name)?;
        let tmp_held = require_child_dir(&app_held, "tmp")?;
        let tmp_name = format!("{}.tmp", uuid::Uuid::new_v4().simple());
        let tmp_path = tmp_dir.join(&tmp_name);
        let mut tmp_file = tmp_held
            .create_new(OsStr::new(&tmp_name), true)
            .map_err(map_open_err)?;
        let mut tmp_guard = TempGuard::new(tmp_path.clone());

        let mut hasher = Sha256::new();
        let mut buf = [0u8; STREAM_CHUNK_BYTES];
        let mut written: u64 = 0;
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(AppAssetError::Io(e)),
            };
            let next = written
                .checked_add(n as u64)
                .ok_or(AppAssetError::QuotaExceeded {
                    used_bytes: scan.total_bytes,
                    attempted_bytes: u64::MAX,
                    quota_bytes: self.limits.quota_bytes,
                })?;
            if next > stream_cap {
                return Err(AppAssetError::QuotaExceeded {
                    used_bytes: scan.total_bytes,
                    attempted_bytes: next,
                    quota_bytes: self.limits.quota_bytes,
                });
            }
            tmp_file.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            written = next;
        }
        let sha256 = hex_encode(&hasher.finalize());
        sync_file_durable(&tmp_file)?;
        drop(tmp_file);

        let ab = &sha256[0..2];
        let cd = &sha256[2..4];
        let blob_name = format!("{sha256}.blob");
        let ab_path = sha_dir.join(ab);
        let cd_path = ab_path.join(cd);
        let final_path = cd_path.join(&blob_name);
        ensure_real_dir(&ab_path)?;
        ensure_real_dir(&cd_path)?;
        check_no_symlink(&final_path)?;

        let existing_len = match fs::symlink_metadata(&final_path) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) {
                    return Err(AppAssetError::SymlinkRefused);
                }
                if !meta.is_file() {
                    return Err(AppAssetError::Invalid(
                        "asset destination is not a regular file",
                    ));
                }
                if self.verify_held_blob(&root_held, &app_dir_name, &sha256, written)? {
                    return Ok(AppAssetMeta {
                        sha256,
                        size_bytes: written,
                        deduplicated: true,
                    });
                }
                Some(meta.len())
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(AppAssetError::Io(e)),
        };

        let effective_used = scan.total_bytes.saturating_sub(existing_len.unwrap_or(0));
        if effective_used
            .checked_add(written)
            .is_none_or(|total| total > self.limits.quota_bytes)
        {
            return Err(AppAssetError::QuotaExceeded {
                used_bytes: effective_used,
                attempted_bytes: written,
                quota_bytes: self.limits.quota_bytes,
            });
        }

        self.check_free_space()?;
        drop(tmp_held);
        drop(app_held);
        drop(root_held);
        check_no_symlink(&final_path)?;
        rename_durable(&tmp_path, &final_path)?;
        tmp_guard.disarm();
        sync_parent_dir(&cd_path)?;
        sync_parent_dir(&ab_path)?;
        sync_parent_dir(&sha_dir)?;

        Ok(AppAssetMeta {
            sha256,
            size_bytes: written,
            deduplicated: false,
        })
    }

    /// Opens a blob without following symlinks, streams SHA-256 over the open file descriptor to
    /// verify integrity in O(1) memory, rewinds to offset 0, and returns the verified handle.
    pub fn open_verified(&self, app_id: &str, sha256: &str) -> Result<File, AppAssetError> {
        let mut file = self.open_blob_file(app_id, sha256)?;
        let (_, actual) = sha256_reader(&mut file)?;
        if actual != sha256 {
            return Err(AppAssetError::Corrupt {
                expected: sha256.to_owned(),
                actual,
            });
        }
        file.seek(SeekFrom::Start(0))?;
        Ok(file)
    }

    /// Verifies a stored blob's SHA-256 in O(1) memory without exposing unverified bytes.
    pub fn verify(&self, app_id: &str, sha256: &str) -> Result<AppAssetMeta, AppAssetError> {
        let mut file = self.open_blob_file(app_id, sha256)?;
        let (size_bytes, actual) = sha256_reader(&mut file)?;
        if actual != sha256 {
            return Err(AppAssetError::Corrupt {
                expected: sha256.to_owned(),
                actual,
            });
        }
        Ok(AppAssetMeta {
            sha256: sha256.to_owned(),
            size_bytes,
            deduplicated: false,
        })
    }

    /// Reads and verifies a blob into memory. Never returns bytes if the SHA-256 mismatches.
    pub fn get(&self, app_id: &str, sha256: &str) -> Result<Vec<u8>, AppAssetError> {
        let mut file = self.open_blob_file(app_id, sha256)?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; STREAM_CHUNK_BYTES];
        let mut out = Vec::new();
        loop {
            let n = match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(AppAssetError::Io(e)),
            };
            if (out.len() as u64).saturating_add(n as u64) > self.limits.quota_bytes {
                return Err(AppAssetError::Invalid("stored asset exceeds app quota"));
            }
            hasher.update(&buf[..n]);
            out.extend_from_slice(&buf[..n]);
        }
        let actual = hex_encode(&hasher.finalize());
        if actual != sha256 {
            return Err(AppAssetError::Corrupt {
                expected: sha256.to_owned(),
                actual,
            });
        }
        Ok(out)
    }

    /// Streams a verified blob to `sink` in 64 KiB chunks. Pre-verifies the open inode first so no
    /// corrupt bytes are written to `sink`, and re-checks the digest over the copied stream.
    pub fn copy_verified<W: Write>(
        &self,
        app_id: &str,
        sha256: &str,
        mut sink: W,
    ) -> Result<u64, AppAssetError> {
        let mut file = self.open_verified(app_id, sha256)?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; STREAM_CHUNK_BYTES];
        let mut copied: u64 = 0;
        loop {
            let n = match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(AppAssetError::Io(e)),
            };
            sink.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            copied = copied.saturating_add(n as u64);
        }
        let actual = hex_encode(&hasher.finalize());
        if actual != sha256 {
            return Err(AppAssetError::Corrupt {
                expected: sha256.to_owned(),
                actual,
            });
        }
        Ok(copied)
    }

    /// Deletes one blob by SHA-256. Returns `Ok(true)` if removed, `Ok(false)` if absent.
    pub fn delete(&self, app_id: &str, sha256: &str) -> Result<bool, AppAssetError> {
        let app_dir_name = validate_app_id(app_id)?;
        validate_sha256(sha256)?;
        let lock = self.app_lock(app_id);
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());

        let root_held = self.open_root_held()?;
        let Some(app_held) = open_child_dir(&root_held, &app_dir_name)? else {
            return Ok(false);
        };
        let Some(sha_held) = open_child_dir(&app_held, "sha256")? else {
            return Ok(false);
        };
        let ab = &sha256[0..2];
        let cd = &sha256[2..4];
        let Some(ab_held) = open_child_dir(&sha_held, ab)? else {
            return Ok(false);
        };
        let Some(cd_held) = open_child_dir(&ab_held, cd)? else {
            return Ok(false);
        };
        let blob_name = format!("{sha256}.blob");
        match cd_held.entry(OsStr::new(&blob_name))? {
            None => return Ok(false),
            Some(entry) if entry.kind == EntryKind::Link => {
                return Err(AppAssetError::SymlinkRefused);
            }
            Some(entry) if entry.kind != EntryKind::File => {
                return Err(AppAssetError::Invalid("asset path is not a regular file"));
            }
            Some(_) => {}
        }
        cd_held.remove(OsStr::new(&blob_name))?;
        drop(cd_held);
        drop(ab_held);

        let ab_path = self.root.join(&app_dir_name).join("sha256").join(ab);
        let cd_path = ab_path.join(cd);
        let _ = sync_parent_dir(&cd_path);
        let _ = fs::remove_dir(&cd_path);
        let _ = fs::remove_dir(&ab_path);
        Ok(true)
    }

    /// Removes every blob for `app_id` whose SHA-256 is not in `retained`, plus any stray temps.
    pub fn gc(
        &self,
        app_id: &str,
        retained: &BTreeSet<String>,
    ) -> Result<AppAssetGcReport, AppAssetError> {
        let app_dir_name = validate_app_id(app_id)?;
        let lock = self.app_lock(app_id);
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());

        let root_held = self.open_root_held()?;
        let Some(app_held) = open_child_dir(&root_held, &app_dir_name)? else {
            return Ok(AppAssetGcReport::default());
        };
        sweep_app_tmp_dir(&app_held)?;

        let Some(sha_held) = open_child_dir(&app_held, "sha256")? else {
            return Ok(AppAssetGcReport::default());
        };
        let mut report = AppAssetGcReport::default();
        let sha_path = self.root.join(&app_dir_name).join("sha256");

        for ab_os in sha_held.names()? {
            let Some(ab) = ab_os.to_str() else {
                continue;
            };
            let Some(ab_held) = open_child_dir(&sha_held, ab)? else {
                continue;
            };
            for cd_os in ab_held.names()? {
                let Some(cd) = cd_os.to_str() else {
                    continue;
                };
                let Some(cd_held) = open_child_dir(&ab_held, cd)? else {
                    continue;
                };
                let mut touched_cd = false;
                for name_os in cd_held.names()? {
                    let Some(name) = name_os.to_str() else {
                        continue;
                    };
                    let Some(sha) = blob_sha_of_name(name) else {
                        continue;
                    };
                    let Some(entry) = cd_held.entry(OsStr::new(name))? else {
                        continue;
                    };
                    if entry.kind == EntryKind::Link {
                        return Err(AppAssetError::SymlinkRefused);
                    }
                    if entry.kind != EntryKind::File {
                        continue;
                    }
                    let size = cd_held.open_file(OsStr::new(name))?.metadata()?.len();
                    if retained.contains(sha) {
                        report.retained_blobs += 1;
                        report.retained_bytes = report.retained_bytes.saturating_add(size);
                    } else {
                        cd_held.remove(OsStr::new(name))?;
                        report.removed_blobs += 1;
                        report.freed_bytes = report.freed_bytes.saturating_add(size);
                        touched_cd = true;
                    }
                }
                drop(cd_held);
                let cd_path = sha_path.join(ab).join(cd);
                if touched_cd {
                    let _ = sync_parent_dir(&cd_path);
                    let _ = fs::remove_dir(&cd_path);
                }
            }
            drop(ab_held);
            let _ = fs::remove_dir(sha_path.join(ab));
        }

        Ok(report)
    }

    /// Removes all asset blobs and scratch files belonging to `app_id` (used on app uninstall).
    pub fn remove_app(&self, app_id: &str) -> Result<(), AppAssetError> {
        let app_dir_name = validate_app_id(app_id)?;
        let lock = self.app_lock(app_id);
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());

        let root_held = self.open_root_held()?;
        match root_held.entry(OsStr::new(&app_dir_name))? {
            None => return Ok(()),
            Some(entry) if entry.kind == EntryKind::Link => {
                return Err(AppAssetError::SymlinkRefused);
            }
            Some(entry) if entry.kind != EntryKind::Folder => {
                return Err(AppAssetError::Invalid(
                    "app asset directory is not a folder",
                ));
            }
            Some(_) => {}
        }
        drop(root_held);
        let app_path = self.root.join(&app_dir_name);
        match fs::remove_dir_all(&app_path) {
            Ok(()) => {
                let _ = sync_parent_dir(&self.root);
                Ok(())
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(AppAssetError::Io(e)),
        }
    }

    /// Returns logical usage (blob count, total bytes, configured quota) for `app_id`.
    pub fn usage(&self, app_id: &str) -> Result<AppAssetUsage, AppAssetError> {
        let app_dir_name = validate_app_id(app_id)?;
        let root_held = self.open_root_held()?;
        let scan = scan_app_blobs(&root_held, &app_dir_name)?;
        Ok(AppAssetUsage {
            blob_count: scan.blob_count,
            total_bytes: scan.total_bytes,
            quota_bytes: self.limits.quota_bytes,
        })
    }

    /// Lists all stored blobs for `app_id`, sorted by SHA-256.
    pub fn list(&self, app_id: &str) -> Result<Vec<AppAssetMeta>, AppAssetError> {
        let app_dir_name = validate_app_id(app_id)?;
        let root_held = self.open_root_held()?;
        let mut scan = scan_app_blobs(&root_held, &app_dir_name)?;
        scan.items.sort_by(|a, b| a.sha256.cmp(&b.sha256));
        Ok(scan.items)
    }

    /// Sweeps orphaned in-flight temp files left behind by a previous crash across all apps.
    pub fn sweep_tmp(&self) -> Result<usize, AppAssetError> {
        let root_held = self.open_root_held()?;
        let mut removed = 0usize;
        for name_os in root_held.names()? {
            let Some(name) = name_os.to_str() else {
                continue;
            };
            if !name.starts_with("app-") {
                continue;
            }
            if let Some(app_held) = open_child_dir(&root_held, name)? {
                removed += sweep_app_tmp_dir(&app_held)?;
            }
        }
        Ok(removed)
    }

    fn app_lock(&self, app_id: &str) -> Arc<Mutex<()>> {
        let mut map = self.locks.lock().unwrap_or_else(|p| p.into_inner());
        Arc::clone(map.entry(app_id.to_owned()).or_default())
    }

    fn check_free_space(&self) -> Result<(), AppAssetError> {
        if self.limits.min_free_disk_bytes == 0 {
            return Ok(());
        }
        let probe = existing_ancestor(&self.root);
        match disk::available_bytes(&probe) {
            Some(free) if free >= self.limits.min_free_disk_bytes => Ok(()),
            _ => Err(AppAssetError::DiskSpaceLow),
        }
    }

    fn open_root_held(&self) -> Result<HeldFolder, AppAssetError> {
        check_no_symlink(&self.root)?;
        HeldFolder::at(&self.root).map_err(map_open_err)
    }

    fn open_blob_file(&self, app_id: &str, sha256: &str) -> Result<File, AppAssetError> {
        let app_dir_name = validate_app_id(app_id)?;
        validate_sha256(sha256)?;
        let root_held = self.open_root_held()?;
        open_held_blob_file(&root_held, &app_dir_name, sha256)
    }

    fn verify_held_blob(
        &self,
        root_held: &HeldFolder,
        app_dir_name: &str,
        sha256: &str,
        expected_size: u64,
    ) -> Result<bool, AppAssetError> {
        let mut file = match open_held_blob_file(root_held, app_dir_name, sha256) {
            Ok(file) => file,
            Err(AppAssetError::NotFound) => return Ok(false),
            Err(err) => return Err(err),
        };
        let (size, actual) = sha256_reader(&mut file)?;
        Ok(size == expected_size && actual == sha256)
    }
}

struct BlobScan {
    blob_count: u64,
    total_bytes: u64,
    max_blob_bytes: u64,
    items: Vec<AppAssetMeta>,
}

fn scan_app_blobs(root_held: &HeldFolder, app_dir_name: &str) -> Result<BlobScan, AppAssetError> {
    let mut scan = BlobScan {
        blob_count: 0,
        total_bytes: 0,
        max_blob_bytes: 0,
        items: Vec::new(),
    };
    let Some(app_held) = open_child_dir(root_held, app_dir_name)? else {
        return Ok(scan);
    };
    let Some(sha_held) = open_child_dir(&app_held, "sha256")? else {
        return Ok(scan);
    };
    for ab_os in sha_held.names()? {
        let Some(ab) = ab_os.to_str() else {
            continue;
        };
        let Some(ab_held) = open_child_dir(&sha_held, ab)? else {
            continue;
        };
        for cd_os in ab_held.names()? {
            let Some(cd) = cd_os.to_str() else {
                continue;
            };
            let Some(cd_held) = open_child_dir(&ab_held, cd)? else {
                continue;
            };
            for name_os in cd_held.names()? {
                let Some(name) = name_os.to_str() else {
                    continue;
                };
                let Some(sha) = blob_sha_of_name(name) else {
                    continue;
                };
                let Some(entry) = cd_held.entry(OsStr::new(name))? else {
                    continue;
                };
                if entry.kind == EntryKind::Link {
                    return Err(AppAssetError::SymlinkRefused);
                }
                if entry.kind != EntryKind::File {
                    continue;
                }
                let size = cd_held
                    .open_file(OsStr::new(name))
                    .map_err(map_open_err)?
                    .metadata()?
                    .len();
                scan.blob_count += 1;
                scan.total_bytes = scan.total_bytes.saturating_add(size);
                scan.max_blob_bytes = scan.max_blob_bytes.max(size);
                scan.items.push(AppAssetMeta {
                    sha256: sha.to_owned(),
                    size_bytes: size,
                    deduplicated: false,
                });
            }
        }
    }
    Ok(scan)
}

fn open_held_blob_file(
    root_held: &HeldFolder,
    app_dir_name: &str,
    sha256: &str,
) -> Result<File, AppAssetError> {
    let Some(app_held) = open_child_dir(root_held, app_dir_name)? else {
        return Err(AppAssetError::NotFound);
    };
    let Some(sha_held) = open_child_dir(&app_held, "sha256")? else {
        return Err(AppAssetError::NotFound);
    };
    let Some(ab_held) = open_child_dir(&sha_held, &sha256[0..2])? else {
        return Err(AppAssetError::NotFound);
    };
    let Some(cd_held) = open_child_dir(&ab_held, &sha256[2..4])? else {
        return Err(AppAssetError::NotFound);
    };
    let blob_name = format!("{sha256}.blob");
    match cd_held.entry(OsStr::new(&blob_name))? {
        None => return Err(AppAssetError::NotFound),
        Some(entry) if entry.kind == EntryKind::Link => return Err(AppAssetError::SymlinkRefused),
        Some(entry) if entry.kind != EntryKind::File => {
            return Err(AppAssetError::Invalid("asset path is not a regular file"));
        }
        Some(_) => {}
    }
    let file = cd_held
        .open_file(OsStr::new(&blob_name))
        .map_err(map_open_err)?;
    if !file.metadata()?.is_file() {
        return Err(AppAssetError::Invalid("asset path is not a regular file"));
    }
    Ok(file)
}

fn sweep_app_tmp_dir(app_held: &HeldFolder) -> Result<usize, AppAssetError> {
    let Some(tmp_held) = open_child_dir(app_held, "tmp")? else {
        return Ok(0);
    };
    let mut removed = 0usize;
    for name_os in tmp_held.names()? {
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if !name.ends_with(".tmp") {
            continue;
        }
        if let Some(entry) = tmp_held.entry(OsStr::new(name))? {
            if entry.kind == EntryKind::Link {
                return Err(AppAssetError::SymlinkRefused);
            }
            if entry.kind == EntryKind::File {
                match tmp_held.remove(OsStr::new(name)) {
                    Ok(()) => removed += 1,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(AppAssetError::Io(e)),
                }
            }
        }
    }
    Ok(removed)
}

fn validate_app_id(app_id: &str) -> Result<String, AppAssetError> {
    let valid = !app_id.is_empty()
        && app_id.len() <= MAX_APP_ID_LEN
        && app_id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'));
    if !valid {
        return Err(AppAssetError::Invalid(
            "app_id must be 1..=64 ASCII lowercase letters, digits, '-' or '_'",
        ));
    }
    // Prefix avoids bare Windows reserved device names like `con` or `nul`.
    Ok(format!("app-{app_id}"))
}

fn validate_sha256(sha256: &str) -> Result<(), AppAssetError> {
    if !is_sha256_lower_hex(sha256) {
        return Err(AppAssetError::Invalid(
            "sha256 must be 64 lowercase hexadecimal characters",
        ));
    }
    Ok(())
}

fn blob_sha_of_name(name: &str) -> Option<&str> {
    name.strip_suffix(".blob")
        .filter(|sha| is_sha256_lower_hex(sha))
}

fn open_child_dir(parent: &HeldFolder, name: &str) -> Result<Option<HeldFolder>, AppAssetError> {
    match parent.entry(OsStr::new(name))? {
        None => Ok(None),
        Some(entry) if entry.kind == EntryKind::Link => Err(AppAssetError::SymlinkRefused),
        Some(entry) if entry.kind != EntryKind::Folder => Err(AppAssetError::Invalid(
            "expected directory in app asset store",
        )),
        Some(_) => parent
            .child(OsStr::new(name))
            .map(Some)
            .map_err(map_open_err),
    }
}

fn require_child_dir(parent: &HeldFolder, name: &str) -> Result<HeldFolder, AppAssetError> {
    open_child_dir(parent, name)?.ok_or(AppAssetError::NotFound)
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        (meta.file_attributes() & 0x0400) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn check_no_symlink(path: &Path) -> Result<(), AppAssetError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if is_symlink_or_reparse(&meta) => Err(AppAssetError::SymlinkRefused),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(AppAssetError::Io(e)),
    }
}

fn ensure_real_dir(path: &Path) -> Result<(), AppAssetError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if is_symlink_or_reparse(&meta) => return Err(AppAssetError::SymlinkRefused),
        Ok(meta) if meta.is_dir() => return Ok(()),
        Ok(_) => {
            return Err(AppAssetError::Invalid(
                "app asset store path is not a directory",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(AppAssetError::Io(e)),
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let meta = fs::symlink_metadata(path)?;
            if is_symlink_or_reparse(&meta) {
                return Err(AppAssetError::SymlinkRefused);
            }
            if !meta.is_dir() {
                return Err(AppAssetError::Invalid(
                    "app asset store path is not a directory",
                ));
            }
            return Ok(());
        }
        Err(e) => return Err(AppAssetError::Io(e)),
    }
    if let Some(parent) = path.parent() {
        sync_parent_dir(parent)?;
    }
    Ok(())
}

fn resolve_root_ancestors(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => fs::canonicalize(parent)
            .map(|canon| canon.join(name))
            .unwrap_or_else(|_| path.to_path_buf()),
        _ => path.to_path_buf(),
    }
}

fn existing_ancestor(path: &Path) -> PathBuf {
    let mut cur = path;
    while !cur.exists() {
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent;
    }
    cur.to_path_buf()
}

fn map_open_err(err: io::Error) -> AppAssetError {
    if err.kind() == io::ErrorKind::NotFound {
        return AppAssetError::NotFound;
    }
    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::ELOOP) {
        return AppAssetError::SymlinkRefused;
    }
    if err.kind() == io::ErrorKind::NotADirectory {
        return AppAssetError::SymlinkRefused;
    }
    AppAssetError::Io(err)
}

#[cfg(test)]
#[path = "assets_tests.rs"]
mod tests;
