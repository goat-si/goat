//! Crash-safe atomic file-backed persistence for [`super::ComposerOutboxHandle`].
//!
//! Design properties:
//! - Zero open file descriptors at rest (100% iOS `0xdead10cc` safe without SQLite pool quiescing).
//! - Same-directory temp file (`0600` on Unix) -> `write_all` -> `sync_all` -> atomic `rename`
//!   -> best-effort parent directory `sync_all`, cleaning up temp files on any failure.
//! - Refuses symlinks, directories, non-normal filenames, and oversized payloads (> 16 MiB).

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_client_core::outbox_delivery::OutboxPersistentSnapshot;

use crate::composer_outbox_ffi::outbox_types::FfiOutboxError;

/// Sibling filename stored next to `conversations.sqlite` by `NativeClientHandle`.
pub const COMPOSER_OUTBOX_STORE_FILENAME: &str = "composer-outbox.json";

/// Upper bound on persisted outbox JSON size to protect mobile memory from corrupted files.
pub const MAX_PERSISTED_OUTBOX_BYTES: u64 = 16 * 1024 * 1024;

static NEXT_TEMP_NONCE: AtomicU64 = AtomicU64::new(1);

/// Classification of snapshot load errors so startup callers can quarantine corrupt files while
/// still failing closed on structural/security violations (symlinks, directories, I/O errors).
#[derive(Debug)]
pub(crate) enum OutboxLoadError {
    Corrupt(String),
    Fatal(FfiOutboxError),
}

impl OutboxLoadError {
    pub(crate) fn into_ffi(self) -> FfiOutboxError {
        match self {
            Self::Corrupt(reason) => FfiOutboxError::Persistence { reason },
            Self::Fatal(err) => err,
        }
    }
}

/// Atomic file store backing [`super::ComposerOutboxHandle`] across process restarts.
#[derive(Debug, Clone)]
pub(crate) struct OutboxFileStore {
    path: PathBuf,
}

impl OutboxFileStore {
    pub(crate) fn new(store_path: &str) -> Result<Self, FfiOutboxError> {
        let path = validate_store_path(store_path)?;
        Ok(Self { path })
    }

    pub(crate) fn from_conversations_path(
        conversations_path: &str,
    ) -> Result<Self, FfiOutboxError> {
        let path = outbox_store_path_from_conversations_path(conversations_path)?;
        Ok(Self { path })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Load an existing snapshot if present, or return `Ok(None)` when the file does not yet exist.
    pub(crate) fn load_snapshot(
        &self,
    ) -> Result<Option<OutboxPersistentSnapshot>, OutboxLoadError> {
        let meta = match fs::symlink_metadata(&self.path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(OutboxLoadError::Fatal(FfiOutboxError::Persistence {
                    reason: format!("failed to inspect outbox store metadata: {err}"),
                }));
            }
        };

        if meta.file_type().is_symlink() {
            return Err(OutboxLoadError::Fatal(FfiOutboxError::Persistence {
                reason: "outbox store path must not be a symlink".into(),
            }));
        }
        if !meta.is_file() {
            return Err(OutboxLoadError::Fatal(FfiOutboxError::Persistence {
                reason: "outbox store path must be a regular file".into(),
            }));
        }
        if meta.len() > MAX_PERSISTED_OUTBOX_BYTES {
            return Err(OutboxLoadError::Corrupt(format!(
                "outbox store exceeds maximum size of {MAX_PERSISTED_OUTBOX_BYTES} bytes"
            )));
        }

        let file = File::open(&self.path).map_err(|err| {
            OutboxLoadError::Fatal(FfiOutboxError::Persistence {
                reason: format!("failed to open outbox store: {err}"),
            })
        })?;
        let opened_meta = file.metadata().map_err(|err| {
            OutboxLoadError::Fatal(FfiOutboxError::Persistence {
                reason: format!("failed to fstat opened outbox store: {err}"),
            })
        })?;
        if !opened_meta.is_file() || !same_regular_inode(&meta, &opened_meta) {
            return Err(OutboxLoadError::Fatal(FfiOutboxError::Persistence {
                reason: "outbox store path changed or is not a regular file during open".into(),
            }));
        }

        let mut bytes = Vec::with_capacity(opened_meta.len().min(64 * 1024) as usize);
        file.take(MAX_PERSISTED_OUTBOX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|err| {
                OutboxLoadError::Fatal(FfiOutboxError::Persistence {
                    reason: format!("failed to read outbox store: {err}"),
                })
            })?;
        if bytes.len() as u64 > MAX_PERSISTED_OUTBOX_BYTES {
            return Err(OutboxLoadError::Corrupt(format!(
                "outbox store exceeds maximum size of {MAX_PERSISTED_OUTBOX_BYTES} bytes"
            )));
        }

        let snapshot: OutboxPersistentSnapshot = serde_json::from_slice(&bytes).map_err(|err| {
            OutboxLoadError::Corrupt(format!("failed to decode persisted outbox snapshot: {err}"))
        })?;
        Ok(Some(snapshot))
    }

    /// Best-effort quarantine of a corrupt or unsupported-schema regular file to `<name>.corrupt`
    /// so `NativeClientHandle::new` recovers cleanly while preserving forensic evidence.
    pub(crate) fn quarantine_corrupt(&self) {
        let Ok(meta) = fs::symlink_metadata(&self.path) else {
            return;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return;
        }
        let Some(file_name) = self.path.file_name().and_then(|n| n.to_str()) else {
            return;
        };
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let quarantine_path = parent.join(format!("{file_name}.corrupt"));
        if fs::rename(&self.path, &quarantine_path).is_ok() {
            sync_parent_dir(parent);
        }
    }

