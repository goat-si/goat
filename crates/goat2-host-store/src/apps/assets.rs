//! Streaming content-addressed disk blob store for GOAT apps (`<dataDir>/apps/assets/`).
//! Bypasses the KV size caps with a 2 GiB default per-app quota, atomic temp-write + rename,
//! held-folder symlink refusal, verified private read snapshots, and per-app deletion/GC.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use goat2_contracts::ARTIFACT_MIN_FREE_DISK_BYTES;
use goat2_host_kit::anchored::{EntryKind, HeldFolder};
use goat2_host_kit::durable_fs::{sync_file_durable, sync_parent_dir};
use goat2_host_kit::primitives::{hex_encode, is_sha256_lower_hex, sha256_reader};
use sha2::{Digest, Sha256};

use crate::artifacts::disk;

/// Folder of per-app asset blobs under `<dataDir>/apps/`.
pub const ASSETS_DIR: &str = "assets";
/// Default per-app asset quota: 2 GiB.
pub const DEFAULT_APP_ASSET_QUOTA_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const STREAM_CHUNK_BYTES: usize = 64 * 1024;
const FREE_SPACE_CHECK_INTERVAL_BYTES: u64 = 1024 * 1024;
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

/// Verified, app-scoped handle to a disk asset backed by a private immutable snapshot
/// (unlinked on Unix, exclusive delete-on-close on Windows) for O(1)-RAM streaming reads.
#[derive(Debug)]
pub struct OpenedAppAsset {
    file: File,
    sha256: String,
    size_bytes: u64,
}

impl OpenedAppAsset {
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    pub fn size_bytes(&self) -> u64 {
        self.size_bytes
    }

    pub fn into_file(self) -> File {
        self.file
    }
}

impl Read for OpenedAppAsset {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }
}

impl Seek for OpenedAppAsset {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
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

#[derive(Default)]
struct RootCoord {
    /// Mutations and reads hold a shared lock; temp sweeps hold the exclusive lock.
    sweep_gate: RwLock<()>,
    apps: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl RootCoord {
    fn app_lock(&self, app_id: &str) -> Arc<Mutex<()>> {
        let mut map = self.apps.lock().unwrap_or_else(|p| p.into_inner());
        Arc::clone(map.entry(app_id.to_owned()).or_default())
    }
}

static ROOT_COORDS: OnceLock<Mutex<HashMap<PathBuf, Arc<RootCoord>>>> = OnceLock::new();

fn root_coord(canonical_root: &Path) -> Arc<RootCoord> {
    let registry = ROOT_COORDS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = registry.lock().unwrap_or_else(|p| p.into_inner());
    Arc::clone(map.entry(canonical_root.to_path_buf()).or_default())
}

struct HeldTempGuard<'a> {
    dir: &'a HeldFolder,
    name: Option<String>,
}

impl<'a> HeldTempGuard<'a> {
    fn new(dir: &'a HeldFolder, name: String) -> Self {
        Self {
            dir,
            name: Some(name),
        }
    }

    fn disarm(&mut self) {
        self.name = None;
    }
}

impl Drop for HeldTempGuard<'_> {
    fn drop(&mut self) {
        if let Some(name) = self.name.take() {
            let _ = self.dir.remove(OsStr::new(&name));
        }
    }
}

#[derive(Clone)]
pub struct AppAssetStore {
    root: PathBuf,
    limits: AppAssetLimits,
    coord: Arc<RootCoord>,
}

