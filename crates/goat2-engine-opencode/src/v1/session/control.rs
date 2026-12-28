//! Session lifetime: the event stream, server exit, interrupt, configuration and shutdown.
//!
//! Ports `broken`, `consume`, `withdrawMemory`, `setConfig`, `interrupt` and `shutdown` of
//! `apps/engine-helper/src/engines/opencode/session.ts:205-224,767-831,850`.
//!
//! Fail-closed beyond the TS (review R2 P1): the pinned SDK's SSE client silently reconnected a
//! dropped stream with `Last-Event-ID`, but OpenCode 1.x sends no event ids and replays nothing,
//! so an approval or `session.idle` sent during the gap was lost and the turn could hang. A stream
//! that fails or ends after the start breaks the session instead; the host's next start resumes it
//! (idle check, child scan, history reconciliation in `start.rs`).

use std::{
    collections::VecDeque,
    sync::{Arc, atomic::Ordering},
};

use goat2_engine_api::{EngineError, Instructions, TurnOutcome, TurnStartResult};
use serde_json::Value;

use super::{
    Inner,
    api::{READ_TIMEOUT, within},
    finish::{has_unknown_roles, prepare_terminal_steers, stop_outcome},
    state::{State, parsed_model, text},
    turns::declined,
};
use crate::{runtime::sse::SseStream, seam::Settings};

const MAX_DESCENDANTS: usize = 2048;
const CLOSED: &str = "OpenCode session is closed";

fn refused(reason: &str) -> EngineError {
    EngineError::Transport(reason.into())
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
    pub(super) async fn consume(self: Arc<Self>, mut stream: SseStream) {
        loop {
            let next = tokio::select! {
                () = self.stopped() => return,
                next = stream.next() => next,
            };
            match next {
                Some(Ok(event)) => {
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
                    if !self.lock().s.closed {
                        self.broken("OpenCode event stream failed");
                    }
                    return;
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

    /// `session.ts:769-775` `setConfig`: a model is recorded for the next prompt. Beyond the TS, which refused it,
    /// another mode is written to the live session and its children, as a turn does it ([Inner::apply_policy]).
    pub(super) async fn set_config(
        self: &Arc<Self>,
        settings: Settings,
    ) -> Result<(), EngineError> {
        let asked = {
            let mut st = self.lock();
            if st.s.closed {
                return Err(refused(CLOSED));
            }
            if settings.model_selection.instance_id.as_str() != self.instance_id
                || parsed_model(&settings.model_selection.model).is_none()
            {
                return Err(refused(
                    "OpenCode model selection is invalid for this session",
                ));
            }
            let asked = self.settings_asked.fetch_add(1, Ordering::SeqCst) + 1;
            // While something is on its way, the recorded mode says little about the one that comes out.
            if !st.s.starting
                && settings.runtime_mode == st.s.config.runtime_mode
                && settings.interaction_mode == st.s.config.interaction_mode
            {
                st.s.config = settings;
                return Ok(());
            }
            asked
        };
        // It runs to its end also when the caller gives up: a half written policy would look like a whole one.
        let inner = Arc::clone(self);
        tokio::spawn(async move { inner.change_mode(asked, settings).await })
            .await
            .unwrap_or_else(|_| Err(refused("OpenCode settings change ended early")))
    }

    /// No turn starts while the mode changes, and the mode does not change while a turn starts.
    ///
    /// `asked` is the number of this change in [Self::settings_asked].
    async fn change_mode(
        self: Arc<Self>,
        asked: u64,
        settings: Settings,
    ) -> Result<(), EngineError> {
        let free = self.wait_until(|st| st.s.closed || !st.s.starting);
        // Another change alone can take [READ_TIMEOUT].
        let _ = tokio::time::timeout(2 * READ_TIMEOUT, free).await;
        {
            let mut st = self.lock();
            if st.s.closed {
                return Err(refused(CLOSED));
            }
            if self.settings_asked.load(Ordering::SeqCst) != asked {
                // The host asked for something else since, and that is what the session gets.
                return Ok(());
            }
            if st.s.uncertain {
                return Err(refused("OpenCode admission requires session recovery"));
            }
            if st.s.starting {
                return Err(refused("OpenCode is still starting a turn"));
            }
            st.s.starting = true;
        }
        let applied = tokio::select! {
            biased;
            () = self.stopped() => Err(declined(CLOSED)),
            applied = self.apply_policy(&settings) => applied,
        };
        let mut st = self.lock();
        st.s.starting = false;
        match applied {
            Ok(()) => {
                st.s.config = settings;
                Ok(())
            }
            Err(
                TurnStartResult::Declined { reason }
                | TurnStartResult::RefusedUnowned { reason }
                | TurnStartResult::Unknown { reason },
            ) => Err(refused(&reason)),
            Err(TurnStartResult::Accepted { .. }) => {
                Err(refused("OpenCode settings change could not be confirmed"))
            }
        }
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
        if self
            .abort_descendants(&self.engine_ref, deadline)
            .await
            .is_err()
        {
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

    /// Stop the subagent of `task` part `part` with the sessions it started. The rest of the turn goes on,
    /// and its end arrives like any other end of a child.
    pub(super) async fn stop_subagent(&self, part: &str) -> Result<(), EngineError> {
        let child = {
            let st = self.lock();
            (st.s.tasks.get(part))
                .filter(|task| !task.ended && !st.s.closed)
                .and_then(|task| task.child.clone())
                .filter(|child| st.s.child_sessions.contains(child))
        };
        let child = child.ok_or_else(|| {
            EngineError::Unavailable("the OpenCode subagent is not working".into())
        })?;
        let deadline = tokio::time::Instant::now() + READ_TIMEOUT;
        let stopped = within(deadline, self.api.abort(&child)).await.is_ok();
        // What it started is stopped also when its own stop was not confirmed.
        let nested = self.abort_descendants(&child, deadline).await.is_ok();
        if stopped && nested {
            Ok(())
        } else {
            Err(EngineError::Transport(
                "OpenCode could not stop the subagent".into(),
            ))
        }
    }

    /// `session.ts:813-827`: abort each descendant of `root`, breadth first, at most 2048.
    async fn abort_descendants(
        &self,
        root: &str,
        deadline: tokio::time::Instant,
    ) -> Result<(), ()> {
        let mut seen = std::collections::HashSet::from([root.to_owned()]);
        let mut pending = VecDeque::from([root.to_owned()]);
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
