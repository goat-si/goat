// Parity-Pair: packages/goat2-client/src/hostStore.ts
//! Stateful latest-first `replayGap` & bounded `history_backfill` coordinator (`#6886`).
//!
//! Tracks per-`(environment_id, thread_id)` omitted sequence gaps delivered on over-budget
//! `HostFrame::ThreadCaughtUp`, issues bounded `ClientFrame::HistoryBackfill` requests without
//! blanking or reloading the thread from seq 0, correlates in-flight `reqId`s, and reconciles
//! gap advancement with both `history_backfill` and legacy `read_page` responses.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use thiserror::Error;

use crate::routing::WireMachineRef;

use super::FeedProjectionError;
use super::pagination::{
    HISTORY_BACKFILL_MAX_LIMIT, ProjectedReplayGap, advance_replay_gap, merge_replay_gap,
    project_history_backfill, project_thread_caught_up,
};

/// Default line limit for one `history_backfill` slice when caller passes `0`.
pub const DEFAULT_HISTORY_BACKFILL_LIMIT: u32 = 100;
/// Maximum simultaneously tracked thread backfill states (matches `MAX_OPEN_THREAD_SESSIONS`).
pub const MAX_TRACKED_BACKFILL_SESSIONS: usize = 128;
/// Maximum `reqId` byte length matching `goat2_contracts::client_frame_id`.
const MAX_REQ_ID_BYTES: usize = 256;
/// Safe integer ceiling matching `goat2_contracts::serde_util::safe_u64`.
const MAX_SAFE_U64: u64 = (1u64 << 53) - 1;

/// Typed errors for latest-first replay-gap backfill operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ReplayBackfillError {
    #[error("invalid backfill input `{field}`: {reason}")]
    InvalidInput { field: &'static str, reason: String },
    #[error("no active replay gap for thread `{thread_id}`")]
    NoActiveGap { thread_id: String },
    #[error("history backfill request `{req_id}` is already in flight for thread `{thread_id}`")]
    BackfillInFlight { thread_id: String, req_id: String },
    #[error(transparent)]
    Projection(#[from] FeedProjectionError),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct BackfillSessionKey {
    environment_id: String,
    thread_id: String,
}

#[derive(Debug, Clone)]
struct HeldBackfillSession {
    cursor_epoch: String,
    cursor_seq: u64,
    replay_gap: Option<ProjectedReplayGap>,
    in_flight_req_id: Option<String>,
    in_flight_machine_node_id: Option<String>,
    last_error: Option<String>,
    inherited_has_more: bool,
    has_older: bool,
    touch_seq: u64,
}

/// Snapshot of one thread's latest-first `replayGap` / backfill state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBackfillState {
    pub environment_id: String,
    pub thread_id: String,
    pub cursor_epoch: String,
    pub cursor_seq: u64,
    pub replay_gap: Option<ProjectedReplayGap>,
    pub in_flight_req_id: Option<String>,
    pub last_error: Option<String>,
    pub has_older: bool,
}

/// Outbound `ClientFrame::HistoryBackfill` command emitted by [`ThreadReplayBackfillStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryBackfillCommand {
    pub req_id: String,
    pub thread_id: String,
    pub machine: Option<WireMachineRef>,
    pub from_seq: u64,
    pub before_seq: u64,
    pub limit: u32,
    pub max_bytes: Option<u32>,
    pub wire_json: String,
}

/// Outcome of applying an inbound `HostFrame::HistoryBackfill` JSON frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryBackfillApplyOutcome {
    /// `true` iff the frame matched the active in-flight `req_id` and updated state.
    pub applied: bool,
    pub thread_id: String,
    pub req_id: String,
    pub line_count: u32,
    pub has_more: bool,
    pub next_before_seq: Option<u64>,
    pub replay_gap: Option<ProjectedReplayGap>,
    pub has_older: bool,
}

/// Returns `true` when `subscribe_thread` should send `"allowReplayGap": true`
/// (cursor resumes only; fresh opens with `after: null` omit it, matching RN `threadMethod.ts`).
pub fn should_offer_allow_replay_gap(has_after_cursor: bool) -> bool {
    has_after_cursor
}

