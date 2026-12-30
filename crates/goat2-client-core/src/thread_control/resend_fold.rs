// Parity-Pair: packages/goat2-client/src/queueFold.ts
// Parity-Pair: packages/goat2-client/src/queueTracker.ts
//! R-20B: Canonical Rust projector over `checkpoint.fold` (`heldInputs`, `openRequests`,
//! `queuedInputs`, `steeredInputs`, `pendingSteers`, `startingInputIds`, `startHold`) and live
//! log events (`checkpoint`, `request.opened`, `request.resolved`, `input.accepted`,
//! `input.changed`, `input.steering`, `input.steer_read`, `input.delivered`, `run.started`,
//! `run.accepted`, `item.completed`, `run.finished`).
//!
//! Line-for-line parity with `crates/goat2-thread-store/src/fold/event.rs`,
//! `packages/goat2-client/src/queueFold.ts`, and `crates/goat2-host-ports/src/core/mod.rs`
//! (`switch_blocker`).

mod turn;

use std::collections::{HashMap, HashSet};

use goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS;
use serde_json::Value;

use super::resend_fold_types::{
    ProjectedOpenRequest, ProjectedQueuedInput, ProjectedResendItem, ProjectedStartHold,
    RawStartHold, StartHoldReasonKind, SwitchBlockerKind, SwitchBlockerState,
    ThreadControlFoldSnapshot, build_open_request, json_str_trimmed, json_u64, parse_open_request,
    parse_queued_input, parse_start_hold, parse_string_list,
};
use super::turn_signals::TurnSignals;
use super::turn_state::LocalTurnInput;
use super::{
    MAX_FOLD_EVENTS_PER_BATCH, MAX_THREAD_CONTROL_FOLD_JSON_BYTES, ThreadControlError,
    check_json_size, trim_non_empty,
};

const SWITCH_BLOCKER_RUNNING_MSG: &str = "The thread is running; switch providers once it is idle.";
const SWITCH_BLOCKER_RESEND_MSG: &str =
    "Resend or drop the unconfirmed message before switching providers.";
const SWITCH_BLOCKER_RUNLESS_MSG: &str = "Answer the open request before switching providers.";
const SWITCH_BLOCKER_START_HOLD_MSG: &str =
    "Waiting for an active engine turn before switching providers.";
const SWITCH_BLOCKER_FENCED_MSG: &str = "The thread is fenced and cannot switch providers.";

fn resend_request_id(run_id: &str) -> String {
    format!("resend:{run_id}")
}

fn clamp_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn take_by_id(
    list: &mut Vec<ProjectedQueuedInput>,
    input_id: &str,
) -> Option<ProjectedQueuedInput> {
    let pos = list.iter().position(|q| q.input_id == input_id)?;
    Some(list.remove(pos))
}

fn iso_if_valid(raw: Option<&str>) -> Option<String> {
    let trimmed = raw.and_then(trim_non_empty)?;
    goat2_contracts::serde_util::is_rfc3339(trimmed).then(|| trimmed.to_owned())
}

#[derive(Debug, Clone)]
struct HeldGroup {
    request_id: String,
    run_id: String,
    inputs: Vec<ProjectedQueuedInput>,
}

/// Incremental, deterministic projector over `checkpoint.fold`, `card` overlays, and live thread
/// log events.
#[derive(Debug, Clone, Default)]
pub struct ThreadControlFoldProjector {
    active_run_id: Option<String>,
    active_run_started_at: Option<String>,
    active_run_input_ids: Vec<String>,
    active_run_reached_engine: bool,
    queued_inputs: Vec<ProjectedQueuedInput>,
    held_inputs: Vec<HeldGroup>,
    steered_inputs: Vec<ProjectedQueuedInput>,
    pending_steers: Vec<ProjectedQueuedInput>,
    starting_input_ids: Vec<String>,
    open_requests: Vec<ProjectedOpenRequest>,
    synthesized_request_ids: HashSet<String>,
    last_run_outcome: Option<String>,
    has_pending_handoff: bool,
    pending_handoff_id: Option<String>,
    queue_revision: Option<u64>,
    fenced: bool,
    start_hold: Option<RawStartHold>,
    turn: TurnSignals,
}

