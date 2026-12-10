//! Fail-closed revocation lists, one file per scope (published, offline) so the two
//! hierarchies never share state.
//!
//! A list is created only together with a new store ([RevocationStore::open] with `fresh: true`,
//! which [super::published::PublishedSnapshotStore::open] and [RevocationStore::create_offline]
//! decide; nothing makes one implicitly). After that, a missing, unreadable or malformed
//! list answers [Code::RevocationUnavailable] for every check: a snapshot whose revocation cannot be
//! confirmed absent is not served. Every read and write holds an OS file lock on `<list>.lock`
//! (shared for checks, exclusive for changes), so two handles or two processes on one folder never
//! lose each other's revocations. Writes go through a uniquely named temp file, fsync and rename,
//! and a write never replaces a list it could not read.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use goat2_contracts::ArtifactSnapshotErrorCode as Code;
use serde::{Deserialize, Serialize};

use super::{SnapshotError, random_hex_128, refuse};

const FORMAT: &str = "goat2.artifact.revocations/1";

/// Which hierarchy a list belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevocationScope {
    Published,
    OfflineSnapshot,
}

impl RevocationScope {
    fn file_name(self) -> &'static str {
        match self {
            Self::Published => "published-revocations.json",
            Self::OfflineSnapshot => "offline-revocations.json",
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RevocationFile {
    format: String,
    /// Snapshot id -> revoked at (Unix ms).
    revoked: BTreeMap<String, u64>,
    /// Offline snapshots sealed in an older key epoch are revoked as a whole.
    #[serde(default)]
    min_key_epoch: u32,
}

/// Whether a snapshot may still be served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevocationStatus {
    Live,
    Revoked { at_ms: u64 },
}

/// One scope's revocation list on disk.
#[derive(Debug)]
pub struct RevocationStore {
    path: PathBuf,
}

/// Holds the list's file lock until dropped (closing the file releases it).
struct ListLock {
    _file: std::fs::File,
}

impl RevocationStore {
    /// The list of `scope` in `dir`. With `fresh` (the store that owns the list was just made)
    /// an empty list is created if none exists; otherwise nothing is created and a missing list
    /// fails every check.
    pub(crate) fn open(
        dir: &Path,
        scope: RevocationScope,
        fresh: bool,
    ) -> Result<Self, SnapshotError> {
        let store = Self {
            path: dir.join(scope.file_name()),
        };
        if fresh {
            let _lock = store.lock(true)?;
            if !store.path.exists() {
                store.write(&RevocationFile {
                    format: FORMAT.into(),
                    ..Default::default()
                })?;
            }
        }
        Ok(store)
    }

