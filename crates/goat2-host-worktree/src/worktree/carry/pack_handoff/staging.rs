//! The destination side of the chunked transfer. Each handoff gets a staging folder named by its
//! id that holds the manifest and every chunk that passed its SHA-256 check. A restart resumes
//! from [`HandoffStaging::missing`]; [`HandoffStaging::abort`] removes the folder, a finished
//! transfer removes it too, and any folder older than [`HANDOFF_STAGING_TTL`] is removed on the
//! next open or sweep. Time comes from the caller, so the expiry is tested without waiting. The
//! caller serializes the operations on one handoff id (as for handoff receipts).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{
    HANDOFF_STAGING_TTL, HandoffError, HandoffManifest, HandoffRefusal, invalid, sha256_hex,
};

const META: &str = "staging.json";
const META_VERSION: u32 = 1;

/// The staging root inside a GOAT data folder.
pub fn staging_root(data_dir: &Path) -> PathBuf {
    data_dir.join("worktrees").join("handoff-staging")
}

/// One piece of a pack on its way: chunk `index` of handoff `handoff_id`, its bytes and the
/// SHA-256 the sender computed. Its encoding inside a Pen 2 frame belongs to the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffChunk {
    pub handoff_id: String,
    pub index: u32,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Meta {
    version: u32,
    created_at_ms: u64,
    manifest: HandoffManifest,
}

/// A whole pack whose size and SHA-256 match its manifest; only [`HandoffStaging::assemble`]
/// (and [`HandoffStaging::finish`]) makes one. A clone shares the bytes.
#[derive(Clone)]
pub struct VerifiedPack {
    manifest: HandoffManifest,
    bytes: std::sync::Arc<Vec<u8>>,
}

impl VerifiedPack {
    pub fn manifest(&self) -> &HandoffManifest {
        &self.manifest
    }

    pub(super) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(super) fn verify(&self) -> Result<(), HandoffError> {
        if self.bytes.len() as u64 != self.manifest.pack_bytes
            || sha256_hex(&self.bytes) != self.manifest.pack_sha256
        {
            return Err(HandoffError::new(
                HandoffRefusal::ChecksumMismatch,
                "The pack does not match its manifest.",
            ));
        }
        Ok(())
    }
}

pub struct HandoffStaging {
    dir: PathBuf,
    manifest: HandoffManifest,
    created_at: SystemTime,
}

fn io_failed(what: &str, error: io::Error) -> HandoffError {
    HandoffError::new(HandoffRefusal::Failed, format!("{what}: {error}"))
}

fn millis(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Older than the TTL, or recorded more than the TTL ahead of `now` (the clock stepped back).
fn expired(created_at: SystemTime, now: SystemTime) -> bool {
    match now.duration_since(created_at) {
        Ok(age) => age > HANDOFF_STAGING_TTL,
        Err(ahead) => ahead.duration() > HANDOFF_STAGING_TTL,
    }
}

fn private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Writes `bytes` to `path` through a durable 0600 temporary file, explicit fsync, atomic rename,
/// and parent directory sync.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    goat2_host_kit::durable_fs::write_file_atomic_with_mode(path, bytes, 0o600)
}

fn remove_dir(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn read_meta(dir: &Path) -> Option<Meta> {
    let meta: Meta = serde_json::from_slice(&fs::read(dir.join(META)).ok()?).ok()?;
    (meta.version == META_VERSION).then_some(meta)
}

/// Removes every staging folder under `root` older than [`HANDOFF_STAGING_TTL`] at `now` (by its
/// recorded start, or by its modification time when it has no readable record). Returns how many.
pub fn sweep_expired(root: &Path, now: SystemTime) -> io::Result<usize> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut removed = 0;
    for entry in entries {
        // A folder another open removed meanwhile is simply gone.
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let is_staging = name
            .to_str()
            .is_some_and(|n| uuid::Uuid::parse_str(n).is_ok_and(|id| id.to_string() == n));
        if !is_staging || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let dir = entry.path();
        let started = match read_meta(&dir) {
            Some(meta) => UNIX_EPOCH + Duration::from_millis(meta.created_at_ms),
            None => match entry.metadata().and_then(|m| m.modified()) {
                Ok(modified) => modified,
                Err(_) => continue,
            },
        };
        if expired(started, now) {
            remove_dir(&dir)?;
            removed += 1;
        }
    }
    Ok(removed)
}

impl HandoffStaging {
    /// Opens the staging folder for `manifest` under `root`, or resumes the one a previous
    /// attempt left with the same manifest. Expired folders are swept first; an id seen with a
    /// different manifest is refused. A pack over the cap is refused before anything is written.
    pub fn open(
        root: &Path,
        manifest: HandoffManifest,
        now: SystemTime,
    ) -> Result<Self, HandoffError> {
        manifest.validate()?;
        sweep_expired(root, now).map_err(|e| io_failed("Cannot sweep handoff staging", e))?;
        let dir = root.join(&manifest.handoff_id);
        if let Some(meta) = read_meta(&dir) {
            if meta.manifest != manifest {
                return Err(invalid(
                    "This handoff id was already used with a different manifest.",
                ));
            }
            return Ok(Self {
                dir,
                manifest,
                created_at: UNIX_EPOCH + Duration::from_millis(meta.created_at_ms),
            });
        }
        // A folder without a readable record is what a crash during creation leaves.
        remove_dir(&dir).map_err(|e| io_failed("Cannot clear handoff staging", e))?;
        private_dir(root)
            .and_then(|()| private_dir(&dir))
            .map_err(|e| io_failed("Cannot create handoff staging", e))?;
        let meta = Meta {
            version: META_VERSION,
            created_at_ms: millis(now),
            manifest: manifest.clone(),
        };
        let bytes = serde_json::to_vec(&meta)
            .map_err(|e| io_failed("Cannot record handoff staging", io::Error::other(e)))?;
        if let Err(e) = write_atomic(&dir.join(META), &bytes) {
            let _ = remove_dir(&dir);
            return Err(io_failed("Cannot record handoff staging", e));
        }
        Ok(Self {
            dir,
            manifest,
            created_at: UNIX_EPOCH + Duration::from_millis(meta.created_at_ms),
        })
    }

