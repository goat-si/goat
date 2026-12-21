//! Manifest tracking, SHA-256 digesting, and atomic private file publishing for non-symlink
//! `AuthOverlay` entries.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_engine_api::private_fs;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::HomeLayoutError;
use super::overlay_ops::{OverlayOps, fs_error, is_hard_link_fallback_error};

/// Tracks GOAT-managed non-symlink file entries (hard links and atomic copies) inside the shadow
/// home so updates from `shared` refresh safely without clobbering pre-existing or locally edited
/// files. Stores entry names and SHA-256 digests only (never filesystem paths).
pub const OVERLAY_MANIFEST_NAME: &str = ".goat-overlay-manifest.json";

pub(super) const OVERLAY_TEMP_PREFIX: &str = ".goat-overlay.tmp-";
const MANIFEST_VERSION: u32 = 1;
const COPY_BUF_BYTES: usize = 16 * 1024;
const TEMP_RETRIES: usize = 16;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct OverlayManifest {
    pub(super) version: u32,
    #[serde(default)]
    pub(super) entries: BTreeMap<String, ManagedEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct ManagedEntry {
    pub(super) kind: ManagedKind,
    pub(super) sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) filename: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum ManagedKind {
    HardLink,
    Copy,
    Detached,
}

/// Deletes an unpublished temporary file on drop unless disarmed after atomic rename.
pub(super) struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    pub(super) fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    pub(super) fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(super) fn manifest_key(name: &str, case_insensitive: bool) -> String {
    if case_insensitive {
        name.to_ascii_lowercase()
    } else {
        name.to_string()
    }
}

pub(super) fn entry_filename<'a>(key: &'a str, entry: &'a ManagedEntry) -> &'a str {
    entry.filename.as_deref().unwrap_or(key)
}

pub(super) fn unique_temp_path(effective: &Path) -> PathBuf {
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    effective.join(format!("{OVERLAY_TEMP_PREFIX}{}-{seq}", std::process::id()))
}

/// Attempts to create a sibling hard link to `target` with `AlreadyExists` retry, then atomically
/// renames it onto `link`. Returns `Ok(None)` when hard links are unavailable and the caller
/// should fall back to atomic private copy.
pub(super) fn try_atomic_hard_link(
    effective: &Path,
    target: &Path,
    link: &Path,
    ops: &dyn OverlayOps,
) -> Result<Option<String>, HomeLayoutError> {
    for _ in 0..TEMP_RETRIES {
        let tmp = unique_temp_path(effective);
        match ops.create_hard_link(target, &tmp) {
            Ok(()) => {
                let mut guard = TempFileGuard::new(tmp.clone());
                let sha256 = sha256_file(&tmp).map_err(fs_error("readFile", &tmp, Some(target)))?;
                std::fs::rename(&tmp, link).map_err(fs_error("rename", link, Some(target)))?;
                guard.disarm();
                return Ok(Some(sha256));
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) if is_hard_link_fallback_error(&err) => return Ok(None),
            Err(err) => return Err(fs_error("hardLink", link, Some(target))(err)),
        }
    }
    Err(HomeLayoutError::FileSystem {
        operation: "hardLink",
        path: link.to_path_buf(),
        target: Some(target.to_path_buf()),
        source: io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate temporary hard link",
        ),
    })
}

pub(super) fn atomic_private_copy(
    effective: &Path,
    target: &Path,
    dest: &Path,
) -> Result<String, HomeLayoutError> {
    let mut src = File::open(target).map_err(fs_error("readFile", target, None))?;
    let (tmp_path, tmp_file) = create_unique_private_temp(effective, dest, Some(target))?;
    // Declare guard before scoping `tmp_file` so `tmp_file` is always closed before `remove_file`.
    let mut guard = TempFileGuard::new(tmp_path.clone());
    let digest = {
        let mut tmp_file = tmp_file;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; COPY_BUF_BYTES];
        loop {
            let n = src
                .read(&mut buf)
                .map_err(fs_error("readFile", target, None))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            tmp_file
                .write_all(&buf[..n])
                .map_err(fs_error("writeFile", dest, Some(target)))?;
        }
        tmp_file
            .sync_all()
            .map_err(fs_error("syncFile", dest, Some(target)))?;
        hex_encode(&hasher.finalize())
    };
    std::fs::rename(&tmp_path, dest).map_err(fs_error("rename", dest, Some(target)))?;
    guard.disarm();
    Ok(digest)
}

