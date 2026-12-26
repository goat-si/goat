//! `MemoryService` sync: hello state, ops, remote ops, peer acks and state, snapshots, and the
//! tombstone ACK ledger.

use super::*;

impl MemoryService {
    /// Registers a trusted bound peer device ID for per-device tombstone purge ACK tracking.
    pub fn register_trusted_peer(&self, peer_device_id: &str) {
        let peer = peer_device_id.trim();
        if peer.is_empty() || peer == self.device_id {
            return;
        }
        let _guard = self
            .tombstone_ack_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut tracker = load_tombstone_acks(&self.memory_root, &self.device_id);
        if tracker.trusted_peers.insert(peer.to_owned()) {
            let _ = save_tombstone_acks(&self.memory_root, &tracker);
            self.mark_status_dirty();
        }
    }

    /// Returns per-device tombstone purge ACK progress (`N/M devices`) across known trusted peers.
    pub fn tombstone_purge_progress(&self) -> Vec<TombstonePurgeProgress> {
        let _guard = self
            .tombstone_ack_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        compute_tombstone_purge_progress(&self.memory_root, &self.device_id)
    }

    // ---- Sync primitives used by memory/peer.rs and memory/links.rs ----

    pub async fn sync_hello_state(
        &self,
    ) -> Result<(String, MemoryVersionVector, MemoryVersionVector, bool), MemoryError> {
        self.run_blocking(|s| {
            Ok((
                s.device_id().to_owned(),
                s.version_vector()?,
                s.floor_vector()?,
                s.snapshot_needed()?,
            ))
        })
        .await
    }

    pub async fn ops_since(
        &self,
        peer_vector: MemoryVersionVector,
        max_ops: usize,
        max_bytes: usize,
    ) -> Result<(Vec<MemorySyncOp>, bool), MemoryError> {
        self.run_blocking(move |s| s.ops_since(&peer_vector, max_ops, max_bytes))
            .await
    }

