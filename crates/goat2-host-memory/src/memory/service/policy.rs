//! `MemoryService` settings, thread ceilings, policy and withdrawal stamps, the send fence and
//! status watches.

use super::*;

impl MemoryService {
    /// Current `memory_enabled` host setting.
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Current `memory_sync_enabled` host setting.
    pub fn is_sync_enabled(&self) -> bool {
        self.sync_enabled.load(Ordering::Relaxed)
    }

    /// Updates live settings from `HostSettings` changes and schedules a status broadcast.
    pub fn update_settings(&self, memory_enabled: bool, memory_sync_enabled: bool) {
        let prev_en = self.enabled.swap(memory_enabled, Ordering::SeqCst);
        if !memory_enabled {
            self.dream.cancel_current_dream();
            // Callers that can refuse the change revoke first ([Self::revoke_frozen_memory]);
            // here a turn-off by any other path revokes too (this process fails closed whatever
            // the record write does).
            if prev_en && let Err(err) = self.revoke_frozen_memory() {
                tracing::warn!(target: "goat2_host_memory::memory::service", %err, "memory turned off without a durable revocation record");
            }
            self.policy_generation.fetch_add(1, Ordering::SeqCst);
        }
        let prev_sync = self
            .sync_enabled
            .swap(memory_sync_enabled, Ordering::SeqCst);
        if let Some(ex) = self
            .extractor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            ex.set_memory_enabled(memory_enabled);
        }
        if prev_en != memory_enabled || prev_sync != memory_sync_enabled {
            self.mark_status_dirty();
            if !prev_en {
                // Outside edits made while memory was off are not embedded yet.
                self.schedule_vector_sync();
            }
            if !prev_sync && memory_sync_enabled {
                self.request_sync(None, SyncOrigin::Person);
            }
        }
    }

    /// Updates all Memory v2 live host settings atomically.
    pub fn update_settings_v2(
        &self,
        memory_enabled: bool,
        memory_sync_enabled: bool,
        episodic_retention: MemoryEpisodicRetention,
        dream_enabled: bool,
        dream_require_l1_approval: bool,
        semantic_enabled: bool,
    ) {
        self.update_settings(memory_enabled, memory_sync_enabled);
        let prev_dream = self.dream_enabled.swap(dream_enabled, Ordering::SeqCst);
        let prev_approval = self
            .dream_require_l1_approval
            .swap(dream_require_l1_approval, Ordering::SeqCst);
        let prev_sem = self
            .semantic_enabled
            .swap(semantic_enabled, Ordering::SeqCst);
        let prev_ret = {
            let mut r = self
                .episodic_retention
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            std::mem::replace(&mut *r, episodic_retention)
        };
        self.model_manager.set_enabled(semantic_enabled);
        if prev_dream != dream_enabled
            || prev_approval != dream_require_l1_approval
            || prev_sem != semantic_enabled
            || prev_ret != episodic_retention
        {
            self.mark_status_dirty();
        }
        // Only drain on a live `true -> false` toggle (boot draining is owned by
        // `recover_incomplete_dreams` after leader-oracle wiring and crash recovery).
        if prev_approval
            && !dream_require_l1_approval
            && memory_enabled
            && let Some(svc) = self.upgrade_arc()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(async move {
                if let Err(err) = svc
                    .dream
                    .drain_pending_l1_for_auto_apply(&svc, Utc::now(), false)
                    .await
                {
                    tracing::warn!(%err, "failed to auto-apply pending L1 approvals after toggling off manual approval");
                }
            });
        }
    }

    /// Current persisted Dreaming model selection preference (`Auto`, `Pinned`, or `DeterministicOnly`).
    pub fn dream_model_config(&self) -> goat2_contracts::MemoryDreamModelConfig {
        self.dream_model
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Hydrates the Dreaming model preference at host startup from `HostSettings` without
    /// silently overriding an existing on-disk `.dream/model_policy.json` `DeterministicOnly`
    /// choice when `HostSettings` still carries the default `Auto` mode.
    pub fn hydrate_dream_model_from_settings(
        &self,
        settings_cfg: goat2_contracts::MemoryDreamModelConfig,
    ) {
        let effective = if settings_cfg.mode == goat2_contracts::MemoryDreamModelMode::Auto {
            match self.dream.model_consent_store().load() {
                Ok(persisted)
                    if persisted.policy == crate::dream::DreamModelPolicy::DeterministicOnly =>
                {
                    goat2_contracts::MemoryDreamModelConfig {
                        mode: goat2_contracts::MemoryDreamModelMode::DeterministicOnly,
                        selection: None,
                    }
                }
                _ => settings_cfg,
            }
        } else {
            settings_cfg
        };
        let changed = {
            let mut guard = self.dream_model.lock().unwrap_or_else(|p| p.into_inner());
            if *guard != effective {
                *guard = effective;
                true
            } else {
                false
            }
        };
        if changed {
            self.mark_status_dirty();
        }
    }

    /// Updates the live Dreaming model preference from an explicit user settings update,
    /// keeping `.dream/model_policy.json` synchronized and scheduling a status broadcast.
    pub fn update_dream_model(&self, next: goat2_contracts::MemoryDreamModelConfig) {
        let policy = crate::dream::DreamModelPolicy::from_contract(&next);
        if let Ok(mut consent) = self.dream.model_consent_store().load()
            && consent.policy != policy
        {
            consent.policy = policy;
            let _ = self.dream.model_consent_store().save(&consent);
        }
        let changed = {
            let mut guard = self.dream_model.lock().unwrap_or_else(|p| p.into_inner());
            if *guard != next {
                *guard = next;
                true
            } else {
                false
            }
        };
        if changed {
            self.mark_status_dirty();
        }
    }

    /// Records a server-captured explicit memory ceiling for a thread (e.g., child/scheduled).
    /// P0-01.8: under the send fence, so writes gathered under the old ceiling finish first and
    /// none starts after; refused ([SendFenceBusy], nothing changed) when such a write does not
    /// finish within [SEND_FENCE_PAUSE_BOUND].
    pub async fn set_thread_ceiling(
        &self,
        thread_id: ThreadId,
        ceiling: MemoryAccessCeiling,
    ) -> Result<(), PolicyChangeRefused> {
        let _fence = self
            .send_fence_pause()
            .await
            .ok_or(PolicyChangeRefused::SendFenceBusy)?;
        let previous = self
            .ceilings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&thread_id)
            .copied();
        // A changed ceiling revokes this thread's frozen blocks durably before it is stored.
        if previous.is_some_and(|p| p != ceiling) {
            self.revoke_policy_stamp(Some(&thread_id))
                .map_err(PolicyChangeRefused::NotRecorded)?;
        }
        self.ceilings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(thread_id.clone(), ceiling);
        // A change of this thread's ceiling moves only this thread's generation: other threads'
        // memory (and their live sessions' frozen blocks) is not affected. A first ceiling is no
        // change (a check compares the ceiling itself).
        if previous.is_some_and(|p| p != ceiling) {
            *self
                .ceiling_versions
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .entry(thread_id)
                .or_default() += 1;
        }
        Ok(())
    }

    /// The host-wide memory policy generation (P0-01.8): it moves when memory is turned off.
    pub fn policy_generation(&self) -> u64 {
        self.policy_generation.load(Ordering::SeqCst)
    }

    /// Invalidate memory gathered before a capability change. The caller must hold the
    /// exclusive send fence until the changed capability has been stored.
    pub fn invalidate_capability_policy(&self) -> Result<(), String> {
        self.revoke_frozen_memory()?;
        self.policy_generation.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    /// The memory policy generation of `thread` (P0-01.8): it moves when memory is turned off or
    /// this thread's ceiling changes (both counters only grow, so their sum moves iff either
    /// does). A caller captures it before it gathers memory for a provider send and sends that
    /// memory only if it is unchanged right before the send.
    pub fn policy_generation_for(&self, thread: &ThreadId) -> u64 {
        let version = self
            .ceiling_versions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(thread)
            .copied()
            .unwrap_or(0);
        self.policy_generation.load(Ordering::SeqCst) + version
    }

    /// The current memory turn-off stamp (P0-01.8; [Self::frozen_policy_stamps]).
    pub fn withdrawal_epoch(&self) -> u64 {
        self.policy_stamps
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .global
    }

    /// The stamps (turn-off, this thread's ceiling) a frozen session block of `thread` built now
    /// records (P0-01.8): it is reused for a resumed session only while both are current.
    pub fn frozen_policy_stamps(&self, thread: Option<&ThreadId>) -> (u64, u64) {
        let stamps = self.policy_stamps.lock().unwrap_or_else(|p| p.into_inner());
        let thread_stamp = thread
            .and_then(|t| stamps.threads.get(t.as_str()).copied())
            .unwrap_or(0);
        (stamps.global, thread_stamp)
    }

    /// P0-01.8: revokes every frozen session block built so far (memory is being turned off).
    /// This process stops reusing them at once; an error means the old durable record could not
    /// be removed, so after a restart they could be reused: the caller refuses the change.
    pub fn revoke_frozen_memory(&self) -> Result<(), String> {
        self.revoke_policy_stamp(None)
    }

    pub(super) fn revoke_policy_stamp(&self, thread: Option<&ThreadId>) -> Result<(), String> {
        let mut stamps = self.policy_stamps.lock().unwrap_or_else(|p| p.into_inner());
        let mut next = stamps.clone();
        match thread {
            None => next.global = fresh_stamp(next.global),
            Some(thread) => {
                let old = next.threads.get(thread.as_str()).copied().unwrap_or(0);
                next.threads
                    .insert(thread.as_str().to_owned(), fresh_stamp(old));
            }
        }
        // Moved in this process first; then the old record goes, so a crash or a failed write
        // below leaves no record, which reads as fresh random stamps (fail closed).
        *stamps = next.clone();
        let path = self.data_dir.join(WITHDRAWAL_EPOCH_FILE);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "could not replace the memory revocation record: {err}"
                ));
            }
        }
        write_policy_stamps(&self.data_dir, &next);
        Ok(())
    }

    /// P0-01.8: held shared across one provider write that carries memory, after its sender
    /// checked the policy generation under it.
    pub async fn send_fence_read(&self) -> tokio::sync::OwnedRwLockReadGuard<()> {
        Arc::clone(&self.send_fence).read_owned().await
    }

    /// Take a policy read permit without waiting behind a pending revocation.
    pub fn try_send_fence_read(&self) -> Option<tokio::sync::OwnedRwLockReadGuard<()>> {
        Arc::clone(&self.send_fence).try_read_owned().ok()
    }

    /// P0-01.8: held exclusively by a memory-off or ceiling change around storing it, so writes
    /// gathered under the old policy finish first and none starts after. None = a write admitted
    /// before did not finish within [SEND_FENCE_PAUSE_BOUND]: the caller must refuse the change
    /// (a write that is admitted may still deliver, so going on unfenced would break the fence).
    pub async fn send_fence_pause(&self) -> Option<tokio::sync::OwnedRwLockWriteGuard<()>> {
        tokio::time::timeout(
            SEND_FENCE_PAUSE_BOUND,
            Arc::clone(&self.send_fence).write_owned(),
        )
        .await
        .ok()
    }

    /// The fence a settings change holds until it is stored, or why the change is refused.
    ///
    /// P0-01.8 (v1 #3973): turning memory off waits (bounded) for provider writes that carry
    /// memory to finish and holds new ones until the change is stored and the memory policy
    /// generation moved, so none gathered before it is written after it. A write admitted before
    /// that does not finish in time refuses the change: going on unfenced could let it deliver
    /// memory after memory was reported off.
    pub async fn settings_change_fence(
        &self,
        memory_enabled: Option<bool>,
        require_l1_approval: Option<bool>,
    ) -> Result<Option<tokio::sync::OwnedRwLockWriteGuard<()>>, String> {
        if memory_enabled == Some(false) {
            let fence = self.send_fence_pause().await.ok_or(
                "Memory was not turned off: a provider write that carries memory is still in progress. Try again.",
            )?;
            // Every frozen session block built so far is revoked durably before the setting is
            // stored (never reused for a resumed session, also after a restart); when that cannot
            // be recorded the change is refused.
            self.revoke_frozen_memory()
                .map_err(|why| format!("Memory was not turned off: {why}. Try again."))?;
            return Ok(Some(fence));
        }
        if require_l1_approval == Some(true) && !self.dream_require_l1_approval() {
            // An automatic L1 write holds the fence shared: it ends before approval is on.
            let fence = self.send_fence_pause().await.ok_or(
                "Approval was not turned on: a memory write is still in progress. Try again.",
            )?;
            return Ok(Some(fence));
        }
        Ok(None)
    }

    /// Returns the launch ceiling for `thread_id` (explicit if captured, else `KindDefault`).
    pub fn thread_ceiling(&self, thread_id: &ThreadId) -> LaunchMemoryCeiling {
        match self
            .ceilings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(thread_id)
            .copied()
        {
            Some(c) => LaunchMemoryCeiling::Explicit(c),
            None => LaunchMemoryCeiling::KindDefault,
        }
    }

    /// Subscribes to debounced [`MemoryStatusSnapshot`] updates.
    pub fn watch_status(&self) -> watch::Receiver<MemoryStatusSnapshot> {
        self.status_tx.subscribe()
    }

    /// Subscribes to local-write and `sync_now` triggers.
    pub fn subscribe_sync_triggers(&self) -> broadcast::Receiver<SyncTrigger> {
        self.sync_triggers.subscribe()
    }

    /// Requests an immediate Pen 2 sync sweep (for all peers or a specific `device_id`).
    pub fn request_sync(&self, device_id: Option<String>, origin: SyncOrigin) {
        let _ = self
            .sync_triggers
            .send(SyncTrigger::SyncNow { device_id, origin });
    }

    /// Records that the Pen node `node_id` opened a memory session to this host.
    pub(crate) fn note_peer_session(&self, node_id: &str) {
        let _ = self.sync_triggers.send(SyncTrigger::PeerSession {
            node_id: node_id.to_owned(),
        });
    }

    /// Marks status dirty so the 500ms-debounced publisher broadcasts an updated snapshot.
    pub fn mark_status_dirty(&self) {
        self.status_dirty.notify_one();
    }
}