impl AppAssetStore {
    pub fn open(dir: impl AsRef<Path>, limits: AppAssetLimits) -> Result<Self, AppAssetError> {
        let root = resolve_root_ancestors(dir.as_ref());
        ensure_real_dir(&root)?;
        let canonical_root = fs::canonicalize(&root)?;
        let coord = root_coord(&canonical_root);
        let store = Self {
            root: canonical_root,
            limits,
            coord,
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
        let _sweep = self
            .coord
            .sweep_gate
            .read()
            .unwrap_or_else(|p| p.into_inner());
        let lock = self.coord.app_lock(app_id);
        let _app_guard = lock.lock().unwrap_or_else(|p| p.into_inner());

        self.check_free_space(0)?;
        ensure_real_dir(&self.root)?;
        let root_held = self.open_root_held()?;
        let app_held = ensure_held_child_dir(&root_held, &app_dir_name)?;
        let tmp_held = ensure_held_child_dir(&app_held, "tmp")?;
        let sha_held = ensure_held_child_dir(&app_held, "sha256")?;

        let scan = scan_app_usage(&sha_held)?;
        let remaining = self.limits.quota_bytes.saturating_sub(scan.total_bytes);
        let stream_cap = remaining
            .max(scan.max_blob_bytes)
            .min(self.limits.quota_bytes);

        let tmp_name = format!("{}.tmp", uuid::Uuid::new_v4().simple());
        let mut tmp_file = tmp_held
            .create_new(OsStr::new(&tmp_name), true)
            .map_err(map_open_err)?;
        let mut tmp_guard = HeldTempGuard::new(&tmp_held, tmp_name.clone());

        let mut hasher = Sha256::new();
        let mut buf = [0u8; STREAM_CHUNK_BYTES];
        let mut written: u64 = 0;
        let mut since_disk_check: u64 = 0;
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
            since_disk_check = since_disk_check.saturating_add(n as u64);
            if since_disk_check >= FREE_SPACE_CHECK_INTERVAL_BYTES {
                self.check_free_space(n as u64)?;
                since_disk_check = 0;
            }
            tmp_file.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            written = next;
        }
        let sha256 = hex_encode(&hasher.finalize());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            tmp_file.set_permissions(fs::Permissions::from_mode(0o400))?;
        }
        sync_file_durable(&tmp_file)?;
        drop(tmp_file);

        let ab = &sha256[0..2];
        let cd = &sha256[2..4];
        let blob_name = format!("{sha256}.blob");
        let ab_held = ensure_held_child_dir(&sha_held, ab)?;
        let cd_held = ensure_held_child_dir(&ab_held, cd)?;

        let existing_len = match cd_held.entry(OsStr::new(&blob_name))? {
            Some(entry) if entry.kind == EntryKind::Link => {
                return Err(AppAssetError::SymlinkRefused);
            }
            Some(entry) if entry.kind != EntryKind::File => {
                return Err(AppAssetError::Invalid(
                    "asset destination is not a regular file",
                ));
            }
            Some(_) => {
                let mut existing = cd_held
                    .open_file(OsStr::new(&blob_name))
                    .map_err(map_open_err)?;
                let (size, actual) = sha256_reader(&mut existing)?;
                if size == written && actual == sha256 {
                    return Ok(AppAssetMeta {
                        sha256,
                        size_bytes: written,
                        deduplicated: true,
                    });
                }
                Some(size)
            }
            None => None,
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

        self.check_free_space(0)?;
        publish_held_temp(
            &self.root,
            &app_dir_name,
            &tmp_held,
            &cd_held,
            &tmp_name,
            ab,
            cd,
            &blob_name,
        )?;
        tmp_guard.disarm();
        cd_held.sync()?;
        ab_held.sync()?;
        sha_held.sync()?;

        Ok(AppAssetMeta {
            sha256,
            size_bytes: written,
            deduplicated: false,
        })
    }

