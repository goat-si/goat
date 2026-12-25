//! Atomic swap of a verified binary, its rollback guard and the receipt.

use super::*;

/// Receipt returned after a verified binary update has been atomically applied and passed its
/// post-swap health check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateReceipt {
    pub version: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub key_id: String,
}

/// RAII rollback guard protecting an atomic binary replacement.
///
/// Unless [`UpdateRollbackGuard::commit`] is called, dropping the guard automatically restores
/// `backup_path` onto `target_path` (or removes `target_path` if no prior binary existed) and
/// removes any leftover staged file.
#[derive(Debug)]
pub struct UpdateRollbackGuard {
    target_path: PathBuf,
    backup_path: Option<PathBuf>,
    staged_path: Option<PathBuf>,
    committed: bool,
    remove_backup_on_commit: bool,
}

impl UpdateRollbackGuard {
    /// Construct a new rollback guard for `target_path`.
    pub fn new(
        target_path: PathBuf,
        backup_path: Option<PathBuf>,
        staged_path: Option<PathBuf>,
        remove_backup_on_commit: bool,
    ) -> Self {
        Self {
            target_path,
            backup_path,
            staged_path,
            committed: false,
            remove_backup_on_commit,
        }
    }

    /// Path of the backup binary, if a prior target existed.
    pub fn backup_path(&self) -> Option<&Path> {
        self.backup_path.as_deref()
    }

    /// Disarm the guard after the post-swap health check passes and clean up temporary files.
    pub fn commit(mut self) -> Result<(), UpdaterError> {
        self.committed = true;
        if let Some(staged) = self.staged_path.take() {
            remove_if_exists(&staged, "remove staged binary")?;
        }
        if self.remove_backup_on_commit
            && let Some(backup) = self.backup_path.take()
        {
            remove_if_exists(&backup, "remove rollback backup")?;
        }
        Ok(())
    }

    /// Explicitly roll back the swap and surface any filesystem failure instead of swallowing it.
    pub fn rollback(mut self) -> Result<(), UpdaterError> {
        self.committed = true;
        self.perform_rollback()
    }

    /// Clean up staging/backup files when the swap failed before modifying `target_path`.
    ///
    /// Never deletes the backup if `target_path` was expected to exist and is now missing.
    pub(super) fn abort_before_swap(mut self, target_existed: bool) {
        self.committed = true;
        if let Some(staged) = self.staged_path.take() {
            let _ = fs::remove_file(staged);
        }
        if target_existed && !self.target_path.exists() {
            // Preserve backup and attempt restoration rather than deleting the only copy.
            if let Err(err) = self.perform_rollback() {
                tracing::warn!(target: "goat2_host_service::service::updater", %err, target = %self.target_path.display(), "rollback after failed swap failed; backup preserved if present");
            }
            return;
        }
        if let Some(backup) = self.backup_path.take() {
            let _ = fs::remove_file(backup);
        }
    }

    pub(super) fn clear_staged(&mut self) {
        self.staged_path = None;
    }

    pub(super) fn perform_rollback(&mut self) -> Result<(), UpdaterError> {
        if let Some(staged) = self.staged_path.take() {
            let _ = fs::remove_file(&staged);
        }
        if let Some(backup) = self.backup_path.take() {
            replace_file_atomically(&backup, &self.target_path).map_err(|source| {
                UpdaterError::Io {
                    action: "restore rollback backup",
                    source,
                }
            })?;
            sync_parent_dir(&self.target_path);
        } else {
            remove_if_exists(&self.target_path, "remove unverified target")?;
            sync_parent_dir(&self.target_path);
        }
        Ok(())
    }
}

impl Drop for UpdateRollbackGuard {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if let Err(err) = self.perform_rollback() {
            tracing::warn!(target: "goat2_host_service::service::updater", %err, target = %self.target_path.display(), "automatic update rollback failed on drop");
        }
    }
}

/// Fail-closed atomic binary updater with signature verification, TOCTOU-safe staging, and
/// automatic rollback.
#[derive(Debug, Clone, Copy)]
pub struct AtomicBinaryUpdater {
    max_payload_bytes: u64,
    remove_backup_on_commit: bool,
}

impl Default for AtomicBinaryUpdater {
    fn default() -> Self {
        Self {
            max_payload_bytes: DEFAULT_MAX_PAYLOAD_BYTES,
            remove_backup_on_commit: true,
        }
    }
}

impl AtomicBinaryUpdater {
    /// Create an updater with default settings (`512 MiB` max payload, remove backup on commit).
    pub fn new() -> Self {
        Self::default()
    }

    /// Override the maximum accepted payload size in bytes.
    pub fn with_max_payload_bytes(mut self, max_payload_bytes: u64) -> Self {
        self.max_payload_bytes = max_payload_bytes;
        self
    }

    /// Configure whether the temporary rollback backup is deleted after commit (default `true`).
    pub fn with_remove_backup_on_commit(mut self, remove: bool) -> Self {
        self.remove_backup_on_commit = remove;
        self
    }

    /// Validate the manifest, verify its Ed25519 signature, check that the target triple matches, and enforce a strictly
    /// monotonic SemVer upgrade.
    pub fn check_manifest(
        &self,
        manifest: &UpdateManifest,
        keyring: &TrustedKeyring,
        current_version: &str,
        expected_target_triple: &str,
    ) -> Result<(), UpdaterError> {
        verify_manifest_signature_with_limit(manifest, keyring, self.max_payload_bytes)?;
        validate_target_triple(expected_target_triple)?;
        if manifest.target_triple != expected_target_triple {
            return Err(UpdaterError::TargetTripleMismatch {
                expected: expected_target_triple.to_owned(),
                actual: manifest.target_triple.clone(),
            });
        }
        ensure_strict_upgrade(current_version, &manifest.version)
    }

