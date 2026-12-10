//! Session lifetime: the event stream, server exit, interrupt, configuration and shutdown.
//!
//! Ports `broken`, `consume`, `withdrawMemory`, `setConfig`, `interrupt` and `shutdown` of
//! `apps/engine-helper/src/engines/opencode/session.ts:205-224,767-831,850`, and the reconnect rule
//! of the pinned SDK's SSE client (`@opencode-ai/sdk@1.15.13` `dist/v2/gen/core/serverSentEvents.gen.js`:
//! a failed or dropped connection is retried with `Last-Event-ID` after a doubling delay from 3
//! seconds, capped at 30; only a clean end of the stream ends it).

use std::{collections::VecDeque, sync::Arc, time::Duration};

use goat2_engine_api::{EngineError, Instructions, TurnOutcome};
use serde_json::Value;

use super::{
    Inner,
    api::{READ_TIMEOUT, within},
    finish::{has_unknown_roles, prepare_terminal_steers, stop_outcome},
    state::{State, parsed_model, text},
};
use crate::{runtime::sse::SseStream, seam::Settings};

const DEFAULT_RETRY: Duration = Duration::from_secs(3);
const MAX_RETRY: Duration = Duration::from_secs(30);
const MAX_DESCENDANTS: usize = 2048;

/// The SDK's reconnect delay for connection attempt `attempt` (1-based).
pub(super) fn backoff(retry: Duration, attempt: u32) -> Duration {
    let factor = 2u32.saturating_pow(attempt.saturating_sub(1).min(16));
    retry.saturating_mul(factor).min(MAX_RETRY)
}

impl Inner {
    /// `session.ts:205-216` `broken`: the session is gone for good. Offers are withdrawn, an admitted
    /// turn fails with `reason` (accepted steers settle first), the stream stops and the host is
    /// told once.
    pub(super) fn broken(self: &Arc<Self>, reason: &str) {
        let mut guard = self.lock();
        self.broken_locked(&mut guard, reason);
    }

    pub(super) fn broken_locked(self: &Arc<Self>, st: &mut State, reason: &str) {
        if st.s.closed {
            return;
        }
        if let Some(background) = st.s.background.as_ref().filter(|held| held.offered) {
            self.sink.continuation_withdrawn(&background.key);
        }
        if let Some(held) = st.active.as_mut().and_then(|turn| turn.deferred.as_mut()) {
            self.withdraw_background(held);
        }
        st.s.background = None;
        st.s.closed = true;
        match st.active.as_mut() {
            Some(turn) if turn.admitted => {
                turn.abort();
                prepare_terminal_steers(turn);
                turn.stop_pending = false;
                let serial = turn.serial;
                self.finish(
                    st,
                    serial,
                    TurnOutcome::Failed {
                        reason: reason.to_owned(),
                    },
                );
            }
            _ => st.active = None,
        }
        self.stop.send_replace(true);
        self.sink.exited(reason);
    }

    /// Resolves once the session stopped listening (`abortEvents`).
    pub(super) async fn stopped(&self) {
        let mut stop = self.stop.subscribe();
        let _ = stop.wait_for(|stopped| *stopped).await;
    }

    /// `server.onExit`: an owned server that exits on its own breaks the session.
    pub(super) async fn watch_exit(self: Arc<Self>) {
        tokio::select! {
            () = self.stopped() => {}
            () = self.server.exited() => {
                if !self.lock().s.closed {
                    self.broken("OpenCode server exited");
                }
            }
        }
    }

    /// `session.ts:220-224` `consume`: route each bus event in order until the session closes.
    pub(super) async fn consume(self: Arc<Self>, mut stream: Option<SseStream>) {
        let mut last_event_id: Option<String> = None;
        let mut retry = DEFAULT_RETRY;
        let mut attempt: u32 = u32::from(stream.is_some());
        loop {
            let Some(current) = stream.as_mut() else {
                attempt = attempt.saturating_add(1);
                let opened = tokio::select! {
                    () = self.stopped() => return,
                    opened = self.api.subscribe(last_event_id.as_deref()) => opened,
                };
                match opened {
                    Ok(opened) => stream = Some(opened),
                    Err(_) => {
                        tokio::select! {
                            () = self.stopped() => return,
                            () = tokio::time::sleep(backoff(retry, attempt)) => {}
                        }
                    }
                }
                continue;
            };
            let next = tokio::select! {
                () = self.stopped() => return,
                next = current.next() => next,
            };
            match next {
                Some(Ok(event)) => {
                    if let Some(id) = event.id.clone() {
                        last_event_id = Some(id);
                    }
                    if let Some(millis) = event.retry {
                        retry = Duration::from_millis(millis);
                    }
                    if self.lock().s.closed {
                        return;
                    }
                    let parsed = event
                        .json()
                        .filter(|value| value.get("properties").is_some_and(Value::is_object));
                    let Some(parsed) = parsed else {
                        self.broken("OpenCode event stream failed");
                        return;
                    };
                    self.route(parsed, false).await;
                    self.routed.send_modify(|count| *count += 1);
                }
                Some(Err(_)) => {
                    stream = None;
                    tokio::select! {
                        () = self.stopped() => return,
                        () = tokio::time::sleep(backoff(retry, attempt)) => {}
                    }
                }
                None => {
                    if !self.lock().s.closed {
                        self.broken("OpenCode event stream ended");
                    }
                    return;
                }
            }
        }
    }

