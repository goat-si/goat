//! R-20A: Deterministic pending-switch write-fence state machine preventing stale `card_updated`
//! and `checkpoint` snapshots from snapping the UI back to an older model.

use std::collections::BTreeMap;

use goat2_contracts::ModelSelection;
use serde::{Deserialize, Serialize};

use super::model_switch::{ModelSwitchKind, model_selections_match};
use super::{
    MAX_GUARDED_THREADS, MAX_MODEL_SWITCH_JSON_BYTES, ThreadControlError, check_json_size,
    trim_non_empty,
};

/// Default timeout before an `InFlight` switch guard expires and yields to incoming host snapshots.
pub const DEFAULT_IN_FLIGHT_TIMEOUT_MS: i64 = 60_000;
/// Default timeout before an `AwaitingEcho` switch guard expires and yields to incoming host snapshots.
pub const DEFAULT_ECHO_TIMEOUT_MS: i64 = 15_000;

fn parse_model_selection_json(
    raw: &str,
    field: &str,
) -> Result<ModelSelection, ThreadControlError> {
    check_json_size(raw, MAX_MODEL_SWITCH_JSON_BYTES)?;
    let parsed: ModelSelection =
        serde_json::from_str(raw).map_err(|err| ThreadControlError::InvalidJson {
            field: field.to_owned(),
            reason: err.to_string(),
        })?;
    if trim_non_empty(parsed.instance_id.as_str()).is_none() {
        return Err(ThreadControlError::InvalidInput {
            field: field.to_owned(),
            reason: "instanceId must be non-empty".to_owned(),
        });
    }
    if trim_non_empty(&parsed.model).is_none() {
        return Err(ThreadControlError::InvalidInput {
            field: field.to_owned(),
            reason: "model must be non-empty".to_owned(),
        });
    }
    Ok(parsed)
}

fn serialize_model_selection(selection: &ModelSelection) -> Result<String, ThreadControlError> {
    serde_json::to_string(selection).map_err(|err| ThreadControlError::InvalidJson {
        field: "model_selection".to_owned(),
        reason: err.to_string(),
    })
}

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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSwitchReconcileResult {
    pub action: ModelSwitchReconcileAction,
    pub effective_selection_json: String,
    pub snapped_back_prevented: bool,
    pub pending: Option<PendingModelSwitch>,
}

#[derive(Debug, Clone)]
struct PendingEntry {
    generation: u64,
    request_id: String,
    phase: PendingSwitchPhase,
    switch_kind: ModelSwitchKind,
    target: ModelSelection,
    baseline: Option<ModelSelection>,
    started_at_ms: i64,
    confirmed_at_ms: Option<i64>,
    min_confirm_seq: Option<u64>,
}

#[derive(Debug, Clone, Default)]
struct ThreadSwitchSlot {
    next_generation: u64,
    confirmed: Option<ModelSelection>,
    confirmed_seq: Option<u64>,
    latest_host_snapshot: Option<ModelSelection>,
    latest_host_seq: Option<u64>,
    pending: Option<PendingEntry>,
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
            target_selection_json: serialize_model_selection(&p.target)?,
            baseline_selection_json: p
                .baseline
                .as_ref()
                .map(serialize_model_selection)
                .transpose()?,
            started_at_ms: p.started_at_ms,
            confirmed_at_ms: p.confirmed_at_ms,
            min_confirm_seq: p.min_confirm_seq,
        }))
    }

    fn effective_selection(&self) -> Option<&ModelSelection> {
        self.pending
            .as_ref()
            .map(|p| &p.target)
            .or(self.confirmed.as_ref())
            .or(self.latest_host_snapshot.as_ref())
    }
}

