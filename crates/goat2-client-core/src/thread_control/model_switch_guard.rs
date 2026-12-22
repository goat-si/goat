//! R-20A: Deterministic pending-switch write-fence state machine preventing stale `card_updated`
//! and `checkpoint` snapshots from snapping the UI back to an older model.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::composer_config::ComposerConfig;
use super::model_switch::ModelSwitchKind;
use super::{MAX_GUARDED_THREADS, ThreadControlError, trim_non_empty};

/// Default timeout before an `InFlight` switch guard expires and yields to incoming host snapshots.
pub const DEFAULT_IN_FLIGHT_TIMEOUT_MS: i64 = 60_000;
/// Default timeout before an `AwaitingEcho` switch guard expires and yields to incoming host snapshots.
pub const DEFAULT_ECHO_TIMEOUT_MS: i64 = 15_000;
/// Replaced switch targets remembered per thread (LivePendingComposerConfigStore.swift).
pub const MAX_REMEMBERED_SWITCH_TARGETS: usize = 8;

/// Lifecycle phase of a pending model switch in [`ModelSwitchGuard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingSwitchPhase {
    InFlight,
    AwaitingEcho,
}

/// Snapshot of a pending switch for one thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingModelSwitch {
    pub thread_key: String,
    pub generation: u64,
    pub request_id: String,
    pub phase: PendingSwitchPhase,
    pub switch_kind: ModelSwitchKind,
    pub target_selection_json: String,
    pub target_runtime_mode: Option<String>,
    pub target_interaction_mode: Option<String>,
    pub baseline_selection_json: Option<String>,
    pub started_at_ms: i64,
    pub confirmed_at_ms: Option<i64>,
    pub min_confirm_seq: Option<u64>,
}

/// Configuration timeouts for [`ModelSwitchGuard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSwitchGuardConfig {
    pub in_flight_timeout_ms: i64,
    pub echo_timeout_ms: i64,
}

impl Default for ModelSwitchGuardConfig {
    fn default() -> Self {
        Self {
            in_flight_timeout_ms: DEFAULT_IN_FLIGHT_TIMEOUT_MS,
            echo_timeout_ms: DEFAULT_ECHO_TIMEOUT_MS,
        }
    }
}

/// Outcome of [`ModelSwitchGuard::confirm_switch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchConfirmOutcome {
    AwaitingHostEcho,
    AlreadyEchoed,
    StaleRequestIgnored,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchConfirmResult {
    pub outcome: SwitchConfirmOutcome,
    pub effective_selection_json: Option<String>,
    pub pending: Option<PendingModelSwitch>,
}

/// Outcome of [`ModelSwitchGuard::fail_switch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchFailOutcome {
    RolledBack,
    StaleRequestIgnored,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchFailResult {
    pub outcome: SwitchFailOutcome,
    pub effective_selection_json: Option<String>,
    pub error_message: Option<String>,
    pub pending: Option<PendingModelSwitch>,
}

/// Action decided by [`ModelSwitchGuard::reconcile_snapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelSwitchReconcileAction {
    AdoptSnapshot,
    ConfirmedBySnapshot,
    HoldPendingStaleBaseline,
    HoldPendingStaleSeq,
    HoldPendingInFlight,
    SupersededByExternalSnapshot,
    ExpiredAdoptSnapshot,
    /// The snapshot carries the target of a switch that the pending one replaced.
    HoldPendingSupersededTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSwitchReconcileResult {
    pub action: ModelSwitchReconcileAction,
    pub effective_selection_json: String,
    pub effective_runtime_mode: Option<String>,
    pub effective_interaction_mode: Option<String>,
    pub snapped_back_prevented: bool,
    pub pending: Option<PendingModelSwitch>,
}

/// Model selection and modes the composer should show for a thread. A mode the host never
/// reported is None.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveComposerConfig {
    pub selection_json: String,
    pub runtime_mode: Option<String>,
    pub interaction_mode: Option<String>,
}