    pub async fn apply_remote_ops(
        &self,
        ops: Vec<MemorySyncOp>,
    ) -> Result<(ApplyBatchOutcome, MemoryVersionVector), MemoryError> {
        let now = now_unix_ms();
        struct RemoteForgetTarget {
            tombstone_id: String,
            origin: String,
            seq: u64,
            memory_id: Option<String>,
            sentence: Option<String>,
            path: Option<String>,
        }
        let forget_targets: Vec<RemoteForgetTarget> = ops
            .iter()
            .filter(|op| op.kind == MemoryOpKind::Forget)
            .filter_map(|op| {
                op.forget_target.as_ref().map(|ft| RemoteForgetTarget {
                    tombstone_id: ft.tombstone_id.clone(),
                    origin: op.origin.clone(),
                    seq: op.seq,
                    memory_id: ft.memory_id.clone(),
                    sentence: ft.sentence.clone(),
                    path: ft.path.clone(),
                })
            })
            .collect();
        let watcher = self.watcher_handle();
        let (res, new_episodic_sessions) = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let outcome = s.apply_remote_ops(&ops, now)?;
                if ops.iter().any(|op| op.kind == MemoryOpKind::Forget) {
                    scope_versions::forget(s.root());
                }
                if let Some(guard) = mutation.as_ref() {
                    guard.record_batch(&outcome.written_paths, &outcome.removed_paths);
                }
                let non_pruned_episodic: BTreeSet<&str> = outcome
                    .written_paths
                    .iter()
                    .map(String::as_str)
                    .filter(|p| p.starts_with("episodic/"))
                    .filter(|p| {
                        s.read_file(p, false).ok().is_some_and(|doc| {
                            !goat2_memory::episodic::is_pruned_stub(&doc.content)
                        })
                    })
                    .collect();
                let episodic_sessions = if non_pruned_episodic.is_empty() {
                    0u32
                } else {
                    let append_ops = ops
                        .iter()
                        .filter(|op| {
                            op.kind == MemoryOpKind::AppendEpisodic
                                && non_pruned_episodic.contains(op.path.as_str())
                        })
                        .count();
                    let count = append_ops.max(non_pruned_episodic.len()).min(32);
                    u32::try_from(count).unwrap_or(32)
                };
                let vec = s.version_vector()?;
                Ok(((outcome, vec), episodic_sessions))
            })
            .await?;
        if !forget_targets.is_empty() {
            let receipts = Arc::clone(&self.receipts);
            let mut removed = res.0.removed_paths.clone();
            let updated = res.0.written_paths.clone();
            let selectors: Vec<(Option<String>, Option<String>)> = forget_targets
                .iter()
                .map(|ft| {
                    if let Some(ref p) = ft.path {
                        removed.push(p.clone());
                    }
                    (ft.memory_id.clone(), ft.sentence.clone())
                })
                .collect();
            let _ = tokio::task::spawn_blocking(move || {
                for (mem_id, sent) in &selectors {
                    receipts.scrub_forgotten_all_threads(
                        mem_id.as_deref(),
                        sent.as_deref(),
                        &removed,
                        &updated,
                    );
                }
            })
            .await;
        }
        for ft in forget_targets {
            self.register_tombstone_for_ack(&ft.tombstone_id, &ft.origin, ft.seq);
            self.record_peer_tombstone_ack_for_id(&ft.tombstone_id, &ft.origin);
        }
        let changed_count = res
            .0
            .written_paths
            .len()
            .saturating_add(res.0.removed_paths.len());
        if changed_count > 0 {
            self.model_manager
                .mark_files_stale(u32::try_from(changed_count).unwrap_or(u32::MAX));
            self.schedule_vector_sync();
        }
        if new_episodic_sessions > 0
            && self.is_enabled()
            && self.dream.leader_status().await.is_leader
        {
            let cursor_store = self.dream.cursor_store();
            let rec_res = tokio::task::spawn_blocking(move || {
                cursor_store.record_completed_sessions(new_episodic_sessions)
            })
            .await;
            match rec_res {
                Ok(Ok(_)) => {
                    if self.is_dream_enabled() {
                        self.dream.request_auto_check();
                    }
                }
                Ok(Err(err)) => {
                    tracing::warn!(%err, "failed to record remote synced episodic session(s)");
                }
                Err(err) => {
                    tracing::warn!(%err, "remote synced episodic cursor task failed");
                }
            }
        }
        self.mark_status_dirty();
        Ok(res)
    }

    pub async fn record_peer_ack(
        &self,
        peer_device_id: String,
        node_id: Option<String>,
        name: Option<String>,
        vector: MemoryVersionVector,
    ) -> Result<GcOutcome, MemoryError> {
        let now = now_unix_ms();
        let peer_for_ack = peer_device_id.clone();
        let vector_for_ack = vector.clone();
        let res = self
            .run_blocking(move |s| {
                s.record_peer_ack(
                    &peer_device_id,
                    node_id.as_deref(),
                    name.as_deref(),
                    &vector,
                    now,
                )
            })
            .await?;
        self.advance_tombstone_acks_from_vector(&peer_for_ack, &vector_for_ack);
        self.mark_status_dirty();
        Ok(res)
    }

    pub async fn set_peer_state(
        &self,
        peer_device_id: String,
        node_id: Option<String>,
        name: Option<String>,
        state: MemorySyncPeerState,
        last_error: Option<String>,
    ) -> Result<(), MemoryError> {
        let now = now_unix_ms();
        self.run_blocking(move |s| {
            s.upsert_peer_status(
                &peer_device_id,
                node_id.as_deref(),
                name.as_deref(),
                state,
                now,
                last_error.as_deref(),
            )
        })
        .await?;
        self.mark_status_dirty();
        Ok(())
    }

    pub async fn build_snapshot(
        &self,
        max_chunk_bytes: usize,
    ) -> Result<Vec<MemorySnapshotChunkData>, MemoryError> {
        self.run_blocking(move |s| s.build_snapshot(max_chunk_bytes))
            .await
    }

    pub async fn apply_snapshot(
        &self,
        files: Vec<MemorySnapshotFile>,
        forgotten_lines: Vec<String>,
        vector: MemoryVersionVector,
        is_final: bool,
    ) -> Result<MemoryVersionVector, MemoryError> {
        let now = now_unix_ms();
        struct SnapshotTombstoneInfo {
            tombstone_id: String,
            origin: String,
            seq: u64,
            memory_id: Option<String>,
            sentence: Option<String>,
            path: Option<String>,
        }
        let snapshot_tombstones: Vec<SnapshotTombstoneInfo> = forgotten_lines
            .iter()
            .filter_map(|line| {
                let val: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
                let tid = val.get("tombstoneId")?.as_str()?.trim().to_owned();
                if tid.is_empty() {
                    return None;
                }
                let origin = val
                    .get("origin")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&self.device_id)
                    .to_owned();
                let seq = vector.get(&origin);
                let memory_id = val
                    .get("memoryId")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                let sentence = val
                    .get("sentence")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                let path = val.get("path").and_then(|v| v.as_str()).map(str::to_owned);
                Some(SnapshotTombstoneInfo {
                    tombstone_id: tid,
                    origin,
                    seq,
                    memory_id,
                    sentence,
                    path,
                })
            })
            .collect();
        let watcher = self.watcher_handle();
        // Scopes that already hold what this chunk brings are left out (see [scope_versions]).
        let (outcome, changed_files, new_episodic_shards, vec) = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let applied = scope_versions::apply_snapshot_chunk(
                    s,
                    files,
                    &forgotten_lines,
                    &vector,
                    is_final,
                    now,
                )?;
                let outcome = applied.outcome;
                if let Some(guard) = mutation.as_ref() {
                    guard.record_batch(&outcome.written_paths, &outcome.removed_paths);
                }
                let episodic_count = outcome
                    .written_paths
                    .iter()
                    .filter(|p| p.starts_with("episodic/"))
                    .filter(|p| {
                        s.read_file(p, false).ok().is_some_and(|doc| {
                            !goat2_memory::episodic::is_pruned_stub(&doc.content)
                        })
                    })
                    .count()
                    .min(32);
                let vec = s.version_vector()?;
                Ok((
                    outcome,
                    applied.changed_files,
                    u32::try_from(episodic_count).unwrap_or(32),
                    vec,
                ))
            })
            .await?;
        if !snapshot_tombstones.is_empty() {
            let receipts = Arc::clone(&self.receipts);
            let mut removed = outcome.removed_paths.clone();
            let updated = outcome.written_paths.clone();
            let selectors: Vec<(Option<String>, Option<String>)> = snapshot_tombstones
                .iter()
                .map(|st| {
                    if let Some(ref p) = st.path {
                        removed.push(p.clone());
                    }
                    (st.memory_id.clone(), st.sentence.clone())
                })
                .collect();
            let _ = tokio::task::spawn_blocking(move || {
                for (mem_id, sent) in &selectors {
                    receipts.scrub_forgotten_all_threads(
                        mem_id.as_deref(),
                        sent.as_deref(),
                        &removed,
                        &updated,
                    );
                }
            })
            .await;
        }
        // Only register the newest bounded window of snapshot tombstones for ACK tracking so
        // historical snapshots never flood `.sync/tombstone_acks.json` or status frames.
        let register_start = snapshot_tombstones
            .len()
            .saturating_sub(MAX_TRACKED_TOMBSTONES);
        for st in &snapshot_tombstones[register_start..] {
            self.register_tombstone_for_ack(&st.tombstone_id, &st.origin, st.seq);
            if st.origin != self.device_id {
                self.record_peer_tombstone_ack_for_id(&st.tombstone_id, &st.origin);
            }
        }
        if new_episodic_shards > 0
            && self.is_enabled()
            && self.dream.leader_status().await.is_leader
        {
            let cursor_store = self.dream.cursor_store();
            match tokio::task::spawn_blocking(move || {
                cursor_store.record_completed_sessions(new_episodic_shards)
            })
            .await
            {
                Ok(Ok(_)) => {
                    self.snapshot_episodic_received
                        .store(true, Ordering::SeqCst);
                }
                Ok(Err(err)) => {
                    tracing::warn!(%err, "failed to record snapshot episodic session(s)");
                }
                Err(err) => {
                    tracing::warn!(%err, "snapshot episodic cursor task failed");
                }
            }
        }
        if is_final {
            // Of every chunk, also of one applied before a restart.
            if changed_files > 0 {
                self.model_manager.mark_files_stale(changed_files);
                self.schedule_vector_sync();
            }
            if self
                .snapshot_episodic_received
                .swap(false, Ordering::SeqCst)
                && self.is_enabled()
                && self.is_dream_enabled()
                && self.dream.leader_status().await.is_leader
            {
                self.dream.request_auto_check();
            }
            self.mark_status_dirty();
        }
        Ok(vec)
    }
}

