//! ACP v2 `session/resume` state machine:
//! - Activates a resumed session ONLY on the `session/resume` success response (never on
//!   `replay_complete` alone).
//! - Holds live updates in FIFO order during an in-flight resume and drains them strictly in
//!   arrival order (through `call_records` and flavor normalization) before clearing `in_flight`.
//! - Flushes held live updates on active-session failure or success; cancels pending requests and
//!   discards unsent updates on inactive-session failure.
//! - Uses a drop guard so cancelled/timed-out resume futures never leave `in_flight` stuck.

use std::collections::VecDeque;
use std::sync::Arc;

use serde_json::Value;

use super::launch::{is_startup_metadata_update, session_update_is_replay};

/// Maximum live updates held in memory while an ACP v2 `session/resume` is in flight.
const MAX_HELD_RESUME_UPDATES: usize = 4_096;

/// How `on_notification` should handle a `session/update` while a v2 resume is in flight.
#[derive(Debug, PartialEq)]
pub(super) enum ResumeUpdateAction {
    /// No resume is in flight: process normally.
    PassThrough,
    /// `replay_complete` marker was observed (never activates the session by itself).
    ReplayMarker,
    /// Historical replay frame dropped before activation.
    DropReplay,
    /// Live update held in FIFO order until resume completes or fails.
    Held,
}

#[derive(Debug)]
struct InFlightResume {
    #[allow(dead_code)] // reason: kept for debug diagnostics of in-flight resume state
    session_id: String,
    /// Whether this session was already active before the resume attempt started.
    was_active: bool,
    /// True when unmarked pre-marker frames must be dropped as historical replay (inactive resume
    /// or full replay from start).
    drop_pre_marker_history: bool,
    /// Whether `sessionUpdate == "replay_complete"` has been seen during this resume.
    replay_complete_seen: bool,
    /// True while flushing `held_live` so concurrent live updates append in strict FIFO order.
    draining: bool,
    /// Live updates buffered in arrival order while resume is pending or draining.
    held_live: VecDeque<Value>,
}

/// Tracks an in-flight ACP v2 `session/resume` attempt.
#[derive(Debug, Default)]
pub(super) struct V2ResumeState {
    in_flight: Option<InFlightResume>,
    /// True once the current session has been activated by a successful setup/resume response.
    activated: bool,
}

impl V2ResumeState {
    /// Record that a `session/resume` request is starting for `session_id`.
    pub(super) fn begin(&mut self, session_id: String, was_active: bool) {
        self.in_flight = Some(InFlightResume {
            session_id,
            was_active,
            drop_pre_marker_history: !was_active,
            replay_complete_seen: false,
            draining: false,
            held_live: VecDeque::new(),
        });
    }

    /// Record a full-replay `session/resume` (`replayFrom: { type: "start" }`): drops unmarked
    /// pre-marker history even though the session was previously active, holding only post-marker
    /// live updates.
    pub(super) fn begin_full_replay(&mut self, session_id: String, was_active: bool) {
        self.in_flight = Some(InFlightResume {
            session_id,
            was_active,
            drop_pre_marker_history: true,
            replay_complete_seen: false,
            draining: false,
            held_live: VecDeque::new(),
        });
    }

    pub(super) fn is_activated(&self) -> bool {
        self.activated
    }

    pub(super) fn mark_activated(&mut self) {
        self.activated = true;
    }

    #[cfg(test)]
    pub(super) fn is_in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    #[cfg(test)]
    pub(super) fn replay_complete_seen(&self) -> bool {
        self.in_flight
            .as_ref()
            .is_some_and(|r| r.replay_complete_seen)
    }