    /// Opens an asset strictly scoped to `app_id`, returning `AppAssetError::NotFound` for unknown
    /// or cross-app hashes. Copies into a private immutable snapshot and verifies SHA-256 before
    /// exposing bytes so concurrent on-disk tampering cannot corrupt readers.
    pub fn open_asset_for_app(
        &self,
        app_id: &str,
        sha256: &str,
    ) -> Result<OpenedAppAsset, AppAssetError> {
        let app_dir_name = validate_app_id(app_id)?;
        validate_sha256(sha256)?;
        let _sweep = self
            .coord
            .sweep_gate
            .read()
            .unwrap_or_else(|p| p.into_inner());

        let root_held = self.open_root_held()?;
        let Some(app_held) = open_child_dir(&root_held, &app_dir_name)? else {
            return Err(AppAssetError::NotFound);
        };
        let mut blob_file = open_blob_under_app(&app_held, sha256)?;
        let tmp_held = ensure_held_child_dir(&app_held, "tmp")?;
        let mut snap = create_private_snapshot(&self.root, &app_dir_name, &tmp_held)?;

        let mut hasher = Sha256::new();
        let mut buf = [0u8; STREAM_CHUNK_BYTES];
        let mut size_bytes: u64 = 0;
        loop {
            let n = match blob_file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(AppAssetError::Io(e)),
            };
            snap.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            size_bytes = size_bytes.saturating_add(n as u64);
        }
        let actual = hex_encode(&hasher.finalize());
        if actual != sha256 {
            return Err(AppAssetError::Corrupt {
                expected: sha256.to_owned(),
                actual,
            });
        }
        snap.seek(SeekFrom::Start(0))?;
        Ok(OpenedAppAsset {
            file: snap,
            sha256: sha256.to_owned(),
            size_bytes,
        })
    }

    /// Opens a verified private file handle for an app-scoped blob.
    pub fn open_verified(&self, app_id: &str, sha256: &str) -> Result<File, AppAssetError> {
        self.open_asset_for_app(app_id, sha256)
            .map(OpenedAppAsset::into_file)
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

    /// Streams a verified blob to `sink` in 64 KiB chunks from a private immutable snapshot so no
    /// unverified or concurrently tampered bytes can ever reach `sink`.
    pub fn copy_verified<W: Write>(
        &self,
        app_id: &str,
        sha256: &str,
        mut sink: W,
    ) -> Result<u64, AppAssetError> {
        let mut asset = self.open_asset_for_app(app_id, sha256)?;
        let mut buf = [0u8; STREAM_CHUNK_BYTES];
        let mut copied: u64 = 0;
        loop {
            let n = match asset.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(AppAssetError::Io(e)),
            };
            sink.write_all(&buf[..n])?;
            copied = copied.saturating_add(n as u64);
        }
        Ok(copied)
    }

    /// Deletes one blob by SHA-256. Returns `Ok(true)` if removed, `Ok(false)` if absent.
    pub fn delete(&self, app_id: &str, sha256: &str) -> Result<bool, AppAssetError> {
        let app_dir_name = validate_app_id(app_id)?;
        validate_sha256(sha256)?;
        let _sweep = self
            .coord
            .sweep_gate
            .read()
            .unwrap_or_else(|p| p.into_inner());
        let lock = self.coord.app_lock(app_id);
        let _app_guard = lock.lock().unwrap_or_else(|p| p.into_inner());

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
        cd_held.sync()?;
        drop(cd_held);

        let sha_path = self.root.join(&app_dir_name).join("sha256");
        let _ = remove_empty_child(&ab_held, &sha_path.join(ab), cd);
        drop(ab_held);
        let _ = remove_empty_child(&sha_held, &sha_path, ab);
        Ok(true)
    }

    /// Removes every blob for `app_id` whose SHA-256 is not in `retained`, plus any stray temps.
    pub fn gc(
        &self,
        app_id: &str,
        retained: &BTreeSet<String>,
    ) -> Result<AppAssetGcReport, AppAssetError> {
        let app_dir_name = validate_app_id(app_id)?;
        let _sweep = self
            .coord
            .sweep_gate
            .read()
            .unwrap_or_else(|p| p.into_inner());
        let lock = self.coord.app_lock(app_id);
        let _app_guard = lock.lock().unwrap_or_else(|p| p.into_inner());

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
                    let size = cd_held
                        .open_file(OsStr::new(name))
                        .map_err(map_open_err)?
                        .metadata()?
                        .len();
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
                if touched_cd {
                    cd_held.sync()?;
                }
                drop(cd_held);
                if touched_cd {
                    let _ = remove_empty_child(&ab_held, &sha_path.join(ab), cd);
                }
            }
            drop(ab_held);
            let _ = remove_empty_child(&sha_held, &sha_path, ab);
        }

        Ok(report)
    }

    /// Removes all asset blobs and scratch files belonging to `app_id` using held directories
    /// (refusing symlinks at every level).
    pub fn remove_app(&self, app_id: &str) -> Result<(), AppAssetError> {
        let app_dir_name = validate_app_id(app_id)?;
        let _sweep = self
            .coord
            .sweep_gate
            .read()
            .unwrap_or_else(|p| p.into_inner());
        let lock = self.coord.app_lock(app_id);
        let _app_guard = lock.lock().unwrap_or_else(|p| p.into_inner());

        let root_held = self.open_root_held()?;
        let Some(app_held) = open_child_dir(&root_held, &app_dir_name)? else {
            return Ok(());
        };
        let app_path = self.root.join(&app_dir_name);
        clear_held_tree(&app_held, &app_path)?;
        drop(app_held);
        remove_empty_child(&root_held, &self.root, &app_dir_name)?;
        root_held.sync()?;
        Ok(())
    }

    /// Returns logical usage (blob count, total bytes, configured quota) for `app_id`.
    pub fn usage(&self, app_id: &str) -> Result<AppAssetUsage, AppAssetError> {
        let app_dir_name = validate_app_id(app_id)?;
        let _sweep = self
            .coord
            .sweep_gate
            .read()
            .unwrap_or_else(|p| p.into_inner());
        let root_held = self.open_root_held()?;
        let Some(app_held) = open_child_dir(&root_held, &app_dir_name)? else {
            return Ok(AppAssetUsage {
                blob_count: 0,
                total_bytes: 0,
                quota_bytes: self.limits.quota_bytes,
            });
        };
        let Some(sha_held) = open_child_dir(&app_held, "sha256")? else {
            return Ok(AppAssetUsage {
                blob_count: 0,
                total_bytes: 0,
                quota_bytes: self.limits.quota_bytes,
            });
        };
        let scan = scan_app_usage(&sha_held)?;
        Ok(AppAssetUsage {
            blob_count: scan.blob_count,
            total_bytes: scan.total_bytes,
            quota_bytes: self.limits.quota_bytes,
        })
    }

    /// Lists all stored blobs for `app_id`, sorted by SHA-256.
    pub fn list(&self, app_id: &str) -> Result<Vec<AppAssetMeta>, AppAssetError> {
        let app_dir_name = validate_app_id(app_id)?;
        let _sweep = self
            .coord
            .sweep_gate
            .read()
            .unwrap_or_else(|p| p.into_inner());
        let root_held = self.open_root_held()?;
        let Some(app_held) = open_child_dir(&root_held, &app_dir_name)? else {
            return Ok(Vec::new());
        };
        let Some(sha_held) = open_child_dir(&app_held, "sha256")? else {
            return Ok(Vec::new());
        };
        let mut items = Vec::new();
        visit_blobs(&sha_held, |sha, size| {
            items.push(AppAssetMeta {
                sha256: sha.to_owned(),
                size_bytes: size,
                deduplicated: false,
            });
        })?;
        items.sort_by(|a, b| a.sha256.cmp(&b.sha256));
        Ok(items)
    }

    /// Sweeps orphaned in-flight temp files across all apps while holding the exclusive sweep gate
    /// so no concurrent put on any handle sharing this root can be disrupted.
    pub fn sweep_tmp(&self) -> Result<usize, AppAssetError> {
        let _sweep = self
            .coord
            .sweep_gate
            .write()
            .unwrap_or_else(|p| p.into_inner());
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

    fn check_free_space(&self, needed_bytes: u64) -> Result<(), AppAssetError> {
        if self.limits.min_free_disk_bytes == 0 {
            return Ok(());
        }
        let required = self.limits.min_free_disk_bytes.saturating_add(needed_bytes);
        let probe = existing_ancestor(&self.root);
        match disk::available_bytes(&probe) {
            Some(free) if free >= required => Ok(()),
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
        let _sweep = self
            .coord
            .sweep_gate
            .read()
            .unwrap_or_else(|p| p.into_inner());
        let root_held = self.open_root_held()?;
        let Some(app_held) = open_child_dir(&root_held, &app_dir_name)? else {
            return Err(AppAssetError::NotFound);
        };
        open_blob_under_app(&app_held, sha256)
    }
}

struct UsageScan {
    blob_count: u64,
    total_bytes: u64,
    max_blob_bytes: u64,
}

fn scan_app_usage(sha_held: &HeldFolder) -> Result<UsageScan, AppAssetError> {
    let mut scan = UsageScan {
        blob_count: 0,
        total_bytes: 0,
        max_blob_bytes: 0,
    };
    visit_blobs(sha_held, |_sha, size| {
        scan.blob_count += 1;
        scan.total_bytes = scan.total_bytes.saturating_add(size);
        scan.max_blob_bytes = scan.max_blob_bytes.max(size);
    })?;
    Ok(scan)
}

fn visit_blobs(
    sha_held: &HeldFolder,
    mut on_blob: impl FnMut(&str, u64),
) -> Result<(), AppAssetError> {
    for ab_os in sha_held.names()? {
        let Some(ab) = ab_os.to_str() else {
            continue;
        };
        let Some(ab_held) = open_child_dir(sha_held, ab)? else {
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
                on_blob(sha, size);
            }
        }
    }
    Ok(())
}

