//! What stops a starting run and what its agent's GOAT calls wait for: the stop's cause, the count of
//! out-of-band interrupts on their way to an engine session, the TurnStarted gate, the start in flight and the
//! memory withdrawal a stop waits for. Moved unchanged from
//! goat2-host-core `core/mod.rs`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::RunId;

use super::sched;

/// Why a start was stopped while `begin_run` waited on it, and what its run records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartStopCause {
    /// A person's Stop: the run ends stopped by a person, and the queue is held.
    Person,
    /// An unmarked stop without hold (an agent's `thread.stop`, a peer's stop): stopped, by no
    /// one recorded.
    Stop,
    /// `task.cancel`: the run records the cancel's reason and origin, as a cancel of a running
    /// run does (`Msg::CancelTask`).
    Cancel {
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
    },
}

impl StartStopCause {
    /// `run.finished` `stoppedBy` of the stopped run.
    pub fn stopped_by(&self) -> Option<goat2_contracts::StoppedBy> {
        match self {
            Self::Person => Some(goat2_contracts::StoppedBy::Person),
            Self::Stop => None,
            Self::Cancel { stopped_by, .. } => stopped_by.clone(),
        }
    }

    /// Whether the queue is held once the engine accepted the stopped turn, as the same stop of a
    /// running run holds it: a person's Stop does, an unmarked stop does not, a cancel only with
    /// an origin (`Msg::CancelTask` holds for a typed cancel). A start the engine never accepted
    /// is always held: its inputs go back to the queue and must not start again at once.
    pub fn holds_once_accepted(&self) -> bool {
        match self {
            Self::Person => true,
            Self::Stop => false,
            Self::Cancel { stopped_by, .. } => stopped_by.is_some(),
        }
    }

    /// The reason a run the engine never took finishes with.
    pub fn unstarted_reason(&self) -> String {
        match self {
            Self::Person | Self::Stop => "stopped".to_owned(),
            Self::Cancel { reason, .. } => reason.clone().unwrap_or_else(|| "cancelled".to_owned()),
        }
    }

    /// The interruption (reason, stoppedBy) an accepted run records. An unmarked stop and a
    /// cancel without a reason record none, as `Msg::Stop` without hold and `Msg::CancelTask` on
    /// a running run do.
    pub fn interruption(&self) -> Option<(Option<String>, Option<goat2_contracts::StoppedBy>)> {
        match self {
            Self::Person => Some((None, Some(goat2_contracts::StoppedBy::Person))),
            Self::Stop => None,
            Self::Cancel {
                reason: Some(reason),
                stopped_by,
            } => Some((Some(reason.clone()), stopped_by.clone())),
            Self::Cancel { reason: None, .. } => None,
        }
    }
}

/// Counts out-of-band interrupts still on their way to the engine, per engine session (process
/// generation) of a thread (`Runtime::start_interrupts`); each [StartInterruptGuard] counts one
/// until dropped. Such an interrupt names no turn and reaches only its own session.
#[derive(Clone, Default)]
pub struct StartInterruptFence(Arc<StartInterruptFenceState>);

#[derive(Default)]
struct StartInterruptFenceState {
    outstanding: Mutex<HashMap<u64, usize>>,
    settled: tokio::sync::Notify,
}

impl StartInterruptFence {
    /// Counts one interrupt to session `process_generation` until the returned guard is dropped
    /// (delivered or abandoned).
    pub fn arm(&self, process_generation: u64) -> StartInterruptGuard {
        *self
            .0
            .outstanding
            .lock()
            .expect("start interrupts")
            .entry(process_generation)
            .or_default() += 1;
        StartInterruptGuard {
            fence: self.clone(),
            process_generation,
        }
    }

    pub fn outstanding(&self, process_generation: u64) -> usize {
        self.0
            .outstanding
            .lock()
            .expect("start interrupts")
            .get(&process_generation)
            .copied()
            .unwrap_or(0)
    }

    /// Waits until no interrupt to session process_generation is outstanding.
    pub async fn settled(&self, process_generation: u64) {
        loop {
            let notified = self.0.settled.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.outstanding(process_generation) == 0 {
                return;
            }
            notified.await;
        }
    }
}

impl std::fmt::Debug for StartInterruptFence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let outstanding = self
            .0
            .outstanding
            .lock()
            .map(|map| map.clone())
            .unwrap_or_default();
        f.debug_struct("StartInterruptFence")
            .field("outstanding", &outstanding)
            .finish()
    }
}