    /// Verify `manifest` against `keyring`, `current_version` (strict SemVer upgrade, blocking
    /// downgrades and replays), and `expected_target_triple` (blocking cross-platform binaries),
    /// stage `candidate_path` beside `target_path`, re-verify exact size and SHA-256 on the staged
    /// file, atomically swap into place with an armed [`UpdateRollbackGuard`], and run
    /// `health_check(target_path)`.
    #[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason the manifest, keyring, version, triple and both paths are each checked here
    pub fn stage_and_apply<F>(
        &self,
        target_path: &Path,
        candidate_path: &Path,
        manifest: &UpdateManifest,
        keyring: &TrustedKeyring,
        current_version: &str,
        expected_target_triple: &str,
        health_check: F,
    ) -> Result<UpdateReceipt, UpdaterError>
    where
        F: FnOnce(&Path) -> Result<(), String>,
    {
        // 1. BEFORE touching disk.
        self.check_manifest(manifest, keyring, current_version, expected_target_triple)?;

        // 2. Validate target_path parent, target_path, and candidate_path (reject symlinks).
        let parent = target_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| UpdaterError::UnsafePath {
                path: target_path.to_path_buf(),
                reason: "target_path must have a parent directory",
            })?;
        let target_name = target_path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty() && !s.contains('/') && !s.contains('\\'))
            .ok_or_else(|| UpdaterError::UnsafePath {
                path: target_path.to_path_buf(),
                reason: "target_path must have a valid UTF-8 file name",
            })?;

        let parent_meta = fs::symlink_metadata(parent).map_err(|source| UpdaterError::Io {
            action: "stat target parent directory",
            source,
        })?;
        if parent_meta.file_type().is_symlink() || !parent_meta.file_type().is_dir() {
            return Err(UpdaterError::UnsafePath {
                path: parent.to_path_buf(),
                reason: "target parent must be a real directory (not a symlink)",
            });
        }

        let target_exists = match fs::symlink_metadata(target_path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(UpdaterError::UnsafePath {
                        path: target_path.to_path_buf(),
                        reason: "symlink target rejected",
                    });
                }
                if !meta.file_type().is_file() {
                    return Err(UpdaterError::UnsafePath {
                        path: target_path.to_path_buf(),
                        reason: "non-regular target file rejected",
                    });
                }
                true
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(source) => {
                return Err(UpdaterError::Io {
                    action: "stat target binary",
                    source,
                });
            }
        };

        let cand_meta =
            fs::symlink_metadata(candidate_path).map_err(|source| UpdaterError::Io {
                action: "stat candidate binary",
                source,
            })?;
        if cand_meta.file_type().is_symlink() {
            return Err(UpdaterError::UnsafePath {
                path: candidate_path.to_path_buf(),
                reason: "symlink candidate rejected",
            });
        }
        if !cand_meta.file_type().is_file() {
            return Err(UpdaterError::UnsafePath {
                path: candidate_path.to_path_buf(),
                reason: "non-regular candidate file rejected",
            });
        }

        // 3. Stage candidate into a unique private file in target_path.parent().
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let staged_path = parent.join(format!(".{target_name}.stage.{nonce}"));
        let stage_res = stage_candidate_file(candidate_path, &staged_path, manifest.size_bytes);
        if let Err(err) = stage_res {
            let _ = fs::remove_file(&staged_path);
            return Err(err);
        }

        // 4. Re-verify exact size + SHA-256 on the staged file on disk (eliminates TOCTOU).
        if let Err(err) = verify_file_sha256(&staged_path, &manifest.sha256, manifest.size_bytes) {
            let _ = fs::remove_file(&staged_path);
            return Err(err);
        }

        // 5. Create same-directory backup of existing target binary (if any).
        let backup_path = if target_exists {
            let path = parent.join(format!(".{target_name}.rollback.{nonce}"));
            if let Err(err) = create_backup_file(target_path, &path) {
                let _ = fs::remove_file(&staged_path);
                let _ = fs::remove_file(&path);
                return Err(err);
            }
            Some(path)
        } else {
            None
        };

        // 6. Arm RAII rollback guard BEFORE atomic swap.
        let mut guard = UpdateRollbackGuard::new(
            target_path.to_path_buf(),
            backup_path,
            Some(staged_path.clone()),
            self.remove_backup_on_commit,
        );

        // Atomic swap into place.
        if let Err(source) = replace_file_atomically(&staged_path, target_path) {
            guard.abort_before_swap(target_exists);
            return Err(UpdaterError::Io {
                action: "atomic swap staged binary into target",
                source,
            });
        }
        guard.clear_staged();
        sync_parent_dir(target_path);

        // 7. Run caller's post-swap health check.
        match health_check(target_path) {
            Ok(()) => {
                // Swap and health check succeeded; backup cleanup failure must not report the live
                // update as failed.
                if let Err(err) = guard.commit() {
                    tracing::warn!(target: "goat2_host_service::service::updater", %err, target = %target_path.display(), "failed to clean up rollback backup after committed update");
                }
                Ok(UpdateReceipt {
                    version: manifest.version.clone(),
                    sha256: manifest.sha256.clone(),
                    size_bytes: manifest.size_bytes,
                    key_id: manifest.key_id.clone(),
                })
            }
            Err(reason) => match guard.rollback() {
                Ok(()) => Err(UpdaterError::HealthCheckFailedRolledBack { reason }),
                Err(rollback_err) => Err(UpdaterError::RollbackFailed {
                    health_check_reason: reason,
                    rollback_error: rollback_err.to_string(),
                }),
            },
        }
    }
}