fn create_unique_private_temp(
    effective: &Path,
    dest: &Path,
    target: Option<&Path>,
) -> Result<(PathBuf, File), HomeLayoutError> {
    for _ in 0..TEMP_RETRIES {
        let candidate = unique_temp_path(effective);
        match private_fs::create_private_file(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(fs_error("writeFile", dest, target)(err)),
        }
    }
    Err(HomeLayoutError::FileSystem {
        operation: "writeFile",
        path: dest.to_path_buf(),
        target: target.map(Path::to_path_buf),
        source: io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate temporary file",
        ),
    })
}

pub(super) fn load_manifest(
    effective: &Path,
    case_insensitive: bool,
) -> Result<(OverlayManifest, bool), HomeLayoutError> {
    let path = effective.join(OVERLAY_MANIFEST_NAME);
    let meta = match std::fs::symlink_metadata(&path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok((
                OverlayManifest {
                    version: MANIFEST_VERSION,
                    entries: BTreeMap::new(),
                },
                false,
            ));
        }
        Err(err) => return Err(fs_error("readManifest", &path, None)(err)),
        Ok(meta) => meta,
    };
    if private_fs::is_link_or_reparse_point(&meta) || !meta.is_file() {
        return Err(HomeLayoutError::FileSystem {
            operation: "readManifest",
            path,
            target: None,
            source: io::Error::new(
                io::ErrorKind::PermissionDenied,
                "overlay manifest must be a regular file",
            ),
        });
    }
    let text = std::fs::read_to_string(&path).map_err(fs_error("readManifest", &path, None))?;
    match serde_json::from_str::<OverlayManifest>(&text) {
        Ok(parsed) if parsed.version == MANIFEST_VERSION => {
            let mut entries = BTreeMap::new();
            for (raw_key, mut entry) in parsed.entries {
                if entry.filename.is_none() {
                    entry.filename = Some(raw_key.clone());
                }
                let key = manifest_key(&raw_key, case_insensitive);
                entries.insert(key, entry);
            }
            Ok((
                OverlayManifest {
                    version: MANIFEST_VERSION,
                    entries,
                },
                true,
            ))
        }
        // Fail closed on corrupt/unknown manifest: treat entries as unmanaged so existing files
        // are never silently overwritten.
        Ok(_) | Err(_) => Ok((
            OverlayManifest {
                version: MANIFEST_VERSION,
                entries: BTreeMap::new(),
            },
            true,
        )),
    }
}

pub(super) fn save_or_remove_manifest(
    effective: &Path,
    manifest: &OverlayManifest,
) -> Result<(), HomeLayoutError> {
    let path = effective.join(OVERLAY_MANIFEST_NAME);
    if manifest.entries.is_empty() {
        match std::fs::symlink_metadata(&path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(fs_error("remove", &path, None)(err)),
            Ok(meta) if private_fs::is_link_or_reparse_point(&meta) || !meta.is_file() => {
                return Err(HomeLayoutError::FileSystem {
                    operation: "writeManifest",
                    path,
                    target: None,
                    source: io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "overlay manifest must be a regular file",
                    ),
                });
            }
            Ok(_) => {
                std::fs::remove_file(&path).map_err(fs_error("remove", &path, None))?;
                return Ok(());
            }
        }
    }
    let body = serde_json::to_vec(&OverlayManifest {
        version: MANIFEST_VERSION,
        entries: manifest.entries.clone(),
    })
    .map_err(|err| fs_error("writeManifest", &path, None)(io::Error::other(err)))?;
    let (tmp_path, tmp_file) = create_unique_private_temp(effective, &path, None)?;
    // Declare guard before scoping `tmp_file` so the handle is closed before `remove_file`.
    let mut guard = TempFileGuard::new(tmp_path.clone());
    {
        let mut tmp_file = tmp_file;
        tmp_file
            .write_all(&body)
            .and_then(|()| tmp_file.sync_all())
            .map_err(fs_error("writeManifest", &path, None))?;
    }
    std::fs::rename(&tmp_path, &path).map_err(fs_error("writeManifest", &path, None))?;
    guard.disarm();
    Ok(())
}

pub(super) fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; COPY_BUF_BYTES];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}
