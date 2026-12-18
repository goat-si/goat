//! Pinned cache-root path confinement, strict component-by-component no-follow root walk,
//! owner-only `0o700` `.spill-stage` isolation, transactional `linkat` backup + `flock`
//! publication with rollback restore, and SHA-256 hex helpers.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use super::spill_dirfd::{
    DirFd, FileIdentity, verify_absolute_dir_identity, verify_absolute_path_identity,
    verify_sealed_fd,
};
use super::spill_types::MediaSpillError;

/// Bounded disk I/O buffer size (64 KiB) for persisted-FD SHA-256 verification.
pub(super) const SPILL_IO_BUF_BYTES: usize = 64 * 1024;
const MAX_RELATIVE_PATH_LEN: usize = 512;
const MAX_PATH_COMPONENTS: usize = 16;
const MAX_ROOT_PATH_LEN: usize = 1024;
/// Private staging directory strictly reserved inside the pinned cache root.
pub(super) const STAGING_DIR_NAME: &str = ".spill-stage";
/// Reserved filename prefix (case-insensitive) for staging directories and temporary spill files.
pub(super) const RESERVED_SPILL_PREFIX: &str = ".spill-";

/// Pinned cache root holding live kernel directory descriptors (`root_fd` and verified `0o700`
/// `staging_fd`) plus `staging_id` so case-insensitive aliases can never traverse staging.
#[derive(Debug)]
pub(super) struct PinnedCacheRoot {
    pinned_root_path: PathBuf,
    root_fd: DirFd,
    staging_fd: DirFd,
    staging_id: FileIdentity,
}

/// Parameters for a transactional publication from `.spill-stage` into a pinned destination.
pub(super) struct PublishSpec<'a> {
    pub(super) tmp_name: &'a str,
    pub(super) identity: FileIdentity,
    pub(super) target_parent: &'a DirFd,
    pub(super) target_name: &'a str,
    pub(super) display_target_path: &'a Path,
    pub(super) expected_len: u64,
    pub(super) expected_digest: &'a str,
}

impl PinnedCacheRoot {
    /// Pins `root_dir` by walking every component from `/` with `O_DIRECTORY | O_NOFOLLOW`, then
    /// creates/opens and validates the exact owner-only `0o700` `.spill-stage` directory.
    pub(super) fn pin(root_dir: &str) -> Result<Self, MediaSpillError> {
        #[cfg(not(unix))]
        {
            let _ = root_dir;
            DirFd::open_fs_root()?;
        }
        let (root_components, pinned_root_path) = parse_and_validate_root_path(root_dir)?;
        let root_fd = walk_and_pin_root(&root_components)?;
        let staging_fd = root_fd.mkdir_and_open_dir_at(STAGING_DIR_NAME)?;
        staging_fd.verify_owner_only_dir()?;
        let staging_id = staging_fd.dir_identity()?;
        Ok(Self {
            pinned_root_path,
            root_fd,
            staging_fd,
            staging_id,
        })
    }

