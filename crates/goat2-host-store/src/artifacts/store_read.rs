use super::*;

impl ArtifactStore {
    /// Opens (creating when missing) the store in `<data_dir>/artifacts/` and runs startup recovery.
    pub fn open(config: ArtifactStoreConfig) -> Result<(Self, RecoveryReport), ArtifactStoreError> {
        if !valid_scope(&config.host_id) {
            return Err(err(Code::InvalidRequest, "invalid host id"));
        }
        // SQLite's no-follow open refuses a symlink anywhere in the path, and ordinary data dirs
        // can sit below one (macOS /var -> /private/var, a symlinked home): resolve the data dir
        // once. The store's own directories, database and sidecars stay under the no-symlink
        // checks below.
        let data_dir = std::fs::canonicalize(&config.data_dir)
            .map_err(io_err("could not resolve the data dir"))?;
        let root = data_dir.join(ARTIFACTS_DIR);
        // Durable store directories before anything can commit (design section 5, recovery).
        for dir in [
            root.clone(),
            blobs::blobs_dir(&root),
            blobs::tmp_dir(&root),
            blobs::sha_dir(&root),
        ] {
            blobs::ensure_dir_durable(&dir)
                .map_err(io_err("could not create the artifact store directories"))?;
        }
        let lock_file = open_lock_file(&root.join(LOCK_FILE))?;
        lock_store(&lock_file, config.lock_wait)?;
        let db_path = root.join(sqlite::DB_FILE);
        let mut writer = sqlite::open_raw(&db_path, true)?;
        if sqlite::user_version(&writer)? > ARTIFACT_SCHEMA_VERSION {
            return Err(err(
                Code::SchemaTooNew,
                "the artifact database is from a newer build",
            ));
        }
        sqlite::configure_auto_vacuum(&writer)?;
        sqlite::configure(&writer)?;
        sqlite::migrate(&mut writer)?;
        sqlite::harden_files(&db_path)?;
        // Every directory entry on the store's path is durable before anything commits, also
        // when an earlier open created a directory and died before syncing it.
        for dir in [
            data_dir.as_path(),
            root.as_path(),
            blobs::blobs_dir(&root).as_path(),
        ] {
            blobs::sync_dir(dir)
                .map_err(io_err("could not sync the artifact store directories"))?;
        }
        let limits = config.limits;
        let kv = kv::ArtifactKv::new(
            root.join(kv::KV_DIR),
            kv::KvLimits {
                min_free_disk_bytes: limits.min_free_disk_bytes,
                ..config.kv_limits
            },
            config.clock.clone(),
        );
        let store = Self {
            inner: Arc::new(Inner {
                root,
                db_path,
                host_id: config.host_id,
                writes: Permits::new(limits.max_concurrent_writes),
                reads: Permits::new(limits.max_concurrent_reads),
                limits,
                clock: config.clock,
                gate: RwLock::new(()),
                publish: Mutex::new(()),
                writer: Mutex::new(writer),
                readers: Mutex::new(Vec::new()),
                writes_since_maintenance: AtomicU64::new(0),
                kv,
                kv_gate: RwLock::new(()),
                #[cfg(test)]
                kv_gate_waiters: AtomicU32::new(0),
                _lock: lock_file,
                #[cfg(test)]
                fail: config.fail,
            }),
        };
        let report = recovery::recover(&store).map_err(ArtifactStoreError::from)?;
        store.maintain();
        Ok((store, report))
    }

    /// The store's directory.
    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    /// The `window.goat.storage` files of this store's artifacts (P1-C), for tests and recovery.
    /// Bridge calls go through [Self::with_kv].
    pub fn kv(&self) -> &kv::ArtifactKv {
        &self.inner.kv
    }

