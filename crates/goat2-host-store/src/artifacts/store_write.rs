use super::*;

impl ArtifactStore {
    /// [ArtifactStore::create] with the ledger `opKind` `create` and the payload of its fields, or
    /// an explicit `(op_kind, payload_sha256)` override (used by `promote` and path-based `create`).
    pub(super) fn create_keyed(
        &self,
        req: CreateArtifact,
        keyed_override: Option<(&'static str, String)>,
    ) -> Result<WriteOutcome, ArtifactStoreError> {
        let _permit = self.inner.writes.try_acquire()?;
        let title = validate_title(&req.title)?;
        if let Some(key) = &req.request {
            validate_key(key)?;
        }
        if req.project_id.as_deref().is_some_and(|p| !valid_scope(p))
            || req
                .thread_id
                .as_ref()
                .is_some_and(|t| !valid_scope(t.as_str()))
            || !req.kind.is_known()
            || !req.origin.is_known()
            || req.labels.purpose.as_ref().is_some_and(|p| !p.is_known())
            || req
                .labels
                .bot_id
                .as_deref()
                .is_some_and(|b| !valid_scope(b))
        {
            return Err(err(Code::InvalidRequest, "invalid artifact fields"));
        }
        // The bridges a frame can have. Links and offline copies are a person's, never declared.
        let caps = req.capabilities;
        if caps.offline_snapshot || caps.share || (caps.ai && req.kind != ArtifactKind::Html) {
            return Err(err(
                Code::InvalidRequest,
                "only storage, and ai for html, can be declared",
            ));
        }
        self.check_text(&req.text)?;
        let (key, payload_sha256) = match keyed_override {
            Some((op_kind, payload)) => (ledger_key(&req.request, op_kind), payload),
            None => (
                ledger_key(&req.request, "create"),
                create_payload(&req, &title),
            ),
        };
        if let Some(key) = &key {
            let conn = self.reader()?;
            if let Some(hit) =
                ledger_lookup(&conn, key, &payload_sha256, self.now(), &self.inner.limits)?
            {
                drop(conn);
                return self.finish_replay(key, hit);
            }
        }
        let prepared = Prepared::new(&req.kind, &req.text)?;
        let plan = Plan {
            key,
            payload_sha256,
            target: Target::Create {
                artifact_id: ArtifactId::new(format!("{}{}", ArtifactId::PREFIX, new_hex_id())),
                title,
                kind: req.kind,
                project_id: req.project_id,
                thread_id: req.thread_id,
                origin: req.origin,
                capabilities: req.capabilities,
                labels: req.labels,
            },
            prepared,
        };
        self.commit_write(plan).map_err(ArtifactStoreError::from)
    }

    /// Adds a version to an artifact, made from `expected_version`.
    pub fn update(&self, req: UpdateArtifact) -> Result<WriteOutcome, ArtifactStoreError> {
        self.update_keyed(req, None)
    }

    pub(super) fn update_keyed(
        &self,
        req: UpdateArtifact,
        payload_override: Option<String>,
    ) -> Result<WriteOutcome, ArtifactStoreError> {
        let _permit = self.inner.writes.try_acquire()?;
        if let Some(key) = &req.request {
            validate_key(key)?;
        }
        if !req.artifact_id.is_well_formed() || req.expected_version == 0 {
            return Err(err(Code::InvalidRequest, "invalid artifact update"));
        }
        match &req.edit {
            ArtifactEdit::Patch { old_text, new_text } => {
                if old_text.is_empty() {
                    return Err(err(Code::InvalidRequest, "patch text is empty"));
                }
                self.check_text(old_text)?;
                self.check_text(new_text)?;
            }
            ArtifactEdit::Replace { text } => self.check_text(text)?,
            ArtifactEdit::Restore { version } if *version == 0 => {
                return Err(err(Code::InvalidRequest, "invalid restore version"));
            }
            ArtifactEdit::Restore { .. } => {}
        }
        let key = ledger_key(&req.request, "update");
        let payload_sha256 = payload_override.unwrap_or_else(|| update_payload(&req));
        // Step 2: the ledger, the latest version and the patch base in one snapshot.
        let (kind, text, change) = {
            let _gate = self.inner.gate.read().unwrap_or_else(|p| p.into_inner());
            let mut conn = self.reader()?;
            let tx = conn.transaction().map_err(sql)?;
            if let Some(key) = &key
                && let Some(hit) =
                    ledger_lookup(&tx, key, &payload_sha256, self.now(), &self.inner.limits)?
            {
                drop(tx);
                drop(conn);
                drop(_gate);
                return self.finish_replay(key, hit);
            }
            let artifact = load_artifact(&tx, &req.artifact_id)?
                .ok_or_else(|| err(Code::NotFound, "artifact not found"))?;
            if artifact.latest_version != req.expected_version {
                return Err(err(
                    Code::VersionConflict,
                    "expected version is not the latest",
                ));
            }
            let (text, change) = match req.edit {
                ArtifactEdit::Replace { text } => (text, ArtifactChange::Replace),
                ArtifactEdit::Restore { version } => {
                    let version = load_version(&tx, &req.artifact_id, version)?
                        .ok_or_else(|| err(Code::NotFound, "artifact version not found"))?;
                    let compressed = self.read_blob_bytes(&version)?;
                    tx.finish().map_err(sql)?;
                    drop(conn);
                    drop(_gate);
                    (
                        decode_text(&self.inner.limits, &version, &compressed)?,
                        ArtifactChange::Restore,
                    )
                }
                ArtifactEdit::Patch { old_text, new_text } => {
                    let version = load_version(&tx, &req.artifact_id, req.expected_version)?
                        .ok_or_else(|| err(Code::Corrupt, "latest version row is missing"))?;
                    let compressed = self.read_blob_bytes(&version)?;
                    tx.finish().map_err(sql)?;
                    drop(conn);
                    drop(_gate);
                    let base = decode_text(&self.inner.limits, &version, &compressed)?;
                    let text =
                        diff::apply_patch(&base, &old_text, &new_text).map_err(|e| match e {
                            diff::PatchError::NotFound => {
                                err(Code::PatchNotFound, "patch text was not found")
                            }
                            diff::PatchError::Ambiguous => {
                                err(Code::PatchAmbiguous, "patch text occurs more than once")
                            }
                        })?;
                    (text, ArtifactChange::Patch)
                }
            };
            (artifact.kind, text, change)
        };
        self.check_text(&text)?;
        let prepared = Prepared::new(&kind, &text)?;
        let plan = Plan {
            key,
            payload_sha256,
            target: Target::Update {
                artifact_id: req.artifact_id,
                expected_version: req.expected_version,
                change,
            },
            prepared,
        };
        self.commit_write(plan).map_err(ArtifactStoreError::from)
    }

    pub(super) fn check_text(&self, text: &str) -> Result<(), ArtifactStoreError> {
        if text.len() as u64 > self.inner.limits.max_text_bytes {
            return Err(err(Code::TooLarge, "artifact text is over the size limit"));
        }
        Ok(())
    }

    /// A ledger hit: bump its last use (LRU) and return the replay or the conflict.
    pub(super) fn finish_replay(
        &self,
        key: &LedgerKey,
        hit: LedgerHit,
    ) -> Result<WriteOutcome, ArtifactStoreError> {
        if hit.is_ok() {
            let conn = self.writer();
            let _ = conn.execute(
                "UPDATE request_ledger SET last_used_at_ms = ?5 WHERE host_id = ?1 AND caller_scope = ?2 AND op_kind = ?3 AND client_request_id = ?4",
                params![key.host_id, key.caller_scope, key.op_kind, key.client_request_id, to_i64(self.now())],
            );
        }
        hit
    }

    /// Steps 3-8 of the write protocol (design section 5).
    pub(super) fn commit_write(&self, plan: Plan) -> Result<WriteOutcome, Stop> {
        let limits = &self.inner.limits;
        // Step 3: free-space floor, fail closed when it cannot be read.
        let free = disk::available_bytes(&self.inner.root)
            .ok_or_else(|| err(Code::DiskSpaceLow, "free disk space could not be read"))?;
        if free < limits.min_free_disk_bytes {
            return Err(err(Code::DiskSpaceLow, "the data volume is low on free space").into());
        }
        let sha = plan.prepared.sha.clone();
        let intent_id = new_hex_id();
        // Step 4: transaction A reserves quota with an intent.
        let writes_file = {
            let mut conn = self.writer();
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            if let Some(key) = &plan.key
                && let Some(hit) =
                    ledger_lookup(&tx, key, &plan.payload_sha256, self.now(), limits)?
            {
                drop(tx);
                drop(conn);
                return Ok(self.finish_replay(key, hit)?);
            }
            check_target(&tx, &plan.target, limits)?;
            // A row being deleted is no dedup target: this writer brings its own file.
            let blob_exists = matches!(blob_row(&tx, &sha)?, Some((_, _, true)));
            let reserve = if blob_exists {
                0
            } else {
                plan.prepared.compressed.len() as u64
            };
            if reserve > 0 {
                let usage = usage_of(&tx, 0)?;
                if usage.stored_bytes.saturating_add(reserve) > self.byte_limits().0 {
                    return Err(
                        err(Code::QuotaExceeded, "the artifact storage quota is full").into(),
                    );
                }
            }
            tx.execute(
                "INSERT INTO pending_blob_writes (intent_id, blob_sha256, stored_bytes, writes_file, state, created_at_ms) VALUES (?1, ?2, ?3, ?4, 'pending', ?5)",
                params![intent_id, sha, to_i64(reserve), !blob_exists, to_i64(self.now())],
            )
            .map_err(sql)?;
            tx.commit().map_err(sql)?;
            !blob_exists
        };
        match self.publish_and_commit(&plan, &intent_id, writes_file) {
            Ok(Committed::Done(outcome, pruned)) => {
                self.fail(FailPoint::AfterCommit)?;
                if pruned {
                    let _ = self.gc();
                }
                self.after_write();
                Ok(outcome)
            }
            Ok(Committed::Ledger(hit)) => {
                self.abort(&intent_id, &sha);
                if let Some(key) = &plan.key {
                    return Ok(self.finish_replay(key, hit)?);
                }
                Ok(hit?)
            }
            Err(Stop::Err(e)) => {
                self.abort(&intent_id, &sha);
                Err(Stop::Err(e))
            }
            #[cfg(test)]
            Err(Stop::Crash) => Err(Stop::Crash),
        }
    }
}
