//! Save-path validation and symlink-safe atomic file writing for generated media outputs.
//!
//! Security invariants:
//! - Validated BEFORE invoking paid vendor APIs.
//! - Relative paths must contain only plain segments (no `.`, `..`, NUL, control chars,
//!   Windows reserved device names, `.git`, or secret file names).
//! - Absolute paths are allowed ONLY when `allow_absolute == true` (`RuntimeMode::FullAccess`
//!   and never from paired phone callers), and are always refused inside `data_dir`, `.git`,
//!   or known credential directories.
//! - Writes atomically via a sibling temp file + rename, refusing symlink parent dirs and
//!   symlink targets. Directory `sync_all` is guarded by `#[cfg(unix)]` (`windows-readonly-sync`).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use goat2_contracts::RuntimeMode;
use goat2_host_kit::data_folders::{Access, FolderRefusal};
use goat2_host_kit::fenced_files::{FenceRule, FencedCaller};
use sha2::{Digest, Sha256};

use crate::error::MediaGenError;

const FORBIDDEN_SEGMENTS: &[&str] = &[
    ".git",
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
    "host.json",
    "managed-secrets.json",
];

/// Policy governing whether and where an `output_path` may be written.
#[derive(Debug, Clone)]
pub struct SavePathPolicy {
    pub workspace_root: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub runtime_mode: RuntimeMode,
    /// Plan-mode threads may never write to workspace or host disk paths.
    pub is_plan_mode: bool,
    /// Paired phones may never write arbitrary host paths.
    pub is_phone_caller: bool,
    /// The caller, when it is an agent behind the Vault fence.
    pub fenced: Option<FencedCaller>,
}

impl SavePathPolicy {
    pub fn allow_absolute(&self) -> bool {
        !self.is_phone_caller && !self.is_plan_mode && self.runtime_mode == RuntimeMode::FullAccess
    }
}

/// Returns true if a path segment looks like a secret/credential file or forbidden directory.
pub fn is_forbidden_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    if FORBIDDEN_SEGMENTS.iter().any(|s| *s == lower) {
        return true;
    }
    if lower == ".env" || lower.starts_with(".env.") {
        return true;
    }
    if matches!(
        lower.as_str(),
        "id_rsa" | "id_ed25519" | "id_ecdsa" | "credentials" | "credentials.json" | "auth.json"
    ) {
        return true;
    }
    goat2_thread_store::is_windows_reserved_device_name(segment)
}

/// Validate and resolve a caller-requested `output_path` before executing any paid generation.
pub fn validate_output_path(
    raw_path: &str,
    policy: &SavePathPolicy,
) -> Result<PathBuf, MediaGenError> {
    if policy.is_phone_caller {
        return Err(MediaGenError::PathDenied(
            "Saving to host paths is not permitted from paired mobile devices.".into(),
        ));
    }
    if policy.is_plan_mode {
        return Err(MediaGenError::PathDenied(
            "Saving to disk paths is not permitted while the thread is in Plan mode.".into(),
        ));
    }
    let trimmed = raw_path.trim();
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed.chars().any(char::is_control)
        || trimmed.len() > 1024
    {
        return Err(MediaGenError::PathDenied("Invalid output_path.".into()));
    }
    let path = Path::new(trimmed);
    let resolved = if path.is_absolute() {
        if !policy.allow_absolute() {
            return Err(MediaGenError::PathDenied(
                "Absolute output_path requires full-access runtime mode.".into(),
            ));
        }
        validate_components(path, true)?;
        path.to_path_buf()
    } else {
        validate_components(path, false)?;
        let root = policy.workspace_root.as_ref().ok_or_else(|| {
            MediaGenError::PathDenied(
                "Relative output_path requires an active workspace directory.".into(),
            )
        })?;
        root.join(path)
    };

    if let Some(caller) = &policy.fenced {
        // Before the other checks, because those can tell whether a name in a hidden folder exists.
        let files = caller.files();
        let files = files.map_err(|rule| MediaGenError::PathDenied(rule.to_string()))?;
        files.check_writable(&resolved).map_err(|refusal| {
            fence_error(
                &refusal,
                &format!("output_path cannot be written: {refusal}"),
            )
        })?;
    }

    if let Some(data_dir) = &policy.data_dir {
        let canon_data = fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.clone());
        let check_target = canonical_ancestor(&resolved);
        if check_target.starts_with(&canon_data) || resolved.starts_with(data_dir) {
            return Err(MediaGenError::PathDenied(
                "output_path may not write inside GOAT's data directory.".into(),
            ));
        }
    }

    reject_symlinks_on_path(&resolved, policy.workspace_root.as_deref())?;
    Ok(resolved)
}

/// What a refusal of the Vault fence's guard is here.
pub(crate) fn fence_error(refusal: &FolderRefusal, ordinary: &str) -> MediaGenError {
    MediaGenError::PathDenied(match FenceRule::of(refusal) {
        Some(rule) => rule.to_string(),
        None => ordinary.to_owned(),
    })
}