pub(super) const WITHDRAWAL_EPOCH_FILE: &str = "memory_policy_stamps.json";

/// P0-01.8: the durable revocation record ([MemoryService::frozen_policy_stamps]).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct PolicyStamps {
    global: u64,
    /// Thread id -> stamp, for threads whose ceiling changed.
    threads: HashMap<String, u64>,
}

/// A random stamp other than `old` (and other than 0, the stamp of a thread never changed).
pub(super) fn fresh_stamp(old: u64) -> u64 {
    loop {
        let stamp: u64 = rand::random();
        if stamp != old && stamp != 0 {
            return stamp;
        }
    }
}

/// P0-01.8: the persisted revocation record; a missing or unreadable one reads as fresh random
/// stamps (no frozen block persisted before matches them), which is then recorded.
pub(super) fn read_policy_stamps(data_dir: &Path) -> PolicyStamps {
    let read = std::fs::read_to_string(data_dir.join(WITHDRAWAL_EPOCH_FILE))
        .ok()
        .and_then(|s| serde_json::from_str::<PolicyStamps>(&s).ok());
    match read {
        Some(stamps) => stamps,
        None => {
            let stamps = PolicyStamps {
                global: fresh_stamp(0),
                threads: HashMap::new(),
            };
            write_policy_stamps(data_dir, &stamps);
            stamps
        }
    }
}

/// P0-01.8: writes the revocation record (temp file, sync, rename). A failure leaves no record
/// (the caller removed the old one first), which reads as fresh stamps: logged, never fail open.
pub(super) fn write_policy_stamps(data_dir: &Path, stamps: &PolicyStamps) {
    use std::io::Write as _;
    let path = data_dir.join(WITHDRAWAL_EPOCH_FILE);
    let tmp = data_dir.join(format!("{WITHDRAWAL_EPOCH_FILE}.tmp"));
    let written = std::fs::create_dir_all(data_dir)
        .and_then(|()| serde_json::to_vec(stamps).map_err(std::io::Error::other))
        .and_then(|bytes| {
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(err) = written {
        tracing::warn!(target: "goat2_host_memory::memory::service", %err, "failed to record the memory revocation stamps");
    }
}
