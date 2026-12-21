//! Parent `(dev, ino)` identity verification and fail-closed cache for Linux `bwrap` `file_mask` entries.
//!
//! Caching `file_mask` destinations by lexical path alone is vulnerable to parent-directory swaps
//! (rename/replace/symlink/bind-mount races) between planning and `exec`. Every cached `file_mask`
//! entry pins its non-symlink parent directory's `(dev, ino)` identity and verifies it on cache
//! lookup and before `bwrap` launch, evicting and failing closed on any mismatch.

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

/// Inspect `target`'s parent directory without following symlinks and return `(parent, (dev, ino))`.
///
/// Fails closed if `target` has no parent, the parent cannot be stat'd, the parent is a symlink,
/// or the parent is not a directory.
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

/// Verify that `target`'s current parent directory is still a non-symlink directory with the exact
/// expected `(dev, ino)` identity.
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

/// Fail-closed cache of Linux `bwrap` `file_mask` entries keyed by normalized target path and
/// pinned to each parent directory's `(dev, ino)`.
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

    /// Record a `file_mask` target after verifying its non-symlink parent directory `(dev, ino)`.
    ///
    /// If the parent cannot be verified (missing, symlink, non-dir) or the live parent `(dev, ino)`
    /// differs from an existing cached entry, evicts any stale entry and fails closed.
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

    /// Look up a cached `file_mask` entry, verifying its live parent `(dev, ino)` identity before
    /// returning a cache hit. Evicts and fails closed if the parent identity changed or became a
    /// symlink/missing.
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

/// Format a validated `/proc/self/fd/<fd>` path for Linux fd-passing.
///
/// Fails closed if `fd < 3` (stdin/stdout/stderr must never be repurposed for fd-passing).
pub fn proc_self_fd_path(fd: i32) -> Result<String, SandboxError> {
    if fd < 3 {
        return Err(SandboxError::InvalidPolicyFd(fd));
    }
    Ok(format!("/proc/self/fd/{fd}"))
}

/// Encode `bwrap` CLI arguments into the NUL-delimited byte stream expected by `bwrap --args <fd>`.
///
/// Accepts raw [`std::ffi::OsStr`] arguments (preserving non-UTF-8 Unix mount paths verbatim with
/// zero `to_string_lossy()`), rejecting empty argument lists and any argument containing an
/// interior NUL byte (which would inject unintended `bwrap` flags).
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

/// Serialize compiled classic BPF instructions into little-endian `struct sock_filter[]` bytes
/// for `bwrap --seccomp <fd>`.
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