fn open_blob_under_app(app_held: &HeldFolder, sha256: &str) -> Result<File, AppAssetError> {
    let Some(sha_held) = open_child_dir(app_held, "sha256")? else {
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

#[cfg(unix)]
fn create_private_snapshot(
    _root: &Path,
    _app_dir_name: &str,
    tmp_held: &HeldFolder,
) -> Result<File, AppAssetError> {
    let snap_name = format!(".snap-{}.tmp", uuid::Uuid::new_v4().simple());
    let file = tmp_held
        .create_new(OsStr::new(&snap_name), true)
        .map_err(map_open_err)?;
    tmp_held.remove(OsStr::new(&snap_name))?;
    Ok(file)
}

#[cfg(windows)]
fn create_private_snapshot(
    root: &Path,
    app_dir_name: &str,
    _tmp_held: &HeldFolder,
) -> Result<File, AppAssetError> {
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    let snap_name = format!(".snap-{}.tmp", uuid::Uuid::new_v4().simple());
    let path = root.join(app_dir_name).join("tmp").join(snap_name);
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    Ok(file)
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)] // -- keeps Unix/Windows publish signatures identical
fn publish_held_temp(
    _root: &Path,
    _app_dir_name: &str,
    tmp_held: &HeldFolder,
    cd_held: &HeldFolder,
    tmp_name: &str,
    _ab: &str,
    _cd: &str,
    blob_name: &str,
) -> Result<(), AppAssetError> {
    cd_held
        .take(tmp_held, OsStr::new(tmp_name), OsStr::new(blob_name))
        .map_err(map_open_err)
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)] // -- keeps Unix/Windows publish signatures identical
fn publish_held_temp(
    root: &Path,
    app_dir_name: &str,
    _tmp_held: &HeldFolder,
    _cd_held: &HeldFolder,
    tmp_name: &str,
    ab: &str,
    cd: &str,
    blob_name: &str,
) -> Result<(), AppAssetError> {
    // Caller holds pinned non-FILE_SHARE_DELETE handles on tmp and cd across the rename.
    let app_path = root.join(app_dir_name);
    let tmp_path = app_path.join("tmp").join(tmp_name);
    let final_path = app_path.join("sha256").join(ab).join(cd).join(blob_name);
    goat2_host_kit::durable_fs::rename_durable(&tmp_path, &final_path)?;
    Ok(())
}

