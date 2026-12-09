//! Destination checks and the in-host claims that keep two clones out of one folder.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use goat2_contracts::ProjectCloneFailureReason;

use super::{CloneError, ClonePathPolicy};

/// v1 normalizeDestinationPath (SourceControlRepositoryService.ts:246-258): trimmed, `~` expanded,
/// made absolute.
pub(super) fn normalize_destination(raw: &str, home: Option<&Path>) -> Result<PathBuf, CloneError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CloneError::new("Choose a destination path before cloning."));
    }
    let expanded = match home {
        Some(home) if trimmed == "~" => home.to_path_buf(),
        Some(home) if trimmed.starts_with("~/") => home.join(&trimmed[2..]),
        _ => PathBuf::from(trimmed),
    };
    std::path::absolute(&expanded).map_err(|e| CloneError::new(e.to_string()))
}

/// v1 prepareDestination (SourceControlRepositoryService.ts:260-298), read-only part: an existing destination must
/// be an empty folder. `true` when the destination already exists.
pub fn check_destination(destination: &Path) -> Result<bool, CloneError> {
    match std::fs::read_dir(destination) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(
                    CloneError::new("Destination path already exists and is not empty.")
                        .with_reason(ProjectCloneFailureReason::DestinationNotEmpty),
                );
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            destination
                .parent()
                .ok_or_else(|| CloneError::new("Choose a destination path before cloning."))?;
            Ok(false)
        }
        Err(_) => Err(
            CloneError::new("Destination path already exists and is not a directory.")
                .with_reason(ProjectCloneFailureReason::DestinationNotDirectory),
        ),
    }
}

/// A destination's folder identity (device and inode) once its clone runs.
pub type FolderId = (u64, u64);

/// One held destination.
pub(super) struct ClaimEntry {
    /// The destination as admitted; its key is recomputed from the disk at every check ([claim_key_of]).
    pub(super) path: PathBuf,
    /// Set when execution has made or confirmed the folder: the folder git works in, whatever it is called later. A
    /// rename above it (say, the parent renamed and replaced by a symlink) changes its path, never this.
    pub(super) running: Option<FolderId>,
}

/// Destinations admitted clones hold in this host, by claim id, so two keys never clone into one folder at once.
/// Two claims conflict when their keys match as the disk is now, or when a new destination is the very folder a
/// running clone works in.
static CLAIMED: LazyLock<std::sync::Mutex<std::collections::HashMap<u64, ClaimEntry>>> =
    LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
pub(super) static NEXT_PERMIT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) fn claimed() -> std::sync::MutexGuard<'static, std::collections::HashMap<u64, ClaimEntry>>
{
    CLAIMED.lock().unwrap_or_else(|p| p.into_inner())
}

/// The folder identity of an existing directory (symlinks followed); `None` when it does not exist or off Unix.
fn folder_id(path: &Path) -> Option<FolderId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Whether another held claim addresses the same folder as `destination`, judged by the disk as it is now and by
/// the folders running clones work in.
pub(super) fn conflicts(
    claims: &std::collections::HashMap<u64, ClaimEntry>,
    own: Option<u64>,
    destination: &Path,
) -> bool {
    let key = claim_key_of(destination);
    let folder = folder_id(destination);
    claims.iter().any(|(id, other)| {
        Some(*id) != own
            && (claim_key_of(&other.path) == key || (folder.is_some() && other.running == folder))
    })
}

pub(super) fn in_progress(destination: &Path) -> CloneError {
    CloneError::new(format!(
        "Another clone into {} is in progress.",
        destination.display()
    ))
    .with_reason(ProjectCloneFailureReason::CloneInProgress)
}

/// A held claim; dropping it frees the destination.
pub struct Claim(pub(super) u64);

impl Drop for Claim {
    fn drop(&mut self) {
        claimed().remove(&self.0);
    }
}

/// An admitted clone: checked, nothing written yet, and its destination held exclusively in this host until the
/// permit is dropped, or until its execution has ended and git's process group is gone. Admission has no side effect
/// beyond that in-memory claim.
pub struct ClonePermit {
    pub(super) destination: PathBuf,
    pub(super) claim: std::sync::Arc<Claim>,
    pub(super) remote_url: String,
    pub(super) https_fallback: Option<String>,
    pub(super) policy: Option<ClonePathPolicy>,
}

/// Only the destination: the URLs may carry credentials.
impl std::fmt::Debug for ClonePermit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClonePermit")
            .field("destination", &self.destination)
            .finish_non_exhaustive()
    }
}

/// The claim key of a destination: the real path of its nearest existing ancestor (symlinks resolved) plus the rest
/// as written, so two spellings of one folder claim the same key. On macOS and Windows, whose volumes are usually
/// case-insensitive, the key is lowercased; a wrong match there only refuses an admission (no effect).
fn claim_key_of(destination: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = destination;
    let base = loop {
        if let Ok(real) = std::fs::canonicalize(at) {
            break real;
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                at = parent;
            }
            _ => break at.to_path_buf(),
        }
    };
    let mut key = base;
    for part in rest.iter().rev() {
        key.push(part);
    }
    if cfg!(any(target_os = "macos", windows)) {
        PathBuf::from(key.to_string_lossy().to_lowercase())
    } else {
        key
    }
}

impl ClonePermit {
    /// The absolute destination this permit holds.
    pub fn destination(&self) -> &Path {
        &self.destination
    }
}