    /// Runs one `window.goat.storage` operation for a frame of `version_id` (P1-C). Under the KV
    /// gate (a delete holds it exclusively while it removes the artifact and its file) it checks,
    /// right before `op`: the artifact still exists, still declares storage and still keeps that
    /// version, and `still_valid` (the caller's handle checks: owner alive, frame generation
    /// current) holds. Nothing it refuses has touched the file.
    pub fn with_kv<T>(
        &self,
        artifact_id: &ArtifactId,
        version_id: &ArtifactVersionId,
        still_valid: impl Fn() -> bool,
        op: impl FnOnce(&kv::ArtifactKv, &dyn Fn() -> bool) -> Result<T, kv::KvError>,
    ) -> Result<Result<T, kv::KvError>, KvRefusal> {
        let _gate = self.inner.kv_gate.read().unwrap_or_else(|p| p.into_inner());
        {
            let _permit = self
                .inner
                .reads
                .try_acquire()
                .map_err(|_| KvRefusal::Busy)?;
            let conn = self.reader().map_err(|_| KvRefusal::Internal)?;
            let record = load_artifact(&conn, artifact_id)
                .map_err(|_| KvRefusal::Internal)?
                .ok_or(KvRefusal::NotFound)?;
            if !record.capabilities.storage {
                return Err(KvRefusal::NotGranted);
            }
            let kept: bool = conn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM artifact_versions WHERE artifact_id = ?1 AND version_id = ?2)",
                    params![artifact_id.as_str(), version_id.as_str()],
                    |r| r.get(0),
                )
                .map_err(|_| KvRefusal::Internal)?;
            if !kept {
                return Err(KvRefusal::Stale);
            }
        }
        if !still_valid() {
            return Err(KvRefusal::Stale);
        }
        // The KV writer asks again once it holds its lock (`set_guarded` / `delete_guarded`).
        Ok(op(&self.inner.kv, &still_valid))
    }

    /// This host's id (the `hostId` of local requests).
    pub fn host_id(&self) -> &str {
        &self.inner.host_id
    }

    pub fn limits(&self) -> &ArtifactLimits {
        &self.inner.limits
    }

    pub(super) fn now(&self) -> u64 {
        (self.inner.clock)()
    }

    #[cfg(test)]
    pub(super) fn fail(&self, point: FailPoint) -> Result<(), Stop> {
        match self
            .inner
            .fail
            .as_ref()
            .map_or(FailAction::Continue, |f| f(point))
        {
            FailAction::Continue => Ok(()),
            FailAction::Crash => Err(Stop::Crash),
            FailAction::Exit => std::process::exit(77),
            FailAction::FailIo => Err(Stop::Err(err(Code::IoError, "injected I/O failure"))),
        }
    }

    #[cfg(not(test))]
    #[inline(always)]
    pub(super) fn fail(&self, _point: FailPoint) -> Result<(), Stop> {
        Ok(())
    }

    pub(super) fn reader(&self) -> Result<Reader<'_>, ArtifactStoreError> {
        let pooled = lock(&self.inner.readers).pop();
        let conn = match pooled {
            Some(conn) => conn,
            None => {
                let conn = sqlite::open_raw(&self.inner.db_path, false)?;
                sqlite::configure(&conn)?;
                conn
            }
        };
        Ok(Reader {
            store: &self.inner,
            conn: Some(conn),
        })
    }

    pub(super) fn writer(&self) -> MutexGuard<'_, Connection> {
        lock(&self.inner.writer)
    }

    // ---------- reads ----------

    /// An artifact's metadata.
    pub fn get(&self, artifact_id: &ArtifactId) -> Result<ArtifactRecord, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        let conn = self.reader()?;
        load_artifact(&conn, artifact_id)?.ok_or_else(|| err(Code::NotFound, "artifact not found"))
    }

    /// An artifact's kept versions, oldest first.
    pub fn versions(
        &self,
        artifact_id: &ArtifactId,
    ) -> Result<Vec<ArtifactVersionRecord>, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        let conn = self.reader()?;
        if load_artifact(&conn, artifact_id)?.is_none() {
            return Err(err(Code::NotFound, "artifact not found"));
        }
        load_versions(&conn, artifact_id)
    }

    /// The text of one version (`None`: the latest).
    pub fn read(
        &self,
        artifact_id: &ArtifactId,
        version: Option<u32>,
    ) -> Result<ArtifactContent, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        let (artifact, version, compressed) = self.read_snapshot(artifact_id, version)?;
        let text = decode_text(&self.inner.limits, &version, &compressed)?;
        Ok(ArtifactContent {
            artifact,
            version,
            text,
        })
    }

    /// Looks up the artifact and version and reads the compressed blob, under the shared blob gate
    /// and one read snapshot; the file is closed before the gate is released.
    pub(super) fn read_snapshot(
        &self,
        artifact_id: &ArtifactId,
        version: Option<u32>,
    ) -> Result<(ArtifactRecord, ArtifactVersionRecord, Vec<u8>), ArtifactStoreError> {
        let _gate = self.inner.gate.read().unwrap_or_else(|p| p.into_inner());
        let mut conn = self.reader()?;
        let tx = conn.transaction().map_err(sql)?;
        let artifact = load_artifact(&tx, artifact_id)?
            .ok_or_else(|| err(Code::NotFound, "artifact not found"))?;
        let number = version.unwrap_or(artifact.latest_version);
        let version = load_version(&tx, artifact_id, number)?
            .ok_or_else(|| err(Code::NotFound, "artifact version not found"))?;
        let compressed = self.read_blob_bytes(&version)?;
        tx.finish().map_err(sql)?;
        Ok((artifact, version, compressed))
    }

    pub(super) fn read_blob_bytes(
        &self,
        version: &ArtifactVersionRecord,
    ) -> Result<Vec<u8>, ArtifactStoreError> {
        blobs::read_blob(
            &self.inner.root,
            &version.content_sha256,
            version.stored_bytes,
        )
        .map_err(|_| err(Code::Corrupt, "artifact blob is missing or damaged"))
    }

    /// Logical quota usage.
    pub fn usage(&self) -> Result<ArtifactUsage, ArtifactStoreError> {
        let conn = self.reader()?;
        usage_of(&conn, &self.inner.limits)
    }

    /// One page of artifacts, newest first (`createdAtMs`, then id), filtered by every set field
    /// of `query`. The cursor names the last artifact of the previous page, so a page never
    /// repeats or skips an artifact that existed on both pages.
    pub fn list(&self, query: &ListArtifacts) -> Result<ArtifactPage, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        let limit = query.limit.unwrap_or(LIST_DEFAULT_LIMIT);
        if limit == 0
            || limit > LIST_MAX_LIMIT
            || query.project_id.as_deref().is_some_and(|p| !valid_scope(p))
            || query
                .thread_id
                .as_ref()
                .is_some_and(|t| !valid_scope(t.as_str()))
            || query.kind.as_ref().is_some_and(|k| !k.is_known())
        {
            return Err(err(Code::InvalidRequest, "invalid artifact list query"));
        }
        let after = query.cursor.as_deref().map(decode_cursor).transpose()?;
        let conn = self.reader()?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {ARTIFACT_COLUMNS} FROM artifacts WHERE (?1 IS NULL OR thread_id = ?1) AND (?2 IS NULL OR project_id = ?2) AND (?3 IS NULL OR kind = ?3) AND (?4 IS NULL OR created_at_ms < ?4 OR (created_at_ms = ?4 AND artifact_id < ?5)) ORDER BY created_at_ms DESC, artifact_id DESC LIMIT ?6"
            ))
            .map_err(sql)?;
        let rows: Vec<(ArtifactRecord, String)> = stmt
            .query_map(
                params![
                    query.thread_id.as_ref().map(ThreadId::as_str),
                    query.project_id,
                    query.kind.as_ref().map(ArtifactKind::as_str),
                    after.as_ref().map(|(ms, _)| to_i64(*ms)),
                    after.as_ref().map(|(_, id)| id.as_str()),
                    i64::from(limit) + 1,
                ],
                row_to_artifact,
            )
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)?;
        let mut artifacts = rows
            .into_iter()
            .map(with_capabilities)
            .collect::<Result<Vec<_>, _>>()?;
        let next_cursor = if artifacts.len() > limit as usize {
            artifacts.truncate(limit as usize);
            artifacts.last().map(encode_cursor)
        } else {
            None
        };
        Ok(ArtifactPage {
            artifacts,
            next_cursor,
        })
    }

    // ---------- writes ----------

    /// Creates an artifact with its first version.
    pub fn create(&self, req: CreateArtifact) -> Result<WriteOutcome, ArtifactStoreError> {
        self.create_keyed(req, None)
    }

    /// The answer an earlier `artifact.promote` with this key committed (`opKind` `promote`), looked
    /// up before the caller reads its source file: `Some` replays it, `idempotency_conflict` when the
    /// key was used with other arguments, `None` when the key is unused (or expired).
    /// `args_sha256` is a hash of the promote call's own arguments (path, title, kind, project), so
    /// a retry replays even after the file changed or went away.
    pub fn promote_replay(
        &self,
        key: &RequestKey,
        args_sha256: &str,
    ) -> Result<Option<WriteOutcome>, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        validate_key(key)?;
        let key = ledger_key_for(key, "promote");
        let payload_sha256 = promote_payload(args_sha256);
        let hit = {
            let conn = self.reader()?;
            ledger_lookup(&conn, &key, &payload_sha256, self.now(), &self.inner.limits)?
        };
        hit.map(|hit| self.finish_replay(&key, hit)).transpose()
    }

    /// Creates the artifact a promote made, keyed by the promote's arguments (see
    /// [ArtifactStore::promote_replay]): the ledger row commits with the version, and a duplicate
    /// racing this one replays instead of writing a second artifact.
    pub fn create_promoted(
        &self,
        req: CreateArtifact,
        args_sha256: &str,
    ) -> Result<WriteOutcome, ArtifactStoreError> {
        if req.request.is_none() {
            return Err(err(Code::InvalidRequest, "a promote needs a request key"));
        }
        self.create_keyed(req, Some(promote_payload(args_sha256)))
    }
}