/// Builds a canonical `ClientFrame::HistoryBackfill` JSON payload.
pub fn build_history_backfill_wire_json(
    req_id: &str,
    thread_id: &str,
    machine: Option<&WireMachineRef>,
    from_seq: u64,
    before_seq: u64,
    limit: u32,
    max_bytes: Option<u32>,
) -> Result<String, ReplayBackfillError> {
    validate_non_empty("req_id", req_id)?;
    if req_id.len() > MAX_REQ_ID_BYTES {
        return Err(ReplayBackfillError::InvalidInput {
            field: "req_id",
            reason: format!("must be 1..={MAX_REQ_ID_BYTES} bytes"),
        });
    }
    validate_non_empty("thread_id", thread_id)?;
    if from_seq < 1 || before_seq <= from_seq || before_seq > MAX_SAFE_U64 {
        return Err(ReplayBackfillError::InvalidInput {
            field: "seq_range",
            reason: "requires 1 <= from_seq < before_seq <= MAX_SAFE_INTEGER".into(),
        });
    }
    let clamped_limit = if limit == 0 {
        DEFAULT_HISTORY_BACKFILL_LIMIT
    } else {
        limit.min(HISTORY_BACKFILL_MAX_LIMIT)
    };
    let mut obj = Map::new();
    obj.insert("type".into(), Value::String("history_backfill".into()));
    obj.insert("reqId".into(), Value::String(req_id.to_owned()));
    obj.insert("threadId".into(), Value::String(thread_id.to_owned()));
    if let Some(m) = machine {
        let node_id = m.node_id.trim();
        let name = m.name.trim();
        if node_id.is_empty() || name.is_empty() {
            return Err(ReplayBackfillError::InvalidInput {
                field: "machine",
                reason: "machine.nodeId and machine.name must not be empty when provided".into(),
            });
        }
        obj.insert("machine".into(), json!({ "nodeId": node_id, "name": name }));
    }
    obj.insert("fromSeq".into(), Value::from(from_seq));
    obj.insert("beforeSeq".into(), Value::from(before_seq));
    obj.insert("limit".into(), Value::from(clamped_limit));
    if let Some(bytes) = max_bytes.filter(|&b| b > 0) {
        obj.insert("maxBytes".into(), Value::from(bytes));
    }
    serde_json::to_string(&Value::Object(obj)).map_err(|e| ReplayBackfillError::InvalidInput {
        field: "wire_json",
        reason: e.to_string(),
    })
}

/// Pure, bounded store coordinating per-thread latest-first `replayGap` and `history_backfill`.
#[derive(Debug, Default)]
pub struct ThreadReplayBackfillStore {
    sessions: BTreeMap<BackfillSessionKey, HeldBackfillSession>,
    touch_seq: u64,
}