// ---------------------------------------------------------------------------
// History Runs Ledger (.history/runs.jsonl), 3-Way Reverse Merge & Tombstone ACKs
// ---------------------------------------------------------------------------

impl MemoryService {
    pub(super) fn register_tombstone_for_ack(
        &self,
        tombstone_id: &str,
        origin_device: &str,
        seq: u64,
    ) {
        let _guard = self
            .tombstone_ack_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut tracker = load_tombstone_acks(&self.memory_root, &self.device_id);
        let saved = tracker.clone();
        let entry = tracker
            .tombstones
            .entry(tombstone_id.to_owned())
            .or_insert_with(|| TombstoneAckEntry {
                tombstone_id: tombstone_id.to_owned(),
                origin_device: origin_device.to_owned(),
                required_seq: seq,
                recorded_at_ms: now_unix_ms(),
                acked_devices: BTreeSet::new(),
            });
        entry.acked_devices.insert(self.device_id.clone());
        prune_tombstone_acks(&mut tracker, &self.device_id);
        // The same snapshot received again tells nothing new.
        if tracker != saved {
            let _ = save_tombstone_acks(&self.memory_root, &tracker);
        }
    }

    pub(super) fn record_peer_tombstone_ack_for_id(&self, tombstone_id: &str, peer_device: &str) {
        let _guard = self
            .tombstone_ack_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut tracker = load_tombstone_acks(&self.memory_root, &self.device_id);
        let saved = tracker.clone();
        if peer_device != self.device_id {
            tracker.trusted_peers.insert(peer_device.to_owned());
        }
        if let Some(entry) = tracker.tombstones.get_mut(tombstone_id) {
            entry.acked_devices.insert(peer_device.to_owned());
            prune_tombstone_acks(&mut tracker, &self.device_id);
            if tracker != saved {
                let _ = save_tombstone_acks(&self.memory_root, &tracker);
            }
        }
    }