#[derive(Debug, Clone)]
struct PendingEntry {
    generation: u64,
    request_id: String,
    phase: PendingSwitchPhase,
    switch_kind: ModelSwitchKind,
    target: ComposerConfig,
    baseline: Option<ComposerConfig>,
    /// Host config seen while the request was in flight. It predates the write, so it is as stale
    /// as the baseline once the request is confirmed.
    in_flight_host: Option<ComposerConfig>,
    started_at_ms: i64,
    confirmed_at_ms: Option<i64>,
    min_confirm_seq: Option<u64>,
    /// Newest host seq known to be from before the write landed.
    stale_through_seq: Option<u64>,
    failed: bool,
    /// The host has published this target.
    seen: bool,
}

impl PendingEntry {
    fn timed_out(&self, config: ModelSwitchGuardConfig, now_ms: i64) -> bool {
        match self.phase {
            PendingSwitchPhase::InFlight => {
                now_ms.saturating_sub(self.started_at_ms) >= config.in_flight_timeout_ms
            }
            PendingSwitchPhase::AwaitingEcho => {
                let anchor = self.confirmed_at_ms.unwrap_or(self.started_at_ms);
                now_ms.saturating_sub(anchor) >= config.echo_timeout_ms
            }
        }
    }

    /// True when host still shows the state from before this switch, or half of its commit.
    fn is_pre_commit(&self, host: &ComposerConfig) -> bool {
        [&self.baseline, &self.in_flight_host]
            .into_iter()
            .flatten()
            .any(|before| host.matches(before) || host.is_partial_commit(before, &self.target))
    }

    fn returns_to_baseline(&self) -> bool {
        self.baseline
            .as_ref()
            .is_some_and(|baseline| baseline.matches(&self.target))
    }

    /// True when a host config with this seq can already include the write.
    fn is_after_write(&self, seq: Option<u64>) -> bool {
        seq.is_some_and(|seq| self.stale_through_seq.is_none_or(|stale| seq > stale))
    }
}

#[derive(Debug, Clone, Default)]
struct ThreadSwitchSlot {
    next_generation: u64,
    confirmed: Option<ComposerConfig>,
    confirmed_seq: Option<u64>,
    latest_host_snapshot: Option<ComposerConfig>,
    latest_host_seq: Option<u64>,
    pending: Option<PendingEntry>,
    /// Switches that a later one replaced before the host echoed them, oldest first.
    replaced: Vec<PendingEntry>,
}

impl ThreadSwitchSlot {
    fn pending_view(
        &self,
        thread_key: &str,
    ) -> Result<Option<PendingModelSwitch>, ThreadControlError> {
        let Some(p) = &self.pending else {
            return Ok(None);
        };
        Ok(Some(PendingModelSwitch {
            thread_key: thread_key.to_owned(),
            generation: p.generation,
            request_id: p.request_id.clone(),
            phase: p.phase,
            switch_kind: p.switch_kind,
            target_selection_json: p.target.selection_json()?,
            target_runtime_mode: p.target.runtime_mode.clone(),
            target_interaction_mode: p.target.interaction_mode.clone(),
            baseline_selection_json: p
                .baseline
                .as_ref()
                .map(ComposerConfig::selection_json)
                .transpose()?,
            started_at_ms: p.started_at_ms,
            confirmed_at_ms: p.confirmed_at_ms,
            min_confirm_seq: p.min_confirm_seq,
        }))
    }

    /// Newest config the host reported.
    fn host_config(&self) -> Option<&ComposerConfig> {
        self.latest_host_snapshot
            .as_ref()
            .or(self.confirmed.as_ref())
            .or_else(|| self.pending.as_ref().and_then(|p| p.baseline.as_ref()))
    }

    /// Config the composer should show. Modes nobody chose come from the host.
    fn effective_config(&self) -> Option<ComposerConfig> {
        self.pending
            .as_ref()
            .map(|p| &p.target)
            .or(self.confirmed.as_ref())
            .or(self.latest_host_snapshot.as_ref())
            .map(|config| config.clone().with_modes_from(self.host_config()))
    }

    fn effective_selection_json(&self) -> Result<Option<String>, ThreadControlError> {
        self.effective_config()
            .map(|config| config.selection_json())
            .transpose()
    }