fn clear_held_tree(dir_held: &HeldFolder, dir_path: &Path) -> Result<(), AppAssetError> {
    for name_os in dir_held.names()? {
        let Some(entry) = dir_held.entry(&name_os)? else {
            continue;
        };
        match entry.kind {
            EntryKind::Link => return Err(AppAssetError::SymlinkRefused),
            EntryKind::Folder => {
                let child = dir_held.child(&name_os).map_err(map_open_err)?;
                let child_path = dir_path.join(&name_os);
                clear_held_tree(&child, &child_path)?;
                drop(child);
                remove_empty_child_os(dir_held, dir_path, &name_os)?;
            }
            EntryKind::File | EntryKind::Other => match dir_held.remove(&name_os) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(AppAssetError::Io(e)),
            },
        }
    }
    Ok(())
}

fn remove_empty_child(
    parent_held: &HeldFolder,
    parent_path: &Path,
    name: &str,
) -> Result<(), AppAssetError> {
    remove_empty_child_os(parent_held, parent_path, OsStr::new(name))
}

#[cfg(unix)]
fn remove_empty_child_os(
    parent_held: &HeldFolder,
    _parent_path: &Path,
    name: &OsStr,
) -> Result<(), AppAssetError> {
    match parent_held.remove_empty(name) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(map_open_err(e)),
    }
}

#[cfg(windows)]
fn remove_empty_child_os(
    parent_held: &HeldFolder,
    parent_path: &Path,
    name: &OsStr,
) -> Result<(), AppAssetError> {
    match parent_held.entry(name)? {
        None => return Ok(()),
        Some(entry) if entry.kind == EntryKind::Link => return Err(AppAssetError::SymlinkRefused),
        Some(entry) if entry.kind != EntryKind::Folder => {
            return Err(AppAssetError::Invalid(
                "expected directory in app asset store",
            ));
        }
        Some(_) => {}
    }
    match fs::remove_dir(parent_path.join(name)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(AppAssetError::Io(e)),
    }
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

fn ensure_held_child_dir(parent: &HeldFolder, name: &str) -> Result<HeldFolder, AppAssetError> {
    if let Some(existing) = open_child_dir(parent, name)? {
        return Ok(existing);
    }
    match parent.make_child(OsStr::new(name)) {
        Ok(()) => {
            parent.sync()?;
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(map_open_err(e)),
    }
    open_child_dir(parent, name)?.ok_or(AppAssetError::NotFound)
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
