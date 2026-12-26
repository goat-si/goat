//! Pure deterministic thread detail session reducer (`M1-D`).
//!
//! Handles conversation items, turn lifecycle (`running`, `waiting`, `needs_input`, `completed`,
//! `failed`), streaming text deltas anchored to `base: u64` snapshot revisions (via `streaming`),
//! and pending approval / `request.ask` card state.

use crate::cursor::utf16_len;
use crate::workspace::session_types::{
    ConversationItem, PendingApprovalCard, PendingAskCard, StreamApplyOutcome, StreamApplyStatus,
    StreamingDelta, ThreadSessionKey, ThreadSessionSnapshot, TurnLifecycleStatus,
};
use crate::workspace::streaming::{AppliedTextDelta, apply_delta_to_item};
use crate::workspace::types::WorkspaceError;
use std::collections::{BTreeMap, VecDeque};

/// Maximum conversation items retained per open session to guarantee bounded mobile RAM.
pub const MAX_SESSION_ITEMS: usize = 8_192;

#[derive(Debug, Clone)]
struct HeldItem {
    item: ConversationItem,
    last_delta_seq: u64,
}

#[derive(Debug, Clone)]
struct SessionState {
    key: ThreadSessionKey,
    base_revision: u64,
    has_applied_mutations: bool,
    turn_id: Option<String>,
    raw_turn_status: TurnLifecycleStatus,
    error_message: Option<String>,
    item_order: VecDeque<String>,
    items: BTreeMap<String, HeldItem>,
    approval_order: Vec<String>,
    pending_approvals: BTreeMap<String, PendingApprovalCard>,
    ask_order: Vec<String>,
    pending_asks: BTreeMap<String, PendingAskCard>,
}

impl SessionState {
    fn from_snapshot(snapshot: ThreadSessionSnapshot) -> Self {
        let mut item_order = VecDeque::with_capacity(snapshot.items.len());
        let mut items = BTreeMap::new();
        for mut item in snapshot.items {
            item.text_utf16_len = utf16_len(&item.text);
            if !items.contains_key(&item.item_id) {
                item_order.push_back(item.item_id.clone());
            }
            items.insert(
                item.item_id.clone(),
                HeldItem {
                    item,
                    last_delta_seq: 0,
                },
            );
        }
        let mut approval_order = Vec::with_capacity(snapshot.pending_approvals.len());
        let mut pending_approvals = BTreeMap::new();
        for card in snapshot.pending_approvals {
            if !pending_approvals.contains_key(&card.request_id) {
                approval_order.push(card.request_id.clone());
            }
            pending_approvals.insert(card.request_id.clone(), card);
        }
        let mut ask_order = Vec::with_capacity(snapshot.pending_asks.len());
        let mut pending_asks = BTreeMap::new();
        for card in snapshot.pending_asks {
            if !pending_asks.contains_key(&card.request_id) {
                ask_order.push(card.request_id.clone());
            }
            pending_asks.insert(card.request_id.clone(), card);
        }
        let mut state = Self {
            key: snapshot.key,
            base_revision: snapshot.base_revision,
            has_applied_mutations: false,
            turn_id: snapshot.turn_id,
            raw_turn_status: snapshot.turn_status,
            error_message: snapshot.error_message,
            item_order,
            items,
            approval_order,
            pending_approvals,
            ask_order,
            pending_asks,
        };
        let _ = state.enforce_item_cap();
        state
    }

    fn effective_turn_status(&self) -> TurnLifecycleStatus {
        let has_pending = !self.pending_approvals.is_empty() || !self.pending_asks.is_empty();
        if has_pending
            && !matches!(
                self.raw_turn_status,
                TurnLifecycleStatus::Completed | TurnLifecycleStatus::Failed
            )
        {
            TurnLifecycleStatus::NeedsInput
        } else {
            self.raw_turn_status
        }
    }