    /// Ends the pending switch, if any, with config as the settled state.
    fn settle(&mut self, config: ComposerConfig, seq: Option<u64>) {
        self.pending = None;
        self.replaced.clear();
        self.confirmed = Some(config);
        self.confirmed_seq = self.confirmed_seq.max(seq);
    }

    /// True when host proves that the pending switch landed.
    ///
    /// A target that was already shown or requested before (A -> B -> A, A -> B -> C -> B) can come
    /// from a late card. The seq does not tell, because every log line raises it. So each other
    /// target requested in between must have failed or been published first, and host must be the
    /// newest config (is_latest).
    fn is_echo(&self, pending: &PendingEntry, host: &ComposerConfig, is_latest: bool) -> bool {
        if !host.matches(&pending.target) {
            return false;
        }
        let returns_to_baseline = pending.returns_to_baseline();
        // A card that leaves out the changed mode matches the baseline too and proves nothing.
        if !returns_to_baseline
            && pending
                .baseline
                .as_ref()
                .is_some_and(|baseline| host.matches(baseline))
        {
            return false;
        }
        let same_target = |r: &PendingEntry| r.target.matches(&pending.target);
        let first_request = if returns_to_baseline {
            Some(0)
        } else {
            self.replaced
                .iter()
                .position(|r| !r.failed && same_target(r))
        };
        let mut between = self
            .replaced
            .iter()
            .skip(first_request.unwrap_or(self.replaced.len()))
            .filter(|r| !r.failed && !same_target(r))
            .peekable();
        between.peek().is_none() || (is_latest && between.all(|r| r.seen))
    }

    fn reconcile_result(
        &self,
        thread_key: &str,
        action: ModelSwitchReconcileAction,
        snapped_back_prevented: bool,
    ) -> Result<ModelSwitchReconcileResult, ThreadControlError> {
        let effective =
            self.effective_config()
                .ok_or_else(|| ThreadControlError::InvalidInput {
                    field: "thread_key".to_owned(),
                    reason: "no model is known for this thread".to_owned(),
                })?;
        Ok(ModelSwitchReconcileResult {
            action,
            effective_selection_json: effective.selection_json()?,
            effective_runtime_mode: effective.runtime_mode,
            effective_interaction_mode: effective.interaction_mode,
            snapped_back_prevented,
            pending: self.pending_view(thread_key)?,
        })
    }
}

fn required<'a>(value: &'a str, field: &str) -> Result<&'a str, ThreadControlError> {
    trim_non_empty(value).ok_or_else(|| ThreadControlError::InvalidInput {
        field: field.to_owned(),
        reason: "must be non-empty".to_owned(),
    })
}

/// Deterministic pending-switch write-fence state machine preventing stale card_updated and
/// checkpoint snapshots from snapping the UI back to an older model or mode.
///
/// Every *_selection_json argument takes a ModelSelection, optionally with runtimeMode and
/// interactionMode, or the ThreadCard.engine shape. A snapshot may also carry only modes. A mode
/// that is left out is not compared.
#[derive(Debug, Clone)]
pub struct ModelSwitchGuard {
    config: ModelSwitchGuardConfig,
    slots: BTreeMap<String, ThreadSwitchSlot>,
}

impl Default for ModelSwitchGuard {
    fn default() -> Self {
        Self::new(ModelSwitchGuardConfig::default())
    }
}

impl ModelSwitchGuard {
    pub fn new(config: ModelSwitchGuardConfig) -> Self {
        Self {
            config: ModelSwitchGuardConfig {
                in_flight_timeout_ms: config.in_flight_timeout_ms.max(1),
                echo_timeout_ms: config.echo_timeout_ms.max(1),
            },
            slots: BTreeMap::new(),
        }
    }

    fn slot(&self, thread_key: &str) -> Option<(&str, &ThreadSwitchSlot)> {
        let (key, slot) = self.slots.get_key_value(trim_non_empty(thread_key)?)?;
        Some((key.as_str(), slot))
    }