    pub(super) fn advance_tombstone_acks_from_vector(
        &self,
        peer_device: &str,
        vector: &MemoryVersionVector,
    ) {
        let _guard = self
            .tombstone_ack_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut tracker = load_tombstone_acks(&self.memory_root, &self.device_id);
        let mut changed = false;
        if peer_device != self.device_id && tracker.trusted_peers.insert(peer_device.to_owned()) {
            changed = true;
        }
        for entry in tracker.tombstones.values_mut() {
            if vector.get(&entry.origin_device) >= entry.required_seq
                && entry.acked_devices.insert(peer_device.to_owned())
            {
                changed = true;
            }
        }
        if changed {
            prune_tombstone_acks(&mut tracker, &self.device_id);
            let _ = save_tombstone_acks(&self.memory_root, &tracker);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TombstoneAckEntry {
    tombstone_id: String,
    origin_device: String,
    required_seq: u64,
    #[serde(default)]
    recorded_at_ms: u64,
    #[serde(default)]
    acked_devices: BTreeSet<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TombstoneAckFile {
    #[serde(default)]
    trusted_peers: BTreeSet<String>,
    #[serde(default)]
    tombstones: BTreeMap<String, TombstoneAckEntry>,
}

pub(super) fn compute_tombstone_purge_progress(
    memory_root: &Path,
    local_device: &str,
) -> Vec<TombstonePurgeProgress> {
    let tracker = load_tombstone_acks(memory_root, local_device);
    let mut all_devices: BTreeSet<String> = tracker.trusted_peers.clone();
    all_devices.insert(local_device.to_owned());
    let total = u32::try_from(all_devices.len()).unwrap_or(u32::MAX);

    let mut ranked: Vec<(bool, u64, TombstonePurgeProgress)> = tracker
        .tombstones
        .values()
        .map(|entry| {
            let acked: Vec<String> = entry.acked_devices.iter().cloned().collect();
            let pending: Vec<String> = all_devices
                .iter()
                .filter(|d| !entry.acked_devices.contains(*d))
                .cloned()
                .collect();
            let is_complete = pending.is_empty();
            (
                is_complete,
                entry.recorded_at_ms,
                TombstonePurgeProgress {
                    tombstone_id: entry.tombstone_id.clone(),
                    acked_devices: acked,
                    total_devices: total,
                    pending_devices: pending,
                },
            )
        })
        .collect();

    // Bound wire payload: keep pending (un-acked) tombstones first, ordered newest-first by
    // `recorded_at_ms`, then newest completed ones.
    ranked.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.tombstone_id.cmp(&b.2.tombstone_id))
    });
    ranked
        .into_iter()
        .take(MAX_WIRE_TOMBSTONE_PURGE_PROGRESS)
        .map(|(_, _, item)| item)
        .collect()
}

pub(super) fn prune_tombstone_acks(tracker: &mut TombstoneAckFile, local_device: &str) {
    if tracker.tombstones.len() <= MAX_TRACKED_TOMBSTONES {
        return;
    }
    let mut all_devices: BTreeSet<String> = tracker.trusted_peers.clone();
    all_devices.insert(local_device.to_owned());

    // First evict oldest fully-acked tombstones by `recorded_at_ms`.
    let mut fully_acked: Vec<(u64, String)> = tracker
        .tombstones
        .iter()
        .filter(|(_, entry)| all_devices.iter().all(|d| entry.acked_devices.contains(d)))
        .map(|(id, entry)| (entry.recorded_at_ms, id.clone()))
        .collect();
    fully_acked.sort();
    for (_, id) in fully_acked {
        if tracker.tombstones.len() <= MAX_TRACKED_TOMBSTONES {
            break;
        }
        tracker.tombstones.remove(&id);
    }

    // If still above cap (e.g. massive backlog of un-acked tombstones), evict oldest entries.
    while tracker.tombstones.len() > MAX_TRACKED_TOMBSTONES {
        let Some(oldest) = tracker
            .tombstones
            .iter()
            .min_by(|(id_a, a), (id_b, b)| {
                a.recorded_at_ms
                    .cmp(&b.recorded_at_ms)
                    .then_with(|| id_a.cmp(id_b))
            })
            .map(|(id, _)| id.clone())
        else {
            break;
        };
        tracker.tombstones.remove(&oldest);
    }
}

pub(super) fn load_tombstone_acks(memory_root: &Path, local_device: &str) -> TombstoneAckFile {
    let Ok(abs) = resolve_no_symlinks(memory_root, Path::new(TOMBSTONE_ACKS_REL_PATH)) else {
        return TombstoneAckFile::default();
    };
    let mut parsed: TombstoneAckFile = fs::read_to_string(&abs)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    for entry in parsed.tombstones.values_mut() {
        entry.acked_devices.insert(local_device.to_owned());
    }
    parsed
}

pub(super) fn save_tombstone_acks(
    memory_root: &Path,
    tracker: &TombstoneAckFile,
) -> Result<(), MemoryError> {
    let abs = resolve_no_symlinks(memory_root, Path::new(TOMBSTONE_ACKS_REL_PATH))?;
    let bytes = serde_json::to_vec_pretty(tracker)?;
    atomic_write_service_file(&abs, &bytes)
}

pub(super) fn atomic_write_service_file(abs: &Path, bytes: &[u8]) -> Result<(), MemoryError> {
    if let Ok(meta) = fs::symlink_metadata(abs)
        && meta.file_type().is_symlink()
    {
        return Err(MemoryError::SymlinkRefused {
            path: abs.display().to_string(),
        });
    }
    let parent = abs.parent().ok_or_else(|| MemoryError::InvalidPath {
        path: abs.display().to_string(),
        reason: "missing parent directory".to_owned(),
    })?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".tmp.{}", Uuid::new_v4().simple()));
    let res = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, abs)?;
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();
    if let Err(err) = res {
        let _ = fs::remove_file(&tmp);
        return Err(MemoryError::Io(err));
    }
    Ok(())
}
