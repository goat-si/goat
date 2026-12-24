use super::*;

impl ArtifactStore {
    /// Deletes an artifact for good: its row and every version (pinned ones too), in one
    /// transaction, then GC unlinks the blobs no other version names. A version a later phase
    /// holds (share, offline snapshot) keeps the whole artifact (`invalid_request`). Returns the
    /// record as it was. Earlier request-ledger answers stay replayable (design section 7).
    pub fn delete(&self, req: &DeleteArtifact) -> Result<DeleteOutcome, ArtifactStoreError> {
        let _permit = self.inner.writes.try_acquire()?;
        // No storage call runs while the artifact and its storage file go (P1-C).
        #[cfg(test)]
        self.inner.kv_gate_waiters.fetch_add(1, Ordering::SeqCst);
        let kv_gate = self
            .inner
            .kv_gate
            .write()
            .unwrap_or_else(|p| p.into_inner());
        if !req.artifact_id.is_well_formed() || req.expected_version == Some(0) {
            return Err(err(Code::InvalidRequest, "invalid artifact delete"));
        }
        if let Some(key) = &req.request {
            validate_key(key)?;
        }
        let key = ledger_key(&req.request, "delete");
        let payload_sha256 = payload_hash(&serde_json::json!([
            "delete",
            req.artifact_id.as_str(),
            req.expected_version
        ]));
        let record = {
            let mut conn = self.writer();
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            let now = self.now();
            // The ledger comes first, so a retry of a committed delete replays instead of
            // answering not_found.
            if let Some(key) = &key
                && let Some(row) = ledger_row(&tx, key, &payload_sha256, now, &self.inner.limits)?
            {
                let artifact: ArtifactRecord = serde_json::from_str(&row?)
                    .map_err(|_| err(Code::Corrupt, "bad request ledger row"))?;
                tx.execute(
                    "UPDATE request_ledger SET last_used_at_ms = ?5 WHERE host_id = ?1 AND caller_scope = ?2 AND op_kind = ?3 AND client_request_id = ?4",
                    params![key.host_id, key.caller_scope, key.op_kind, key.client_request_id, to_i64(now)],
                )
                .map_err(sql)?;
                tx.commit().map_err(sql)?;
                return Ok(DeleteOutcome {
                    artifact,
                    replayed: true,
                });
            }
            let record = load_artifact(&tx, &req.artifact_id)?
                .ok_or_else(|| err(Code::NotFound, "artifact not found"))?;
            if req
                .expected_version
                .is_some_and(|expected| expected != record.latest_version)
            {
                return Err(err(
                    Code::VersionConflict,
                    "expected version is not the latest",
                ));
            }
            let held: bool = tx
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM artifact_versions WHERE artifact_id = ?1 AND hold_count > 0)",
                    params![req.artifact_id.as_str()],
                    |r| r.get(0),
                )
                .map_err(sql)?;
            if held {
                return Err(err(
                    Code::InvalidRequest,
                    "a version of this artifact is held",
                ));
            }
            tx.execute(
                "UPDATE blobs SET ref_count = ref_count - (SELECT COUNT(*) FROM artifact_versions v WHERE v.artifact_id = ?1 AND v.blob_sha256 = blobs.blob_sha256) WHERE blob_sha256 IN (SELECT blob_sha256 FROM artifact_versions WHERE artifact_id = ?1)",
                params![req.artifact_id.as_str()],
            )
            .map_err(sql)?;
            stamp_unreferenced(&tx, now)?;
            tx.execute(
                "DELETE FROM artifact_versions WHERE artifact_id = ?1",
                params![req.artifact_id.as_str()],
            )
            .map_err(sql)?;
            tx.execute(
                "DELETE FROM artifacts WHERE artifact_id = ?1",
                params![req.artifact_id.as_str()],
            )
            .map_err(sql)?;
            if let Some(key) = &key {
                let json = serde_json::to_string(&record)
                    .map_err(|_| err(Code::Corrupt, "could not encode a delete result"))?;
                ledger_insert_json(&tx, key, &payload_sha256, &json, now, &self.inner.limits)?;
            }
            tx.commit().map_err(sql)?;
            record
        };
        // Its storage goes with it (a failure leaves an orphan the next open sweeps).
        let _ = self.inner.kv.remove_artifact(&req.artifact_id);
        drop(kv_gate);
        // Unreferenced blobs past their grace go now (none of this delete's: their grace just
        // started); a failed pass leaves counted rows the next pass finishes.
        let _ = self.gc();
        self.after_write();
        Ok(DeleteOutcome {
            artifact: record,
            replayed: false,
        })
    }

    /// Pins a version so retention never prunes it; the pin past the per-artifact cap is refused.
    pub fn pin_version(
        &self,
        artifact_id: &ArtifactId,
        version: u32,
    ) -> Result<(), ArtifactStoreError> {
        self.set_pinned(artifact_id, version, true)
    }

    /// Unpins a version; it becomes rolling again and the next write may prune it.
    pub fn unpin_version(
        &self,
        artifact_id: &ArtifactId,
        version: u32,
    ) -> Result<(), ArtifactStoreError> {
        self.set_pinned(artifact_id, version, false)
    }

    /// The record and its retained versions, newest first (the UI's `artifact_get` answer).
    pub fn detail(
        &self,
        artifact_id: &ArtifactId,
    ) -> Result<ArtifactDetailValue, ArtifactStoreError> {
        let artifact = self.get(artifact_id)?;
        let mut versions = self.versions(artifact_id)?;
        versions.reverse();
        Ok(ArtifactDetailValue { artifact, versions })
    }

    /// Changes the title without creating a version.
    pub fn rename(
        &self,
        artifact_id: &ArtifactId,
        title: &str,
    ) -> Result<ArtifactDetailValue, ArtifactStoreError> {
        let title = validate_title(title)?;
        let _permit = self.inner.writes.try_acquire()?;
        {
            let conn = self.writer();
            let changed = conn
                .execute(
                    "UPDATE artifacts SET title = ?2, updated_at_ms = ?3, title_key = ?4, purpose_rule = NULL WHERE artifact_id = ?1",
                    params![artifact_id.as_str(), title, to_i64(self.now()), schema_v5::title_key(&title)],
                )
                .map_err(sql)?;
            if changed == 0 {
                return Err(err(Code::NotFound, "artifact not found"));
            }
        }
        self.apply_rules(artifact_id);
        self.detail(artifact_id)
    }

    /// Changes the bookmark without changing the updated time or creating a version.
    pub fn set_starred(
        &self,
        artifact_id: &ArtifactId,
        starred: bool,
    ) -> Result<ArtifactDetailValue, ArtifactStoreError> {
        let _permit = self.inner.writes.try_acquire()?;
        {
            let conn = self.writer();
            let changed = conn
                .execute(
                    "UPDATE artifacts SET starred = ?2 WHERE artifact_id = ?1",
                    params![artifact_id.as_str(), starred],
                )
                .map_err(sql)?;
            if changed == 0 {
                return Err(err(Code::NotFound, "artifact not found"));
            }
        }
        self.detail(artifact_id)
    }

    /// Pins or unpins one version (`artifact_set_pinned`, the 25-pin cap applies), then answers
    /// [Self::detail].
    pub fn set_pinned_detail(
        &self,
        artifact_id: &ArtifactId,
        version: u32,
        pinned: bool,
    ) -> Result<ArtifactDetailValue, ArtifactStoreError> {
        self.set_pinned(artifact_id, version, pinned)?;
        self.detail(artifact_id)
    }

    pub(super) fn set_pinned(
        &self,
        artifact_id: &ArtifactId,
        version: u32,
        pinned: bool,
    ) -> Result<(), ArtifactStoreError> {
        let _permit = self.inner.writes.try_acquire()?;
        let mut conn = self.writer();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        let row = load_version(&tx, artifact_id, version)?
            .ok_or_else(|| err(Code::NotFound, "artifact version not found"))?;
        if row.pinned == pinned {
            return Ok(());
        }
        if pinned {
            let count: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM artifact_versions WHERE artifact_id = ?1 AND pinned = 1",
                    params![artifact_id.as_str()],
                    |r| r.get(0),
                )
                .map_err(sql)?;
            if to_u64(count) >= u64::from(self.inner.limits.max_pinned_versions) {
                return Err(err(
                    Code::PinnedVersionLimitExceeded,
                    "this artifact has the most pinned versions allowed",
                ));
            }
        }
        tx.execute(
            "UPDATE artifact_versions SET pinned = ?3 WHERE artifact_id = ?1 AND version = ?2",
            params![artifact_id.as_str(), version, pinned],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)
    }
}
