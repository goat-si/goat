//! Paths cannot detect parent swaps. Pin each mask to its non-symlink parent `(dev, ino)` and
//! verify on lookup and before launch. Evict and fail closed on mismatch.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::SandboxError;

/// POSIX `(dev, ino)` identity of a non-symlink parent directory hosting a masked file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParentDirIdentity {
    pub dev: u64,
    pub ino: u64,
}

/// One cached `bwrap` `file_mask` entry pinned to its verified parent directory `(dev, ino)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMaskCacheEntry {
    pub target: PathBuf,
    pub parent: PathBuf,
    pub parent_identity: ParentDirIdentity,
}

/// Return the parent and `(dev, ino)`. Reject absent, unreadable, symlink or non-directory parents.
#[cfg(unix)]
pub fn stat_parent_dir_identity(
    target: &Path,
) -> Result<(PathBuf, ParentDirIdentity), SandboxError> {
    use std::os::unix::fs::MetadataExt;

    let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_file_mask",
            detail: format!("file_mask target {target:?} has no parent directory"),
        });
    };
    let meta = std::fs::symlink_metadata(parent).map_err(|source| SandboxError::Io {
        stage: "linux_bwrap_file_mask_parent_stat",
        source,
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_file_mask",
            detail: format!(
                "file_mask parent directory {parent:?} must be a non-symlink directory"
            ),
        });
    }
    Ok((
        parent.to_path_buf(),
        ParentDirIdentity {
            dev: meta.dev(),
            ino: meta.ino(),
        },
    ))
}

#[cfg(not(unix))]
pub fn stat_parent_dir_identity(
    target: &Path,
) -> Result<(PathBuf, ParentDirIdentity), SandboxError> {
    let _ = target;
    Err(SandboxError::PlatformUnsupported(
        "Linux bwrap file_mask parent (dev, ino) verification requires Unix metadata",
    ))
}

/// Require the same non-symlink parent directory `(dev, ino)`.
pub fn verify_file_mask_parent_identity(
    target: &Path,
    expected: ParentDirIdentity,
) -> Result<(), SandboxError> {
    let (parent, actual) = stat_parent_dir_identity(target)?;
    if actual != expected {
        return Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_file_mask",
            detail: format!(
                "file_mask parent {parent:?} identity mismatch: expected (dev={}, ino={}), got (dev={}, ino={})",
                expected.dev, expected.ino, actual.dev, actual.ino
            ),
        });
    }
    Ok(())
}

/// File masks keyed by normalized target path and pinned to parent identity.
#[derive(Debug, Default, Clone)]
pub struct BwrapFileMaskCache {
    entries: BTreeMap<PathBuf, FileMaskCacheEntry>,
}

impl BwrapFileMaskCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Verify the parent before insertion. Evict and fail on unverifiable or changed identity.
    pub fn insert_or_verify(
        &mut self,
        target: PathBuf,
    ) -> Result<FileMaskCacheEntry, SandboxError> {
        let (parent, live_id) = match stat_parent_dir_identity(&target) {
            Ok(pair) => pair,
            Err(err) => {
                self.entries.remove(&target);
                return Err(err);
            }
        };
        if let Some(existing) = self.entries.get(&target) {
            if existing.parent_identity != live_id {
                let expected = existing.parent_identity;
                self.entries.remove(&target);
                return Err(SandboxError::EnforcementFailed {
                    stage: "linux_bwrap_file_mask",
                    detail: format!(
                        "cached file_mask parent {parent:?} changed from (dev={}, ino={}) to (dev={}, ino={}); evicted fail-closed",
                        expected.dev, expected.ino, live_id.dev, live_id.ino
                    ),
                });
            }
            return Ok(existing.clone());
        }
        let entry = FileMaskCacheEntry {
            target: target.clone(),
            parent,
            parent_identity: live_id,
        };
        self.entries.insert(target, entry.clone());
        Ok(entry)
    }

    /// Verify before returning a hit. Evict and fail on missing, linked or changed parents.
    pub fn get_verified(
        &mut self,
        target: &Path,
    ) -> Result<Option<FileMaskCacheEntry>, SandboxError> {
        let Some(cached) = self.entries.get(target).cloned() else {
            return Ok(None);
        };
        match verify_file_mask_parent_identity(target, cached.parent_identity) {
            Ok(()) => Ok(Some(cached)),
            Err(err) => {
                self.entries.remove(target);
                Err(err)
            }
        }
    }

    /// Verify every cached `file_mask` entry's parent `(dev, ino)` identity.
    pub fn verify_all(&self) -> Result<(), SandboxError> {
        for entry in self.entries.values() {
            verify_file_mask_parent_identity(&entry.target, entry.parent_identity)?;
        }
        Ok(())
    }

    /// Return all currently cached entries in deterministic path order.
    pub fn entries(&self) -> Vec<FileMaskCacheEntry> {
        self.entries.values().cloned().collect()
    }
}

/// Format `/proc/self/fd/<fd>` for descriptors >= 3 to keep stdio reserved.
pub fn proc_self_fd_path(fd: i32) -> Result<String, SandboxError> {
    if fd < 3 {
        return Err(SandboxError::InvalidPolicyFd(fd));
    }
    Ok(format!("/proc/self/fd/{fd}"))
}

/// Encode raw [`std::ffi::OsStr`] bytes for NUL-delimited `bwrap --args`. Reject empty lists and
/// embedded NULs that could inject flags.
pub fn encode_bwrap_args_fd<S: AsRef<std::ffi::OsStr>>(
    args: &[S],
) -> Result<Vec<u8>, SandboxError> {
    if args.is_empty() {
        return Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_args",
            detail: "bwrap argument list must not be empty".to_string(),
        });
    }
    let mut out = Vec::new();
    for arg in args {
        let os = arg.as_ref();
        #[cfg(unix)]
        let bytes = {
            use std::os::unix::ffi::OsStrExt;
            os.as_bytes()
        };
        #[cfg(not(unix))]
        let bytes = os
            .to_str()
            .ok_or_else(|| SandboxError::EnforcementFailed {
                stage: "linux_bwrap_args",
                detail: "bwrap argument must be valid UTF-8 on non-Unix platforms".to_string(),
            })?
            .as_bytes();
        if bytes.contains(&0) {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_args",
                detail: "bwrap argument contains forbidden interior NUL byte".to_string(),
            });
        }
        out.extend_from_slice(bytes);
        out.push(0);
    }
    Ok(out)
}

/// Encode `struct sock_filter[]` in little-endian order for `bwrap --seccomp`.
pub fn encode_seccomp_bpf_bytes(instructions: &[crate::linux::BpfInstruction]) -> Vec<u8> {
    let mut out = Vec::with_capacity(instructions.len() * 8);
    for ins in instructions {
        out.extend_from_slice(&ins.code.to_ne_bytes());
        out.push(ins.jt);
        out.push(ins.jf);
        out.extend_from_slice(&ins.k.to_ne_bytes());
    }
    out
}

/// Resolve `bwrap` from trusted absolute system locations only (never relative `PATH`).
pub fn resolve_trusted_bwrap_binary(candidates: &[&str]) -> Result<PathBuf, SandboxError> {
    for raw in candidates {
        if !crate::policy::is_unix_absolute(raw) {
            continue;
        }
        let path = Path::new(raw);
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
    }
    Err(SandboxError::EnforcementFailed {
        stage: "linux_bwrap_binary",
        detail: "trusted bwrap binary not found in standard system locations; failing closed"
            .to_string(),
    })
}