impl ThreadReplayBackfillStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn next_touch(&mut self) -> u64 {
        self.touch_seq = self.touch_seq.wrapping_add(1);
        self.touch_seq
    }

    fn ensure_capacity_for(&mut self, key: &BackfillSessionKey) {
        if self.sessions.contains_key(key) {
            return;
        }
        while self.sessions.len() >= MAX_TRACKED_BACKFILL_SESSIONS {
            let Some(oldest) = self
                .sessions
                .iter()
                .min_by_key(|(_, v)| v.touch_seq)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.sessions.remove(&oldest);
        }
    }

    fn snapshot_of(key: &BackfillSessionKey, held: &HeldBackfillSession) -> ThreadBackfillState {
        ThreadBackfillState {
            environment_id: key.environment_id.clone(),
            thread_id: key.thread_id.clone(),
            cursor_epoch: held.cursor_epoch.clone(),
            cursor_seq: held.cursor_seq,
            replay_gap: held.replay_gap.clone(),
            in_flight_req_id: held.in_flight_req_id.clone(),
            last_error: held.last_error.clone(),
            has_older: held.has_older,
        }
    }

    /// Applies a `HostFrame::ThreadCaughtUp` JSON payload, preserving existing thread state
    /// without blanking/reloading from seq 0 and merging any same-epoch `replayGap`.
    pub fn apply_thread_caught_up_json(
        &mut self,
        environment_id: &str,
        caught_up_json: &str,
    ) -> Result<ThreadBackfillState, ReplayBackfillError> {
        validate_non_empty("environment_id", environment_id)?;
        let projected = project_thread_caught_up(caught_up_json)?;
        if projected.thread_id.trim().is_empty() {
            return Err(ReplayBackfillError::InvalidInput {
                field: "thread_id",
                reason: "must not be empty".into(),
            });
        }
        let key = BackfillSessionKey {
            environment_id: environment_id.to_owned(),
            thread_id: projected.thread_id.clone(),
        };
        self.ensure_capacity_for(&key);
        let touch = self.next_touch();

        // Fail-closed: only adopt a replayGap whose epoch matches this ThreadCaughtUp's cursor epoch
        // when the cursor epoch is present.
        let incoming_gap = projected.replay_gap.as_ref().filter(|g| {
            projected.cursor_epoch.is_empty() || g.cursor_epoch == projected.cursor_epoch
        });
        let inherited_has_more = projected.inherited_history.as_ref().is_some_and(|h| {
            h.next_cursor_json.is_some() || h.status.eq_ignore_ascii_case("pending")
        });

        let entry = self
            .sessions
            .entry(key.clone())
            .or_insert_with(|| HeldBackfillSession {
                cursor_epoch: projected.cursor_epoch.clone(),
                cursor_seq: projected.cursor_seq,
                replay_gap: None,
                in_flight_req_id: None,
                in_flight_machine_node_id: None,
                last_error: None,
                inherited_has_more: false,
                has_older: false,
                touch_seq: touch,
            });

        let epoch_changed = !entry.cursor_epoch.is_empty()
            && !projected.cursor_epoch.is_empty()
            && entry.cursor_epoch != projected.cursor_epoch;
        if epoch_changed {
            entry.replay_gap = None;
            entry.inherited_has_more = false;
            entry.has_older = false;
        }
        // Every `ThreadCaughtUp` starts a fresh subscription generation (matching RN
        // `threadMethod.ts`), so any pre-resubscribe in-flight backfill request must be
        // invalidated and never allowed to shrink or erase a newly merged gap.
        entry.in_flight_req_id = None;
        entry.in_flight_machine_node_id = None;
        entry.last_error = None;
        entry.cursor_epoch = projected.cursor_epoch;
        entry.cursor_seq = projected.cursor_seq;
        entry.replay_gap = merge_replay_gap(entry.replay_gap.as_ref(), incoming_gap);
        if projected.inherited_history.is_some() {
            entry.inherited_has_more = inherited_has_more;
        }
        entry.has_older = entry.has_older || entry.replay_gap.is_some() || entry.inherited_has_more;
        entry.touch_seq = touch;

        Ok(Self::snapshot_of(&key, entry))
    }

    /// Returns the currently tracked backfill state for `(environment_id, thread_id)`.
    pub fn state(&self, environment_id: &str, thread_id: &str) -> Option<ThreadBackfillState> {
        let key = BackfillSessionKey {
            environment_id: environment_id.to_owned(),
            thread_id: thread_id.to_owned(),
        };
        self.sessions.get(&key).map(|h| Self::snapshot_of(&key, h))
    }

    /// Starts one bounded `history_backfill` request covering the active `replayGap`
    /// `[from_seq, to_seq + 1)` and returns the wire-ready `ClientFrame::HistoryBackfill` JSON.
    pub fn begin_history_backfill(
        &mut self,
        environment_id: &str,
        thread_id: &str,
        req_id: &str,
        machine: Option<&WireMachineRef>,
        limit: u32,
        max_bytes: Option<u32>,
    ) -> Result<HistoryBackfillCommand, ReplayBackfillError> {
        validate_non_empty("environment_id", environment_id)?;
        validate_non_empty("thread_id", thread_id)?;
        validate_non_empty("req_id", req_id)?;
        if req_id.len() > MAX_REQ_ID_BYTES {
            return Err(ReplayBackfillError::InvalidInput {
                field: "req_id",
                reason: format!("must be 1..={MAX_REQ_ID_BYTES} bytes"),
            });
        }
        let key = BackfillSessionKey {
            environment_id: environment_id.to_owned(),
            thread_id: thread_id.to_owned(),
        };
        let touch = self.next_touch();
        let Some(entry) = self.sessions.get_mut(&key) else {
            return Err(ReplayBackfillError::NoActiveGap {
                thread_id: thread_id.to_owned(),
            });
        };
        if let Some(ref active_req) = entry.in_flight_req_id {
            return Err(ReplayBackfillError::BackfillInFlight {
                thread_id: thread_id.to_owned(),
                req_id: active_req.clone(),
            });
        }
        let Some(gap) = entry.replay_gap.as_ref().filter(|g| g.is_valid()) else {
            return Err(ReplayBackfillError::NoActiveGap {
                thread_id: thread_id.to_owned(),
            });
        };
        let from_seq = gap.from_seq;
        let before_seq =
            gap.to_seq
                .checked_add(1)
                .ok_or_else(|| ReplayBackfillError::InvalidInput {
                    field: "before_seq",
                    reason: "to_seq overflow".into(),
                })?;
        let clamped_limit = if limit == 0 {
            DEFAULT_HISTORY_BACKFILL_LIMIT
        } else {
            limit.min(HISTORY_BACKFILL_MAX_LIMIT)
        };
        let normalized_max_bytes = max_bytes.filter(|&b| b > 0);
        let normalized_machine = machine.map(|m| WireMachineRef {
            node_id: m.node_id.trim().to_owned(),
            name: m.name.trim().to_owned(),
        });
        let wire_json = build_history_backfill_wire_json(
            req_id,
            thread_id,
            normalized_machine.as_ref(),
            from_seq,
            before_seq,
            clamped_limit,
            normalized_max_bytes,
        )?;
        entry.in_flight_req_id = Some(req_id.to_owned());
        entry.in_flight_machine_node_id = normalized_machine.as_ref().map(|m| m.node_id.clone());
        entry.last_error = None;
        entry.touch_seq = touch;

        Ok(HistoryBackfillCommand {
            req_id: req_id.to_owned(),
            thread_id: thread_id.to_owned(),
            machine: normalized_machine,
            from_seq,
            before_seq,
            limit: clamped_limit,
            max_bytes: normalized_max_bytes,
            wire_json,
        })
    }

    /// Applies an inbound `HostFrame::HistoryBackfill` JSON frame.
    /// Responses whose `reqId` does not match the active in-flight request are safely ignored
    /// (`applied: false`, matching `packages/goat2-client/src/hostStore.ts`).
    pub fn apply_history_backfill_json(
        &mut self,
        environment_id: &str,
        backfill_json: &str,
    ) -> Result<HistoryBackfillApplyOutcome, ReplayBackfillError> {
        validate_non_empty("environment_id", environment_id)?;
        let projected = project_history_backfill(backfill_json)?;
        let key = BackfillSessionKey {
            environment_id: environment_id.to_owned(),
            thread_id: projected.thread_id.clone(),
        };
        let touch = self.next_touch();
        let Some(entry) = self.sessions.get_mut(&key) else {
            return Ok(HistoryBackfillApplyOutcome {
                applied: false,
                thread_id: projected.thread_id,
                req_id: projected.req_id,
                line_count: projected.line_count,
                has_more: projected.has_more,
                next_before_seq: projected.next_before_seq,
                replay_gap: None,
                has_older: false,
            });
        };
        let machine_matches = projected.machine.as_ref().map(|m| m.node_id.as_str())
            == entry.in_flight_machine_node_id.as_deref();
        if entry.in_flight_req_id.as_deref() != Some(projected.req_id.as_str()) || !machine_matches
        {
            return Ok(HistoryBackfillApplyOutcome {
                applied: false,
                thread_id: projected.thread_id,
                req_id: projected.req_id,
                line_count: projected.line_count,
                has_more: projected.has_more,
                next_before_seq: projected.next_before_seq,
                replay_gap: entry.replay_gap.clone(),
                has_older: entry.has_older,
            });
        }
        entry.in_flight_req_id = None;
        entry.in_flight_machine_node_id = None;
        entry.last_error = None;
        entry.replay_gap = advance_replay_gap(
            entry.replay_gap.as_ref(),
            &projected.line_seqs,
            projected.has_more,
            projected.next_before_seq,
        );
        entry.has_older =
            entry.replay_gap.is_some() || projected.has_more || entry.inherited_has_more;
        entry.touch_seq = touch;

        Ok(HistoryBackfillApplyOutcome {
            applied: true,
            thread_id: projected.thread_id,
            req_id: projected.req_id,
            line_count: projected.line_count,
            has_more: projected.has_more,
            next_before_seq: projected.next_before_seq,
            replay_gap: entry.replay_gap.clone(),
            has_older: entry.has_older,
        })
    }

    /// Marks an in-flight `history_backfill` request failed (e.g. `HostFrame::Error`), clearing
    /// `in_flight_req_id` while preserving the active `replayGap` for retry or `read_page` fallback.
    pub fn fail_history_backfill(
        &mut self,
        environment_id: &str,
        thread_id: &str,
        req_id: &str,
        error_message: &str,
    ) -> bool {
        let key = BackfillSessionKey {
            environment_id: environment_id.to_owned(),
            thread_id: thread_id.to_owned(),
        };
        let touch = self.next_touch();
        let Some(entry) = self.sessions.get_mut(&key) else {
            return false;
        };
        if entry.in_flight_req_id.as_deref() != Some(req_id) {
            return false;
        }
        entry.in_flight_req_id = None;
        entry.in_flight_machine_node_id = None;
        entry.last_error = Some(error_message.to_owned());
        entry.touch_seq = touch;
        true
    }

    /// Reconciles an applied legacy `read_page` response against an active `replayGap`
    /// (mirrors `packages/goat2-client/src/hostStore.ts:758-767` & `threadProjection.ts:878-881`).
    pub fn reconcile_page_read(
        &mut self,
        environment_id: &str,
        thread_id: &str,
        requested_before_seq: Option<u64>,
        line_seqs: &[u64],
        has_more: bool,
        is_internal: bool,
    ) -> Option<ThreadBackfillState> {
        let key = BackfillSessionKey {
            environment_id: environment_id.to_owned(),
            thread_id: thread_id.to_owned(),
        };
        let touch = self.next_touch();
        let entry = self.sessions.get_mut(&key)?;
        if let Some(ref gap) = entry.replay_gap {
            let prev_gap = Some(gap.clone());
            let min_line_seq = line_seqs.iter().copied().min();
            if requested_before_seq == gap.to_seq.checked_add(1) {
                entry.replay_gap = advance_replay_gap(Some(gap), line_seqs, has_more, None);
            } else if (!has_more && !is_internal) || min_line_seq.is_some_and(|s| s <= gap.from_seq)
            {
                entry.replay_gap = None;
            }
            if entry.replay_gap != prev_gap {
                entry.in_flight_req_id = None;
                entry.in_flight_machine_node_id = None;
            }
            entry.has_older = entry.replay_gap.is_some() || has_more || entry.inherited_has_more;
        }
        entry.touch_seq = touch;
        Some(Self::snapshot_of(&key, entry))
    }

    /// Drops an unbackfilled `replayGap` once local line-window eviction advances past `gap.to_seq`
    /// (mirrors `packages/client-runtime/src/goat2/threadProjection.ts:735-737, 935-937`).
    pub fn note_window_evicted(
        &mut self,
        environment_id: &str,
        thread_id: &str,
        oldest_retained_seq: u64,
    ) -> Option<ThreadBackfillState> {
        let key = BackfillSessionKey {
            environment_id: environment_id.to_owned(),
            thread_id: thread_id.to_owned(),
        };
        let touch = self.next_touch();
        let entry = self.sessions.get_mut(&key)?;
        if let Some(ref gap) = entry.replay_gap
            && oldest_retained_seq > gap.to_seq
        {
            entry.replay_gap = None;
            entry.in_flight_req_id = None;
            entry.in_flight_machine_node_id = None;
            entry.has_older = true;
        }
        entry.touch_seq = touch;
        Some(Self::snapshot_of(&key, entry))
    }

    /// Removes all tracked backfill state for `(environment_id, thread_id)` (on `thread_reset` or close).
    pub fn clear_session(&mut self, environment_id: &str, thread_id: &str) -> bool {
        let key = BackfillSessionKey {
            environment_id: environment_id.to_owned(),
            thread_id: thread_id.to_owned(),
        };
        self.sessions.remove(&key).is_some()
    }
}

fn validate_non_empty(field: &'static str, value: &str) -> Result<(), ReplayBackfillError> {
    if value.trim().is_empty() {
        return Err(ReplayBackfillError::InvalidInput {
            field,
            reason: "must not be empty".into(),
        });
    }
    Ok(())
}