    fn ensure_slot(&mut self, key: &str) -> Result<&mut ThreadSwitchSlot, ThreadControlError> {
        if !self.slots.contains_key(key) && self.slots.len() >= MAX_GUARDED_THREADS {
            return Err(ThreadControlError::LimitExceeded {
                field: "thread_key".to_owned(),
                max_items: MAX_GUARDED_THREADS,
            });
        }
        Ok(self.slots.entry(key.to_owned()).or_default())
    }

    /// Starts a guarded switch for thread_key. A switch that is still pending is remembered (up to
    /// [MAX_REMEMBERED_SWITCH_TARGETS]), so its late cards cannot replace the new target.
    pub fn begin_switch(
        &mut self,
        thread_key: &str,
        request_id: &str,
        target_selection_json: &str,
        baseline_selection_json: Option<&str>,
        baseline_seq: Option<u64>,
        now_ms: i64,
    ) -> Result<PendingModelSwitch, ThreadControlError> {
        let key = required(thread_key, "thread_key")?;
        let request_id = required(request_id, "request_id")?.to_owned();
        let explicit_baseline = baseline_selection_json
            .and_then(trim_non_empty)
            .filter(|s| *s != "null")
            .map(|s| ComposerConfig::parse(s, "baseline_selection_json", None))
            .transpose()?;
        let known = self
            .slot(key)
            .and_then(|(_, slot)| slot.effective_config())
            .or_else(|| explicit_baseline.clone());
        let target = ComposerConfig::parse(
            target_selection_json,
            "target_selection_json",
            known.as_ref(),
        )?;
        if target
            .selection
            .instance_id
            .as_str()
            .eq_ignore_ascii_case("default")
        {
            return Err(ThreadControlError::MissingProviderInstanceId);
        }

        let slot = self.ensure_slot(key)?;
        slot.next_generation = slot.next_generation.saturating_add(1);
        let previous = slot.pending.take();
        // Preserve authoritative host baseline across rapid consecutive switches A -> B -> C.
        let baseline = slot
            .latest_host_snapshot
            .clone()
            .or_else(|| slot.confirmed.clone())
            .or_else(|| previous.as_ref().and_then(|p| p.baseline.clone()))
            .or(explicit_baseline);
        let switch_kind = match baseline.as_ref() {
            None => ModelSwitchKind::Initial,
            Some(base) if base.selection.instance_id == target.selection.instance_id => {
                ModelSwitchKind::SameProvider
            }
            Some(_) => ModelSwitchKind::CrossProvider,
        };
        let newest_known_seq = [
            baseline_seq,
            slot.latest_host_seq,
            slot.confirmed_seq,
            previous.as_ref().and_then(|p| p.min_confirm_seq),
        ]
        .into_iter()
        .flatten()
        .max();

        slot.pending = Some(PendingEntry {
            generation: slot.next_generation,
            request_id,
            phase: PendingSwitchPhase::InFlight,
            switch_kind,
            // Modes chosen in a switch that is still pending stay chosen.
            target: target.with_modes_from(previous.as_ref().map(|p| &p.target)),
            baseline,
            in_flight_host: None,
            started_at_ms: now_ms,
            confirmed_at_ms: None,
            min_confirm_seq: newest_known_seq,
            stale_through_seq: newest_known_seq,
            failed: false,
            seen: false,
        });
        if let Some(previous) = previous {
            if slot.replaced.len() >= MAX_REMEMBERED_SWITCH_TARGETS {
                slot.replaced.remove(0);
            }
            slot.replaced.push(previous);
        }

        slot.pending_view(key)?
            .ok_or_else(|| ThreadControlError::InvalidInput {
                field: "pending".to_owned(),
                reason: "pending entry was not stored".to_owned(),
            })
    }

