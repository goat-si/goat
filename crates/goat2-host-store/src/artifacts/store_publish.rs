use super::*;

impl ArtifactStore {
    /// Steps 5-7: tmp file, publication, durable handoff, transaction B.
    pub(super) fn publish_and_commit(
        &self,
        plan: &Plan,
        intent_id: &str,
        writes_file: bool,
    ) -> Result<Committed, Stop> {
        let root = &self.inner.root;
        let limits = &self.inner.limits;
        let sha = &plan.prepared.sha;
        self.fail(FailPoint::BeforeTmp)?;
        if writes_file {
            let tmp = blobs::tmp_path(root, intent_id);
            blobs::write_tmp(&tmp, &plan.prepared.compressed)
                .map_err(io_err("could not write the artifact blob"))?;
            self.fail(FailPoint::BeforeRename)?;
            let _publish = lock(&self.inner.publish);
            let owned = matches!(blob_row(&self.writer(), sha)?, Some((_, _, true)));
            blobs::publish(root, &tmp, sha, owned, &plan.prepared.compressed)
                .map_err(io_err("could not publish the artifact blob"))?;
        }
        blobs::sync_chain(root, sha)
            .map_err(io_err("could not sync the artifact blob directories"))?;
        self.fail(FailPoint::AfterRename)?;

        // Step 7: transaction B.
        // An update may prune the version a frame shows: no storage call of that frame runs
        // across the commit (P1-C review r2). Same order as delete: KV gate, then the writer.
        let _kv_gate = matches!(plan.target, Target::Update { .. }).then(|| {
            self.inner
                .kv_gate
                .write()
                .unwrap_or_else(|p| p.into_inner())
        });
        let mut conn = self.writer();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        let now = self.now();
        if let Some(key) = &plan.key
            && let Some(hit) = ledger_lookup(&tx, key, &plan.payload_sha256, now, limits)?
        {
            return Ok(Committed::Ledger(hit));
        }
        let previous = check_target(&tx, &plan.target, limits)?;
        match blob_row(&tx, sha)? {
            Some((_, _, true)) => {
                tx.execute(
                    "UPDATE blobs SET ref_count = ref_count + 1, unreferenced_at_ms = NULL WHERE blob_sha256 = ?1",
                    params![sha],
                )
                .map_err(sql)?;
            }
            // GC marked the row deleting and may have unlinked its file; this writer published
            // its own file after that (publication waits for GC's publish lock), so revive it.
            Some((_, _, false)) if writes_file => {
                tx.execute(
                    "UPDATE blobs SET state = 'live', ref_count = 1, unreferenced_at_ms = NULL, stored_bytes = ?2, raw_bytes = ?3 WHERE blob_sha256 = ?1",
                    params![sha, to_i64(plan.prepared.compressed.len() as u64), to_i64(plan.prepared.raw_bytes)],
                )
                .map_err(sql)?;
            }
            None if writes_file => {
                tx.execute(
                    "INSERT INTO blobs (blob_sha256, stored_bytes, raw_bytes, ref_count, created_at_ms) VALUES (?1, ?2, ?3, 1, ?4)",
                    params![sha, to_i64(plan.prepared.compressed.len() as u64), to_i64(plan.prepared.raw_bytes), to_i64(now)],
                )
                .map_err(sql)?;
            }
            // A dedup intent pins its live blob row against GC; anything else breaks that invariant.
            _ => return Err(err(Code::Corrupt, "deduplicated blob row disappeared").into()),
        }
        let stored_bytes = blob_row(&tx, sha)?.map_or(0, |(stored, _, _)| stored);
        let (artifact_id, version) = match &plan.target {
            Target::Create {
                artifact_id,
                title,
                kind,
                project_id,
                thread_id,
                origin,
                capabilities,
                labels,
            } => {
                let version_id = new_version_id();
                let title_key = schema_v5::title_key(title);
                let (purpose, purpose_source, rule) = match &labels.purpose {
                    Some(purpose) => (purpose.clone(), "agent", None),
                    None => {
                        let interactive = plan.prepared.interactive || capabilities.storage;
                        let (purpose, rule) = purpose::classify(&title_key, kind, interactive);
                        (purpose, "rule", Some(rule))
                    }
                };
                let (source_kind, source_id) = match (&labels.bot_id, thread_id) {
                    (Some(bot), _) => ("bot", Some(bot.as_str())),
                    (None, Some(thread)) => ("thread", Some(thread.as_str())),
                    (None, None) => ("person", None),
                };
                tx.execute(
                    "INSERT INTO artifacts (artifact_id, title, kind, status, project_id, thread_id, latest_version, latest_version_id, capabilities_json, created_at_ms, updated_at_ms, origin, title_key, source_kind, source_id, purpose, purpose_source, purpose_rule) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                    params![
                        artifact_id.as_str(),
                        title,
                        kind.as_str(),
                        ArtifactStatus::Active.as_str(),
                        project_id,
                        thread_id.as_ref().map(ThreadId::as_str),
                        version_id.as_str(),
                        serde_json::to_string(capabilities).unwrap_or_else(|_| "{}".into()),
                        to_i64(now),
                        origin.as_str(),
                        title_key,
                        source_kind,
                        source_id,
                        purpose.as_str(),
                        purpose_source,
                        rule,
                    ],
                )
                .map_err(sql)?;
                insert_version(
                    &tx,
                    artifact_id,
                    1,
                    &version_id,
                    sha,
                    &plan.prepared,
                    stored_bytes,
                    ArtifactChange::Create,
                    now,
                )?;
                (artifact_id.clone(), 1u32)
            }
            Target::Update {
                artifact_id,
                change,
                ..
            } => {
                let next = previous + 1;
                let version_id = new_version_id();
                insert_version(
                    &tx,
                    artifact_id,
                    next,
                    &version_id,
                    sha,
                    &plan.prepared,
                    stored_bytes,
                    change.clone(),
                    now,
                )?;
                tx.execute(
                    "UPDATE artifacts SET latest_version = ?2, latest_version_id = ?3, updated_at_ms = ?4 WHERE artifact_id = ?1",
                    params![artifact_id.as_str(), next, version_id.as_str(), to_i64(now)],
                )
                .map_err(sql)?;
                let row = library_write::load_rule_input(&tx, artifact_id)?;
                if let Some(row) = row {
                    library_write::store_rule(&tx, &row, plan.prepared.interactive)?;
                }
                (artifact_id.clone(), next)
            }
        };
        let pruned = prune_rolling(&tx, &artifact_id, limits.max_rolling_versions)?;
        stamp_unreferenced(&tx, now)?;
        let artifact = load_artifact(&tx, &artifact_id)?
            .ok_or_else(|| err(Code::Corrupt, "artifact row disappeared"))?;
        let version_record = load_version(&tx, &artifact_id, version)?
            .ok_or_else(|| err(Code::Corrupt, "version row disappeared"))?;
        search::store_digest(
            &tx,
            artifact_id.as_str(),
            version_record.version_id.as_str(),
            &plan.prepared.digest,
        )?;
        let outcome = WriteOutcome {
            artifact,
            version: version_record,
            replayed: false,
        };
        if let Some(key) = &plan.key {
            ledger_insert(&tx, key, &plan.payload_sha256, &outcome, now, limits)?;
        }
        tx.execute(
            "DELETE FROM pending_blob_writes WHERE intent_id = ?1",
            params![intent_id],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)?;
        Ok(Committed::Done(outcome, pruned > 0))
    }

    /// The abort path (design section 5): always remove this writer's tmp file, remove the final
    /// file when nothing else names the hash, then drop the intent (or mark it `aborted` when an
    /// unlink failed, keeping its bytes counted). Errors leave the intent for recovery.
    pub(super) fn abort(&self, intent_id: &str, sha: &str) {
        let root = &self.inner.root;
        let mut unlinked = self.unlink_checked(&blobs::tmp_path(root, intent_id));
        let _publish = lock(&self.inner.publish);
        let mut conn = self.writer();
        let Ok(tx) = conn.transaction_with_behavior(TransactionBehavior::Immediate) else {
            return;
        };
        let Ok(shared) = hash_in_use(&tx, sha, Some(intent_id)) else {
            return;
        };
        if !shared {
            unlinked &= self.unlink_checked(&blobs::final_path(root, sha));
        }
        let statement = if unlinked {
            "DELETE FROM pending_blob_writes WHERE intent_id = ?1"
        } else {
            "UPDATE pending_blob_writes SET state = 'aborted' WHERE intent_id = ?1"
        };
        if tx.execute(statement, params![intent_id]).is_ok() {
            let _ = tx.commit();
        }
    }

    /// Unlinks a file (missing is success); false when it failed (or a test injected a failure).
    pub(super) fn unlink_checked(&self, path: &Path) -> bool {
        #[cfg(test)]
        if self
            .inner
            .fail
            .as_ref()
            .is_some_and(|f| f(FailPoint::AbortUnlink) == FailAction::FailIo)
        {
            return false;
        }
        blobs::remove_if_exists(path).is_ok()
    }

    pub(super) fn after_write(&self) {
        let n = self
            .inner
            .writes_since_maintenance
            .fetch_add(1, Ordering::Relaxed)
            + 1;
        if n >= MAINTENANCE_INTERVAL {
            self.maintain_after_commit();
        }
    }

    pub(super) fn maintain_after_commit(&self) {
        let _ = self.gc();
        self.inner
            .writes_since_maintenance
            .store(0, Ordering::Relaxed);
        let conn = self.writer();
        let _ = sqlite::maintain_commit(&conn, &self.inner.db_path);
        let _ = sqlite::harden_files(&self.inner.db_path);
    }

    /// GC (design section 5, P1-C section 6): releases `aborted` intents whose files can now go
    /// and unlinks blobs that no version and no intent names and that lost their last version at
    /// least [ArtifactLimits::blob_gc_grace_ms] ago. Returns how many blob rows it removed.
    pub(super) fn gc(&self) -> Result<u64, Stop> {
        let root = &self.inner.root;
        let cutoff = to_i64(
            self.now()
                .saturating_sub(self.inner.limits.blob_gc_grace_ms),
        );
        let _gate = self.inner.gate.write().unwrap_or_else(|p| p.into_inner());
        let _publish = lock(&self.inner.publish);
        let mut conn = self.writer();
        // Aborted intents.
        let aborted: Vec<(String, String)> = {
            let mut stmt = conn
                .prepare("SELECT intent_id, blob_sha256 FROM pending_blob_writes WHERE state = 'aborted'")
                .map_err(sql)?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(sql)?
                .collect::<Result<_, _>>()
                .map_err(sql)?
        };
        for (intent_id, sha) in aborted {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            let mut ok = blobs::remove_if_exists(&blobs::tmp_path(root, &intent_id)).is_ok();
            if !hash_in_use(&tx, &sha, Some(&intent_id))? {
                ok &= self.gc_unlink(&blobs::final_path(root, &sha))?;
            }
            if ok {
                tx.execute(
                    "DELETE FROM pending_blob_writes WHERE intent_id = ?1",
                    params![intent_id],
                )
                .map_err(sql)?;
            }
            tx.commit().map_err(sql)?;
        }
        // Unreferenced blobs, in two steps so a row never claims a file that is gone while it
        // still looks live: mark it `deleting` (still counted, never a dedup target), unlink,
        // then drop the row. A failure between the steps leaves a counted `deleting` row that
        // the next pass (or open) finishes, or that a writer of the same text revives. Marking
        // checks the version rows themselves, not only the counter, and waits out the grace.
        let zero: Vec<String> = {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT blob_sha256 FROM blobs WHERE {COLLECTABLE}"
                ))
                .map_err(sql)?;
            stmt.query_map(params![cutoff], |r| r.get(0))
                .map_err(sql)?
                .collect::<Result<_, _>>()
                .map_err(sql)?
        };
        let mut removed = 0;
        for sha in zero {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            let marked = tx
                .execute(
                    &format!("UPDATE blobs SET state = 'deleting' WHERE blob_sha256 = ?2 AND {COLLECTABLE}"),
                    params![cutoff, sha],
                )
                .map_err(sql)?;
            tx.commit().map_err(sql)?;
            if marked == 0 || !self.gc_unlink(&blobs::final_path(root, &sha))? {
                continue;
            }
            self.fail(FailPoint::GcAfterUnlink)?;
            let dropped = conn
                .execute(
                    "DELETE FROM blobs WHERE blob_sha256 = ?1 AND state = 'deleting' AND NOT EXISTS (SELECT 1 FROM pending_blob_writes p WHERE p.blob_sha256 = ?1)",
                    params![sha],
                )
                .map_err(sql)?;
            removed += dropped as u64;
        }
        Ok(removed)
    }

    pub(super) fn gc_unlink(&self, path: &Path) -> Result<bool, Stop> {
        #[cfg(test)]
        if let Some(f) = self.inner.fail.as_ref() {
            match f(FailPoint::GcUnlink) {
                FailAction::FailIo => return Ok(false),
                FailAction::Crash => return Err(Stop::Crash),
                FailAction::Exit => std::process::exit(77),
                FailAction::Continue => {}
            }
        }
        Ok(blobs::remove_if_exists(path).is_ok())
    }

    /// WAL and space maintenance: GC, `incremental_vacuum`, checkpoints (design section 6).
    pub fn maintain(&self) -> MaintenanceReport {
        let _ = self.gc();
        self.inner
            .writes_since_maintenance
            .store(0, Ordering::Relaxed);
        let report = {
            let conn = self.writer();
            sqlite::maintain(&conn, &self.inner.db_path)
        };
        let _ = sqlite::harden_files(&self.inner.db_path);
        report
    }

    // ---------- metadata ----------

    /// Clears `thread_id` on every artifact of a thread deleted for good; keeps everything else.
    /// Returns how many artifacts it detached.
    pub fn detach_thread(&self, thread_id: &ThreadId) -> Result<u64, ArtifactStoreError> {
        let _permit = self.inner.writes.try_acquire()?;
        let conn = self.writer();
        let n = conn
            .execute(
                "UPDATE artifacts SET thread_id = NULL, source_id = IIF(source_kind = 'thread', NULL, source_id) WHERE thread_id = ?1",
                params![thread_id.as_str()],
            )
            .map_err(sql)?;
        Ok(n as u64)
    }

    /// The artifacts that point at a thread.
    pub fn artifacts_of(
        &self,
        thread_id: &ThreadId,
    ) -> Result<Vec<ArtifactId>, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        let conn = self.reader()?;
        let mut stmt = conn
            .prepare("SELECT artifact_id FROM artifacts WHERE thread_id = ?1")
            .map_err(sql)?;
        stmt.query_map(params![thread_id.as_str()], |r| {
            r.get::<_, String>(0).map(ArtifactId::new)
        })
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)
    }

    /// The distinct threads artifacts still point at (the host detaches the ones that are gone).
    pub fn thread_ids(&self) -> Result<Vec<ThreadId>, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        let conn = self.reader()?;
        let mut stmt = conn
            .prepare("SELECT DISTINCT thread_id FROM artifacts WHERE thread_id IS NOT NULL ORDER BY thread_id")
            .map_err(sql)?;
        stmt.query_map([], |r| r.get::<_, String>(0).map(ThreadId::new))
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)
    }
}