impl ThreadControlFoldProjector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn is_active_run(&self, run_id: Option<&str>) -> bool {
        match (run_id, self.active_run_id.as_deref()) {
            (Some(r), Some(active)) => r == active,
            _ => false,
        }
    }

    fn holds_run(&self, run_id: &str) -> bool {
        self.start_hold.as_ref().is_some_and(|h| h.run_id == run_id)
    }

    /// Ends the start hold of run_id: the engine took the run, or the run is over.
    fn end_start_hold(&mut self, run_id: Option<&str>) {
        if run_id.is_some_and(|run| self.holds_run(run)) {
            self.start_hold = None;
        }
    }

    fn ensure_resend(&mut self, run_id: &str, at: Option<&str>) -> usize {
        let req_id = resend_request_id(run_id);
        if !self.open_requests.iter().any(|r| r.request_id == req_id) {
            let summary = clamp_chars(
                &format!("Run {run_id} may not have reached the engine. Resend or drop it."),
                NEEDS_YOU_SUMMARY_MAX_CHARS,
            );
            self.open_requests.push(build_open_request(
                req_id.clone(),
                Some(run_id.to_owned()),
                None,
                "resend".to_owned(),
                summary,
                None,
                None,
                None,
                false,
                at.and_then(trim_non_empty).map(str::to_owned),
                None,
            ));
            self.synthesized_request_ids.insert(req_id.clone());
        }
        if let Some(pos) = self.held_inputs.iter().position(|h| h.run_id == run_id) {
            return pos;
        }
        self.held_inputs.push(HeldGroup {
            request_id: req_id,
            run_id: run_id.to_owned(),
            inputs: Vec::new(),
        });
        self.held_inputs.len().saturating_sub(1)
    }

    fn parse_queued_array(value: Option<&Value>) -> Vec<ProjectedQueuedInput> {
        value
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_object)
                    .filter_map(parse_queued_input)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn apply_fold_obj(&mut self, fold: &serde_json::Map<String, Value>) {
        self.active_run_id = json_str_trimmed(fold, "activeRunId");
        self.active_run_started_at = fold
            .get("activeRunStartedAt")
            .and_then(Value::as_str)
            .and_then(|s| iso_if_valid(Some(s)));
        self.active_run_input_ids = parse_string_list(fold.get("activeRunInputIds"));
        self.active_run_reached_engine = fold
            .get("activeRunReachedEngine")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.queued_inputs = Self::parse_queued_array(fold.get("queuedInputs"));
        self.steered_inputs = Self::parse_queued_array(fold.get("steeredInputs"));
        self.pending_steers = Self::parse_queued_array(fold.get("pendingSteers"));
        self.starting_input_ids = parse_string_list(fold.get("startingInputIds"));
        self.held_inputs = fold
            .get("heldInputs")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_object)
                    .filter_map(|h| {
                        let req_id = json_str_trimmed(h, "requestId")?;
                        let run_id = json_str_trimmed(h, "runId").unwrap_or_else(|| {
                            req_id.strip_prefix("resend:").unwrap_or(&req_id).to_owned()
                        });
                        Some(HeldGroup {
                            request_id: req_id,
                            run_id,
                            inputs: Self::parse_queued_array(h.get("inputs")),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.open_requests = fold
            .get("openRequests")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_object)
                    .filter_map(|req| parse_open_request(req, None))
                    .collect()
            })
            .unwrap_or_default();
        self.synthesized_request_ids.clear();
        self.last_run_outcome = json_str_trimmed(fold, "lastRunOutcome");
        if let Some(ph) = fold.get("pendingHandoff").filter(|v| !v.is_null()) {
            self.has_pending_handoff = true;
            self.pending_handoff_id = ph
                .as_object()
                .and_then(|obj| json_str_trimmed(obj, "contextHandoffId"));
        } else {
            self.has_pending_handoff = false;
            self.pending_handoff_id = None;
        }
        if self
            .start_hold
            .as_ref()
            .is_some_and(|h| self.active_run_id.as_deref() != Some(h.run_id.as_str()))
        {
            self.start_hold = None;
        }
        self.enforce_starting_invariant();
        self.turn.apply_fold(
            self.active_run_id.as_deref(),
            self.active_run_reached_engine,
            &self.active_run_input_ids,
            &self.queued_inputs,
        );
    }

    fn is_full_served_card(card: &serde_json::Map<String, Value>) -> bool {
        card.contains_key("id")
            || card.contains_key("status")
            || card.contains_key("cardSeq")
            || card.contains_key("appliedSeq")
            || card.contains_key("engine")
            || card.contains_key("kind")
    }

    fn apply_card_obj(
        &mut self,
        card: &serde_json::Map<String, Value>,
        persisted_checkpoint: bool,
    ) {
        self.turn
            .apply_card(card, persisted_checkpoint, Self::is_full_served_card(card));
        if let Some(rev) = json_u64(card.get("queueRevision")) {
            self.queue_revision = Some(rev);
        }
        if persisted_checkpoint {
            // Persisted checkpoint cards strip wire-only `fenced` and `startHold`: never wipe
            // live wire-only state when absent; only adopt them if explicitly present and non-null.
            if card.get("fenced").is_some_and(|v| !v.is_null()) {
                self.fenced = true;
            }
            if let Some(hold) = card
                .get("startHold")
                .and_then(Value::as_object)
                .and_then(parse_start_hold)
            {
                self.start_hold = Some(hold);
            }
        } else {
            let full_card = Self::is_full_served_card(card);
            if card.contains_key("fenced") || full_card {
                self.fenced = card.get("fenced").is_some_and(|v| !v.is_null());
            }
            if card.contains_key("startHold") || full_card {
                self.start_hold = card
                    .get("startHold")
                    .and_then(Value::as_object)
                    .and_then(parse_start_hold);
            }
        }
        if self.active_run_id.is_none()
            && let Some(active) = json_str_trimmed(card, "activeRunId")
        {
            self.active_run_id = Some(active);
        }
    }

    fn enforce_starting_invariant(&mut self) {
        if self.starting_input_ids.is_empty() {
            return;
        }
        let queued_ids: HashSet<&str> = self
            .queued_inputs
            .iter()
            .map(|q| q.input_id.as_str())
            .collect();
        let active_ids: HashSet<&str> = self
            .active_run_input_ids
            .iter()
            .map(String::as_str)
            .collect();
        self.starting_input_ids
            .retain(|id| queued_ids.contains(id.as_str()) && !active_ids.contains(id.as_str()));
    }

    fn apply_event_obj(&mut self, obj: &serde_json::Map<String, Value>) {
        let Some(raw_tag) = obj
            .get("type")
            .and_then(Value::as_str)
            .and_then(trim_non_empty)
        else {
            return;
        };
        let tag = raw_tag.to_ascii_lowercase();
        let line_at = obj.get("at").and_then(Value::as_str);
        self.turn.observe(
            &tag,
            obj,
            self.active_run_id.as_deref(),
            &self.queued_inputs,
        );

        match tag.as_str() {
            "checkpoint" => {
                if let Some(fold) = obj.get("fold").and_then(Value::as_object) {
                    self.apply_fold_obj(fold);
                }
                if let Some(card) = obj.get("card").and_then(Value::as_object) {
                    self.apply_card_obj(card, true);
                }
                return;
            }
            "thread_caught_up" => {
                if let Some(fold) = obj.get("fold").and_then(Value::as_object) {
                    self.apply_fold_obj(fold);
                }
                if let Some(card) = obj.get("card").and_then(Value::as_object) {
                    self.apply_card_obj(card, false);
                }
                return;
            }
            "card_updated" | "card_changed" | "thread.card" => {
                if let Some(card) = obj.get("card").and_then(Value::as_object) {
                    self.apply_card_obj(card, false);
                } else {
                    self.apply_card_obj(obj, false);
                }
                return;
            }
            "input.steering" | "input_steering" => {
                if let Some(id) = json_str_trimmed(obj, "inputId")
                    && let Some(input) = take_by_id(&mut self.queued_inputs, &id)
                {
                    self.pending_steers.push(input);
                }
            }
            "input.steer_read" | "input_steer_read" => {
                if let Some(id) = json_str_trimmed(obj, "inputId") {
                    self.steered_inputs.retain(|q| q.input_id != id);
                }
            }
            "input.accepted" | "input_accepted" => {
                if let Some(item) = parse_queued_input(obj) {
                    let id = item.input_id.as_str();
                    let known = self.queued_inputs.iter().any(|q| q.input_id == id)
                        || self.steered_inputs.iter().any(|q| q.input_id == id)
                        || self.pending_steers.iter().any(|q| q.input_id == id)
                        || self
                            .held_inputs
                            .iter()
                            .any(|h| h.inputs.iter().any(|q| q.input_id == id));
                    if !known {
                        let starts_run = obj
                            .get("startsRun")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let pushed_id = item.input_id.clone();
                        self.queued_inputs.push(item);
                        if starts_run {
                            self.starting_input_ids.push(pushed_id);
                        }
                    }
                }
            }
            "input.changed" | "input_changed" => {
                if let Some(id) = json_str_trimmed(obj, "inputId") {
                    if obj.get("startsRun").and_then(Value::as_bool) == Some(false) {
                        self.starting_input_ids.retain(|s| s != &id);
                    }
                    if obj.get("cancelled").and_then(Value::as_bool) == Some(true) {
                        take_by_id(&mut self.queued_inputs, &id);
                    } else if let Some(pos) =
                        self.queued_inputs.iter().position(|q| q.input_id == id)
                    {
                        if let Some(text) = obj.get("text").and_then(Value::as_str) {
                            self.queued_inputs[pos].text = text.to_owned();
                            self.queued_inputs[pos].context_records_count = 0;
                        }
                        if let Some(mode) = json_str_trimmed(obj, "mode") {
                            self.queued_inputs[pos].mode = mode;
                        }
                        if let Some(target_pos) = json_u64(obj.get("position")) {
                            let item = self.queued_inputs.remove(pos);
                            let idx = usize::try_from(target_pos)
                                .unwrap_or(usize::MAX)
                                .min(self.queued_inputs.len());
                            self.queued_inputs.insert(idx, item);
                        }
                    }
                }
            }
            "input.delivered" | "input_delivered" => {
                self.apply_input_delivered(obj, line_at);
            }
            "run.started" | "run_started" => {
                let run_id = json_str_trimmed(obj, "runId");
                self.active_run_id = run_id.clone();
                self.active_run_started_at = iso_if_valid(line_at);
                self.active_run_input_ids = parse_string_list(obj.get("inputIds"));
                self.active_run_reached_engine = false;
                self.steered_inputs.clear();
                // The host writes run.started before it asks the engine for a turn, and only that
                // request can be held. So a hold for this run is still valid, in whichever order
                // the card and this line arrive. A new run ends the hold of an older one.
                if run_id.is_some_and(|run| !self.holds_run(&run)) {
                    self.start_hold = None;
                }
            }
            "run.accepted" | "run_accepted" => {
                let run_id = json_str_trimmed(obj, "runId");
                if self.is_active_run(run_id.as_deref()) {
                    self.active_run_reached_engine = true;
                }
                self.end_start_hold(run_id.as_deref());
            }
            "item.completed" | "item_completed" => {
                if self.is_active_run(json_str_trimmed(obj, "runId").as_deref()) {
                    self.active_run_reached_engine = true;
                }
                if let Some(item) = obj.get("item").and_then(Value::as_object)
                    && json_str_trimmed(item, "type")
                        .is_some_and(|t| t.eq_ignore_ascii_case("handoff"))
                {
                    let status = json_str_trimmed(item, "handoffStatus")
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    let item_handoff_id = json_str_trimmed(item, "contextHandoffId");
                    let matches_active = match (&self.pending_handoff_id, &item_handoff_id) {
                        (Some(active_id), Some(cid)) => active_id == cid,
                        (Some(_), None) => false,
                        (None, _) => true,
                    };
                    if (status == "ready" || status == "failed") && matches_active {
                        self.has_pending_handoff = false;
                        self.pending_handoff_id = None;
                    }
                }
            }
            "provider.switched" | "provider_switched" => {
                self.has_pending_handoff = true;
                self.pending_handoff_id = json_str_trimmed(obj, "contextHandoffId");
            }
            "branch.switched" | "branch_switched" => {
                self.has_pending_handoff = false;
                self.pending_handoff_id = None;
            }
            "session.cleared" | "session_cleared" => {
                self.has_pending_handoff = false;
                self.pending_handoff_id = None;
                self.start_hold = None;
            }
            "request.opened" | "request_opened" => {
                if let Some(opened) = parse_open_request(obj, line_at) {
                    if opened.kind != "resend" && self.is_active_run(opened.run_id.as_deref()) {
                        self.active_run_reached_engine = true;
                    }
                    if let Some(existing) = self
                        .open_requests
                        .iter_mut()
                        .find(|r| r.request_id == opened.request_id)
                    {
                        let was_synthesized =
                            self.synthesized_request_ids.remove(&opened.request_id);
                        let is_resumed_message = opened.response_mode.as_deref() == Some("message")
                            && opened.resumed_after_restart;
                        if was_synthesized || is_resumed_message {
                            let preserved = existing.opened_at.clone();
                            *existing = opened;
                            existing.opened_at = preserved;
                        }
                    } else {
                        self.open_requests.push(opened);
                    }
                }
            }
            "request.resolved" | "request_resolved" => {
                if let Some(req_id) = json_str_trimmed(obj, "requestId") {
                    self.synthesized_request_ids.remove(&req_id);
                    self.open_requests.retain(|r| r.request_id != req_id);
                    if let Some(pos) = self.held_inputs.iter().position(|h| h.request_id == req_id)
                    {
                        let hold = self.held_inputs.remove(pos);
                        if json_str_trimmed(obj, "outcome")
                            .is_some_and(|o| o.eq_ignore_ascii_case("resend"))
                        {
                            let mut next = hold.inputs;
                            next.append(&mut self.queued_inputs);
                            self.queued_inputs = next;
                        }
                    }
                }
            }
            "run.finished" | "run_finished" => self.apply_run_finished(obj, line_at),
            _ => {}
        }

        self.enforce_starting_invariant();
    }

    fn apply_input_delivered(
        &mut self,
        obj: &serde_json::Map<String, Value>,
        line_at: Option<&str>,
    ) {
        let Some(id) = json_str_trimmed(obj, "inputId") else {
            return;
        };
        self.starting_input_ids.retain(|s| s != &id);
        let is_steer = json_str_trimmed(obj, "as").is_some_and(|a| a.eq_ignore_ascii_case("steer"));
        let outcome = json_str_trimmed(obj, "outcome")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let run_id = json_str_trimmed(obj, "runId");
        match outcome.as_str() {
            "accepted" => {
                let taken = if is_steer {
                    take_by_id(&mut self.pending_steers, &id)
                        .or_else(|| take_by_id(&mut self.queued_inputs, &id))
                } else {
                    take_by_id(&mut self.queued_inputs, &id)
                };
                if is_steer && let Some(item) = taken {
                    self.steered_inputs.push(item);
                }
                if !is_steer {
                    if self.is_active_run(run_id.as_deref()) {
                        self.active_run_reached_engine = true;
                    }
                    self.end_start_hold(run_id.as_deref());
                }
            }
            "declined" => {
                self.active_run_input_ids.retain(|s| s != &id);
                if is_steer && let Some(pending) = take_by_id(&mut self.pending_steers, &id) {
                    self.queued_inputs.insert(0, pending);
                }
                if is_steer
                    && !self.queued_inputs.iter().any(|q| q.input_id == id)
                    && let Some(mut steered) = take_by_id(&mut self.steered_inputs, &id)
                {
                    steered.mode = "followup".to_owned();
                    self.queued_inputs.push(steered);
                }
            }
            "refused" => {
                self.active_run_input_ids.retain(|s| s != &id);
                take_by_id(&mut self.queued_inputs, &id);
                if is_steer {
                    take_by_id(&mut self.pending_steers, &id);
                }
            }
            _ => {
                self.active_run_input_ids.retain(|s| s != &id);
                let taken = if is_steer {
                    take_by_id(&mut self.pending_steers, &id)
                        .or_else(|| take_by_id(&mut self.queued_inputs, &id))
                        .or_else(|| take_by_id(&mut self.steered_inputs, &id))
                } else {
                    take_by_id(&mut self.queued_inputs, &id)
                };
                if let (Some(item), Some(rid)) = (taken, run_id.as_deref()) {
                    let idx = self.ensure_resend(rid, line_at);
                    self.held_inputs[idx].inputs.push(item);
                }
            }
        }
    }

    fn apply_run_finished(&mut self, obj: &serde_json::Map<String, Value>, line_at: Option<&str>) {
        let Some(finished_run_id) = json_str_trimmed(obj, "runId") else {
            return;
        };
        if !self.is_active_run(Some(&finished_run_id)) {
            return;
        }
        let run_inputs = std::mem::take(&mut self.active_run_input_ids);
        let outcome = json_str_trimmed(obj, "outcome")
            .unwrap_or_else(|| "unknown".to_owned())
            .to_ascii_lowercase();
        let unknown_outcome = !matches!(outcome.as_str(), "completed" | "failed" | "interrupted");
        let resend_id = resend_request_id(&finished_run_id);
        let resend_open = self.open_requests.iter().any(|r| r.request_id == resend_id);

        if self.active_run_reached_engine {
            for id in &run_inputs {
                take_by_id(&mut self.queued_inputs, id);
            }
        } else if unknown_outcome || resend_open {
            let held: Vec<ProjectedQueuedInput> = run_inputs
                .iter()
                .filter_map(|id| take_by_id(&mut self.queued_inputs, id))
                .collect();
            let idx = self.ensure_resend(&finished_run_id, line_at);
            self.held_inputs[idx].inputs.extend(held);
        }
        if unknown_outcome {
            self.ensure_resend(&finished_run_id, line_at);
        }
        if !self.pending_steers.is_empty() {
            let pending = std::mem::take(&mut self.pending_steers);
            let idx = self.ensure_resend(&finished_run_id, line_at);
            self.held_inputs[idx].inputs.extend(pending);
        }

        self.active_run_id = None;
        self.active_run_started_at = None;
        self.active_run_reached_engine = false;
        self.last_run_outcome = Some(outcome);
        self.end_start_hold(Some(&finished_run_id));
    }

    pub fn apply_checkpoint_fold_json(
        &mut self,
        fold_json: &str,
        card_json: Option<&str>,
    ) -> Result<(), ThreadControlError> {
        check_json_size(fold_json, MAX_THREAD_CONTROL_FOLD_JSON_BYTES)?;
        let fold_val: Value =
            serde_json::from_str(fold_json).map_err(|err| ThreadControlError::InvalidJson {
                field: "fold_json".to_owned(),
                reason: err.to_string(),
            })?;
        let Some(fold_obj) = fold_val.as_object() else {
            return Err(ThreadControlError::InvalidInput {
                field: "fold_json".to_owned(),
                reason: "expected a JSON object for checkpoint.fold".to_owned(),
            });
        };
        self.apply_fold_obj(fold_obj);
        if let Some(raw_card) = card_json {
            check_json_size(raw_card, MAX_THREAD_CONTROL_FOLD_JSON_BYTES)?;
            if let Some(trimmed) = trim_non_empty(raw_card).filter(|s| *s != "null") {
                self.apply_card_overlay_json(trimmed)?;
            }
        }
        Ok(())
    }

    pub fn apply_card_overlay_json(&mut self, card_json: &str) -> Result<(), ThreadControlError> {
        check_json_size(card_json, MAX_THREAD_CONTROL_FOLD_JSON_BYTES)?;
        let card_val: Value =
            serde_json::from_str(card_json).map_err(|err| ThreadControlError::InvalidJson {
                field: "card_json".to_owned(),
                reason: err.to_string(),
            })?;
        let Some(card_obj) = card_val.as_object() else {
            return Err(ThreadControlError::InvalidInput {
                field: "card_json".to_owned(),
                reason: "expected a JSON object for card overlay".to_owned(),
            });
        };
        self.apply_card_obj(card_obj, false);
        Ok(())
    }

    pub fn apply_event_json(&mut self, event_json: &str) -> Result<(), ThreadControlError> {
        check_json_size(event_json, MAX_THREAD_CONTROL_FOLD_JSON_BYTES)?;
        let val: Value =
            serde_json::from_str(event_json).map_err(|err| ThreadControlError::InvalidJson {
                field: "event_json".to_owned(),
                reason: err.to_string(),
            })?;
        let Some(obj) = val.as_object() else {
            return Err(ThreadControlError::InvalidInput {
                field: "event_json".to_owned(),
                reason: "expected a JSON object for event".to_owned(),
            });
        };
        self.apply_event_obj(obj);
        Ok(())
    }

    pub fn apply_events_json(&mut self, events_json: &str) -> Result<u64, ThreadControlError> {
        check_json_size(events_json, MAX_THREAD_CONTROL_FOLD_JSON_BYTES)?;
        let trimmed = trim_non_empty(events_json).unwrap_or("[]");
        if trimmed == "null" {
            return Ok(0);
        }
        let val: Value =
            serde_json::from_str(trimmed).map_err(|err| ThreadControlError::InvalidJson {
                field: "events_json".to_owned(),
                reason: err.to_string(),
            })?;
        let Some(arr) = val.as_array() else {
            return Err(ThreadControlError::InvalidInput {
                field: "events_json".to_owned(),
                reason: "expected a JSON array of event objects".to_owned(),
            });
        };
        if arr.len() > MAX_FOLD_EVENTS_PER_BATCH {
            return Err(ThreadControlError::LimitExceeded {
                field: "events_json".to_owned(),
                max_items: MAX_FOLD_EVENTS_PER_BATCH,
            });
        }
        let mut applied = 0u64;
        for entry in arr {
            if let Some(obj) = entry.as_object() {
                self.apply_event_obj(obj);
                applied = applied.saturating_add(1);
            }
        }
        Ok(applied)
    }

    pub fn snapshot(&self) -> ThreadControlFoldSnapshot {
        let (visible_queued_inputs, starting_inputs) = self.split_queue();
        let open_resend_items = self.project_resend_items();
        let open_runless_requests = self
            .open_requests
            .iter()
            .filter(|r| r.is_runless)
            .cloned()
            .collect();
        let start_hold = self.project_start_hold();
        let switch_blocker = self.compute_switch_blocker(start_hold.as_ref());
        let turn = self.turn_state(&visible_queued_inputs, &LocalTurnInput::default());

        ThreadControlFoldSnapshot {
            active_run_id: self.active_run_id.clone(),
            active_run_started_at: self.active_run_started_at.clone(),
            active_run_reached_engine: self.active_run_reached_engine,
            last_run_outcome: self.last_run_outcome.clone(),
            queue_revision: self.queue_revision,
            fenced: self.fenced,
            has_pending_handoff: self.has_pending_handoff,
            visible_queued_inputs,
            starting_inputs,
            pending_steers: self.pending_steers.clone(),
            steered_inputs: self.steered_inputs.clone(),
            open_resend_items,
            open_runless_requests,
            all_open_requests: self.open_requests.clone(),
            start_hold,
            switch_blocker,
            turn,
        }
    }

    fn project_resend_items(&self) -> Vec<ProjectedResendItem> {
        let held_by_req_id: HashMap<&str, &HeldGroup> = self
            .held_inputs
            .iter()
            .map(|g| (g.request_id.as_str(), g))
            .collect();
        let mut out = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();

        for req in &self.open_requests {
            if req.kind != "resend" {
                continue;
            }
            seen.insert(req.request_id.as_str());
            let held_inputs = held_by_req_id
                .get(req.request_id.as_str())
                .map(|g| g.inputs.clone())
                .unwrap_or_default();
            let held_input_texts = held_inputs.iter().map(|i| i.text.clone()).collect();
            let run_id = req.run_id.clone().or_else(|| {
                held_by_req_id
                    .get(req.request_id.as_str())
                    .map(|g| g.run_id.clone())
            });
            out.push(ProjectedResendItem {
                request_id: req.request_id.clone(),
                run_id,
                summary: req.summary.clone(),
                opened_at: req.opened_at.clone(),
                held_inputs,
                held_input_texts,
            });
        }
        for group in &self.held_inputs {
            if seen.contains(group.request_id.as_str()) {
                continue;
            }
            let held_input_texts = group.inputs.iter().map(|i| i.text.clone()).collect();
            let summary = clamp_chars(
                &format!(
                    "Run {} may not have reached the engine. Resend or drop it.",
                    group.run_id
                ),
                NEEDS_YOU_SUMMARY_MAX_CHARS,
            );
            out.push(ProjectedResendItem {
                request_id: group.request_id.clone(),
                run_id: Some(group.run_id.clone()),
                summary,
                opened_at: None,
                held_inputs: group.inputs.clone(),
                held_input_texts,
            });
        }
        out
    }

    fn project_start_hold(&self) -> Option<ProjectedStartHold> {
        let h = self.start_hold.as_ref()?;
        let is_active = !self.fenced && self.active_run_id.as_deref() == Some(h.run_id.as_str());
        let stoppable_native_turn_id =
            if is_active && matches!(h.reason, StartHoldReasonKind::UnownedTurn) {
                h.native_turn_id.clone()
            } else {
                None
            };
        let turn_label = match &h.native_turn_id {
            Some(id) => format!("turn {id}"),
            None => "a turn".to_owned(),
        };
        let (title, description) = match &h.reason {
            StartHoldReasonKind::RestartSurvivor => (
                "Waiting for an earlier Codex turn".to_owned(),
                format!(
                    "Codex is still working on {turn_label}, which an earlier run of this thread started. This message starts when it ends."
                ),
            ),
            StartHoldReasonKind::UnownedTurn | StartHoldReasonKind::Other { .. } => (
                "Waiting for another Codex turn".to_owned(),
                format!(
                    "Codex is working on {turn_label} that no message here started, such as a goal continuation. This message starts when it ends."
                ),
            ),
        };
        Some(ProjectedStartHold {
            run_id: h.run_id.clone(),
            reason: h.reason.clone(),
            native_turn_id: h.native_turn_id.clone(),
            is_active,
            stoppable_native_turn_id,
            title,
            description,
        })
    }

    fn compute_switch_blocker(
        &self,
        start_hold: Option<&ProjectedStartHold>,
    ) -> SwitchBlockerState {
        let blocked_by_fence = self.fenced;
        let blocked_by_active_run = self.active_run_id.is_some();
        let blocked_by_pending_steer = !self.pending_steers.is_empty();
        let blocked_by_starting_input = !self.starting_input_ids.is_empty();
        let blocked_by_resend =
            !self.held_inputs.is_empty() || self.open_requests.iter().any(|r| r.kind == "resend");
        let blocked_by_open_runless_request =
            self.open_requests.iter().any(|r| r.blocks_provider_switch);
        let blocked_by_non_engine_runless_request = self
            .open_requests
            .iter()
            .any(|r| r.blocks_provider_switch && !r.is_engine_session_request);
        let blocked_by_start_hold = start_hold.is_some_and(|h| h.is_active);

        let blocked_before_session_stop = blocked_by_fence
            || blocked_by_active_run
            || blocked_by_pending_steer
            || blocked_by_starting_input
            || blocked_by_resend
            || blocked_by_non_engine_runless_request;
        let blocked_after_session_stop =
            blocked_before_session_stop || blocked_by_open_runless_request;
        let can_switch_cross_provider = !blocked_after_session_stop && !blocked_by_start_hold;

        let (primary_kind, message) = if blocked_by_fence {
            (
                SwitchBlockerKind::Fenced,
                Some(SWITCH_BLOCKER_FENCED_MSG.to_owned()),
            )
        } else if blocked_by_start_hold {
            (
                SwitchBlockerKind::StartHold,
                Some(SWITCH_BLOCKER_START_HOLD_MSG.to_owned()),
            )
        } else if blocked_by_active_run {
            (
                SwitchBlockerKind::ActiveRun,
                Some(SWITCH_BLOCKER_RUNNING_MSG.to_owned()),
            )
        } else if blocked_by_pending_steer {
            (
                SwitchBlockerKind::PendingSteer,
                Some(SWITCH_BLOCKER_RUNNING_MSG.to_owned()),
            )
        } else if blocked_by_starting_input {
            (
                SwitchBlockerKind::StartingInput,
                Some(SWITCH_BLOCKER_RUNNING_MSG.to_owned()),
            )
        } else if blocked_by_resend {
            (
                SwitchBlockerKind::UnconfirmedResend,
                Some(SWITCH_BLOCKER_RESEND_MSG.to_owned()),
            )
        } else if blocked_by_open_runless_request {
            (
                SwitchBlockerKind::OpenRunlessRequest,
                Some(SWITCH_BLOCKER_RUNLESS_MSG.to_owned()),
            )
        } else {
            (SwitchBlockerKind::None, None)
        };

        SwitchBlockerState {
            can_switch_cross_provider,
            blocked_before_session_stop,
            blocked_after_session_stop,
            blocked_by_fence,
            blocked_by_active_run,
            blocked_by_pending_steer,
            blocked_by_starting_input,
            blocked_by_resend,
            blocked_by_open_runless_request,
            blocked_by_non_engine_runless_request,
            blocked_by_start_hold,
            primary_kind,
            message,
        }
    }
}