    /// Confirms the RPC succeeded for request_id. For a replaced switch the outcome is
    /// StaleRequestIgnored, and the guard notes that it can still land.
    pub fn confirm_switch(
        &mut self,
        thread_key: &str,
        request_id: &str,
        confirmed_seq: Option<u64>,
        now_ms: i64,
    ) -> Result<SwitchConfirmResult, ThreadControlError> {
        let key = required(thread_key, "thread_key")?;
        let request_id = required(request_id, "request_id")?;
        let Some(slot) = self.slots.get_mut(key) else {
            return Ok(SwitchConfirmResult {
                outcome: SwitchConfirmOutcome::StaleRequestIgnored,
                effective_selection_json: None,
                pending: None,
            });
        };
        let is_current = slot
            .pending
            .as_ref()
            .is_some_and(|p| p.request_id == request_id);
        let host = slot.latest_host_snapshot.clone();
        let host_seq = slot.latest_host_seq;

        let already_echoed = is_current
            && slot.pending.as_ref().is_some_and(|p| {
                host.as_ref()
                    .is_some_and(|host| slot.is_echo(p, host, true))
                    && confirmed_seq.is_none_or(|min| host_seq.is_some_and(|seq| seq >= min))
            });
        let outcome = if already_echoed {
            if let Some(target) = slot.pending.as_ref().map(|p| p.target.clone()) {
                slot.settle(target, confirmed_seq.or(host_seq));
            }
            SwitchConfirmOutcome::AlreadyEchoed
        } else {
            let entry = if is_current {
                slot.pending.as_mut()
            } else {
                slot.replaced
                    .iter_mut()
                    .rev()
                    .find(|r| r.request_id == request_id)
            };
            if let Some(entry) = entry {
                entry.phase = PendingSwitchPhase::AwaitingEcho;
                entry.confirmed_at_ms = Some(now_ms);
                entry.min_confirm_seq = entry.min_confirm_seq.max(confirmed_seq);
                // Unless the host config is known to be newer than this write, it predates it.
                let host_is_newer =
                    confirmed_seq.is_some_and(|seq| host_seq.is_some_and(|host| host >= seq));
                if !host_is_newer {
                    entry.stale_through_seq = entry.stale_through_seq.max(host_seq);
                    entry.in_flight_host = host.filter(|host| !host.matches(&entry.target));
                }
            }
            if is_current {
                SwitchConfirmOutcome::AwaitingHostEcho
            } else {
                SwitchConfirmOutcome::StaleRequestIgnored
            }
        };

        Ok(SwitchConfirmResult {
            outcome,
            effective_selection_json: slot.effective_selection_json()?,
            pending: slot.pending_view(key)?,
        })
    }

    /// Fails the switch for request_id. The newest switch rolls back to the freshest host config,
    /// or to the switch it replaced when that one has not failed and the host has not moved on
    /// (pending is then that earlier switch).
    pub fn fail_switch(
        &mut self,
        thread_key: &str,
        request_id: &str,
        error_message: Option<&str>,
    ) -> Result<SwitchFailResult, ThreadControlError> {
        let key = required(thread_key, "thread_key")?;
        let request_id = required(request_id, "request_id")?;
        let Some(slot) = self.slots.get_mut(key) else {
            return Ok(SwitchFailResult {
                outcome: SwitchFailOutcome::StaleRequestIgnored,
                effective_selection_json: None,
                error_message: None,
                pending: None,
            });
        };
        let Some(failed) = slot.pending.take_if(|p| p.request_id == request_id) else {
            if let Some(replaced) = slot
                .replaced
                .iter_mut()
                .rev()
                .find(|r| r.request_id == request_id)
            {
                replaced.failed = true;
            }
            return Ok(SwitchFailResult {
                outcome: SwitchFailOutcome::StaleRequestIgnored,
                effective_selection_json: slot.effective_selection_json()?,
                error_message: None,
                pending: slot.pending_view(key)?,
            });
        };

        let restorable = slot.replaced.iter().rposition(|r| {
            !r.failed
                && slot
                    .latest_host_snapshot
                    .as_ref()
                    .is_none_or(|host| r.is_pre_commit(host))
        });
        if let Some(index) = restorable {
            slot.replaced.truncate(index + 1);
            slot.pending = slot.replaced.pop();
        } else {
            slot.replaced.clear();
            if let Some(latest) = slot.latest_host_snapshot.clone() {
                let latest_not_older = match (slot.latest_host_seq, slot.confirmed_seq) {
                    (Some(latest_seq), Some(conf_seq)) => latest_seq >= conf_seq,
                    _ => true,
                };
                if slot.confirmed.is_none() || latest_not_older {
                    slot.settle(latest, slot.latest_host_seq);
                }
            } else if slot.confirmed.is_none() {
                slot.confirmed = failed.baseline;
            }
        }

        Ok(SwitchFailResult {
            outcome: SwitchFailOutcome::RolledBack,
            effective_selection_json: slot.effective_selection_json()?,
            error_message: error_message.and_then(trim_non_empty).map(str::to_owned),
            pending: slot.pending_view(key)?,
        })
    }