/// Deterministic pending-switch write-fence state machine preventing stale `card_updated` and
/// `checkpoint` snapshots from snapping the UI back to an older model.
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

    fn ensure_slot(
        &mut self,
        thread_key: &str,
    ) -> Result<&mut ThreadSwitchSlot, ThreadControlError> {
        let key = trim_non_empty(thread_key).ok_or_else(|| ThreadControlError::InvalidInput {
            field: "thread_key".to_owned(),
            reason: "must be non-empty".to_owned(),
        })?;
        if !self.slots.contains_key(key) && self.slots.len() >= MAX_GUARDED_THREADS {
            return Err(ThreadControlError::LimitExceeded {
                field: "thread_key".to_owned(),
                max_items: MAX_GUARDED_THREADS,
            });
        }
        Ok(self.slots.entry(key.to_owned()).or_default())
    }

    /// Starts a guarded model switch for `thread_key`.
    pub fn begin_switch(
        &mut self,
        thread_key: &str,
        request_id: &str,
        target_selection_json: &str,
        baseline_selection_json: Option<&str>,
        baseline_seq: Option<u64>,
        now_ms: i64,
    ) -> Result<PendingModelSwitch, ThreadControlError> {
        let req_id = trim_non_empty(request_id)
            .ok_or_else(|| ThreadControlError::InvalidInput {
                field: "request_id".to_owned(),
                reason: "must be non-empty".to_owned(),
            })?
            .to_owned();
        let target = parse_model_selection_json(target_selection_json, "target_selection_json")?;
        if target.instance_id.as_str().eq_ignore_ascii_case("default") {
            return Err(ThreadControlError::MissingProviderInstanceId);
        }
        let explicit_baseline = baseline_selection_json
            .and_then(trim_non_empty)
            .filter(|s| *s != "null")
            .map(|s| parse_model_selection_json(s, "baseline_selection_json"))
            .transpose()?;

        let key = trim_non_empty(thread_key)
            .ok_or_else(|| ThreadControlError::InvalidInput {
                field: "thread_key".to_owned(),
                reason: "must be non-empty".to_owned(),
            })?
            .to_owned();
        let slot = self.ensure_slot(&key)?;
        slot.next_generation = slot.next_generation.saturating_add(1);
        let generation = slot.next_generation;

        // Preserve authoritative host baseline across rapid consecutive switches A -> B -> C.
        let baseline = slot
            .latest_host_snapshot
            .clone()
            .or_else(|| slot.confirmed.clone())
            .or_else(|| slot.pending.as_ref().and_then(|p| p.baseline.clone()))
            .or(explicit_baseline);

        let switch_kind = match baseline.as_ref() {
            None => ModelSwitchKind::Initial,
            Some(base) if base.instance_id == target.instance_id => ModelSwitchKind::SameProvider,
            Some(_) => ModelSwitchKind::CrossProvider,
        };

        let min_confirm_seq = [
            baseline_seq,
            slot.latest_host_seq,
            slot.confirmed_seq,
            slot.pending.as_ref().and_then(|p| p.min_confirm_seq),
        ]
        .into_iter()
        .flatten()
        .max();

        slot.pending = Some(PendingEntry {
            generation,
            request_id: req_id,
            phase: PendingSwitchPhase::InFlight,
            switch_kind,
            target,
            baseline,
            started_at_ms: now_ms,
            confirmed_at_ms: None,
            min_confirm_seq,
        });

        slot.pending_view(&key)?
            .ok_or_else(|| ThreadControlError::InvalidInput {
                field: "pending".to_owned(),
                reason: "pending entry was not stored".to_owned(),
            })
    }

    /// Confirms the RPC succeeded for `request_id`.
    pub fn confirm_switch(
        &mut self,
        thread_key: &str,
        request_id: &str,
        confirmed_seq: Option<u64>,
        now_ms: i64,
    ) -> Result<SwitchConfirmResult, ThreadControlError> {
        let key = trim_non_empty(thread_key).ok_or_else(|| ThreadControlError::InvalidInput {
            field: "thread_key".to_owned(),
            reason: "must be non-empty".to_owned(),
        })?;
        let req_id =
            trim_non_empty(request_id).ok_or_else(|| ThreadControlError::InvalidInput {
                field: "request_id".to_owned(),
                reason: "must be non-empty".to_owned(),
            })?;
        let Some(slot) = self.slots.get_mut(key) else {
            return Ok(SwitchConfirmResult {
                outcome: SwitchConfirmOutcome::StaleRequestIgnored,
                effective_selection_json: None,
                pending: None,
            });
        };
        if slot.pending.as_ref().is_none_or(|p| p.request_id != req_id) {
            return Ok(SwitchConfirmResult {
                outcome: SwitchConfirmOutcome::StaleRequestIgnored,
                effective_selection_json: slot
                    .effective_selection()
                    .map(serialize_model_selection)
                    .transpose()?,
                pending: slot.pending_view(key)?,
            });
        }

        let already_echoed = slot.pending.as_ref().is_some_and(|p| {
            slot.latest_host_snapshot
                .as_ref()
                .is_some_and(|snap| model_selections_match(snap, &p.target))
                && confirmed_seq
                    .is_none_or(|min_seq| slot.latest_host_seq.is_some_and(|s| s >= min_seq))
        });

        if already_echoed {
            if let Some(pending) = slot.pending.take() {
                slot.confirmed = Some(pending.target);
                slot.confirmed_seq = confirmed_seq.or(slot.latest_host_seq);
            }
            return Ok(SwitchConfirmResult {
                outcome: SwitchConfirmOutcome::AlreadyEchoed,
                effective_selection_json: slot
                    .effective_selection()
                    .map(serialize_model_selection)
                    .transpose()?,
                pending: None,
            });
        }

        if let Some(pending) = slot.pending.as_mut() {
            pending.phase = PendingSwitchPhase::AwaitingEcho;
            pending.confirmed_at_ms = Some(now_ms);
            if let Some(seq) = confirmed_seq {
                pending.min_confirm_seq = Some(pending.min_confirm_seq.map_or(seq, |p| p.max(seq)));
            }
        }

        Ok(SwitchConfirmResult {
            outcome: SwitchConfirmOutcome::AwaitingHostEcho,
            effective_selection_json: slot
                .effective_selection()
                .map(serialize_model_selection)
                .transpose()?,
            pending: slot.pending_view(key)?,
        })
    }

    /// Fails the pending switch for `request_id` and rolls back to the freshest host snapshot.
    pub fn fail_switch(
        &mut self,
        thread_key: &str,
        request_id: &str,
        error_message: Option<&str>,
    ) -> Result<SwitchFailResult, ThreadControlError> {
        let key = trim_non_empty(thread_key).ok_or_else(|| ThreadControlError::InvalidInput {
            field: "thread_key".to_owned(),
            reason: "must be non-empty".to_owned(),
        })?;
        let req_id =
            trim_non_empty(request_id).ok_or_else(|| ThreadControlError::InvalidInput {
                field: "request_id".to_owned(),
                reason: "must be non-empty".to_owned(),
            })?;
        let Some(slot) = self.slots.get_mut(key) else {
            return Ok(SwitchFailResult {
                outcome: SwitchFailOutcome::StaleRequestIgnored,
                effective_selection_json: None,
                error_message: None,
                pending: None,
            });
        };
        if slot.pending.as_ref().is_none_or(|p| p.request_id != req_id) {
            return Ok(SwitchFailResult {
                outcome: SwitchFailOutcome::StaleRequestIgnored,
                effective_selection_json: slot
                    .effective_selection()
                    .map(serialize_model_selection)
                    .transpose()?,
                error_message: None,
                pending: slot.pending_view(key)?,
            });
        }

        let failed = slot.pending.take();
        if let Some(latest) = slot.latest_host_snapshot.clone() {
            let latest_not_older = match (slot.latest_host_seq, slot.confirmed_seq) {
                (Some(latest_seq), Some(conf_seq)) => latest_seq >= conf_seq,
                _ => true,
            };
            if slot.confirmed.is_none() || latest_not_older {
                slot.confirmed = Some(latest);
                if let Some(seq) = slot.latest_host_seq {
                    slot.confirmed_seq = Some(slot.confirmed_seq.map_or(seq, |prev| prev.max(seq)));
                }
            }
        } else if slot.confirmed.is_none() {
            slot.confirmed = failed.and_then(|p| p.baseline);
        }

        Ok(SwitchFailResult {
            outcome: SwitchFailOutcome::RolledBack,
            effective_selection_json: slot
                .effective_selection()
                .map(serialize_model_selection)
                .transpose()?,
            error_message: error_message.and_then(trim_non_empty).map(str::to_owned),
            pending: None,
        })
    }

    /// Reconciles an incoming host `card_updated` / `checkpoint` snapshot against the pending
    /// switch guard, preventing stale snapshots from snapping the UI back to an older model.
    pub fn reconcile_snapshot(
        &mut self,
        thread_key: &str,
        snapshot_selection_json: &str,
        snapshot_seq: Option<u64>,
        now_ms: i64,
    ) -> Result<ModelSwitchReconcileResult, ThreadControlError> {
        let key = trim_non_empty(thread_key)
            .ok_or_else(|| ThreadControlError::InvalidInput {
                field: "thread_key".to_owned(),
                reason: "must be non-empty".to_owned(),
            })?
            .to_owned();
        let snapshot =
            parse_model_selection_json(snapshot_selection_json, "snapshot_selection_json")?;
        let config = self.config;
        let slot = self.ensure_slot(&key)?;

        // Never overwrite a sequenced host snapshot with an unsequenced or older snapshot.
        match (snapshot_seq, slot.latest_host_seq) {
            (Some(incoming), Some(prev)) if incoming >= prev => {
                slot.latest_host_snapshot = Some(snapshot.clone());
                slot.latest_host_seq = Some(incoming);
            }
            (Some(incoming), None) => {
                slot.latest_host_snapshot = Some(snapshot.clone());
                slot.latest_host_seq = Some(incoming);
            }
            (None, None) => {
                slot.latest_host_snapshot = Some(snapshot.clone());
            }
            (Some(_), Some(_)) | (None, Some(_)) => {}
        }

        let Some(pending) = slot.pending.clone() else {
            if let (Some(incoming), Some(confirmed_seq)) = (snapshot_seq, slot.confirmed_seq)
                && incoming < confirmed_seq
                && let Some(confirmed) = &slot.confirmed
            {
                return Ok(ModelSwitchReconcileResult {
                    action: ModelSwitchReconcileAction::HoldPendingStaleSeq,
                    effective_selection_json: serialize_model_selection(confirmed)?,
                    snapped_back_prevented: true,
                    pending: None,
                });
            }
            slot.confirmed = Some(snapshot.clone());
            if let Some(seq) = snapshot_seq {
                slot.confirmed_seq = Some(slot.confirmed_seq.map_or(seq, |prev| prev.max(seq)));
            }
            return Ok(ModelSwitchReconcileResult {
                action: ModelSwitchReconcileAction::AdoptSnapshot,
                effective_selection_json: serialize_model_selection(&snapshot)?,
                snapped_back_prevented: false,
                pending: None,
            });
        };

        // 1. Stale sequence number must be rejected BEFORE target match or timeout adoption so
        // an out-of-order snapshot (e.g. A->B->A race) can never prematurely confirm or regress seq.
        let min_seq_floor = pending
            .min_confirm_seq
            .into_iter()
            .chain(slot.confirmed_seq)
            .max();
        if let (Some(incoming), Some(floor)) = (snapshot_seq, min_seq_floor)
            && incoming < floor
        {
            return Ok(ModelSwitchReconcileResult {
                action: ModelSwitchReconcileAction::HoldPendingStaleSeq,
                effective_selection_json: serialize_model_selection(&pending.target)?,
                snapped_back_prevented: true,
                pending: slot.pending_view(&key)?,
            });
        }

        // 2. Snapshot matches pending target (and is not stale-seq) -> host echoed our switch.
        if model_selections_match(&snapshot, &pending.target) {
            slot.pending = None;
            slot.confirmed = Some(snapshot.clone());
            if let Some(seq) = snapshot_seq {
                slot.confirmed_seq = Some(slot.confirmed_seq.map_or(seq, |prev| prev.max(seq)));
            }
            return Ok(ModelSwitchReconcileResult {
                action: ModelSwitchReconcileAction::ConfirmedBySnapshot,
                effective_selection_json: serialize_model_selection(&snapshot)?,
                snapped_back_prevented: false,
                pending: None,
            });
        }

        // 3. Timeout check so UI can never stay wedged indefinitely.
        let timed_out = match pending.phase {
            PendingSwitchPhase::InFlight => {
                now_ms.saturating_sub(pending.started_at_ms) >= config.in_flight_timeout_ms
            }
            PendingSwitchPhase::AwaitingEcho => {
                let anchor = pending.confirmed_at_ms.unwrap_or(pending.started_at_ms);
                now_ms.saturating_sub(anchor) >= config.echo_timeout_ms
            }
        };
        if timed_out {
            slot.pending = None;
            slot.confirmed = Some(snapshot.clone());
            if let Some(seq) = snapshot_seq {
                slot.confirmed_seq = Some(slot.confirmed_seq.map_or(seq, |prev| prev.max(seq)));
            }
            return Ok(ModelSwitchReconcileResult {
                action: ModelSwitchReconcileAction::ExpiredAdoptSnapshot,
                effective_selection_json: serialize_model_selection(&snapshot)?,
                snapped_back_prevented: false,
                pending: None,
            });
        }

        // 4. Snapshot still carries pre-switch baseline -> reject snap-back.
        if pending
            .baseline
            .as_ref()
            .is_some_and(|base| model_selections_match(&snapshot, base))
        {
            return Ok(ModelSwitchReconcileResult {
                action: ModelSwitchReconcileAction::HoldPendingStaleBaseline,
                effective_selection_json: serialize_model_selection(&pending.target)?,
                snapped_back_prevented: true,
                pending: slot.pending_view(&key)?,
            });
        }

        // 5. Third selection (neither baseline nor target).
        match pending.phase {
            PendingSwitchPhase::InFlight => Ok(ModelSwitchReconcileResult {
                action: ModelSwitchReconcileAction::HoldPendingInFlight,
                effective_selection_json: serialize_model_selection(&pending.target)?,
                snapped_back_prevented: true,
                pending: slot.pending_view(&key)?,
            }),
            PendingSwitchPhase::AwaitingEcho => {
                slot.pending = None;
                slot.confirmed = Some(snapshot.clone());
                if let Some(seq) = snapshot_seq {
                    slot.confirmed_seq = Some(slot.confirmed_seq.map_or(seq, |prev| prev.max(seq)));
                }
                Ok(ModelSwitchReconcileResult {
                    action: ModelSwitchReconcileAction::SupersededByExternalSnapshot,
                    effective_selection_json: serialize_model_selection(&snapshot)?,
                    snapped_back_prevented: false,
                    pending: None,
                })
            }
        }
    }

    pub fn pending_switch(
        &self,
        thread_key: &str,
    ) -> Result<Option<PendingModelSwitch>, ThreadControlError> {
        let Some(key) = trim_non_empty(thread_key) else {
            return Ok(None);
        };
        let Some(slot) = self.slots.get(key) else {
            return Ok(None);
        };
        slot.pending_view(key)
    }

    pub fn effective_selection_json(
        &self,
        thread_key: &str,
    ) -> Result<Option<String>, ThreadControlError> {
        let Some(key) = trim_non_empty(thread_key) else {
            return Ok(None);
        };
        let Some(slot) = self.slots.get(key) else {
            return Ok(None);
        };
        slot.effective_selection()
            .map(serialize_model_selection)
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