/// One-shot convenience projector over an optional `checkpoint.fold`, optional `card` overlay, and
/// optional JSON array of live log events.
pub fn project_thread_control_fold(
    checkpoint_fold_json: Option<&str>,
    card_json: Option<&str>,
    events_json: Option<&str>,
) -> Result<ThreadControlFoldSnapshot, ThreadControlError> {
    if let Some(raw) = checkpoint_fold_json {
        check_json_size(raw, MAX_THREAD_CONTROL_FOLD_JSON_BYTES)?;
    }
    if let Some(raw) = card_json {
        check_json_size(raw, MAX_THREAD_CONTROL_FOLD_JSON_BYTES)?;
    }
    if let Some(raw) = events_json {
        check_json_size(raw, MAX_THREAD_CONTROL_FOLD_JSON_BYTES)?;
    }
    let mut projector = ThreadControlFoldProjector::new();
    if let Some(fold) = checkpoint_fold_json
        .and_then(trim_non_empty)
        .filter(|s| *s != "null")
    {
        projector.apply_checkpoint_fold_json(fold, card_json)?;
    } else if let Some(card) = card_json.and_then(trim_non_empty).filter(|s| *s != "null") {
        projector.apply_card_overlay_json(card)?;
    }
    if let Some(events) = events_json
        .and_then(trim_non_empty)
        .filter(|s| *s != "null")
    {
        projector.apply_events_json(events)?;
    }
    Ok(projector.snapshot())
}