/// One outstanding out-of-band interrupt ([StartInterruptFence::arm]).
pub struct StartInterruptGuard {
    fence: StartInterruptFence,
    process_generation: u64,
}

impl Drop for StartInterruptGuard {
    fn drop(&mut self) {
        let state = &self.fence.0;
        if let Ok(mut outstanding) = state.outstanding.lock()
            && let Some(count) = outstanding.get_mut(&self.process_generation)
        {
            *count -= 1;
            if *count == 0 {
                outstanding.remove(&self.process_generation);
            }
        }
        state.settled.notify_waiters();
    }
}

/// The binding of a starting run to the agent's GOAT calls, for engines whose
/// EngineSession::reports_turn_started is true (E-RACE, owner waiver 2026-11-29). Until the
/// engine's TurnStarted names this run, a call is held (bounded) instead of being counted for
/// it: during Codex's start guard an older turn GOAT stopped can still call GOAT with the same
/// engine-process token.
#[derive(Debug, Clone)]
pub struct StartGate {
    pub run_id: RunId,
    pub process_generation: u64,
    pub slot: Arc<sched::RunSlot>,
    pub state: Arc<tokio::sync::watch::Sender<GateState>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateState {
    /// The start is in flight and the engine has not said the turn runs.
    Waiting,
    /// TurnStarted named this run: it is the active run.
    Bound,
    /// The start ended without the turn running (declined, refused, unknown, finished first).
    Refused,
}

impl StartGate {
    pub fn current(&self) -> GateState {
        *self.state.borrow()
    }
}

/// Waiting becomes Refused; a bound gate stays bound. True when it changed.
pub fn refuse(state: &mut GateState) -> bool {
    if *state == GateState::Waiting {
        *state = GateState::Refused;
        true
    } else {
        false
    }
}

/// P0-01.8: the memory withdrawal a stop waits for before it sends an engine's shutdown
/// (`Actor::withdrawal_before_stop`), shared by the actor's stop and the retirement of an
/// unresponsive session.
pub struct StopWithdrawal {
    /// Turns true once the withdrawal call has answered (or failed, or reached its bound) and
    /// its result is counted.
    pub ended: tokio::sync::watch::Receiver<bool>,
    /// Set when the stop gave up waiting: a failure of the call after that is the stop's doing
    /// and is not counted.
    pub host_stopped: Arc<AtomicBool>,
    /// How long the stop waits: the call's own bound and a margin for a call task that never got
    /// to run.
    pub wait: Duration,
}

impl StopWithdrawal {
    /// Waits for the withdrawal's verdict within [Self::wait]; a wait that ends there marks the
    /// stop as the cause of any later failure.
    pub async fn wait(mut self) {
        if tokio::time::timeout(self.wait, self.ended.wait_for(|ended| *ended))
            .await
            .is_err()
        {
            self.host_stopped.store(true, Ordering::SeqCst);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartDispatchPhase {
    /// Registered before pre-start awaits (e.g. memory recall); `session.start_turn` has not
    /// been called yet.
    Preparing,
    /// Actor has armed dispatch and is calling / awaiting `session.start_turn` or
    /// `session.start_continuation`.
    Dispatching,
    /// Stop arrived while still `Preparing`; actor must skip `session.start_turn` completely.
    CancelledBeforeStart,
    /// Stop arrived while `Dispatching`.
    StopRequested,
}

#[derive(Clone)]
pub struct PendingStart {
    pub run_id: RunId,
    pub session: Arc<dyn goat2_engine_api::EngineSession>,
    /// Set by any stop of this start (a person's Stop or task.cancel); [PendingStart::stop_cause]
    /// says which.
    pub stopped_by_person: Arc<AtomicBool>,
    /// The first stop's cause, written before [PendingStart::stopped_by_person] is set.
    pub stop_cause: Arc<Mutex<Option<StartStopCause>>>,
    pub stop_notify: Arc<tokio::sync::Notify>,
    pub phase: StartDispatchPhase,
}

impl std::fmt::Debug for PendingStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingStart")
            .field("run_id", &self.run_id)
            .field("phase", &self.phase)
            .field(
                "stopped_by_person",
                &self.stopped_by_person.load(Ordering::SeqCst),
            )
            .finish()
    }
}

/// What `Host::start_interrupts_state` answers.
pub enum StartInterrupts {
    Clear,
    /// Within the stop grace: wait (recheck at its end).
    Waiting {
        fence: StartInterruptFence,
        recheck_at: tokio::time::Instant,
    },
    /// Past the stop grace.
    Overdue {
        fence: StartInterruptFence,
        recheck_at: tokio::time::Instant,
    },
}