    fn pending_counts(&self) -> (u32, u32) {
        (
            u32::try_from(self.pending_approvals.len()).unwrap_or(u32::MAX),
            u32::try_from(self.pending_asks.len()).unwrap_or(u32::MAX),
        )
    }

    fn to_snapshot(&self) -> ThreadSessionSnapshot {
        let items = self
            .item_order
            .iter()
            .filter_map(|id| self.items.get(id).map(|held| held.item.clone()))
            .collect();
        let pending_approvals = self
            .approval_order
            .iter()
            .filter_map(|id| self.pending_approvals.get(id).cloned())
            .collect();
        let pending_asks = self
            .ask_order
            .iter()
            .filter_map(|id| self.pending_asks.get(id).cloned())
            .collect();
        ThreadSessionSnapshot {
            key: self.key.clone(),
            base_revision: self.base_revision,
            turn_id: self.turn_id.clone(),
            turn_status: self.effective_turn_status(),
            error_message: self.error_message.clone(),
            items,
            pending_approvals,
            pending_asks,
        }
    }

    /// Compares two normalized session states by reference with zero snapshot allocations/clones,
    /// matching `self.to_snapshot() == other.to_snapshot()` (including `effective_turn_status()`).
    fn equals_snapshot_state(&self, other: &Self) -> bool {
        if self.key != other.key
            || self.base_revision != other.base_revision
            || self.turn_id != other.turn_id
            || self.effective_turn_status() != other.effective_turn_status()
            || self.error_message != other.error_message
            || self.item_order.len() != other.item_order.len()
            || self.approval_order != other.approval_order
            || self.ask_order != other.ask_order
            || self.pending_approvals != other.pending_approvals
            || self.pending_asks != other.pending_asks
        {
            return false;
        }
        self.item_order
            .iter()
            .zip(other.item_order.iter())
            .all(|(a_id, b_id)| {
                a_id == b_id
                    && self.items.get(a_id).map(|h| &h.item)
                        == other.items.get(b_id).map(|h| &h.item)
            })
    }

    fn enforce_item_cap(&mut self) -> Vec<String> {
        let mut evicted = Vec::new();
        while self.item_order.len() > MAX_SESSION_ITEMS {
            if let Some(id) = self.item_order.pop_front() {
                self.items.remove(&id);
                evicted.push(id);
            }
        }
        evicted
    }
}

/// Multi-scope store of open thread detail sessions.
#[derive(Debug, Clone, Default)]
pub struct ThreadSessionStore {
    sessions: BTreeMap<ThreadSessionKey, SessionState>,
}

