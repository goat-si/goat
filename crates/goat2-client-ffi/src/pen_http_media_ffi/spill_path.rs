//! Pinned cache-root path confinement, private staging isolation, reserved `.spill-*` namespace,
//! and SHA-256 hex helpers for OPT-15 zero-copy media spill.

use std::fs::File;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use super::spill_dirfd::{DirFd, FileIdentity};
use super::spill_types::MediaSpillError;

const MAX_RELATIVE_PATH_LEN: usize = 512;
const MAX_PATH_COMPONENTS: usize = 16;
/// Private staging directory strictly reserved inside the pinned cache root.
pub(super) const STAGING_DIR_NAME: &str = ".spill-stage";
/// Reserved filename prefix for staging directories and temporary spill files.
pub(super) const RESERVED_SPILL_PREFIX: &str = ".spill-";

/// Pinned cache root holding live kernel directory descriptors (`root_fd` and private
/// `staging_fd`) so concurrent directory swaps cannot redirect any read, write, rename, or unlink.
#[derive(Debug)]
pub(super) struct PinnedCacheRoot {
    canonical_root: PathBuf,
    root_fd: DirFd,
    staging_fd: DirFd,
}

impl PinnedCacheRoot {
    /// Pins `root_dir`, refusing symlinks at `root_dir` (and any newly created leaf directories),
    /// and opens both `root_fd` and the private `.spill-stage` directory descriptor.
    pub(super) fn pin(root_dir: &str) -> Result<Self, MediaSpillError> {
        let trimmed = root_dir.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            return Err(MediaSpillError::InvalidPath {
                reason: "cache root must be a non-empty printable path".into(),
            });
        }
        let raw = Path::new(trimmed);
        let root_fd = open_or_create_pinned_root(raw)?;
        let canonical_root = std::fs::canonicalize(raw).map_err(|e| MediaSpillError::Io {
            reason: format!("canonicalize cache root: {}", e.kind()),
        })?;
        if !root_fd.matches_path(&canonical_root)? {
            return Err(MediaSpillError::PathEscape {
                reason: "cache root changed concurrently during pin".into(),
            });
        }
        let staging_fd = root_fd.mkdir_and_open_dir_at(STAGING_DIR_NAME)?;
        Ok(Self {
            canonical_root,
            root_fd,
            staging_fd,
        })
    }

    /// Validates `rel` as a safe caller-addressable relative file path strictly inside this root.
    ///
    /// Rejects absolute paths, Windows drive prefixes, `..`, `.`, empty segments, backslashes,
    /// control/NUL characters, and any reserved `.spill-*` segment (including `.spill-stage`).
    pub(super) fn parse_relative_components(rel: &str) -> Result<Vec<String>, MediaSpillError> {
        if rel.is_empty()
            || rel.len() > MAX_RELATIVE_PATH_LEN
            || rel.chars().any(char::is_control)
            || rel.starts_with('/')
            || rel.starts_with('\\')
            || rel.contains('\\')
        {
            return Err(MediaSpillError::InvalidPath {
                reason: "relative path contains disallowed characters or root prefix".into(),
            });
        }
        let bytes = rel.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return Err(MediaSpillError::PathEscape {
                reason: "drive-prefixed path is not allowed".into(),
            });
        }

        let mut parts = Vec::new();
        for seg in rel.split('/') {
            if seg.is_empty() || seg == "." || seg == ".." {
                return Err(MediaSpillError::PathEscape {
                    reason: "relative path must not contain empty, '.' or '..' segments".into(),
                });
            }
            if seg.starts_with(RESERVED_SPILL_PREFIX) {
                return Err(MediaSpillError::PathEscape {
                    reason: "reserved '.spill-*' staging namespace cannot be addressed directly"
                        .into(),
                });
            }
            parts.push(seg.to_owned());
        }

        if parts.is_empty() || parts.len() > MAX_PATH_COMPONENTS {
            return Err(MediaSpillError::InvalidPath {
                reason: "relative path has invalid depth".into(),
            });
        }

        for comp in Path::new(rel).components() {
            if !matches!(comp, Component::Normal(_)) {
                return Err(MediaSpillError::PathEscape {
                    reason: "path contains non-normal component".into(),
                });
            }
        }
        Ok(parts)
    }

    /// Walks/creates parent directories relative to `root_fd` with `O_NOFOLLOW`, pins the target's
    /// parent directory descriptor, verifies the target slot is not a symlink or directory, and
    /// returns `(pinned_parent_fd, leaf_file_name, display_target_path)`.
    pub(super) fn prepare_write_target(
        &self,
        rel: &str,
    ) -> Result<(DirFd, String, PathBuf), MediaSpillError> {
        let parts = Self::parse_relative_components(rel)?;
        let Some((file_name, parent_parts)) = parts.split_last() else {
            return Err(MediaSpillError::InvalidPath {
                reason: "missing target file name".into(),
            });
        };

        let mut display = self.canonical_root.clone();
        let mut parent_fd: Option<DirFd> = None;
        for seg in parent_parts {
            display.push(seg);
            let next = match &parent_fd {
                None => self.root_fd.mkdir_and_open_dir_at(seg)?,
                Some(cur) => cur.mkdir_and_open_dir_at(seg)?,
            };
            parent_fd = Some(next);
        }

        let target_parent = match parent_fd {
            Some(fd) => fd,
            None => self.root_fd.open_dir_at(".")?,
        };
        target_parent.verify_publish_slot(file_name)?;
        display.push(file_name);
        Ok((target_parent, file_name.clone(), display))
    }

    /// Atomically creates a private staged file inside `.spill-stage` using `O_CREAT | O_EXCL |
    /// O_NOFOLLOW` and returns `(temp_name, file, identity)`.
    pub(super) fn create_staged_file(
        &self,
    ) -> Result<(String, File, FileIdentity), MediaSpillError> {
        for _ in 0..8 {
            let mut rand_bytes = [0u8; 12];
            getrandom::fill(&mut rand_bytes).map_err(|_| MediaSpillError::Io {
                reason: "entropy unavailable for staging file".into(),
            })?;
            let tmp_name = format!(
                "{RESERVED_SPILL_PREFIX}{}.tmp",
                encode_hex_lower(&rand_bytes)
            );
            if let Some((file, identity)) =
                self.staging_fd.create_exclusive_rw_file_at(&tmp_name)?
            {
                return Ok((tmp_name, file, identity));
            }
        }
        Err(MediaSpillError::Io {
            reason: "staging file name collision".into(),
        })
    }

    /// Publishes `tmp_name` (bound to `identity`) from the private staging directory to
    /// `target_parent / target_name` atomically via `renameat`, verifying identity both before and
    /// immediately after publication while the verified descriptor stays open.
    pub(super) fn publish_staged_file(
        &self,
        tmp_name: &str,
        identity: FileIdentity,
        target_parent: &DirFd,
        target_name: &str,
    ) -> Result<(), MediaSpillError> {
        self.staging_fd.verify_entry_identity(tmp_name, identity)?;
        target_parent.verify_publish_slot(target_name)?;
        self.staging_fd
            .rename_at(tmp_name, target_parent, target_name)?;
        target_parent.verify_entry_identity(target_name, identity)?;
        Ok(())
    }

    /// Unlinks `tmp_name` inside the pinned staging directory only if it still matches `identity`.
    pub(super) fn cleanup_staged_file(&self, tmp_name: &str, identity: FileIdentity) {
        self.staging_fd
            .unlink_if_identity_matches(tmp_name, identity);
    }

    /// Walks relative components from `root_fd` using `O_DIRECTORY | O_NOFOLLOW` and opens the
    /// target regular file with `O_RDONLY | O_NOFOLLOW`.
    pub(super) fn open_read_file(&self, rel: &str) -> Result<(File, u64), MediaSpillError> {
        let parts = Self::parse_relative_components(rel)?;
        let Some((file_name, parent_parts)) = parts.split_last() else {
            return Err(MediaSpillError::InvalidPath {
                reason: "missing source file name".into(),
            });
        };

        let mut parent_fd: Option<DirFd> = None;
        for seg in parent_parts {
            let next = match &parent_fd {
                None => self.root_fd.open_dir_at(seg)?,
                Some(cur) => cur.open_dir_at(seg)?,
            };
            parent_fd = Some(next);
        }

        let (file, len, _id) = match &parent_fd {
            None => self.root_fd.open_readonly_file_at(file_name)?,
            Some(cur) => cur.open_readonly_file_at(file_name)?,
        };
        Ok((file, len))
    }

    #[cfg(test)]
    pub(super) fn staging_path_for_test(&self, tmp_name: &str) -> PathBuf {
        self.canonical_root.join(STAGING_DIR_NAME).join(tmp_name)
    }
}