    pub fn manifest(&self) -> &HandoffManifest {
        &self.manifest
    }

    fn chunk_path(&self, index: usize) -> PathBuf {
        self.dir.join(format!("chunk-{index:05}"))
    }

    fn live(&self, now: SystemTime) -> Result<(), HandoffError> {
        if expired(self.created_at, now) {
            let _ = remove_dir(&self.dir);
            return Err(HandoffError::new(
                HandoffRefusal::StagingExpired,
                "The handoff took longer than 15 minutes; its staging was removed. Start it again.",
            ));
        }
        Ok(())
    }

    /// Stores chunk `chunk.index` if its size and SHA-256 match the manifest; a corrupt chunk is
    /// refused with [`HandoffRefusal::ChecksumMismatch`] and not stored, so it stays missing.
    pub fn accept(&mut self, chunk: &HandoffChunk, now: SystemTime) -> Result<(), HandoffError> {
        self.live(now)?;
        if chunk.handoff_id != self.manifest.handoff_id {
            return Err(invalid("The chunk belongs to another handoff."));
        }
        let index = chunk.index as usize;
        let Some(expected) = self.manifest.chunk_sha256.get(index) else {
            return Err(invalid(format!(
                "Chunk {index} is past the end of the pack."
            )));
        };
        if chunk.bytes.len() != self.manifest.chunk_len(index)
            || chunk.sha256 != *expected
            || sha256_hex(&chunk.bytes) != *expected
        {
            return Err(HandoffError::new(
                HandoffRefusal::ChecksumMismatch,
                format!("Chunk {index} does not match its SHA-256; send it again."),
            ));
        }
        write_atomic(&self.chunk_path(index), &chunk.bytes)
            .map_err(|e| io_failed("Cannot store a handoff chunk", e))
    }

    /// Indices still to send: absent, or stored with the wrong size.
    pub fn missing(&self) -> Vec<u32> {
        (0..self.manifest.chunk_count())
            .filter(|&i| {
                fs::metadata(self.chunk_path(i))
                    .map(|m| m.len() != self.manifest.chunk_len(i) as u64)
                    .unwrap_or(true)
            })
            .filter_map(|i| u32::try_from(i).ok())
            .collect()
    }

    /// Joins the chunks and checks each one and the whole pack again, **keeping** the staging
    /// folder on disk until the caller commits with [`Self::complete`] (so a failed or interrupted
    /// `restore_pack` can retry without losing staged chunks). A chunk that went bad on disk is
    /// dropped (it becomes missing again); a pack whose chunks all match but whose whole SHA-256
    /// does not is permanently inconsistent, so its staging is removed and the call fails.
    pub fn assemble(&self, now: SystemTime) -> Result<VerifiedPack, HandoffError> {
        #[cfg(test)]
        crate::worktree::blocking::step_probe::hit("pack chunks", &self.dir);
        self.live(now)?;
        let missing = self.missing();
        if !missing.is_empty() {
            return Err(invalid(format!(
                "{} chunks are still missing.",
                missing.len()
            )));
        }
        let mut bytes =
            Vec::with_capacity(self.manifest.chunk_len(0) * self.manifest.chunk_count());
        for (index, expected) in self.manifest.chunk_sha256.iter().enumerate() {
            let path = self.chunk_path(index);
            let chunk = fs::read(&path).map_err(|e| io_failed("Cannot read a handoff chunk", e))?;
            if chunk.len() != self.manifest.chunk_len(index) || sha256_hex(&chunk) != *expected {
                let _ = fs::remove_file(&path);
                return Err(HandoffError::new(
                    HandoffRefusal::ChecksumMismatch,
                    format!("Stored chunk {index} changed on disk; send it again."),
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        let pack = VerifiedPack {
            manifest: self.manifest.clone(),
            bytes: std::sync::Arc::new(bytes),
        };
        if let Err(err) = pack.verify() {
            // Every chunk matched its hash, yet the combined pack disagrees with the manifest:
            // permanently inconsistent, so clear staging.
            let _ = remove_dir(&self.dir);
            return Err(err);
        }
        Ok(pack)
    }

    /// Removes the staging folder after `restore_pack` has succeeded and no longer needs the chunks.
    pub fn complete(self) -> Result<(), HandoffError> {
        remove_dir(&self.dir).map_err(|e| io_failed("Cannot remove handoff staging", e))
    }

    /// Joins the chunks, checks each one and the whole pack again, and removes the folder.
    /// Restore flows that must remain retryable if `restore_pack` fails should call
    /// [`Self::assemble`] first and [`Self::complete`] only after restore succeeds.
    pub fn finish(self, now: SystemTime) -> Result<VerifiedPack, HandoffError> {
        let pack = self.assemble(now)?;
        let _ = remove_dir(&self.dir);
        Ok(pack)
    }

    /// Gives the transfer up and removes its staging folder.
    pub fn abort(self) -> Result<(), HandoffError> {
        remove_dir(&self.dir).map_err(|e| io_failed("Cannot remove handoff staging", e))
    }
}
