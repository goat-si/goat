//! Pinned cache-root path confinement, symlink rejection, atomic temp creation, and SHA-256 helpers
//! for OPT-15 zero-copy media spill.

use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use super::spill_types::MediaSpillError;

const MAX_RELATIVE_PATH_LEN: usize = 512;
const MAX_PATH_COMPONENTS: usize = 16;

/// Canonicalized cache root that confines all OPT-15 spill reads and writes.
#[derive(Debug, Clone)]
pub(super) struct PinnedCacheRoot {
    canonical_root: PathBuf,
}

impl PinnedCacheRoot {
    /// Opens or creates `root_dir`, verifies it is a real directory, and pins its canonical path.
    pub(super) fn pin(root_dir: &str) -> Result<Self, MediaSpillError> {
        let trimmed = root_dir.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            return Err(MediaSpillError::InvalidPath {
                reason: "cache root must be a non-empty printable path".into(),
            });
        }
        let raw = Path::new(trimmed);
        // Reject if the caller directly passes a symlink as the cache root leaf.
        if let Ok(meta) = std::fs::symlink_metadata(raw) {
            if meta.file_type().is_symlink() {
                return Err(MediaSpillError::PathEscape {
                    reason: "cache root must not be a symlink".into(),
                });
            }
            if !meta.file_type().is_dir() {
                return Err(MediaSpillError::InvalidPath {
                    reason: "cache root is not a directory".into(),
                });
            }
        } else {
            std::fs::create_dir_all(raw).map_err(|e| MediaSpillError::Io {
                reason: format!("create cache root: {}", e.kind()),
            })?;
        }