/// Opens an existing directory with `O_NOFOLLOW` or safely walks/creates missing leaf segments
/// from the nearest existing directory without following symlinks at the created leaf components.
fn open_or_create_pinned_root(raw: &Path) -> Result<DirFd, MediaSpillError> {
    match DirFd::open_root(raw) {
        Ok(fd) => return Ok(fd),
        Err(MediaSpillError::NotFound { .. }) => {}
        Err(err) => return Err(err),
    }

    // Find the deepest existing ancestor and collect missing tail segments.
    let mut missing = Vec::new();
    let mut probe = raw.to_path_buf();
    while !probe.exists() {
        let Some(name) = probe.file_name().and_then(|s| s.to_str()) else {
            return Err(MediaSpillError::InvalidPath {
                reason: "cache root has no valid existing ancestor".into(),
            });
        };
        missing.push(name.to_owned());
        let Some(parent) = probe.parent() else {
            return Err(MediaSpillError::InvalidPath {
                reason: "cache root has no parent directory".into(),
            });
        };
        probe = parent.to_path_buf();
    }

    // Reject if the deepest existing ancestor itself is a symlink leaf.
    if let Ok(meta) = std::fs::symlink_metadata(&probe)
        && meta.file_type().is_symlink()
    {
        return Err(MediaSpillError::PathEscape {
            reason: "cache root ancestor is a symlink".into(),
        });
    }

    let mut cur = match DirFd::open_root(&probe) {
        Ok(fd) => fd,
        Err(MediaSpillError::NotFound { .. }) => {
            return Err(MediaSpillError::Io {
                reason: format!("open cache ancestor: {}", ErrorKind::NotFound),
            });
        }
        Err(err) => return Err(err),
    };
    for seg in missing.into_iter().rev() {
        cur = cur.mkdir_and_open_dir_at(&seg)?;
    }
    Ok(cur)
}

/// Validates and normalizes an optional expected SHA-256 hex digest (64 ASCII hex characters).
pub(super) fn normalize_expected_sha256(
    raw: Option<String>,
) -> Result<Option<String>, MediaSpillError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let trimmed = value.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(MediaSpillError::InvalidConfig {
            reason: "expected_sha256_hex must be 64 ASCII hex characters".into(),
        });
    }
    Ok(Some(trimmed.to_ascii_lowercase()))
}

/// Lowercase hex encoding without extra dependencies.
pub(super) fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}