    /// `session.ts:768` `withdrawMemory`: every later prompt (a racing steer too) carries the
    /// replacement; nothing to call.
    pub(super) fn withdraw_memory(&self, instructions: Option<Instructions>) {
        self.lock().s.instructions = instructions;
    }

    /// `session.ts:769-775` `setConfig`: a model switch within the instance; never a mode switch.
    pub(super) fn set_config(&self, settings: Settings) -> Result<(), EngineError> {
        let mut st = self.lock();
        if settings.runtime_mode != st.s.config.runtime_mode {
            return Err(EngineError::Unsupported(
                "OpenCode 1.x cannot change runtime mode in a session".into(),
            ));
        }
        if settings.model_selection.instance_id.as_str() != self.instance_id
            || parsed_model(&settings.model_selection.model).is_none()
        {
            return Err(EngineError::Transport(
                "OpenCode model selection is invalid for this session".into(),
            ));
        }
        st.s.config = settings;
        Ok(())
    }

    /// `session.ts:804-831` `interrupt`: abort the session and every native descendant (within 10
    /// seconds); the turn ends interrupted once OpenCode reports idle. A failed stop breaks the
    /// session rather than claim an interruption.
    pub(super) async fn interrupt(self: &Arc<Self>, turn_id: &str) -> Result<(), EngineError> {
        let serial = {
            let mut guard = self.lock();
            let Some(turn) = guard.active.as_mut().filter(|turn| turn.id == turn_id) else {
                return Ok(());
            };
            turn.interrupted = true;
            turn.stop_pending = true;
            if let Some(held) = turn.deferred.as_mut() {
                self.withdraw_background(held);
            }
            turn.abort();
            turn.serial
        };
        let deadline = tokio::time::Instant::now() + READ_TIMEOUT;
        let mut failed = within(deadline, self.api.abort(&self.engine_ref))
            .await
            .is_err();
        if self.abort_descendants(deadline).await.is_err() {
            failed = true;
        }
        let mut guard = self.lock();
        let st = &mut *guard;
        if let Some(turn) = st.turn(serial) {
            turn.stop_pending = false;
        }
        if failed {
            self.broken_locked(st, "OpenCode interrupt could not be confirmed");
            return Err(EngineError::Transport("OpenCode interrupt failed".into()));
        }
        if let Some(turn) = st.turn(serial).filter(|turn| turn.stop_idle) {
            let last = stop_outcome(turn);
            self.finish(st, serial, last);
        }
        Ok(())
    }

    /// `session.ts:813-827`: abort each descendant, breadth first, at most 2048.
    async fn abort_descendants(&self, deadline: tokio::time::Instant) -> Result<(), ()> {
        let mut seen = std::collections::HashSet::from([self.engine_ref.clone()]);
        let mut pending = VecDeque::from([self.engine_ref.clone()]);
        while let Some(parent) = pending.pop_front() {
            let children = within(deadline, self.api.children(&parent))
                .await
                .map_err(|_| ())?;
            for child in children.as_array().ok_or(())? {
                let id = text(child, "id").ok_or(())?;
                if seen.contains(id) {
                    continue;
                }
                if seen.len() >= MAX_DESCENDANTS {
                    return Err(());
                }
                seen.insert(id.to_owned());
                pending.push_back(id.to_owned());
                within(deadline, self.api.abort(id)).await.map_err(|_| ())?;
            }
        }
        Ok(())
    }

    /// `session.ts:850` `shutdown`: withdraw offers, end an admitted turn interrupted (failed when
    /// its text could not be reconciled), stop listening and close an owned server.
    pub(super) async fn shutdown(self: &Arc<Self>) {
        {
            let mut guard = self.lock();
            let st = &mut *guard;
            if let Some(mut held) = st.s.background.take() {
                self.withdraw_background(&mut held);
            }
            st.s.closed = true;
            if let Some(turn) = st.active.as_mut() {
                if let Some(held) = turn.deferred.as_mut() {
                    self.withdraw_background(held);
                }
                turn.abort();
                if turn.admitted {
                    prepare_terminal_steers(turn);
                    turn.stop_pending = false;
                    let outcome = if !turn.early_deltas.is_empty() || has_unknown_roles(turn) {
                        TurnOutcome::Failed {
                            reason: "OpenCode message could not be reconciled during shutdown"
                                .into(),
                        }
                    } else {
                        TurnOutcome::Interrupted
                    };
                    let serial = turn.serial;
                    self.finish(st, serial, outcome);
                } else {
                    st.active = None;
                }
            }
        }
        self.stop.send_replace(true);
        self.server.close().await;
    }
}