    /// Atomically persist `snapshot` using a same-directory temp file, `sync_all()`, and `rename`.
    pub(crate) fn save_snapshot(
        &self,
        snapshot: &OutboxPersistentSnapshot,
    ) -> Result<(), FfiOutboxError> {
        let payload = serde_json::to_vec(snapshot).map_err(|err| FfiOutboxError::Persistence {
            reason: format!("failed to serialize outbox snapshot: {err}"),
        })?;
        if payload.len() as u64 > MAX_PERSISTED_OUTBOX_BYTES {
            return Err(FfiOutboxError::Persistence {
                reason: format!(
                    "serialized outbox snapshot exceeds maximum size of {MAX_PERSISTED_OUTBOX_BYTES} bytes"
                ),
            });
        }

        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|err| FfiOutboxError::Persistence {
            reason: format!("failed to create outbox store directory: {err}"),
        })?;

        match fs::symlink_metadata(&self.path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(FfiOutboxError::Persistence {
                        reason: "outbox store path must not be a symlink".into(),
                    });
                }
                if !meta.is_file() {
                    return Err(FfiOutboxError::Persistence {
                        reason: "outbox store path must be a regular file".into(),
                    });
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                return Err(FfiOutboxError::Persistence {
                    reason: format!("failed to inspect outbox store path: {err}"),
                });
            }
        }

        let pid = std::process::id();
        let mut tmp_path = None;
        let mut tmp_file = None;
        for _ in 0..16 {
            let nonce = NEXT_TEMP_NONCE.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(".composer-outbox.{pid}.{nonce}.tmp"));
            match open_private_new_file(&candidate) {
                Ok(file) => {
                    tmp_path = Some(candidate);
                    tmp_file = Some(file);
                    break;
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(FfiOutboxError::Persistence {
                        reason: format!("failed to create temporary outbox store file: {err}"),
                    });
                }
            }
        }
        let (Some(tmp_path), Some(mut file)) = (tmp_path, tmp_file) else {
            return Err(FfiOutboxError::Persistence {
                reason: "failed to allocate unique temporary outbox store file".into(),
            });
        };

        let write_result = (|| -> std::io::Result<()> {
            file.write_all(&payload)?;
            file.sync_all()?;
            Ok(())
        })();
        drop(file);
        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(FfiOutboxError::Persistence {
                reason: format!("failed to write temporary outbox store file: {err}"),
            });
        }

        if let Err(err) = fs::rename(&tmp_path, &self.path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(FfiOutboxError::Persistence {
                reason: format!("failed to atomically replace outbox store file: {err}"),
            });
        }

        sync_parent_dir(parent);
        Ok(())
    }
}

pub(crate) fn validate_store_path(raw: &str) -> Result<PathBuf, FfiOutboxError> {
    if raw.trim().is_empty() || raw.contains('\0') {
        return Err(FfiOutboxError::InvalidInput {
            field: "store_path".into(),
            reason: "store_path must not be empty or contain NUL bytes".into(),
        });
    }
    if raw == "."
        || raw.ends_with('/')
        || raw.ends_with('\\')
        || raw.ends_with("/.")
        || raw.ends_with("\\.")
    {
        return Err(FfiOutboxError::InvalidInput {
            field: "store_path".into(),
            reason: "store_path must name a file, not a directory".into(),
        });
    }
    let path = PathBuf::from(raw);
    let Some(Component::Normal(file_os)) = path.components().next_back() else {
        return Err(FfiOutboxError::InvalidInput {
            field: "store_path".into(),
            reason: "store_path must end in a normal filename".into(),
        });
    };
    let Some(file_name) = file_os.to_str() else {
        return Err(FfiOutboxError::InvalidInput {
            field: "store_path".into(),
            reason: "store_path filename must be valid UTF-8".into(),
        });
    };
    if file_name.is_empty() {
        return Err(FfiOutboxError::InvalidInput {
            field: "store_path".into(),
            reason: "store_path filename cannot be empty".into(),
        });
    }
    Ok(path)
}

/// Derive sibling `composer-outbox.json` beside `conversations_path` (matching `SiblingStoreLayout`).
pub(crate) fn outbox_store_path_from_conversations_path(
    conversations_path: &str,
) -> Result<PathBuf, FfiOutboxError> {
    let validated =
        validate_store_path(conversations_path).map_err(|_| FfiOutboxError::InvalidInput {
            field: "conversations_db_path".into(),
            reason: "conversations_db_path must name a file, not a directory".into(),
        })?;
    let file_name = validated
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or_default();
    if file_name.eq_ignore_ascii_case(COMPOSER_OUTBOX_STORE_FILENAME) {
        return Err(FfiOutboxError::InvalidInput {
            field: "conversations_db_path".into(),
            reason: format!(
                "conversations_db_path must not alias {COMPOSER_OUTBOX_STORE_FILENAME}"
            ),
        });
    }
    let sibling = match validated.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            parent.join(COMPOSER_OUTBOX_STORE_FILENAME)
        }
        _ => PathBuf::from(COMPOSER_OUTBOX_STORE_FILENAME),
    };
    Ok(sibling)
}

fn open_private_new_file(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

#[cfg(unix)]
fn same_regular_inode(lstat_meta: &fs::Metadata, fstat_meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    lstat_meta.dev() == fstat_meta.dev() && lstat_meta.ino() == fstat_meta.ino()
}

#[cfg(not(unix))]
fn same_regular_inode(_lstat_meta: &fs::Metadata, _fstat_meta: &fs::Metadata) -> bool {
    true
}

#[cfg(unix)]
fn sync_parent_dir(parent: &Path) {
    if let Ok(dir) = File::open(parent) {
        let _ = dir.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_parent_dir(_parent: &Path) {}
