use super::super::*;
use super::PENDING_L1_MAX_AGE_DAYS;

impl MemoryDreamEngine {
    /// At startup expire proposals past [`PENDING_L1_MAX_AGE_DAYS`] or with changed base
    /// hashes. Preserve fresh entries and `cleanupMigration`, removing the file if empty.
    /// Return `Ok(Vec::new())` without waiting if the proposal lock is busy.
    pub fn expire_stale_pending_l1_approvals_sync(&self) -> Result<Vec<String>, MemoryError> {
        let Ok(_guard) = self.pending_l1_lock.try_lock() else {
            return Ok(Vec::new());
        };
        self.expire_stale_pending_l1_locked_at(Utc::now())
    }

    /// Expires stale items relative to `now`; the caller holds `pending_l1_lock`.
    pub(super) fn expire_stale_pending_l1_locked_at(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<String>, MemoryError> {
        let (items, cleanup_migration) = self.read_pending_l1_envelope()?;
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let max_age = chrono::Duration::days(PENDING_L1_MAX_AGE_DAYS);
        let mut surviving = Vec::with_capacity(items.len());
        let mut expired = Vec::new();
        for item in items {
            let target_path = item.path.as_deref().unwrap_or("MEMORY.md");
            if !matches!(target_path, "MEMORY.md" | "USER.md") {
                expired.push(format!("{target_path}@{}", item.run_id));
                continue;
            }
            let age_expired = DateTime::parse_from_rfc3339(&item.at)
                .is_ok_and(|at| now.signed_duration_since(at.with_timezone(&Utc)) > max_age);
            if age_expired {
                expired.push(format!("{target_path}@{} (age>7d)", item.run_id));
                continue;
            }
            let abs = resolve_no_symlinks(&self.memory_root, Path::new(target_path))?;
            let current_content = match fs::read_to_string(&abs) {
                Ok(text) => text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(MemoryError::Io(e)),
            };
            let current_sha = sha256_str_hex(&current_content);
            if current_sha != item.base_sha256 {
                expired.push(format!("{target_path}@{}", item.run_id));
            } else {
                surviving.push(item);
            }
        }
        if !expired.is_empty() {
            self.write_pending_l1_approvals(&surviving, cleanup_migration)?;
            tracing::info!(
                expired = ?expired,
                remaining = surviving.len(),
                "auto-expired stale pending L1 dreaming approval(s)"
            );
        }
        Ok(expired)
    }

    /// Like [`Self::expire_stale_pending_l1_approvals_sync`], but waits for a busy proposal lock,
    /// and marks `MemoryService` status dirty when any stale approval was cleared.
    pub async fn expire_stale_pending_l1_approvals(
        &self,
        service: &MemoryService,
    ) -> Result<Vec<String>, MemoryError> {
        self.expire_stale_pending_l1_approvals_at(service, Utc::now())
            .await
    }

    /// Expires stale pending L1 approvals relative to an explicit `now` timestamp.
    pub async fn expire_stale_pending_l1_approvals_at(
        &self,
        service: &MemoryService,
        now: DateTime<Utc>,
    ) -> Result<Vec<String>, MemoryError> {
        let expired = {
            let _guard = self.lock_pending_l1().await;
            self.expire_stale_pending_l1_locked_at(now)?
        };
        if !expired.is_empty() {
            service.mark_status_dirty();
        }
        Ok(expired)
    }

    /// On-disk envelope supporting both legacy single-object `.dream/pending_l1_approval.json`
    /// and multi-file L1 approvals (`MEMORY.md` + `USER.md`) with optional cleanup-migration flag.
    pub(in super::super) fn read_pending_l1_envelope(
        &self,
    ) -> Result<(Vec<PendingL1Approval>, bool), MemoryError> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum StoredPending {
            Multi {
                items: Vec<PendingL1Approval>,
                #[serde(default, rename = "cleanupMigration")]
                cleanup_migration: bool,
            },
            Single(PendingL1Approval),
        }
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(DREAM_PENDING_L1_REL_PATH))?;
        match fs::read_to_string(&abs) {
            Ok(raw) if !raw.trim().is_empty() => match serde_json::from_str::<StoredPending>(&raw)?
            {
                StoredPending::Multi {
                    items,
                    cleanup_migration,
                } => Ok((items, cleanup_migration)),
                StoredPending::Single(item) => Ok((vec![item], false)),
            },
            Ok(_) => Ok((Vec::new(), false)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Vec::new(), false)),
            Err(e) => Err(MemoryError::Io(e)),
        }
    }

    pub(in super::super) fn read_pending_l1_approvals(
        &self,
    ) -> Result<Vec<PendingL1Approval>, MemoryError> {
        Ok(self.read_pending_l1_envelope()?.0)
    }

    /// Writes pending L1 approvals atomically (single non-migration item serialized as the legacy
    /// object for backwards compatibility; multi-file or cleanup-migration items serialized with
    /// the envelope `{ "items": [...], "cleanupMigration": ... }`).
    pub(in super::super) fn write_pending_l1_approvals(
        &self,
        items: &[PendingL1Approval],
        cleanup_migration: bool,
    ) -> Result<(), MemoryError> {
        ensure_dir_no_symlinks(&self.memory_root, Path::new(WATERMARK_DIR))?;
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(DREAM_PENDING_L1_REL_PATH))?;
        if items.is_empty() {
            match fs::remove_file(&abs) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(MemoryError::Io(e)),
            }
        }
        let bytes = if items.len() == 1 && !cleanup_migration {
            serde_json::to_vec_pretty(&items[0])?
        } else {
            serde_json::to_vec_pretty(&serde_json::json!({
                "items": items,
                "cleanupMigration": cleanup_migration,
            }))?
        };
        atomic_write_bytes_no_symlinks(&abs, &bytes)
    }

    /// Loads the primary pending L1 approval staged by dreaming (`MEMORY.md` first if present).
    pub(in super::super) fn read_pending_l1_approval(
        &self,
    ) -> Result<Option<PendingL1Approval>, MemoryError> {
        Ok(self.read_pending_l1_approvals()?.into_iter().next())
    }

    /// Waits for the proposal lock. Every writer of `.dream/pending_l1_approval.json` (commit,
    /// approve, dismiss, expiry) holds it, so their read-check-write steps never interleave. A
    /// busy lock is never an error: it used to surface as a false "revision mismatch" (2026-12-21).
    pub(in super::super) async fn lock_pending_l1(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.pending_l1_lock.lock().await
    }

    /// Loads the primary staged L1 approval without taking the lock: writers replace the file
    /// atomically, so a reader sees it before or after a write, never a partial one.
    pub fn pending_l1_approval(&self) -> Result<Option<PendingL1Approval>, MemoryError> {
        self.read_pending_l1_approval()
    }

    /// Loads all staged L1 dreaming approvals (`MEMORY.md` and/or `USER.md`) without taking the
    /// lock (see [`Self::pending_l1_approval`]). An approve in flight may already have written its
    /// L1 file; use [`Self::pending_l1_approvals_settled`] when that matters.
    pub fn pending_l1_approvals(&self) -> Result<Vec<PendingL1Approval>, MemoryError> {
        self.read_pending_l1_approvals()
    }

    /// Loads the staged approvals after any approve, dismiss or commit in flight has finished, so
    /// the proposals and the L1 files on disk belong to the same state.
    pub(in super::super) async fn pending_l1_approvals_settled(
        &self,
    ) -> Result<Vec<PendingL1Approval>, MemoryError> {
        let _guard = self.lock_pending_l1().await;
        self.read_pending_l1_approvals()
    }

    /// Dismisses a proposal using the existing UI's no-op behavior for a stale run id.
    pub async fn dismiss_pending_l1(
        &self,
        expected_run_id: Option<String>,
    ) -> Result<bool, MemoryError> {
        Ok(self
            .dismiss_pending_l1_inner(expected_run_id.as_deref(), false)
            .await?
            .is_some())
    }

    /// Dismisses a proposal and returns its run id, reporting a mismatched id as a conflict.
    pub async fn dismiss_pending_l1_matching(
        &self,
        expected_run_id: Option<&str>,
    ) -> Result<Option<String>, MemoryError> {
        self.dismiss_pending_l1_inner(expected_run_id, true).await
    }

    pub(in super::super) async fn dismiss_pending_l1_inner(
        &self,
        expected_run_id: Option<&str>,
        conflict_on_mismatch: bool,
    ) -> Result<Option<String>, MemoryError> {
        let _guard = self.lock_pending_l1().await;
        let Some(pending) = self.read_pending_l1_approval()? else {
            return Ok(None);
        };
        if expected_run_id.is_some_and(|id| id != pending.run_id) {
            if conflict_on_mismatch {
                return Err(MemoryError::Conflict {
                    current_revision: pending.run_id,
                    current_content: pending.proposed_content,
                });
            }
            return Ok(None);
        }
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(DREAM_PENDING_L1_REL_PATH))?;
        match fs::remove_file(&abs) {
            Ok(()) => Ok(Some(pending.run_id)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(MemoryError::Io(e)),
        }
    }
}