impl ThreadSessionStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open_count(&self) -> usize {
        self.sessions.len()
    }

    pub fn contains(&self, key: &ThreadSessionKey) -> bool {
        self.sessions.contains_key(key)
    }

    pub fn open_keys(&self) -> Vec<ThreadSessionKey> {
        self.sessions.keys().cloned().collect()
    }

    pub fn base_revision(&self, key: &ThreadSessionKey) -> Option<u64> {
        self.sessions.get(key).map(|s| s.base_revision)
    }

    pub fn pending_counts(
        &self,
        key: &ThreadSessionKey,
    ) -> Option<(u32, u32, TurnLifecycleStatus)> {
        self.sessions.get(key).map(|s| {
            let (approvals, asks) = s.pending_counts();
            (approvals, asks, s.effective_turn_status())
        })
    }

    pub fn turn_meta(&self, key: &ThreadSessionKey) -> (Option<String>, Option<String>) {
        self.sessions
            .get(key)
            .map(|s| (s.turn_id.clone(), s.error_message.clone()))
            .unwrap_or((None, None))
    }

    /// Hydrate or replace a thread session from an authoritative snapshot.
    ///
    /// When `force` is `false`:
    /// - Rejects strictly older snapshots (`got_base < held_base`) with `StaleBase`.
    /// - Rejects equal-base retries after live mutations have been applied (or whose contents
    ///   diverge from the held snapshot) with `StaleBase`, so retried snapshots never erase
    ///   streamed deltas or `last_delta_seq`.
    /// - Returns `Ok(None)` for an identical unmodified equal-base re-delivery.
    pub fn reset_session(
        &mut self,
        snapshot: ThreadSessionSnapshot,
        force: bool,
    ) -> Result<Option<u64>, WorkspaceError> {
        validate_key(&snapshot.key)?;
        for item in &snapshot.items {
            if item.item_id.trim().is_empty() {
                return Err(WorkspaceError::InvalidQuery {
                    field: "item_id".to_owned(),
                    reason: "must not be empty".to_owned(),
                });
            }
        }
        for approval in &snapshot.pending_approvals {
            validate_request_id(&approval.request_id)?;
        }
        for ask in &snapshot.pending_asks {
            validate_request_id(&ask.request_id)?;
        }
        if !force && let Some(existing) = self.sessions.get(&snapshot.key) {
            if snapshot.base_revision < existing.base_revision {
                return Err(WorkspaceError::StaleBase {
                    scope: format!("{}:{}", snapshot.key.environment_id, snapshot.key.thread_id),
                    expected_base: existing.base_revision,
                    got_base: snapshot.base_revision,
                });
            }
            if snapshot.base_revision == existing.base_revision && existing.has_applied_mutations {
                return Err(WorkspaceError::StaleBase {
                    scope: format!("{}:{}", snapshot.key.environment_id, snapshot.key.thread_id),
                    expected_base: existing.base_revision.saturating_add(1),
                    got_base: snapshot.base_revision,
                });
            }
        }
        let candidate = SessionState::from_snapshot(snapshot);
        if !force
            && let Some(existing) = self.sessions.get(&candidate.key)
            && candidate.base_revision == existing.base_revision
        {
            if !existing.has_applied_mutations && existing.equals_snapshot_state(&candidate) {
                return Ok(None);
            }
            return Err(WorkspaceError::StaleBase {
                scope: format!(
                    "{}:{}",
                    candidate.key.environment_id, candidate.key.thread_id
                ),
                expected_base: existing.base_revision.saturating_add(1),
                got_base: candidate.base_revision,
            });
        }
        let base = candidate.base_revision;
        let key = candidate.key.clone();
        self.sessions.insert(key, candidate);
        Ok(Some(base))
    }

    pub fn remove_session(&mut self, key: &ThreadSessionKey) -> Result<bool, WorkspaceError> {
        validate_key(key)?;
        Ok(self.sessions.remove(key).is_some())
    }

    pub fn snapshot(&self, key: &ThreadSessionKey) -> Option<ThreadSessionSnapshot> {
        self.sessions.get(key).map(SessionState::to_snapshot)
    }

    /// Upsert one item; returns `Ok(Some((normalized_item, evicted_ids)))` when stored state changed.
    pub fn upsert_item(
        &mut self,
        key: &ThreadSessionKey,
        mut item: ConversationItem,
    ) -> Result<Option<(ConversationItem, Vec<String>)>, WorkspaceError> {
        validate_key(key)?;
        if item.item_id.trim().is_empty() {
            return Err(WorkspaceError::InvalidQuery {
                field: "item_id".to_owned(),
                reason: "must not be empty".to_owned(),
            });
        }
        let session = session_mut(&mut self.sessions, key)?;
        item.text_utf16_len = utf16_len(&item.text);
        if let Some(existing) = session.items.get_mut(&item.item_id) {
            if existing.item == item {
                return Ok(None);
            }
            existing.item = item.clone();
            session.has_applied_mutations = true;
            return Ok(Some((item, Vec::new())));
        }
        session.item_order.push_back(item.item_id.clone());
        session.items.insert(
            item.item_id.clone(),
            HeldItem {
                item: item.clone(),
                last_delta_seq: 0,
            },
        );
        session.has_applied_mutations = true;
        let evicted = session.enforce_item_cap();
        Ok(Some((item, evicted)))
    }

    pub fn remove_item(
        &mut self,
        key: &ThreadSessionKey,
        item_id: &str,
    ) -> Result<bool, WorkspaceError> {
        validate_key(key)?;
        let session = session_mut(&mut self.sessions, key)?;
        if session.items.remove(item_id).is_none() {
            return Ok(false);
        }
        session.item_order.retain(|id| id != item_id);
        session.has_applied_mutations = true;
        Ok(true)
    }

    pub fn apply_streaming_delta(
        &mut self,
        key: &ThreadSessionKey,
        delta: &StreamingDelta,
    ) -> Result<(StreamApplyOutcome, Option<AppliedTextDelta>), WorkspaceError> {
        validate_key(key)?;
        let Some(session) = self.sessions.get_mut(key) else {
            return Ok((
                StreamApplyOutcome {
                    status: StreamApplyStatus::SessionNotOpen,
                    revision: 0,
                    current_text_utf16_len: 0,
                    needs_resync: true,
                },
                None,
            ));
        };
        if delta.base < session.base_revision {
            return Ok((
                StreamApplyOutcome {
                    status: StreamApplyStatus::StaleBase {
                        expected_base: session.base_revision,
                        got_base: delta.base,
                    },
                    revision: 0,
                    current_text_utf16_len: session
                        .items
                        .get(&delta.item_id)
                        .map_or(0, |h| h.item.text_utf16_len),
                    needs_resync: false,
                },
                None,
            ));
        }
        if delta.base > session.base_revision {
            return Ok((
                StreamApplyOutcome {
                    status: StreamApplyStatus::FutureBase {
                        expected_base: session.base_revision,
                        got_base: delta.base,
                    },
                    revision: 0,
                    current_text_utf16_len: session
                        .items
                        .get(&delta.item_id)
                        .map_or(0, |h| h.item.text_utf16_len),
                    needs_resync: true,
                },
                None,
            ));
        }
        let Some(held) = session.items.get_mut(&delta.item_id) else {
            return Ok((
                StreamApplyOutcome {
                    status: StreamApplyStatus::ItemNotFound,
                    revision: 0,
                    current_text_utf16_len: 0,
                    needs_resync: true,
                },
                None,
            ));
        };
        let (outcome, applied) =
            apply_delta_to_item(&mut held.item, &mut held.last_delta_seq, delta);
        if applied.is_some() {
            session.has_applied_mutations = true;
        }
        Ok((outcome, applied))
    }

    pub fn set_turn_status(
        &mut self,
        key: &ThreadSessionKey,
        turn_id: Option<String>,
        status: TurnLifecycleStatus,
        error_message: Option<String>,
    ) -> Result<(bool, TurnLifecycleStatus), WorkspaceError> {
        validate_key(key)?;
        let session = session_mut(&mut self.sessions, key)?;
        let prev_effective = session.effective_turn_status();
        let prev_turn = session.turn_id.clone();
        let prev_error = session.error_message.clone();
        session.turn_id = turn_id;
        session.raw_turn_status = status;
        session.error_message = error_message;
        let next_effective = session.effective_turn_status();
        let changed = prev_effective != next_effective
            || prev_turn != session.turn_id
            || prev_error != session.error_message;
        if changed {
            session.has_applied_mutations = true;
        }
        Ok((changed, next_effective))
    }

    pub fn upsert_pending_approval(
        &mut self,
        key: &ThreadSessionKey,
        card: PendingApprovalCard,
    ) -> Result<(bool, bool, TurnLifecycleStatus), WorkspaceError> {
        validate_key(key)?;
        validate_request_id(&card.request_id)?;
        let session = session_mut(&mut self.sessions, key)?;
        let prev = session.effective_turn_status();
        let changed = match session.pending_approvals.get(&card.request_id) {
            Some(existing) if existing == &card => false,
            Some(_) => {
                session
                    .pending_approvals
                    .insert(card.request_id.clone(), card);
                true
            }
            None => {
                session.approval_order.push(card.request_id.clone());
                session
                    .pending_approvals
                    .insert(card.request_id.clone(), card);
                true
            }
        };
        if changed {
            session.has_applied_mutations = true;
        }
        let next = session.effective_turn_status();
        Ok((changed, prev != next, next))
    }

    pub fn resolve_pending_approval(
        &mut self,
        key: &ThreadSessionKey,
        request_id: &str,
    ) -> Result<(bool, bool, TurnLifecycleStatus), WorkspaceError> {
        validate_key(key)?;
        let session = session_mut(&mut self.sessions, key)?;
        let prev = session.effective_turn_status();
        if session.pending_approvals.remove(request_id).is_none() {
            return Ok((false, false, prev));
        }
        session.approval_order.retain(|id| id != request_id);
        relax_needs_input_if_cleared(session);
        session.has_applied_mutations = true;
        let next = session.effective_turn_status();
        Ok((true, prev != next, next))
    }

    pub fn upsert_pending_ask(
        &mut self,
        key: &ThreadSessionKey,
        card: PendingAskCard,
    ) -> Result<(bool, bool, TurnLifecycleStatus), WorkspaceError> {
        validate_key(key)?;
        validate_request_id(&card.request_id)?;
        let session = session_mut(&mut self.sessions, key)?;
        let prev = session.effective_turn_status();
        let changed = match session.pending_asks.get(&card.request_id) {
            Some(existing) if existing == &card => false,
            Some(_) => {
                session.pending_asks.insert(card.request_id.clone(), card);
                true
            }
            None => {
                session.ask_order.push(card.request_id.clone());
                session.pending_asks.insert(card.request_id.clone(), card);
                true
            }
        };
        if changed {
            session.has_applied_mutations = true;
        }
        let next = session.effective_turn_status();
        Ok((changed, prev != next, next))
    }

    pub fn resolve_pending_ask(
        &mut self,
        key: &ThreadSessionKey,
        request_id: &str,
    ) -> Result<(bool, bool, TurnLifecycleStatus), WorkspaceError> {
        validate_key(key)?;
        let session = session_mut(&mut self.sessions, key)?;
        let prev = session.effective_turn_status();
        if session.pending_asks.remove(request_id).is_none() {
            return Ok((false, false, prev));
        }
        session.ask_order.retain(|id| id != request_id);
        relax_needs_input_if_cleared(session);
        session.has_applied_mutations = true;
        let next = session.effective_turn_status();
        Ok((true, prev != next, next))
    }
}

