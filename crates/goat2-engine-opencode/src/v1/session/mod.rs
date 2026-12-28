//! One OpenCode 1.x session: the port of `OpenCodeSession`
//! (`apps/engine-helper/src/engines/opencode/session.ts`).
//!
//! The TS class ran on one JavaScript thread; here its fields sit behind one lock ([state::State])
//! that is never held across an await. Every TS `await` is a point where the state may have moved
//! on, so each continuation re-checks its turn by serial (`this.active === turn`). Dropping the lock
//! wakes waiters ([Inner::wait_until]), which stands in for the TS `idle` promises. Bus events are
//! routed one at a time in stream order ([control]); spawned tasks replace `void` promises and
//! `setImmediate`.
//!
//! Files: [start] (create and resume), [route] (bus events), [turns] (admission, steering,
//! continuations), [finish] (turn ends), [requests] (approvals, questions, detached children),
//! [policy] (access rules of a running session), [control] (stream, settings, interrupt, shutdown).

mod api;
mod control;
mod finish;
mod policy;
mod requests;
mod route;
mod start;
mod state;
mod step_end;
mod turns;

use std::{
    ops::{Deref, DerefMut},
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::AtomicU64},
};

use async_trait::async_trait;
use goat2_engine_api::{
    EngineError, Instructions, ProgramStatus, RequestAnswer, RunningProgram, SteerResult,
    SubagentDetail, TurnStartResult,
};
use tokio::sync::watch;

use crate::{
    runtime::server::SharedServer,
    seam::{Backend, Input, Settings, Sink},
    v1::{permissions::Rule, project::subagent_detail},
};
use api::Api;
use state::State;

/// A running OpenCode 1.x session (the [Backend] the core drives).
pub(crate) struct Session {
    inner: Arc<Inner>,
}

/// What the session's tasks share.
struct Inner {
    /// The native session id (`engineRef`).
    engine_ref: String,
    api: Api,
    server: SharedServer,
    sink: Arc<dyn Sink>,
    /// The provider instance the session was started for (`params.modelSelection.instanceId`).
    instance_id: String,
    /// GOAT appended the trailing subagent deny (`subagentsDenied`).
    subagents_denied: bool,
    /// What opens the folders that the person gave the thread beside its work folder.
    folders: Vec<Rule>,
    /// Counts the settings that the host asked for, with a change or a turn, so that an older change that still
    /// waits does not undo a newer one.
    settings_asked: AtomicU64,
    state: Mutex<State>,
    /// Bumped whenever the state lock is released.
    changed: watch::Sender<u64>,
    /// `abortEvents`: true once the session stops listening.
    stop: watch::Sender<bool>,
    /// Bus events routed so far (tests wait on it the way the TS fake's `sendEvent` did).
    routed: watch::Sender<u64>,
}

/// The state lock; releasing it wakes [Inner::wait_until] waiters.
struct Locked<'a> {
    guard: MutexGuard<'a, State>,
    changed: &'a watch::Sender<u64>,
}

impl Deref for Locked<'_> {
    type Target = State;
    fn deref(&self) -> &State {
        &self.guard
    }
}

impl DerefMut for Locked<'_> {
    fn deref_mut(&mut self) -> &mut State {
        &mut self.guard
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        self.changed
            .send_modify(|version| *version = version.wrapping_add(1));
    }
}

impl Inner {
    fn lock(&self) -> Locked<'_> {
        Locked {
            guard: self.state.lock().unwrap_or_else(PoisonError::into_inner),
            changed: &self.changed,
        }
    }

    /// Wait until `done` holds (re-checked after every state change).
    async fn wait_until(&self, mut done: impl FnMut(&State) -> bool) {
        let mut changed = self.changed.subscribe();
        loop {
            if done(&self.lock()) {
                return;
            }
            if changed.changed().await.is_err() {
                return;
            }
        }
    }
}

impl Drop for Session {
    /// A session dropped without `shutdown` stops its tasks; the owned server goes with the last
    /// reference ([crate::runtime::server::OwnedServer] kills its group on drop).
    fn drop(&mut self) {
        self.inner.stop.send_replace(true);
    }
}

#[async_trait]
impl Backend for Session {
    fn engine_ref(&self) -> String {
        self.inner.engine_ref.clone()
    }

    fn process_group_id(&self) -> Option<i32> {
        self.inner.server.process_group_id()
    }

    /// A held wake, a background task or a request outside a turn: each lives in this server only.
    fn has_pending_background_work(&self) -> bool {
        let st = self.inner.lock();
        st.s.background.is_some()
            || st.s.detached_children.len() > 0
            || !st.s.session_requests.is_empty()
    }

    fn running_program(&self) -> Option<RunningProgram> {
        self.inner.server.running_program()
    }

    fn program_status(&self) -> ProgramStatus {
        self.inner.server.program_status()
    }

    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<SubagentDetail>, EngineError> {
        let child = {
            let st = self.inner.lock();
            st.s.task_child(item_id)
                .filter(|child| st.s.child_sessions.contains(*child))
                .map(str::to_owned)
        };
        let Some(child) = child else {
            return Ok(None);
        };
        let failed = || EngineError::Transport("OpenCode could not read the subagent".into());
        let history = self.inner.api.messages(&child).await;
        let history = history.map_err(|_| failed())?;
        let messages = history.as_array().ok_or_else(failed)?;
        Ok(Some(subagent_detail(messages)))
    }

    async fn stop_subagent(&self, item_id: &str) -> Result<(), EngineError> {
        self.inner.stop_subagent(item_id).await
    }

    async fn start_turn(&self, inputs: Vec<Input>, settings: Settings) -> TurnStartResult {
        self.inner.start_turn(inputs, settings).await
    }

    async fn steer(&self, turn_id: &str, inputs: Vec<Input>) -> SteerResult {
        self.inner.steer(turn_id, inputs).await
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        self.inner.interrupt(turn_id).await
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        self.inner.answer_request(key, answer).await
    }

    async fn set_config(&self, settings: Settings) -> Result<(), EngineError> {
        self.inner.set_config(settings).await
    }

    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<Input>,
        settings: Settings,
    ) -> TurnStartResult {
        self.inner.start_continuation(key, inputs, settings).await
    }

    async fn withdraw_memory(&self, instructions: Option<Instructions>) -> Result<(), EngineError> {
        self.inner.withdraw_memory(instructions);
        Ok(())
    }

    async fn shutdown(&self) {
        self.inner.shutdown().await;
    }

    async fn force_shutdown(&self) {
        // One poll of the graceful shutdown ends the turn and closes the session before its server
        // dies, so the lost connection is not reported as a failure. The kill then replaces its wait.
        let _ = tokio::time::timeout(std::time::Duration::ZERO, self.inner.shutdown()).await;
        self.inner.server.force_close();
        self.inner.server.close().await;
    }
}

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
