//! Start gate lifecycle for engines that report `TurnStarted` before a run becomes active.

use super::super::*;

impl Host {
    /// The start gate of a thread's starting run (engines that report TurnStarted): its state
    /// and how many GOAT calls wait on it now (each waiting call holds one receiver); None when
    /// no gate is open. Read-only; tests observe held calls with it instead of sleeping.
    #[doc(hidden)]
    pub fn start_gate_probe(&self, id: &ThreadId) -> Option<(GateState, usize)> {
        let gate = self.runtime_of(id)?.start_gate?;
        Some((gate.current(), gate.state.receiver_count()))
    }

    /// A starting run on an engine that reports TurnStarted: the session is live for this
    /// process generation, but the run is not the active run for GOAT calls yet.
    pub(crate) fn open_start_gate(
        &self,
        id: &ThreadId,
        run_id: &RunId,
        process_generation: u64,
        slot: Arc<sched::RunSlot>,
        binding_hints: crate::screen::ScreenBindingHints,
    ) {
        self.runtime_update(id, |rt| {
            if let Some(old) = rt.start_gate.take() {
                old.state.send_if_modified(refuse);
            }
            rt.busy = true;
            rt.session_alive = true;
            rt.process_generation = process_generation;
            rt.active_run = None;
            rt.screen_turn_id = None;
            rt.stopping = false;
            rt.start_hold = None;
            rt.start_hold_pending_run = None;
            rt.pending_start = None;
            rt.run_stop = None;
            rt.run_slot = None;
            rt.report = None;
            rt.notified.clear();
            rt.last_answer.clear();
            rt.screen_binding_hints = binding_hints;
            rt.start_gate = Some(StartGate {
                run_id: run_id.clone(),
                process_generation,
                slot,
                state: Arc::new(tokio::sync::watch::channel(GateState::Waiting).0),
            });
        });
    }

    /// The engine said the turn GOAT started for run_id runs: it becomes the active run. Only
    /// for the waiting gate of this run and process generation; a duplicate or a stray id
    /// changes nothing.
    pub(crate) fn bind_start_gate(
        &self,
        id: &ThreadId,
        process_generation: u64,
        run_id: &RunId,
        turn_id: &str,
    ) {
        self.runtime_update(id, |rt| {
            let Some(gate) = rt.start_gate.clone() else {
                return;
            };
            if gate.run_id != *run_id
                || gate.process_generation != process_generation
                || rt.process_generation != process_generation
                || gate.current() != GateState::Waiting
            {
                return;
            }
            if rt.active_run.as_ref() != Some(run_id) {
                rt.report = None;
                rt.notified.clear();
                rt.last_answer.clear();
            }
            rt.active_run = Some(run_id.clone());
            rt.screen_turn_id = Some(turn_id.to_owned());
            rt.run_slot = Some(gate.slot.clone());
            gate.state.send_replace(GateState::Bound);
        });
    }

    /// The start of run_id ended without its turn running: held calls refused, a bound run unbound.
    pub(crate) fn refuse_start_gate(&self, id: &ThreadId, run_id: &RunId) {
        self.runtime_update(id, |rt| {
            if rt.start_gate.as_ref().is_some_and(|g| g.run_id == *run_id) {
                let gate = rt.start_gate.take().expect("checked");
                if !gate.state.send_if_modified(refuse) && rt.active_run.as_ref() == Some(run_id) {
                    (rt.active_run, rt.run_slot, rt.screen_turn_id) = (None, None, None);
                    rt.screen_binding_hints = Default::default();
                }
            }
        });
    }

    /// For a GOAT call that found no active run: when a start is in flight for this process
    /// generation, wait (at most turn_started_hold) for its TurnStarted or its end.
    pub async fn await_start_gate(&self, id: &ThreadId, process_generation: u64) {
        let gate = self.runtime_of(id).and_then(|rt| rt.start_gate);
        let Some(gate) = gate.filter(|g| g.process_generation == process_generation) else {
            return;
        };
        let mut rx = gate.state.subscribe();
        let _ = tokio::time::timeout(
            self.inner.opts.turn_started_hold,
            rx.wait_for(|s| *s != GateState::Waiting),
        )
        .await;
    }
}