    /// Classify and optionally buffer a `session/update` notification while resume is in flight.
    pub(super) fn on_update(&mut self, params: &Value) -> ResumeUpdateAction {
        let Some(resume) = self.in_flight.as_mut() else {
            return ResumeUpdateAction::PassThrough;
        };
        if session_update_is_replay(params) {
            return ResumeUpdateAction::DropReplay;
        }
        let kind = params
            .get("update")
            .and_then(|u| u.get("sessionUpdate"))
            .and_then(Value::as_str);
        if kind == Some("replay_complete") {
            // Never activate the session on `replay_complete` alone; wait for the RPC response.
            resume.replay_complete_seen = true;
            return ResumeUpdateAction::ReplayMarker;
        }
        if resume.draining {
            if resume.held_live.len() < MAX_HELD_RESUME_UPDATES {
                resume.held_live.push_back(params.clone());
            }
            return ResumeUpdateAction::Held;
        }
        if is_startup_metadata_update(params) {
            return ResumeUpdateAction::PassThrough;
        }
        if !resume.drop_pre_marker_history || resume.replay_complete_seen {
            if resume.held_live.len() < MAX_HELD_RESUME_UPDATES {
                resume.held_live.push_back(params.clone());
            }
            ResumeUpdateAction::Held
        } else {
            ResumeUpdateAction::DropReplay
        }
    }

    /// Enter FIFO drain mode on a `session/resume` success response (activating the session).
    pub(super) fn begin_success_drain(&mut self) -> bool {
        self.activated = true;
        if let Some(resume) = self.in_flight.as_mut() {
            resume.draining = true;
            true
        } else {
            false
        }
    }

    /// Handle `session/resume` failure: returns `true` to enter FIFO drain mode (active session),
    /// or `false` after clearing `in_flight` and discarding held updates (inactive session).
    pub(super) fn begin_failure_drain(&mut self) -> bool {
        let should_flush = self.in_flight.as_ref().is_some_and(|r| r.was_active);
        if should_flush {
            if let Some(resume) = self.in_flight.as_mut() {
                resume.draining = true;
            }
            true
        } else {
            self.in_flight = None;
            false
        }
    }

    /// Pop the next held update in FIFO order, clearing `in_flight` once the queue is empty.
    pub(super) fn pop_or_finish_drain(&mut self) -> Option<Value> {
        let next = self
            .in_flight
            .as_mut()
            .and_then(|resume| resume.held_live.pop_front());
        if next.is_none() {
            self.in_flight = None;
        }
        next
    }

    #[cfg(test)]
    pub(super) fn on_success(&mut self) -> Vec<Value> {
        self.activated = true;
        self.in_flight
            .take()
            .map(|r| r.held_live.into_iter().collect())
            .unwrap_or_default()
    }
}

/// Ensures an in-flight v2 resume never stays stuck if its future is cancelled or timed out.
pub(super) struct ResumeInFlightGuard {
    shared: Arc<super::Shared>,
    armed: bool,
}

impl ResumeInFlightGuard {
    pub(super) fn arm(shared: &Arc<super::Shared>) -> Self {
        Self {
            shared: Arc::clone(shared),
            armed: true,
        }
    }

    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ResumeInFlightGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let shared = Arc::clone(&self.shared);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                shared.finish_v2_resume_failure();
            });
        } else {
            let _ = shared.state().v2_resume.begin_failure_drain();
            while shared.state().v2_resume.pop_or_finish_drain().is_some() {}
        }
    }
}

impl super::Shared {
    /// Deliver one live `session/update` through `call_records`, flavor normalization, and
    /// projection (shared by live notifications and FIFO v2 resume drain).
    pub(super) fn deliver_live_session_update(self: &Arc<Self>, params: Value) {
        if let (Some(session), Some(update)) = (
            super::text_field(&params, "sessionId"),
            params.get("update"),
        ) {
            let flavor = Arc::clone(&self.flavor);
            let extra_goat_tools = self.strict_mcp_only_tools.as_deref().unwrap_or(&[]);
            self.state().call_records.observe_with_extra_goat_tools(
                &session,
                update,
                extra_goat_tools,
                |tool| flavor.normalize_tool_call(tool),
            );
        }
        let params = self.flavor.normalize_update(params);
        let extra_events = self.flavor.session_update_events(&params);
        let active_update = self.on_session_update(&params);
        let had_extra = !extra_events.is_empty();
        for event in extra_events {
            self.on_flavor_event(event);
        }
        if active_update || had_extra {
            self.note_agent_work();
            self.rearm_deferred_finalize();
            self.rearm_idle_settlement();
            self.rearm_transcript_settlement();
        }
        self.ensure_subagent_idle_watch();
    }