    /// Reconciles an incoming host card_updated / checkpoint snapshot against the pending
    /// switch guard, preventing stale snapshots from snapping the UI back to an older config.
    pub fn reconcile_snapshot(
        &mut self,
        thread_key: &str,
        snapshot_selection_json: &str,
        snapshot_seq: Option<u64>,
        now_ms: i64,
    ) -> Result<ModelSwitchReconcileResult, ThreadControlError> {
        let key = required(thread_key, "thread_key")?;
        let known = self
            .slot(key)
            .and_then(|(_, slot)| slot.host_config())
            .cloned();
        let reported = ComposerConfig::parse(
            snapshot_selection_json,
            "snapshot_selection_json",
            known.as_ref(),
        )?;
        let snapshot = reported.clone().with_modes_from(known.as_ref());
        let config = self.config;
        let slot = self.ensure_slot(key)?;

        // Never overwrite a sequenced host snapshot with an unsequenced or older snapshot.
        let is_latest = match (snapshot_seq, slot.latest_host_seq) {
            (Some(incoming), Some(prev)) => incoming >= prev,
            (None, Some(_)) => false,
            (_, None) => true,
        };
        if is_latest {
            slot.latest_host_snapshot = Some(snapshot.clone());
            slot.latest_host_seq = snapshot_seq;
        }

        let Some(pending) = slot.pending.clone() else {
            if let (Some(incoming), Some(confirmed_seq)) = (snapshot_seq, slot.confirmed_seq)
                && incoming < confirmed_seq
                && slot.confirmed.is_some()
            {
                return slot.reconcile_result(
                    key,
                    ModelSwitchReconcileAction::HoldPendingStaleSeq,
                    true,
                );
            }
            slot.settle(snapshot, snapshot_seq);
            return slot.reconcile_result(key, ModelSwitchReconcileAction::AdoptSnapshot, false);
        };

        // 1. Stale sequence number must be rejected BEFORE target match or timeout adoption so
        // an out-of-order snapshot (e.g. A->B->A race) can never prematurely confirm or regress seq.
        let min_seq_floor = pending.min_confirm_seq.max(slot.confirmed_seq);
        if let (Some(incoming), Some(floor)) = (snapshot_seq, min_seq_floor)
            && incoming < floor
        {
            return slot.reconcile_result(
                key,
                ModelSwitchReconcileAction::HoldPendingStaleSeq,
                true,
            );
        }

        for replaced in &mut slot.replaced {
            replaced.seen |= snapshot.matches(&replaced.target);
        }

        // 2. Snapshot matches pending target (and is not stale-seq) -> host echoed our switch.
        if slot.is_echo(&pending, &reported, is_latest) {
            let echoed = reported.with_modes_from(Some(&pending.target));
            if is_latest {
                slot.latest_host_snapshot = Some(echoed.clone());
            }
            slot.settle(echoed, snapshot_seq);
            return slot.reconcile_result(
                key,
                ModelSwitchReconcileAction::ConfirmedBySnapshot,
                false,
            );
        }

        // 3. Timeout check so UI can never stay wedged indefinitely.
        if pending.timed_out(config, now_ms) {
            slot.settle(snapshot, snapshot_seq);
            return slot.reconcile_result(
                key,
                ModelSwitchReconcileAction::ExpiredAdoptSnapshot,
                false,
            );
        }

        // 4. Snapshot still carries the state from before the switch, or its first half.
        if pending.is_pre_commit(&snapshot) {
            return slot.reconcile_result(
                key,
                ModelSwitchReconcileAction::HoldPendingStaleBaseline,
                true,
            );
        }

        // 5. Snapshot carries the target of a switch that this one replaced.
        if slot.replaced.iter().any(|r| reported.matches(&r.target)) {
            return slot.reconcile_result(
                key,
                ModelSwitchReconcileAction::HoldPendingSupersededTarget,
                true,
            );
        }

        // 6. Unknown config. With no baseline, a snapshot from before the write becomes it.
        let in_flight = pending.phase == PendingSwitchPhase::InFlight;
        let predates_write = snapshot_seq.is_some() && !pending.is_after_write(snapshot_seq);
        if pending.baseline.is_none()
            && (in_flight || predates_write)
            && let Some(pending) = slot.pending.as_mut()
        {
            pending.baseline = Some(snapshot.clone());
            if !in_flight {
                return slot.reconcile_result(
                    key,
                    ModelSwitchReconcileAction::HoldPendingStaleBaseline,
                    true,
                );
            }
        }
        if in_flight {
            return slot.reconcile_result(
                key,
                ModelSwitchReconcileAction::HoldPendingInFlight,
                true,
            );
        }
        slot.settle(snapshot, snapshot_seq);
        slot.reconcile_result(
            key,
            ModelSwitchReconcileAction::SupersededByExternalSnapshot,
            false,
        )
    }

