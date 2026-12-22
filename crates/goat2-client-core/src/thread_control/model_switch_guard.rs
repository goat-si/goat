//! R-20A: Deterministic pending-switch write-fence state machine preventing stale `card_updated`
//! and `checkpoint` snapshots from snapping the UI back to an older model.

use std::collections::BTreeMap;

use goat2_contracts::ModelSelection;
use serde::{Deserialize, Serialize};

use super::composer_config::{ComposerConfig, ConfigPatch};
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
    /// Only what this request changes. Anything else comes from [ThreadSwitchSlot::target_at].
    chosen: ConfigPatch,
    /// Selection known when the switch began, for a request that only chose modes.
    known_selection: ModelSelection,
    baseline: Option<ComposerConfig>,
    /// Another client's config, and its seq, seen before the confirm. The same card again does not
    /// show whether that change came before or after this one.
    in_flight_host: Option<(ComposerConfig, Option<u64>)>,
    /// Half of a commit (of this or an earlier request) that a card showed on the way here.
    half_commit: Option<ComposerConfig>,
    started_at_ms: i64,
    confirmed_at_ms: Option<i64>,
    min_confirm_seq: Option<u64>,
    /// Newest host seq known to be from before the write landed.
    stale_through_seq: Option<u64>,
    failed: bool,
    /// The host published this target, or a later one.
    passed: bool,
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

    /// True while the host can still publish this switch.
    fn can_land(&self) -> bool {
        !self.failed && !self.passed
    }

    /// True when host still shows the state from before this switch, or half of its commit.
    fn is_pre_commit(&self, target: &ComposerConfig, host: &ComposerConfig) -> bool {
        self.baseline
            .as_ref()
            .is_some_and(|before| host.matches(before) || host.is_partial_commit(before, target))
    }

    /// Config this request leads to when the host refused every earlier one.
    fn target_on(&self, host: &ComposerConfig) -> ComposerConfig {
        ComposerConfig {
            selection: self
                .chosen
                .selection
                .clone()
                .unwrap_or_else(|| host.selection.clone()),
            modes: self.chosen.modes.clone().or(&host.modes),
        }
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
        let (Some(p), Some(target)) = (&self.pending, self.pending_target()) else {
            return Ok(None);
        };
        Ok(Some(PendingModelSwitch {
            thread_key: thread_key.to_owned(),
            generation: p.generation,
            request_id: p.request_id.clone(),
            phase: p.phase,
            switch_kind: p.switch_kind,
            target_selection_json: target.selection_json()?,
            target_runtime_mode: target.modes.runtime,
            target_interaction_mode: target.modes.interaction,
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

    /// Config a request leads to. index is its place in replaced, or the length of replaced for the
    /// pending one. What the request did not choose comes from the earlier requests that count, and
    /// then from the host, so nothing is carried over from a refused request.
    fn target_at(
        &self,
        index: usize,
        counts: impl Fn(&PendingEntry) -> bool,
    ) -> Option<ComposerConfig> {
        let entry = self.replaced.get(index).or(self.pending.as_ref())?;
        let chosen = self
            .replaced
            .iter()
            .take(index)
            .rev()
            .filter(|earlier| counts(earlier))
            .fold(entry.chosen.clone(), |chosen, earlier| {
                chosen.or(&earlier.chosen)
            });
        Some(ComposerConfig {
            selection: chosen.selection.unwrap_or_else(|| {
                self.latest_host_snapshot
                    .as_ref()
                    .map_or(&entry.known_selection, |host| &host.selection)
                    .clone()
            }),
            modes: chosen.modes,
        })
    }

    /// Targets the host can still publish, in commit order. The pending one is last.
    fn targets_ahead(&self) -> Vec<(usize, ComposerConfig)> {
        (0..=self.replaced.len())
            .filter(|index| self.replaced.get(*index).is_none_or(PendingEntry::can_land))
            .filter_map(|index| Some((index, self.target_at(index, PendingEntry::can_land)?)))
            .collect()
    }

    fn pending_target(&self) -> Option<ComposerConfig> {
        self.pending.as_ref()?;
        self.target_at(self.replaced.len(), PendingEntry::can_land)
    }

    /// True when host is a state from before the request at index landed: its baseline, an earlier
    /// target, or half of a commit. Anything else is a change by another client.
    fn is_on_the_way_to(&self, index: usize, host: &ComposerConfig) -> bool {
        let Some(baseline) = self
            .replaced
            .get(index)
            .or(self.pending.as_ref())
            .and_then(|entry| entry.baseline.as_ref())
        else {
            return false;
        };
        let targets: Vec<(usize, ComposerConfig)> = (0..=index)
            .filter(|place| self.replaced.get(*place).is_none_or(|r| !r.failed))
            .filter_map(|place| Some((place, self.target_at(place, PendingEntry::can_land)?)))
            .collect();
        host.matches(baseline)
            || targets
                .iter()
                .any(|(place, target)| *place < index && host.matches(target))
            || shows_half_commit(host, baseline, &targets)
    }

    /// Config the composer should show. Modes nobody chose come from the host.
    fn effective_config(&self) -> Option<ComposerConfig> {
        self.pending_target()
            .or_else(|| self.confirmed.clone())
            .or_else(|| self.latest_host_snapshot.clone())
            .map(|config| config.with_modes_from(self.host_config()))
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

    /// Follows the host through the requests, which it commits in order. Returns true when the card
    /// proves that it reached the pending one.
    ///
    /// The seq cannot tell which request a card shows, because every log line raises it. So a card
    /// counts for the next request when it shows that target. It counts for a later one (the host
    /// may skip cards) only when the config changed since previous. In A -> B -> A, another card of
    /// A therefore proves nothing until B was published or refused.
    fn follow_host(
        &mut self,
        reported: &ComposerConfig,
        snapshot: &ComposerConfig,
        previous: Option<&ComposerConfig>,
    ) -> bool {
        let pending_index = self.replaced.len();
        let ahead = self.targets_ahead();
        let shows_next = ahead
            .first()
            .is_some_and(|(_, target)| snapshot.satisfies(target));
        let first = if shows_next {
            Some(0)
        } else if let Some(previous) = previous {
            ahead
                .iter()
                .position(|(index, target)| {
                    reported.newly_shows(target, previous)
                        || self.replaced.get(*index).is_some_and(|replaced| {
                            reported.newly_shows(&replaced.target_on(previous), previous)
                        })
                })
                // Half of an earlier commit can look like a later target.
                .filter(|found| !shows_half_commit(snapshot, previous, &ahead[..*found]))
        } else {
            // No earlier config to compare with: only the next request can be told apart.
            ahead
                .first()
                .filter(|(_, target)| reported.matches(target))
                .map(|_| 0)
        };
        let Some(first) = first else {
            return false;
        };
        // Requests in a row for the same config cannot be told apart, and need not be.
        let reached = ahead
            .iter()
            .skip(first + 1)
            .take_while(|(_, target)| snapshot.satisfies(target))
            .last()
            .or(ahead.get(first))
            .map_or(0, |(index, _)| *index);
        for passed in self.replaced.iter_mut().take(reached + 1) {
            passed.passed = true;
        }
        reached == pending_index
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
            effective_runtime_mode: effective.modes.runtime,
            effective_interaction_mode: effective.modes.interaction,
            snapped_back_prevented,
            pending: self.pending_view(thread_key)?,
        })
    }
}

/// True when card can be the first half of one of the commits in targets. The host may have skipped
/// cards, so that commit can start from previous or from any earlier target.
fn shows_half_commit(
    card: &ComposerConfig,
    previous: &ComposerConfig,
    targets: &[(usize, ComposerConfig)],
) -> bool {
    targets.iter().enumerate().any(|(place, (_, target))| {
        std::iter::once(previous)
            .chain(targets[..place].iter().map(|(_, earlier)| earlier))
            .any(|before| card.is_partial_commit(before, target))
    })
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
            .map(|s| {
                let field = "baseline_selection_json";
                ConfigPatch::parse(s, field)?.on(None, field)
            })
            .transpose()?;
        let field = "target_selection_json";
        let chosen = ConfigPatch::parse(target_selection_json, field)?;
        let known = self
            .slot(key)
            .and_then(|(_, slot)| slot.effective_config())
            .or_else(|| explicit_baseline.clone());
        let selection = chosen
            .clone()
            .on(known.as_ref().map(|config| &config.selection), field)?
            .selection;
        if selection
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
            Some(base) if base.selection.instance_id == selection.instance_id => {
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

        slot.replaced.extend(previous);
        if slot.replaced.len() > MAX_REMEMBERED_SWITCH_TARGETS {
            let forgotten = slot.replaced.remove(0);
            if forgotten.can_land()
                && let Some(next) = slot.replaced.first_mut()
            {
                next.chosen = next.chosen.clone().or(&forgotten.chosen);
            }
        }
        slot.pending = Some(PendingEntry {
            generation: slot.next_generation,
            request_id,
            phase: PendingSwitchPhase::InFlight,
            switch_kind,
            chosen,
            known_selection: selection,
            baseline,
            in_flight_host: None,
            half_commit: None,
            started_at_ms: now_ms,
            confirmed_at_ms: None,
            min_confirm_seq: newest_known_seq,
            stale_through_seq: newest_known_seq,
            failed: false,
            passed: false,
        });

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
        let host = slot.latest_host_snapshot.clone();
        let host_seq = slot.latest_host_seq;
        let pending_index = slot.replaced.len();
        let is_current = slot
            .pending
            .as_ref()
            .is_some_and(|p| p.request_id == request_id);
        let index = if is_current {
            Some(pending_index)
        } else {
            slot.replaced
                .iter()
                .rposition(|r| r.request_id == request_id)
        };
        let target = index.and_then(|index| slot.target_at(index, PendingEntry::can_land));

        // The host already shows the target, and no earlier switch can still change that.
        let echoed = host.clone().filter(|host| {
            is_current
                && !slot.replaced.iter().any(PendingEntry::can_land)
                && target.as_ref().is_some_and(|target| host.satisfies(target))
                && confirmed_seq.is_none_or(|min| host_seq.is_some_and(|seq| seq >= min))
        });
        let outcome = if let Some(echoed) = echoed {
            slot.settle(echoed, confirmed_seq.or(host_seq));
            SwitchConfirmOutcome::AlreadyEchoed
        } else {
            let on_the_way = index
                .zip(host.as_ref())
                .is_some_and(|(index, host)| slot.is_on_the_way_to(index, host));
            let entry = match index {
                Some(index) if index < pending_index => slot.replaced.get_mut(index),
                Some(_) => slot.pending.as_mut(),
                None => None,
            };
            if let (Some(entry), Some(target)) = (entry, target) {
                entry.phase = PendingSwitchPhase::AwaitingEcho;
                entry.confirmed_at_ms = Some(now_ms);
                entry.min_confirm_seq = entry.min_confirm_seq.max(confirmed_seq);
                let host_is_newer =
                    confirmed_seq.is_some_and(|seq| host_seq.is_some_and(|host| host >= seq));
                if let Some(host) = host.filter(|_| !host_is_newer) {
                    if on_the_way {
                        entry.stale_through_seq = entry.stale_through_seq.max(host_seq);
                    } else if !host.matches(&target) {
                        entry.in_flight_host = Some((host, host_seq));
                    }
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

        let restorable = (0..slot.replaced.len()).rev().find(|&index| {
            slot.replaced[index].can_land()
                && slot
                    .latest_host_snapshot
                    .as_ref()
                    .is_none_or(|host| slot.is_on_the_way_to(index, host))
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
        let field = "snapshot_selection_json";
        let reported = ConfigPatch::parse(snapshot_selection_json, field)?
            .on(known.as_ref().map(|config| &config.selection), field)?;
        let snapshot = reported.clone().with_modes_from(known.as_ref());
        let config = self.config;
        let slot = self.ensure_slot(key)?;
        let previous_seq = slot.latest_host_seq;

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
        let min_seq_floor = pending
            .min_confirm_seq
            .max(slot.confirmed_seq)
            .max(previous_seq);
        if let (Some(incoming), Some(floor)) = (snapshot_seq, min_seq_floor)
            && incoming < floor
        {
            return slot.reconcile_result(
                key,
                ModelSwitchReconcileAction::HoldPendingStaleSeq,
                true,
            );
        }

        // 2. Snapshot shows that the host reached the pending switch. A snapshot without a seq has no
        // place in the order once others have one, so it counts only for a lone switch.
        let has_order = is_latest || !slot.replaced.iter().any(PendingEntry::can_land);
        if has_order && slot.follow_host(&reported, &snapshot, known.as_ref()) {
            let mut echoed = reported;
            echoed.modes = echoed.modes.or(&pending.chosen.modes);
            let echoed = echoed.with_modes_from(known.as_ref());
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
        let target = slot.pending_target();
        let is_half_commit = pending
            .half_commit
            .as_ref()
            .is_some_and(|half| snapshot.matches(half))
            || known.as_ref().is_some_and(|previous| {
                !snapshot.matches(previous)
                    && shows_half_commit(&snapshot, previous, &slot.targets_ahead())
            });
        let is_repeated_in_flight_host =
            pending.in_flight_host.as_ref().is_some_and(|(host, seq)| {
                snapshot.matches(host) && (snapshot_seq.is_none() || snapshot_seq <= *seq)
            });
        if let Some(pending) = slot.pending.as_mut().filter(|_| is_half_commit) {
            pending.half_commit = Some(snapshot.clone());
        }
        if is_half_commit
            || is_repeated_in_flight_host
            || target.is_some_and(|target| pending.is_pre_commit(&target, &snapshot))
        {
            return slot.reconcile_result(
                key,
                ModelSwitchReconcileAction::HoldPendingStaleBaseline,
                true,
            );
        }

        // 5. Snapshot carries the target of a switch that this one replaced.
        let shows_replaced = (0..slot.replaced.len()).any(|index| {
            slot.target_at(index, PendingEntry::can_land)
                .is_some_and(|target| reported.matches(&target))
        });
        if shows_replaced {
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
        // Requests without an answer do not count: they may never have reached the host.
        let target = slot.target_at(slot.replaced.len(), |earlier| {
            earlier.can_land() && earlier.phase == PendingSwitchPhase::AwaitingEcho
        });
        let settled = match (target, host) {
            (Some(target), Some(host))
                if pending.phase == PendingSwitchPhase::AwaitingEcho
                    && slot.is_on_the_way_to(slot.replaced.len(), &host)
                    && !pending.is_after_write(host_seq) =>
            {
                target.with_modes_from(Some(&host))
            }
            (_, Some(host)) | (Some(host), None) => host,
            (None, None) => return Ok(None),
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
                    runtime_mode: config.modes.runtime,
                    interaction_mode: config.modes.interaction,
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
