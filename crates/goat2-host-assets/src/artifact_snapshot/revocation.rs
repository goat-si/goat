//! Fail-closed revocation lists, one file per scope (published, offline) so the two
//! hierarchies never share state.
//!
//! The list is created when its snapshot store is first made ([RevocationStore::init]). After
//! that, a missing, unreadable or malformed list answers [ArtifactSnapshotErrorCode::RevocationUnavailable]
//! for every check: a snapshot whose revocation cannot be confirmed absent is not served. Writes
//! go through a temp file, fsync and rename, and a write never replaces a list it could not read.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_contracts::ArtifactSnapshotErrorCode as Code;
use serde::{Deserialize, Serialize};

use super::{SnapshotError, refuse};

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
    lock: Mutex<()>,
}

impl RevocationStore {
    /// The list of `scope` in `dir`. Does not touch the disk.
    pub fn at(dir: &Path, scope: RevocationScope) -> Self {
        Self {
            path: dir.join(scope.file_name()),
            lock: Mutex::new(()),
        }
    }

    /// Creates an empty list when none exists yet (the snapshot store is new). An existing list,
    /// readable or not, is left as it is.
    pub fn init(&self) -> Result<(), SnapshotError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        if self.path.exists() {
            return Ok(());
        }
        self.write(&RevocationFile {
            format: FORMAT.into(),
            ..Default::default()
        })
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
        std::fs::create_dir_all(dir).map_err(io)?;
        let tmp = self.path.with_extension("json.tmp");
        {
            let mut out = std::fs::File::create(&tmp).map_err(io)?;
            out.write_all(&bytes).map_err(io)?;
            out.sync_all().map_err(io)?;
        }
        std::fs::rename(&tmp, &self.path).map_err(io)?;
        #[cfg(unix)]
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    }

    /// Revokes one snapshot for good. Refuses (and changes nothing) when the list cannot be read.
    pub fn revoke(&self, snapshot_id: &str, at_ms: u64) -> Result<(), SnapshotError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut file = self.read()?;
        file.revoked.entry(snapshot_id.to_owned()).or_insert(at_ms);
        self.write(&file)
    }

    /// Revokes every offline snapshot sealed in an epoch below `epoch` (key rotation).
    pub fn retire_epochs_below(&self, epoch: u32) -> Result<(), SnapshotError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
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
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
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