    /// Ends a switch whose timeout passed without a further snapshot, so a held external change
    /// cannot stay hidden. Returns None while nothing has expired.
    ///
    /// The newest host config wins. The one exception is a confirmed switch after which the host
    /// reported nothing newer: its target stays.
    pub fn expire_switch(
        &mut self,
        thread_key: &str,
        now_ms: i64,
    ) -> Result<Option<ModelSwitchReconcileResult>, ThreadControlError> {
        let key = required(thread_key, "thread_key")?;
        let config = self.config;
        let Some(slot) = self.slots.get_mut(key) else {
            return Ok(None);
        };
        let Some(pending) = slot.pending.clone().filter(|p| p.timed_out(config, now_ms)) else {
            return Ok(None);
        };
        let host_seq = slot.latest_host_seq;
        let host = slot
            .latest_host_snapshot
            .clone()
            .or_else(|| slot.confirmed.clone())
            .or_else(|| pending.baseline.clone());
        let keeps_target = pending.phase == PendingSwitchPhase::AwaitingEcho
            && host.as_ref().is_none_or(|host| match host_seq {
                Some(_) => !pending.is_after_write(host_seq),
                None => pending.is_pre_commit(host),
            });
        let settled = if keeps_target {
            pending.target.clone().with_modes_from(host.as_ref())
        } else {
            host.unwrap_or(pending.target)
        };
        // Later switches start from, and fail back to, the config that was settled here.
        slot.latest_host_snapshot = Some(settled.clone());
        slot.settle(settled, host_seq);
        slot.reconcile_result(key, ModelSwitchReconcileAction::ExpiredAdoptSnapshot, false)
            .map(Some)
    }

    pub fn pending_switch(
        &self,
        thread_key: &str,
    ) -> Result<Option<PendingModelSwitch>, ThreadControlError> {
        match self.slot(thread_key) {
            Some((key, slot)) => slot.pending_view(key),
            None => Ok(None),
        }
    }

    pub fn effective_selection_json(
        &self,
        thread_key: &str,
    ) -> Result<Option<String>, ThreadControlError> {
        match self.slot(thread_key) {
            Some((_, slot)) => slot.effective_selection_json(),
            None => Ok(None),
        }
    }

    /// Model selection and modes the composer should show.
    pub fn effective_config(
        &self,
        thread_key: &str,
    ) -> Result<Option<EffectiveComposerConfig>, ThreadControlError> {
        self.slot(thread_key)
            .and_then(|(_, slot)| slot.effective_config())
            .map(|config| {
                Ok(EffectiveComposerConfig {
                    selection_json: config.selection_json()?,
                    runtime_mode: config.runtime_mode,
                    interaction_mode: config.interaction_mode,
                })
            })
            .transpose()
    }

    pub fn clear_thread(&mut self, thread_key: &str) -> bool {
        let Some(key) = trim_non_empty(thread_key) else {
            return false;
        };
        self.slots.remove(key).is_some()
    }

    pub fn clear_all(&mut self) {
        self.slots.clear();
    }
}