/// [write_output_atomic] for any caller. For an agent behind the Vault fence the fence's guard opens the file, once, and
/// looks again at where it lies before it gets its name.
pub fn write_output(
    dest: &Path,
    bytes: &[u8],
    workspace_root: Option<&Path>,
    fenced: Option<&FencedCaller>,
) -> Result<(u64, String), MediaGenError> {
    let Some(caller) = fenced else {
        return write_output_atomic(dest, bytes, workspace_root);
    };
    let files = (caller.files()).map_err(|rule| MediaGenError::PathDenied(rule.to_string()))?;
    let refused = |refusal: FolderRefusal| match refusal {
        FolderRefusal::Io(err) => {
            MediaGenError::Storage(format!("Failed to write output file: {err}"))
        }
        refusal => fence_error(
            &refusal,
            &format!("output_path cannot be written: {refusal}"),
        ),
    };
    let mut file = files.open(dest, Access::Replace).map_err(refused)?;
    (file.file().write_all(bytes)).map_err(|err| refused(err.into()))?;
    match file.commit() {
        // The file is in place.
        Err(FolderRefusal::NotConfirmed(err)) => {
            tracing::warn!("the disk did not confirm a saved media file: {err}");
        }
        done => done.map_err(refused)?,
    }
    Ok((bytes.len() as u64, crate::inputs::sha256_hex(bytes)))
}

fn validate_components(path: &Path, allow_root: bool) -> Result<(), MediaGenError> {
    let mut normal_count = 0usize;
    for comp in path.components() {
        match comp {
            Component::RootDir | Component::Prefix(_) => {
                if !allow_root {
                    return Err(MediaGenError::PathDenied(
                        "Relative output_path may not include a root or drive prefix.".into(),
                    ));
                }
            }
            Component::CurDir | Component::ParentDir => {
                return Err(MediaGenError::PathDenied(
                    "output_path may not contain '.' or '..' segments.".into(),
                ));
            }
            Component::Normal(os) => {
                let s = os.to_str().ok_or_else(|| {
                    MediaGenError::PathDenied("output_path must be valid UTF-8.".into())
                })?;
                if s.is_empty() || is_forbidden_segment(s) {
                    return Err(MediaGenError::PathDenied(format!(
                        "output_path segment '{s}' is not permitted."
                    )));
                }
                normal_count += 1;
            }
        }
    }
    if normal_count == 0 {
        return Err(MediaGenError::PathDenied(
            "output_path must name a file.".into(),
        ));
    }
    Ok(())
}

fn canonical_ancestor(path: &Path) -> PathBuf {
    let mut cur = path;
    while let Some(parent) = cur.parent() {
        if let Ok(canon) = fs::canonicalize(parent) {
            if let Ok(rest) = path.strip_prefix(parent) {
                return canon.join(rest);
            }
            return canon;
        }
        cur = parent;
    }
    path.to_path_buf()
}

fn reject_symlinks_on_path(target: &Path, stop_at: Option<&Path>) -> Result<(), MediaGenError> {
    // Check existing ancestors down from workspace root (or full path if absolute) for symlinks.
    let mut cursor = target.to_path_buf();
    let stop_canon = stop_at.and_then(|p| fs::canonicalize(p).ok());
    loop {
        if let Ok(meta) = fs::symlink_metadata(&cursor) {
            if meta.file_type().is_symlink() {
                return Err(MediaGenError::PathDenied(
                    "output_path cannot target or traverse a symbolic link.".into(),
                ));
            }
            if cursor == target && meta.is_dir() {
                return Err(MediaGenError::PathDenied(
                    "output_path points to an existing directory.".into(),
                ));
            }
        }
        if let Some(stop) = stop_at
            && (cursor == stop
                || stop_canon
                    .as_ref()
                    .is_some_and(|sc| fs::canonicalize(&cursor).ok().as_ref() == Some(sc)))
        {
            break;
        }
        let Some(parent) = cursor.parent() else {
            break;
        };
        if parent == cursor {
            break;
        }
        cursor = parent.to_path_buf();
    }
    Ok(())
}

/// Write `bytes` atomically to a validated destination path, returning `(size_bytes, sha256_hex)`.
pub fn write_output_atomic(
    dest: &Path,
    bytes: &[u8],
    workspace_root: Option<&Path>,
) -> Result<(u64, String), MediaGenError> {
    reject_symlinks_on_path(dest, workspace_root)?;
    let parent = dest
        .parent()
        .ok_or_else(|| MediaGenError::PathDenied("output_path has no parent directory.".into()))?;
    fs::create_dir_all(parent)
        .map_err(|e| MediaGenError::Storage(format!("Failed to create output directory: {e}")))?;
    reject_symlinks_on_path(dest, workspace_root)?;

    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| MediaGenError::PathDenied("Invalid output filename.".into()))?;
    let tmp_name = format!(".{file_name}.goat-tmp-{}", uuid::Uuid::new_v4().simple());
    let tmp_path = parent.join(tmp_name);

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }

    let write_res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(MediaGenError::Storage(format!(
            "Failed to write output file: {err}"
        )));
    }

    // Re-check destination is not a symlink right before rename.
    if let Ok(meta) = fs::symlink_metadata(dest)
        && (meta.file_type().is_symlink() || meta.is_dir())
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(MediaGenError::PathDenied(
            "output_path target became a symlink or directory.".into(),
        ));
    }

    if let Err(err) = fs::rename(&tmp_path, dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(MediaGenError::Storage(format!(
            "Failed to commit output file: {err}"
        )));
    }

    #[cfg(unix)]
    if let Ok(dir_file) = fs::File::open(parent) {
        let _ = dir_file.sync_all();
    }

    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let sha256: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((bytes.len() as u64, sha256))
}