fn relax_needs_input_if_cleared(session: &mut SessionState) {
    if session.pending_approvals.is_empty()
        && session.pending_asks.is_empty()
        && session.raw_turn_status == TurnLifecycleStatus::NeedsInput
    {
        session.raw_turn_status = TurnLifecycleStatus::Waiting;
    }
}

fn session_mut<'a>(
    sessions: &'a mut BTreeMap<ThreadSessionKey, SessionState>,
    key: &ThreadSessionKey,
) -> Result<&'a mut SessionState, WorkspaceError> {
    sessions
        .get_mut(key)
        .ok_or_else(|| WorkspaceError::NotFound {
            id: format!("{}:{}", key.environment_id, key.thread_id),
        })
}

fn validate_key(key: &ThreadSessionKey) -> Result<(), WorkspaceError> {
    key.validate()
        .map_err(|(field, reason)| WorkspaceError::InvalidQuery {
            field: field.to_owned(),
            reason: reason.to_owned(),
        })
}

fn validate_request_id(request_id: &str) -> Result<(), WorkspaceError> {
    if request_id.trim().is_empty() {
        return Err(WorkspaceError::InvalidQuery {
            field: "request_id".to_owned(),
            reason: "must not be empty".to_owned(),
        });
    }
    Ok(())
}