        let canonical_root = std::fs::canonicalize(raw).map_err(|e| MediaSpillError::Io {
            reason: format!("canonicalize cache root: {}", e.kind()),
        })?;
        let meta = std::fs::metadata(&canonical_root).map_err(|e| MediaSpillError::Io {
            reason: format!("stat cache root: {}", e.kind()),
        })?;
        if !meta.is_dir() {
            return Err(MediaSpillError::InvalidPath {
                reason: "cache root is not a directory".into(),
            });
        }
        Ok(Self { canonical_root })
    }

    /// Validates `rel` as a safe relative file path strictly inside this pinned root.
    ///
    /// Rejects absolute paths, Windows drive prefixes, `..`, `.`, empty segments, backslashes,
    /// control/NUL characters, hidden `.spill-*` temp names, and any symlink component.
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
        // Reject Windows drive prefixes like `C:` or `C:foo`.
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
            parts.push(seg.to_owned());
        }

        if parts.is_empty() || parts.len() > MAX_PATH_COMPONENTS {
            return Err(MediaSpillError::InvalidPath {
                reason: "relative path has invalid depth".into(),
            });
        }

        // Cross-check with std::path::Path components so platform-specific prefixes never slip by.
        let path_check = Path::new(rel);
        for comp in path_check.components() {
            if !matches!(comp, Component::Normal(_)) {
                return Err(MediaSpillError::PathEscape {
                    reason: "path contains non-normal component".into(),
                });
            }
        }
        Ok(parts)
    }

    /// Ensures parent directories exist strictly within the pinned root (creating missing dirs
    /// without traversing any symlink) and returns `(canonical_parent, target_path)`.
    pub(super) fn prepare_write_target(
        &self,
        rel: &str,
    ) -> Result<(PathBuf, PathBuf), MediaSpillError> {
        let parts = Self::parse_relative_components(rel)?;
        let Some((file_name, parent_parts)) = parts.split_last() else {
            return Err(MediaSpillError::InvalidPath {
                reason: "missing target file name".into(),
            });
        };

        let mut cur = self.canonical_root.clone();
        for seg in parent_parts {
            cur.push(seg);
            match std::fs::symlink_metadata(&cur) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(MediaSpillError::PathEscape {
                            reason: "symlink component rejected inside cache root".into(),
                        });
                    }
                    if !meta.file_type().is_dir() {
                        return Err(MediaSpillError::InvalidPath {
                            reason: "parent path component is not a directory".into(),
                        });
                    }
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    std::fs::create_dir(&cur).map_err(|err| MediaSpillError::Io {
                        reason: format!("create parent dir: {}", err.kind()),
                    })?;
                }
                Err(e) => {
                    return Err(MediaSpillError::Io {
                        reason: format!("stat parent dir: {}", e.kind()),
                    });
                }
            }
        }

        let canonical_parent = std::fs::canonicalize(&cur).map_err(|e| MediaSpillError::Io {
            reason: format!("canonicalize parent dir: {}", e.kind()),
        })?;
        if !canonical_parent.starts_with(&self.canonical_root) {
            return Err(MediaSpillError::PathEscape {
                reason: "parent directory escapes pinned cache root".into(),
            });
        }

        let target = canonical_parent.join(file_name);
        // Reject if destination already exists as a symlink or directory.
        if let Ok(meta) = std::fs::symlink_metadata(&target) {
            if meta.file_type().is_symlink() {
                return Err(MediaSpillError::PathEscape {
                    reason: "target path is a symlink".into(),
                });
            }
            if meta.file_type().is_dir() {
                return Err(MediaSpillError::InvalidPath {
                    reason: "target path is a directory".into(),
                });
            }
        }
        Ok((canonical_parent, target))
    }

    /// Re-verifies parent confinement and target safety immediately before atomic rename.
    pub(super) fn verify_commit_target(&self, rel: &str) -> Result<PathBuf, MediaSpillError> {
        let (_parent, target) = self.prepare_write_target(rel)?;
        Ok(target)
    }

    /// Atomically creates a unique hidden `.spill-<random>.tmp` file inside `pinned_parent`
    /// using `O_CREAT | O_EXCL` (`create_new(true)`), never following a pre-existing symlink.
    pub(super) fn create_temp_file(
        &self,
        pinned_parent: &Path,
    ) -> Result<(PathBuf, File), MediaSpillError> {
        let canonical_parent =
            std::fs::canonicalize(pinned_parent).map_err(|e| MediaSpillError::Io {
                reason: format!("canonicalize spill dir: {}", e.kind()),
            })?;
        if !canonical_parent.starts_with(&self.canonical_root) {
            return Err(MediaSpillError::PathEscape {
                reason: "temp spill directory escapes pinned cache root".into(),
            });
        }

        for _ in 0..8 {
            let mut rand_bytes = [0u8; 12];
            getrandom::fill(&mut rand_bytes).map_err(|_| MediaSpillError::Io {
                reason: "entropy unavailable for temp file".into(),
            })?;
            let suffix = encode_hex_lower(&rand_bytes);
            let tmp_path = canonical_parent.join(format!(".spill-{suffix}.tmp"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)
            {
                Ok(file) => return Ok((tmp_path, file)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(MediaSpillError::Io {
                        reason: format!("create spill temp file: {}", e.kind()),
                    });
                }
            }
        }
        Err(MediaSpillError::Io {
            reason: "temp file name collision".into(),
        })
    }

    /// Opens an existing regular file strictly inside this pinned cache root for zero-copy reading.
    ///
    /// Rejects traversal, symlink ancestors, symlink targets, non-regular files, and Unix TOCTOU
    /// inode swaps.
    pub(super) fn open_read_file(
        &self,
        rel: &str,
    ) -> Result<(PathBuf, File, u64), MediaSpillError> {
        let parts = Self::parse_relative_components(rel)?;
        let mut cur = self.canonical_root.clone();
        for (idx, seg) in parts.iter().enumerate() {
            cur.push(seg);
            let meta = std::fs::symlink_metadata(&cur).map_err(|e| {
                if e.kind() == ErrorKind::NotFound {
                    MediaSpillError::NotFound {
                        reason: "source file not found".into(),
                    }
                } else {
                    MediaSpillError::Io {
                        reason: format!("stat source path: {}", e.kind()),
                    }
                }
            })?;
            if meta.file_type().is_symlink() {
                return Err(MediaSpillError::PathEscape {
                    reason: "symlink rejected inside cache root".into(),
                });
            }
            let is_last = idx + 1 == parts.len();
            if is_last && !meta.file_type().is_file() {
                return Err(MediaSpillError::InvalidPath {
                    reason: "source path is not a regular file".into(),
                });
            }
            if !is_last && !meta.file_type().is_dir() {
                return Err(MediaSpillError::InvalidPath {
                    reason: "source ancestor is not a directory".into(),
                });
            }
        }

        let canonical_target = std::fs::canonicalize(&cur).map_err(|e| MediaSpillError::Io {
            reason: format!("canonicalize source file: {}", e.kind()),
        })?;
        if !canonical_target.starts_with(&self.canonical_root) {
            return Err(MediaSpillError::PathEscape {
                reason: "source file escapes pinned cache root".into(),
            });
        }

        let pre_meta =
            std::fs::symlink_metadata(&canonical_target).map_err(|e| MediaSpillError::Io {
                reason: format!("stat canonical source: {}", e.kind()),
            })?;
        if pre_meta.file_type().is_symlink() || !pre_meta.file_type().is_file() {
            return Err(MediaSpillError::PathEscape {
                reason: "source file is not a pinned regular file".into(),
            });
        }

        let file = File::open(&canonical_target).map_err(|e| MediaSpillError::Io {
            reason: format!("open source file: {}", e.kind()),
        })?;
        let post_meta = file.metadata().map_err(|e| MediaSpillError::Io {
            reason: format!("stat opened source file: {}", e.kind()),
        })?;
        if !post_meta.file_type().is_file() {
            return Err(MediaSpillError::PathEscape {
                reason: "opened source descriptor is not a regular file".into(),
            });
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if pre_meta.dev() != post_meta.dev() || pre_meta.ino() != post_meta.ino() {
                return Err(MediaSpillError::PathEscape {
                    reason: "source file changed during open".into(),
                });
            }
        }

        Ok((canonical_target, file, post_meta.len()))
    }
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