    /// Validates `rel` as a safe caller-addressable relative file path strictly inside this root.
    ///
    /// Rejects absolute paths, Windows drive prefixes, `..`, `.`, empty segments, backslashes,
    /// control/NUL characters, and any case-insensitive `.spill-*` segment.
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
            if seg.to_ascii_lowercase().starts_with(RESERVED_SPILL_PREFIX) {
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

    /// Walks/creates parent directories relative to `root_fd` with `O_NOFOLLOW`, rejects any
    /// directory aliasing `staging_id`, verifies the target slot, and returns
    /// `(pinned_parent_fd, leaf_file_name, expected_target_path)`.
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

        let mut display = self.pinned_root_path.clone();
        let mut parent_fd: Option<DirFd> = None;
        for seg in parent_parts {
            display.push(seg);
            let next = match &parent_fd {
                None => self.root_fd.mkdir_and_open_dir_at(seg)?,
                Some(cur) => cur.mkdir_and_open_dir_at(seg)?,
            };
            if next.dir_identity()? == self.staging_id {
                return Err(MediaSpillError::PathEscape {
                    reason: "target parent aliases private staging directory".into(),
                });
            }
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
    /// O_NOFOLLOW` mode `0o600` and returns `(temp_name, file, identity)`.
    pub(super) fn create_staged_file(
        &self,
    ) -> Result<(String, File, FileIdentity), MediaSpillError> {
        self.staging_fd.verify_owner_only_dir()?;
        for _ in 0..8 {
            let tmp_name = random_spill_name(RESERVED_SPILL_PREFIX)?;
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

    /// Serialized transactional publication of `tmp_name` (`identity`) -> `target_parent /
    /// target_name`:
    /// 1. Acquires an exclusive advisory `flock` on `spec.target_parent` so writers addressing the
    ///    same destination directory (even through nested cache roots) serialize and readers
    ///    acquiring `LOCK_SH` never observe unverified publications.
    /// 2. Re-verifies staging dir (`0o700`), staged entry identity, and parent path from `/`.
    /// 3. If a pre-existing regular file occupies `target_name`, hardlinks it into `.spill-stage`
    ///    as a backup via `linkat` before `renameat` so it is preserved across verification.
    /// 4. Executes `renameat`, runs optional `post_rename_hook`, reopens with `O_NOFOLLOW`,
    ///    verifies exact `0o400` seal + SHA-256 digest + receipt walk from `/`.
    /// 5. On ANY post-rename failure, verifies `target_name` still holds `spec.identity` (never
    ///    overwriting another publication's inode), restores `backup -> target_name`, preserves
    ///    the backup if restore fails, and surfaces rollback errors to the caller.
    pub(super) fn publish_transactionally(
        &self,
        spec: &PublishSpec<'_>,
        post_rename_hook: Option<&mut dyn FnMut() -> Result<(), MediaSpillError>>,
    ) -> Result<(), MediaSpillError> {
        let _pub_lock = spec.target_parent.lock_exclusive()?;
        self.staging_fd.verify_owner_only_dir()?;
        let _ = self
            .staging_fd
            .open_verified_entry(spec.tmp_name, spec.identity)?;
        self.verify_parent_path(spec.display_target_path, spec.target_parent)?;

        // Back up any pre-existing regular destination file via atomic hardlink in `.spill-stage`.
        let backup: Option<(String, FileIdentity)> =
            match spec.target_parent.open_readonly_file_at(spec.target_name) {
                Ok((_prev_file, _prev_len, prev_id)) => {
                    let bak_name =
                        self.create_backup_link(spec.target_parent, spec.target_name, prev_id)?;
                    Some((bak_name, prev_id))
                }
                Err(MediaSpillError::NotFound { .. }) => None,
                Err(err) => return Err(err),
            };

        if let Err(err) =
            self.staging_fd
                .rename_at(spec.tmp_name, spec.target_parent, spec.target_name)
        {
            if let Some((bak_name, prev_id)) = backup {
                self.staging_fd
                    .unlink_if_identity_matches(&bak_name, prev_id);
            }
            return Err(err);
        }

        // Every fallible step after `renameat` (hook, reopen, seal check, digest re-hash, receipt
        // path walk) runs inside this closure so ANY error triggers transactional rollback.
        let verify_result = (|| -> Result<(), MediaSpillError> {
            if let Some(hook) = post_rename_hook {
                hook()?;
            }
            let (mut published_file, pub_len) = spec
                .target_parent
                .open_verified_entry(spec.target_name, spec.identity)?;
            let (pub_id, sealed_len) = verify_sealed_fd(&published_file)?;
            if pub_id != spec.identity
                || pub_len != spec.expected_len
                || sealed_len != spec.expected_len
            {
                return Err(MediaSpillError::PathEscape {
                    reason: "published file identity or size drifted".into(),
                });
            }
            verify_fd_content(&mut published_file, spec.expected_len, spec.expected_digest)?;
            verify_absolute_path_identity(spec.display_target_path, spec.identity)?;
            Ok(())
        })();

        match verify_result {
            Ok(()) => {
                if let Some((bak_name, prev_id)) = backup {
                    self.staging_fd
                        .unlink_if_identity_matches(&bak_name, prev_id);
                }
                Ok(())
            }
            Err(primary_err) => {
                if let Err(rollback_err) = self.rollback_publication(spec, backup.as_ref()) {
                    return Err(MediaSpillError::Io {
                        reason: format!(
                            "publish verification failed ({primary_err}); rollback failed ({rollback_err})"
                        ),
                    });
                }
                Err(primary_err)
            }
        }
    }

    fn rollback_publication(
        &self,
        spec: &PublishSpec<'_>,
        backup: Option<&(String, FileIdentity)>,
    ) -> Result<(), MediaSpillError> {
        match spec.target_parent.open_readonly_file_at(spec.target_name) {
            Ok((_cur_file, _cur_len, cur_id)) if cur_id == spec.identity => {
                if let Some((bak_name, _prev_id)) = backup {
                    // Never unlink `bak_name` when restore fails: preserve the sole backup.
                    self.staging_fd
                        .rename_at(bak_name, spec.target_parent, spec.target_name)
                } else {
                    spec.target_parent
                        .unlink_if_identity_matches(spec.target_name, spec.identity);
                    Ok(())
                }
            }
            Ok(_) => Err(MediaSpillError::PathEscape {
                reason:
                    "destination inode replaced concurrently; skipped rollback and preserved backup"
                        .into(),
            }),
            Err(MediaSpillError::NotFound { .. }) => {
                if let Some((bak_name, prev_id)) = backup {
                    match self.staging_fd.link_at_exclusive(
                        bak_name,
                        spec.target_parent,
                        spec.target_name,
                    )? {
                        true => {
                            self.staging_fd
                                .unlink_if_identity_matches(bak_name, *prev_id);
                            Ok(())
                        }
                        false => Err(MediaSpillError::PathEscape {
                            reason:
                                "destination populated concurrently; skipped rollback and preserved backup"
                                    .into(),
                        }),
                    }
                } else {
                    Ok(())
                }
            }
            Err(err) => Err(err),
        }
    }

    fn create_backup_link(
        &self,
        target_parent: &DirFd,
        target_name: &str,
        prev_id: FileIdentity,
    ) -> Result<String, MediaSpillError> {
        for _ in 0..8 {
            let bak_name = random_spill_name(".spill-bak-")?;
            if target_parent.link_at_exclusive(target_name, &self.staging_fd, &bak_name)? {
                if let Err(err) = self.staging_fd.open_verified_entry(&bak_name, prev_id) {
                    self.staging_fd.unlink_entry(&bak_name);
                    return Err(err);
                }
                return Ok(bak_name);
            }
        }
        Err(MediaSpillError::Io {
            reason: "failed to allocate unique backup hardlink".into(),
        })
    }

    pub(super) fn verify_parent_path(
        &self,
        display_path: &Path,
        target_parent: &DirFd,
    ) -> Result<(), MediaSpillError> {
        let parent = display_path
            .parent()
            .ok_or_else(|| MediaSpillError::InvalidPath {
                reason: "published path missing parent directory".into(),
            })?;
        let expected = target_parent.dir_identity()?;
        verify_absolute_dir_identity(parent, expected)
    }

    pub(super) fn cleanup_staged_file(&self, tmp_name: &str, identity: FileIdentity) {
        self.staging_fd
            .unlink_if_identity_matches(tmp_name, identity);
    }

    /// Walks relative components from `root_fd` using `O_DIRECTORY | O_NOFOLLOW`, rejecting any
    /// staging-directory alias, and opens the target regular file non-blockingly.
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
            if next.dir_identity()? == self.staging_id {
                return Err(MediaSpillError::PathEscape {
                    reason: "source path aliases private staging directory".into(),
                });
            }
            parent_fd = Some(next);
        }

        let target_dir = parent_fd.as_ref().unwrap_or(&self.root_fd);
        let _read_lock = target_dir.lock_shared()?;
        let (file, len, _id) = target_dir.open_readonly_file_at(file_name)?;
        Ok((file, len))
    }

    #[cfg(all(test, unix))]
    pub(super) fn staging_path_for_test(&self, tmp_name: &str) -> PathBuf {
        self.pinned_root_path.join(STAGING_DIR_NAME).join(tmp_name)
    }
}

fn random_spill_name(prefix: &str) -> Result<String, MediaSpillError> {
    let mut rand_bytes = [0u8; 12];
    getrandom::fill(&mut rand_bytes).map_err(|_| MediaSpillError::Io {
        reason: "entropy unavailable for staging file".into(),
    })?;
    Ok(format!("{prefix}{}.tmp", encode_hex_lower(&rand_bytes)))
}

fn parse_and_validate_root_path(root_dir: &str) -> Result<(Vec<String>, PathBuf), MediaSpillError> {
    if root_dir.is_empty()
        || root_dir.len() > MAX_ROOT_PATH_LEN
        || root_dir.chars().any(char::is_control)
        || root_dir.contains('\\')
    {
        return Err(MediaSpillError::InvalidPath {
            reason: "cache root must be a printable path".into(),
        });
    }
    if !root_dir.starts_with('/') {
        return Err(MediaSpillError::InvalidPath {
            reason: "cache root must be an absolute path".into(),
        });
    }
    if root_dir.ends_with('/') {
        return Err(MediaSpillError::PathEscape {
            reason: "cache root must not end with a trailing separator".into(),
        });
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let normalized = if let Some(rest) = root_dir.strip_prefix("/var/") {
        format!("/private/var/{rest}")
    } else if let Some(rest) = root_dir.strip_prefix("/tmp/") {
        format!("/private/tmp/{rest}")
    } else {
        root_dir.to_owned()
    };
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let normalized = root_dir.to_owned();

    let mut parts = Vec::new();
    let mut rebuilt = PathBuf::from("/");
    for seg in normalized[1..].split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(MediaSpillError::PathEscape {
                reason: "cache root must not contain empty, '.' or '..' components".into(),
            });
        }
        parts.push(seg.to_owned());
        rebuilt.push(seg);
    }
    if parts.is_empty() {
        return Err(MediaSpillError::InvalidPath {
            reason: "cache root cannot be filesystem root".into(),
        });
    }
    Ok((parts, rebuilt))
}

fn walk_and_pin_root(root_components: &[String]) -> Result<DirFd, MediaSpillError> {
    let mut cur = DirFd::open_fs_root()?;
    let mut creating = false;
    for seg in root_components {
        if creating {
            cur = cur.mkdir_and_open_dir_at(seg)?;
            continue;
        }
        match cur.open_dir_at(seg) {
            Ok(next) => cur = next,
            Err(MediaSpillError::NotFound { .. }) => {
                creating = true;
                cur = cur.mkdir_and_open_dir_at(seg)?;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(cur)
}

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

pub(super) fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Rewinds `file` and verifies its persisted byte length and SHA-256 digest in bounded 64 KiB chunks.
pub(super) fn verify_fd_content(
    file: &mut File,
    expected_len: u64,
    expected_digest: &str,
) -> Result<(), MediaSpillError> {
    file.seek(SeekFrom::Start(0))
        .map_err(|e| MediaSpillError::Io {
            reason: format!("seek file for verification: {}", e.kind()),
        })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; SPILL_IO_BUF_BYTES];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(|e| MediaSpillError::Io {
            reason: format!("read file for verification: {}", e.kind()),
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    if total != expected_len {
        return Err(MediaSpillError::SizeMismatch {
            expected: expected_len,
            actual: total,
        });
    }
    let digest = encode_hex_lower(&hasher.finalize());
    if digest != expected_digest {
        return Err(MediaSpillError::DigestMismatch {
            expected: expected_digest.to_owned(),
            actual: digest,
        });
    }
    Ok(())
}