    /// Drain all held live updates strictly in FIFO order through the full live update pipeline
    /// (recording `call_records` and flavor normalization) without holding `state` across delivery.
    pub(super) fn drain_v2_resume_held(self: &Arc<Self>) {
        loop {
            let next = self.state().v2_resume.pop_or_finish_drain();
            let Some(update) = next else {
                break;
            };
            self.deliver_live_session_update(update);
        }
    }

    /// Complete a failed or cancelled v2 `session/resume`: flush held live updates in FIFO order
    /// if the session was active, or cancel pending requests and discard unsent updates if inactive.
    pub(super) fn finish_v2_resume_failure(self: &Arc<Self>) {
        let flush_held = self.state().v2_resume.begin_failure_drain();
        if flush_held {
            self.drain_v2_resume_held();
        } else {
            let mut out = Vec::new();
            {
                let mut state = self.state();
                self.cancel_pending(&mut state, &mut out, false);
            }
            for event in out {
                super::emit(self, event);
            }
        }
    }

    /// Issue `session/resume` or `session/load` with ACP v2 activation-on-success semantics:
    /// never activates on `replay_complete` alone, flushes held live updates in FIFO order when an
    /// active-session resume fails before marker or on success, cancels pending requests &
    /// discards unsent updates when an inactive-session resume fails, and cleans up via a drop
    /// guard if cancelled/timed out mid-flight.
    #[allow(clippy::too_many_arguments)] // reason: mirrors setup_once request parameters directly
    pub(super) async fn request_session_resume(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        timeout: std::time::Duration,
        gate: Option<&Arc<dyn goat2_engine_api::SendGate>>,
        track_v2: bool,
        session_id: &str,
    ) -> Result<Value, agent_client_protocol::Error> {
        let mut guard = if track_v2 {
            {
                let mut state = self.state();
                let was_active = state.v2_resume.is_activated();
                state.v2_resume.begin(session_id.to_owned(), was_active);
            }
            Some(ResumeInFlightGuard::arm(self))
        } else {
            None
        };
        let result = self.request_gated(method, params, timeout, gate).await;
        if let Some(g) = guard.as_mut() {
            g.disarm();
        }
        match result {
            Ok(value) => {
                if track_v2 {
                    let should_drain = self.state().v2_resume.begin_success_drain();
                    if should_drain {
                        self.drain_v2_resume_held();
                    }
                } else {
                    self.state().v2_resume.mark_activated();
                }
                Ok(value)
            }
            Err(error) => {
                if track_v2 {
                    self.finish_v2_resume_failure();
                }
                Err(error)
            }
        }
    }