    /// Makes the offline-snapshot list of one device in a new folder `dir`, for the device key epoch
    /// `key_epoch`: envelopes sealed in an older epoch are refused from the start. Refuses
    /// (`already_exists`) when `dir` exists. This is the only way an offline list is made, so a
    /// lost list or folder is never replaced by an empty one behind the caller's back; making a
    /// new one after a loss is an explicit act that should come with a new key epoch (which retires
    /// every envelope sealed before it).
    pub fn create_offline(dir: &Path, key_epoch: u32) -> Result<Self, SnapshotError> {
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|_| refuse(Code::IoError, "the revocation folder could not be made"))?;
        }
        std::fs::create_dir(dir).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                refuse(
                    Code::AlreadyExists,
                    "an offline revocation list already exists here",
                )
            } else {
                refuse(Code::IoError, "the revocation folder could not be made")
            }
        })?;
        let store = Self::open(dir, RevocationScope::OfflineSnapshot, true)?;
        if key_epoch > 0 {
            store.retire_epochs_below(key_epoch)?;
        }
        Ok(store)
    }

    /// The offline-snapshot list made by [Self::create_offline] in `dir`. Creates nothing: a missing
    /// folder or list fails every check closed.
    pub fn open_offline(dir: &Path) -> Self {
        Self {
            path: dir.join(RevocationScope::OfflineSnapshot.file_name()),
        }
    }

    fn lock(&self, exclusive: bool) -> Result<ListLock, SnapshotError> {
        let unavailable = || {
            refuse(
                Code::RevocationUnavailable,
                "the revocation list cannot be locked",
            )
        };
        let dir = self.path.parent().ok_or_else(unavailable)?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(format!(
                "{}.lock",
                self.path.file_name().and_then(|n| n.to_str()).unwrap_or("revocations")
            )))
            .map_err(|_| unavailable())?;
        if exclusive {
            file.lock()
        } else {
            file.lock_shared()
        }
        .map_err(|_| unavailable())?;
        Ok(ListLock { _file: file })
    }

    fn read(&self) -> Result<RevocationFile, SnapshotError> {
        let unavailable = || {
            refuse(
                Code::RevocationUnavailable,
                "the revocation list cannot be read",
            )
        };
        let bytes = std::fs::read(&self.path).map_err(|_| unavailable())?;
        let file: RevocationFile = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        if file.format != FORMAT {
            return Err(unavailable());
        }
        Ok(file)
    }

    fn write(&self, file: &RevocationFile) -> Result<(), SnapshotError> {
        let io = |_| refuse(Code::IoError, "the revocation list could not be written");
        let bytes = serde_json::to_vec_pretty(file).map_err(|_| refuse(Code::IoError, "encode"))?;
        let dir = self
            .path
            .parent()
            .ok_or_else(|| refuse(Code::IoError, "no folder"))?;
        let tmp = self
            .path
            .with_extension(format!("json.{}.tmp", random_hex_128()?));
        let written = (|| {
            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)
                .map_err(io)?;
            out.write_all(&bytes).map_err(io)?;
            out.sync_all().map_err(io)?;
            std::fs::rename(&tmp, &self.path).map_err(io)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        written?;
        #[cfg(unix)]
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        #[cfg(not(unix))]
        let _ = dir;
        Ok(())
    }

    /// Revokes one snapshot for good. Refuses (and changes nothing) when the list cannot be read.
    pub fn revoke(&self, snapshot_id: &str, at_ms: u64) -> Result<(), SnapshotError> {
        let _lock = self.lock(true)?;
        let mut file = self.read()?;
        file.revoked.entry(snapshot_id.to_owned()).or_insert(at_ms);
        self.write(&file)
    }

    /// Revokes every offline snapshot sealed in an epoch below `epoch` (key rotation).
    pub fn retire_epochs_below(&self, epoch: u32) -> Result<(), SnapshotError> {
        let _lock = self.lock(true)?;
        let mut file = self.read()?;
        file.min_key_epoch = file.min_key_epoch.max(epoch);
        self.write(&file)
    }

    /// Whether `snapshot_id` (sealed in `key_epoch`, 0 for published snapshots) is still live.
    /// Fails closed: an unreadable list is an error, never `Live`.
    pub fn check(
        &self,
        snapshot_id: &str,
        key_epoch: u32,
    ) -> Result<RevocationStatus, SnapshotError> {
        let _lock = self.lock(false)?;
        let file = self.read()?;
        if let Some(at_ms) = file.revoked.get(snapshot_id) {
            return Ok(RevocationStatus::Revoked { at_ms: *at_ms });
        }
        if key_epoch < file.min_key_epoch {
            return Ok(RevocationStatus::Revoked { at_ms: 0 });
        }
        Ok(RevocationStatus::Live)
    }

    /// [Self::check] as a refusal: `Ok` only for a live snapshot.
    pub fn require_live(&self, snapshot_id: &str, key_epoch: u32) -> Result<(), SnapshotError> {
        match self.check(snapshot_id, key_epoch)? {
            RevocationStatus::Live => Ok(()),
            RevocationStatus::Revoked { .. } => {
                Err(refuse(Code::Revoked, "this snapshot was revoked"))
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}