    /// Record ACP v2 rewind cursors (first-seen anchor sequence is immutable), subagent
    /// first-update sequence / parent session, and root-session `state.background` entries.
    pub(super) fn note_v2_update_metadata(
        state: &mut super::State,
        params: &Value,
        update: &Value,
        kind: &str,
        session: Option<&str>,
        root_session_id: Option<&str>,
    ) {
        state.update_seq = state.update_seq.saturating_add(1);
        let update_seq = state.update_seq;
        if kind != "session_rewound"
            && let Some(cursor_id) = super::text_field(update, "cursorId")
                .or_else(|| super::text_field(params, "cursorId"))
        {
            state
                .cursor_sequences
                .entry(cursor_id)
                .or_insert(update_seq);
        }
        if kind == "subagent_update"
            && let Some(child_id) = super::text_field(update, "sessionId")
        {
            let parent_id =
                super::text_field(update, "parentSessionId").or_else(|| session.map(str::to_owned));
            state
                .subagents
                .note_child_first_update(&child_id, parent_id.as_deref(), update_seq);
        }
        let is_root_session = match (session, root_session_id) {
            (Some(s), Some(root)) => s == root,
            _ => true,
        };
        if is_root_session
            && let Some(bg) = update
                .get("background")
                .or_else(|| update.pointer("/state/background"))
                .and_then(Value::as_array)
        {
            state.v2_background_work = bg
                .iter()
                .filter_map(|item| {
                    let id = super::text_field(item, "id")
                        .or_else(|| super::text_field(item, "workId"))
                        .or_else(|| super::text_field(item, "sessionId"))?;
                    Some(super::rewind::BackgroundWorkItem {
                        id,
                        kind: super::text_field(item, "kind")
                            .or_else(|| super::text_field(item, "type"))
                            .unwrap_or_else(|| "background".into()),
                        label: super::text_field(item, "label")
                            .or_else(|| super::text_field(item, "title"))
                            .or_else(|| super::text_field(item, "description")),
                        child_session_id: super::text_field(item, "sessionId"),
                    })
                })
                .collect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text_update(text: &str) -> Value {
        json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": text}
            }
        })
    }

    #[test]
    fn replay_complete_alone_never_activates_and_full_replay_drops_pre_marker_history() {
        let mut state = V2ResumeState::default();
        state.begin("s1".into(), false);
        assert_eq!(
            state.on_update(&text_update("old")),
            ResumeUpdateAction::DropReplay
        );
        assert_eq!(
            state.on_update(
                &json!({"sessionId": "s1", "update": {"sessionUpdate": "replay_complete"}})
            ),
            ResumeUpdateAction::ReplayMarker
        );
        assert!(!state.is_activated() && state.replay_complete_seen());
        assert_eq!(
            state.on_update(&text_update("live-1")),
            ResumeUpdateAction::Held
        );
        assert_eq!(state.on_success(), vec![text_update("live-1")]);
        assert!(state.is_activated());

        // Full replay on an active session drops unmarked pre-marker history and holds post-marker live.
        state.begin_full_replay("s1".into(), true);
        assert_eq!(
            state.on_update(&text_update("history")),
            ResumeUpdateAction::DropReplay
        );
        assert_eq!(
            state.on_update(
                &json!({"sessionId": "s1", "update": {"sessionUpdate": "replay_complete"}})
            ),
            ResumeUpdateAction::ReplayMarker
        );
        assert_eq!(
            state.on_update(&text_update("after")),
            ResumeUpdateAction::Held
        );
        assert_eq!(state.on_success(), vec![text_update("after")]);
    }

    #[tokio::test]
    async fn request_session_resume_failure_and_drop_never_deadlock_or_wedge() {
        use super::super::{EngineEvent, InitializeInfo, Pending, test_support::*};
        // 1. Inactive failure through request_session_resume: no deadlock, cancels pending, discards held.
        let (shared, mut events) = test_shared_with(
            None,
            Some(InitializeInfo {
                protocol_version: 2,
                session_resume: true,
                ..Default::default()
            }),
        );
        let (conn, _driver) = super::super::rewind::tests::mock_conn(|_, _| async {
            Err(agent_client_protocol::Error::new(
                -32002,
                "session not found",
            ))
        })
        .await;
        let _ = shared.conn.set(conn);
        let (responder, _lines) = test_responder("session/request_permission", json!({})).await;
        shared.state().pending.insert(
            "perm:1".into(),
            Pending::Permission {
                responder: responder.into(),
                options: vec![],
                identity: None,
                shown_command: None,
                suppress_session: false,
                execute_turn: None,
                computer: None,
            },
        );
        let err = shared
            .request_session_resume(
                "session/resume",
                json!({"sessionId": "sess-1"}),
                std::time::Duration::from_secs(2),
                None,
                true,
                "sess-1",
            )
            .await;
        assert!(
            err.is_err()
                && !shared.state().v2_resume.is_activated()
                && !shared.state().v2_resume.is_in_flight()
        );
        let closed: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        assert!(
            closed
                .iter()
                .any(|e| matches!(e, EngineEvent::RequestClosed { key } if key == "perm:1"))
        );

        // 2. Active failure through request_session_resume: flushes held live updates in FIFO order.
        let (shared, mut events) = test_shared_with(
            None,
            Some(InitializeInfo {
                protocol_version: 2,
                session_resume: true,
                ..Default::default()
            }),
        );
        let (gate_tx, gate_rx) = tokio::sync::oneshot::channel::<()>();
        let gate_rx = Arc::new(tokio::sync::Mutex::new(Some(gate_rx)));
        let (conn, _driver) = super::super::rewind::tests::mock_conn(move |_, _| {
            let gate_rx = Arc::clone(&gate_rx);
            async move {
                if let Some(rx) = gate_rx.lock().await.take() {
                    let _ = rx.await;
                }
                Err(agent_client_protocol::Error::new(-32002, "resume failed"))
            }
        })
        .await;
        let _ = shared.conn.set(conn);
        {
            let mut st = shared.state();
            st.turn = Some(active_turn(2, "hi"));
            st.v2_resume.mark_activated();
        }
        let shared_req = Arc::clone(&shared);
        let req = tokio::spawn(async move {
            shared_req
                .request_session_resume(
                    "session/resume",
                    json!({"sessionId": "sess-1"}),
                    std::time::Duration::from_secs(2),
                    None,
                    true,
                    "sess-1",
                )
                .await
        });
        while !shared.state().v2_resume.is_in_flight() {
            tokio::task::yield_now().await;
        }
        for chunk in ["first-", "second"] {
            shared.on_notification("session/update", json!({"sessionId": "sess-1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": chunk}}}));
        }
        assert!(events.try_recv().is_err());
        let _ = gate_tx.send(());
        assert!(req.await.unwrap().is_err());
        let deltas: Vec<String> = std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|e| match e {
                EngineEvent::TextDelta { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(deltas, vec!["first-", "second"]);

        // 3. Dropped/timed-out request_session_resume clears in_flight via drop guard.
        let (shared, _events) = test_shared_with(
            None,
            Some(InitializeInfo {
                protocol_version: 2,
                session_resume: true,
                ..Default::default()
            }),
        );
        let (conn, _driver) = super::super::rewind::tests::mock_conn(|_, _| async {
            std::future::pending::<Result<Value, agent_client_protocol::Error>>().await
        })
        .await;
        let _ = shared.conn.set(conn);
        let timed = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            shared.request_session_resume(
                "session/resume",
                json!({"sessionId": "sess-1"}),
                std::time::Duration::from_secs(5),
                None,
                true,
                "sess-1",
            ),
        )
        .await;
        assert!(timed.is_err());
        tokio::task::yield_now().await;
        tokio::task::yield_now().await;
        assert!(!shared.state().v2_resume.is_in_flight());
    }

    #[test]
    fn retried_v2_prompt_accepts_fresh_message_id_after_forgotten_idempotency_key() {
        let mut turn = super::super::test_support::active_turn(2, "hello");
        assert!(turn.consumes_echoed_prompt("user_message", &json!({"sessionUpdate": "user_message", "messageId": "msg-1", "content": [{"type": "text", "text": "hello"}]})));
        assert!(!turn.consumes_echoed_prompt("user_message", &json!({"sessionUpdate": "user_message", "messageId": "msg-other", "content": [{"type": "text", "text": "hello"}]})));
        turn.accept_fresh_message_id = true;
        assert!(turn.consumes_echoed_prompt("user_message", &json!({"sessionUpdate": "user_message", "messageId": "msg-fresh", "content": [{"type": "text", "text": "hello"}]})));
        assert_eq!(
            turn.consumed_prompt_message_id.as_deref(),
            Some("msg-fresh")
        );
    }
}
