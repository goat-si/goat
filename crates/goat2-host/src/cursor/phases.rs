//! Host-owned cursor phases per screen target.
//!
//! Ported from GOAT v1 `apps/server/src/cua/ScreenCursorPhases.ts:1-169` @ 916b5ccc1b2 with the same
//! rules: a host call shows `thinking`, the last settled call of the current generation shows
//! `resting`, an ended target hides (`yielded` on takeover) and stays down for that generation, and
//! switching targets inside one turn (A -> B -> A) bumps the generation so a surface drops reports
//! from the earlier owner. `ScreenTargetRef` is v1 `packages/contracts/src/screenCode.ts:157-165`;
//! it stays host-internal (the wire carries only the snapshot).

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::{AgentCursorOwner, AgentCursorPhase, AgentCursorSnapshot, RunId};

/// v1 `ScreenTargetRef.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScreenTargetKind {
    App,
    Tab,
}

/// v1 `ScreenTargetRef`: one tab or app window a turn acts on, at a target generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenTargetRef {
    pub id: String,
    pub kind: ScreenTargetKind,
    pub environment_id: String,
    pub run_id: String,
    pub turn_id: String,
    pub generation: u64,
}

/// v1 `CallKey = number | string`. Cell calls are `"<cellId>\u{0}<n>"` strings so a cut cell's calls
/// can be settled together (`end_cell`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CallKey {
    Num(u64),
    Text(String),
}

impl From<u64> for CallKey {
    fn from(value: u64) -> Self {
        Self::Num(value)
    }
}

impl From<&str> for CallKey {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

/// v1 `ComputerUseOverlayHideReason` (`packages/contracts/src/computerUseOverlay.ts:31-39`). Every
/// reason hides the cursor and the window border alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorHideReason {
    Idle,
    Capture,
    HumanInput,
    Takeover,
    Private,
    ScreenLocked,
    Ended,
}

/// What the host publishes: the wire snapshot, plus why it hides (v1 `AgentCursorEvent` show/hide).
#[derive(Debug, Clone, PartialEq)]
pub struct CursorPhaseEvent {
    pub snapshot: AgentCursorSnapshot,
    pub hide_reason: Option<CursorHideReason>,
}

/// The owner without its sequence (v1 `Omit<AgentCursorOwner, "sequence">`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Owner {
    environment_id: String,
    run_id: String,
    turn_id: String,
    target_id: String,
    generation: u64,
}

#[derive(Debug)]
struct State {
    owner: Owner,
    ref_generation: u64,
    sequence: u64,
    pending: HashMap<CallKey, u64>,
    ended: bool,
}

/// v1 `key(ref)`: environment, run, turn, target id.
type TargetKey = (String, String, String, String);
/// v1 `turnKey(ref)`: environment, run, turn, target kind.
type TurnKey = (String, String, String, ScreenTargetKind);

fn target_key(r: &ScreenTargetRef) -> TargetKey {
    (
        r.environment_id.clone(),
        r.run_id.clone(),
        r.turn_id.clone(),
        r.id.clone(),
    )
}

fn turn_key(r: &ScreenTargetRef) -> TurnKey {
    (
        r.environment_id.clone(),
        r.run_id.clone(),
        r.turn_id.clone(),
        r.kind,
    )
}

fn owner_of(r: &ScreenTargetRef) -> Owner {
    Owner {
        environment_id: r.environment_id.clone(),
        run_id: r.run_id.clone(),
        turn_id: r.turn_id.clone(),
        target_id: r.id.clone(),
        generation: r.generation,
    }
}

fn fresh(r: &ScreenTargetRef, ended: bool) -> State {
    State {
        owner: owner_of(r),
        ref_generation: r.generation,
        sequence: 0,
        pending: HashMap::new(),
        ended,
    }
}

/// Where events go. A sink should not panic (push to a channel); a panic while a guard is already
/// unwinding is caught and that one event dropped.
pub type CursorSink = Arc<dyn Fn(CursorPhaseEvent) + Send + Sync>;

/// Hands events to the sink one at a time, in the order the state changes happened. Events are
/// queued while the state is locked (so queue order is sequence order across threads) and delivered
/// after the lock is released, by whichever caller is not already delivering. A sink that calls back
/// into the phases object queues its events behind the current one instead of deadlocking, and no
/// report can overtake an earlier one (so a late event from an earlier owner never re-shows a
/// cursor the host has since hidden).
struct Dispatch {
    sink: CursorSink,
    queue: Mutex<VecDeque<CursorPhaseEvent>>,
    draining: AtomicBool,
}

/// Clears the draining flag even when the sink panics, so later events still flow.
struct DrainFlag<'a>(&'a AtomicBool);

impl Drop for DrainFlag<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Dispatch {
    fn new(sink: CursorSink) -> Self {
        Self {
            sink,
            queue: Mutex::default(),
            draining: AtomicBool::new(false),
        }
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, VecDeque<CursorPhaseEvent>> {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn push(&self, event: CursorPhaseEvent) {
        self.queue().push_back(event);
    }

    fn drain(&self) {
        loop {
            if self.draining.swap(true, Ordering::AcqRel) {
                return; // another caller, or an outer frame of this one, delivers it
            }
            let flag = DrainFlag(&self.draining);
            loop {
                let next = self.queue().pop_front();
                let Some(event) = next else { break };
                if std::thread::panicking() {
                    let sink = &self.sink;
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sink(event)));
                } else {
                    (self.sink)(event);
                }
            }
            drop(flag);
            // An event queued between the last pop and clearing the flag would otherwise wait.
            if self.queue().is_empty() {
                return;
            }
        }
    }
}

/// Host-owned phase port (v1 `ScreenCursorPhases`). A guest can request a host call but cannot
/// publish cursor state.
pub struct ScreenCursorPhases {
    targets: HashMap<TargetKey, State>,
    terminal_generations: HashMap<TargetKey, u64>,
    turn_generations: HashMap<TurnKey, (String, u64)>,
    dispatch: Arc<Dispatch>,
}

/// The next event of a state: bumps its sequence. Callers finish every map update first.
fn next_event(
    state: &mut State,
    phase: AgentCursorPhase,
    hide_reason: Option<CursorHideReason>,
) -> CursorPhaseEvent {
    state.sequence += 1;
    let o = &state.owner;
    CursorPhaseEvent {
        snapshot: AgentCursorSnapshot {
            identity: AgentCursorOwner {
                environment_id: o.environment_id.clone(),
                run_id: RunId::new(o.run_id.clone()),
                turn_id: o.turn_id.clone(),
                target_id: o.target_id.clone(),
                generation: o.generation,
                sequence: state.sequence,
            },
            phase,
            point: None,
            label: None,
            needs_you: None,
        },
        hide_reason,
    }
}

impl ScreenCursorPhases {
    pub fn new(publish: impl Fn(CursorPhaseEvent) + Send + Sync + 'static) -> Self {
        Self {
            targets: HashMap::new(),
            terminal_generations: HashMap::new(),
            turn_generations: HashMap::new(),
            dispatch: Arc::new(Dispatch::new(Arc::new(publish))),
        }
    }

    fn send(&self, event: Option<CursorPhaseEvent>) {
        if let Some(event) = event {
            self.dispatch.push(event);
            self.dispatch.drain();
        }
    }

    /// v1 `state(ref)` (`ScreenCursorPhases.ts:35-70`): `None` stands for v1's detached ended state
    /// returned for a generation that already ended (it is never stored and every caller ignores it).
    fn state(&mut self, r: &ScreenTargetRef) -> Option<&mut State> {
        let key = target_key(r);
        let terminal = self
            .terminal_generations
            .get(&key)
            .is_some_and(|g| *g >= r.generation);
        if !self.targets.contains_key(&key) && terminal {
            return None;
        }
        let state = self.targets.entry(key).or_insert_with(|| fresh(r, false));
        if state.ref_generation > r.generation {
            return Some(state);
        }
        if state.ref_generation != r.generation {
            *state = fresh(r, false);
        }
        Some(state)
    }

    /// The cursor generation captured for a call on this target ref, including after an A -> B -> A
    /// switch (v1 `generationOf`).
    pub fn generation_of(&self, r: &ScreenTargetRef, call: Option<&CallKey>) -> u64 {
        match self.targets.get(&target_key(r)) {
            Some(state) if !state.ended && state.ref_generation == r.generation => call
                .and_then(|c| state.pending.get(c).copied())
                .unwrap_or(state.owner.generation),
            _ => r.generation,
        }
    }

    /// v1 `hostCallStarted`: show `thinking` for this call.
    pub fn host_call_started(&mut self, r: &ScreenTargetRef, call: CallKey) {
        let event = self.started_event(r, call);
        self.send(event);
    }

    /// [`Self::host_call_started`] returning its event; shared callers reach it through
    /// [`CursorOps`]. The direct methods deliver synchronously and suit an unshared phases object.
    fn started_event(&mut self, r: &ScreenTargetRef, call: CallKey) -> Option<CursorPhaseEvent> {
        let tkey = turn_key(r);
        let active = self.turn_generations.get(&tkey).cloned();
        let state = self.state(r)?;
        if state.ended || state.ref_generation != r.generation || state.pending.contains_key(&call)
        {
            return None;
        }
        if let Some((active_target, active_generation)) = &active
            && *active_target != r.id
            && state.owner.generation <= *active_generation
        {
            state.owner.generation = active_generation + 1;
            state.sequence = 0;
        }
        let generation = state.owner.generation;
        state.pending.insert(call, generation);
        let turn_generation = active.map_or(0, |(_, g)| g).max(generation);
        self.turn_generations
            .insert(tkey, (r.id.clone(), turn_generation));
        let state = self.targets.get_mut(&target_key(r))?;
        Some(next_event(state, AgentCursorPhase::Thinking, None))
    }

    /// v1 `hostCallSettled`: `resting` once the current generation has no call in flight.
    pub fn host_call_settled(&mut self, r: &ScreenTargetRef, call: &CallKey) {
        let event = self.settled_event(r, call);
        self.send(event);
    }

    /// [`Self::host_call_settled`] returning its event (see [`CursorOps`]).
    fn settled_event(&mut self, r: &ScreenTargetRef, call: &CallKey) -> Option<CursorPhaseEvent> {
        let state = self.targets.get_mut(&target_key(r))?;
        if state.ended || state.ref_generation != r.generation {
            return None;
        }
        let call_generation = state.pending.remove(call)?;
        if call_generation != state.owner.generation
            || state.pending.values().any(|g| *g == state.owner.generation)
        {
            return None;
        }
        // v1 keeps "resting" as the shipped six-phase wire name.
        Some(next_event(state, AgentCursorPhase::Resting, None))
    }

    /// v1 `endCell`: settles a finished or failed cell's in-flight calls to `resting` without
    /// hiding the target.
    pub fn end_cell(&mut self, r: &ScreenTargetRef, cell_id: &str) {
        let event = self.end_cell_event(r, cell_id);
        self.send(event);
    }

    /// [`Self::end_cell`] returning its event (see [`CursorOps`]).
    fn end_cell_event(&mut self, r: &ScreenTargetRef, cell_id: &str) -> Option<CursorPhaseEvent> {
        let state = self.targets.get_mut(&target_key(r))?;
        if state.ended || state.ref_generation != r.generation {
            return None;
        }
        let prefix = format!("{cell_id}\u{0}");
        let current = state.owner.generation;
        let mut removed_current = false;
        state.pending.retain(|call, generation| {
            let cut = matches!(call, CallKey::Text(text) if text.starts_with(&prefix));
            if cut && *generation == current {
                removed_current = true;
            }
            !cut
        });
        if !removed_current || state.pending.values().any(|g| *g == current) {
            return None;
        }
        Some(next_event(state, AgentCursorPhase::Resting, None))
    }

    /// v1 `ended`: hide (`yielded` on takeover) and keep this generation down.
    pub fn ended(&mut self, r: &ScreenTargetRef, reason: CursorHideReason) {
        let event = self.ended_event(r, reason);
        self.send(event);
    }

    /// [`Self::ended`] returning its event (see [`CursorOps`]).
    fn ended_event(
        &mut self,
        r: &ScreenTargetRef,
        reason: CursorHideReason,
    ) -> Option<CursorPhaseEvent> {
        let key = target_key(r);
        match self.targets.get(&key) {
            Some(state) if !state.ended && state.ref_generation == r.generation => {}
            _ => return None,
        }
        // Finish v1's transition (mark ended, clear pending, remove the target, record the terminal
        // generation) before publishing.
        let mut state = self.targets.remove(&key)?;
        state.ended = true;
        state.pending.clear();
        self.terminal_generations.insert(key, r.generation);
        let phase = if reason == CursorHideReason::Takeover {
            AgentCursorPhase::Yielded
        } else {
            AgentCursorPhase::Hidden
        };
        Some(next_event(&mut state, phase, Some(reason)))
    }

    /// v1 `finishTurn`: forget every target of a finished turn.
    pub fn finish_turn(&mut self, run_id: &str, turn_id: &str) {
        let same = |run: &str, turn: &str| run == run_id && turn == turn_id;
        self.targets.retain(|(_, run, turn, _), _| !same(run, turn));
        self.terminal_generations
            .retain(|(_, run, turn, _), _| !same(run, turn));
        self.turn_generations
            .retain(|(_, run, turn, _), _| !same(run, turn));
    }

    /// Run one operation on shared phases; its event is delivered after the lock is released, e.g.
    /// `ScreenCursorPhases::shared(&p, |ops| ops.ended(&target, CursorHideReason::Takeover))`. The
    /// closure only sees [`CursorOps`], which returns events and cannot publish under the lock.
    pub fn shared(
        phases: &Arc<Mutex<Self>>,
        op: impl FnOnce(&mut CursorOps<'_>) -> Option<CursorPhaseEvent>,
    ) {
        let dispatch = {
            let mut locked = lock(phases);
            let event = op(&mut CursorOps(&mut locked));
            if let Some(event) = event {
                locked.dispatch.push(event);
            }
            locked.dispatch.clone()
        };
        dispatch.drain();
    }

    /// v1 `track` (`ScreenCursorPhases.ts:116-121`): start the call now and settle it when the
    /// returned guard drops, so a call that fails, panics or is cancelled (its future dropped) still
    /// settles, as v1's `Effect.ensuring` does. The guard exists before the start event is
    /// delivered, so a panicking sink still settles the call. A call the host refused (ended
    /// generation, stale ref, or the same call already in flight) gets an inert guard, so dropping
    /// it never settles another guard's call. Do not hold the `phases` mutex when the guard drops.
    pub fn track(phases: &Arc<Mutex<Self>>, r: &ScreenTargetRef, call: CallKey) -> HostCallGuard {
        let (armed, dispatch) = {
            let mut locked = lock(phases);
            let event = locked.started_event(r, call.clone());
            let armed = event.is_some();
            if let Some(event) = event {
                locked.dispatch.push(event);
            }
            (armed, locked.dispatch.clone())
        };
        let guard = HostCallGuard {
            phases: phases.clone(),
            target: r.clone(),
            call,
            armed,
        };
        dispatch.drain();
        guard
    }
}

/// The operations [`ScreenCursorPhases::shared`] may run: each returns its event instead of
/// publishing it.
pub struct CursorOps<'a>(&'a mut ScreenCursorPhases);

impl CursorOps<'_> {
    pub fn started(&mut self, r: &ScreenTargetRef, call: CallKey) -> Option<CursorPhaseEvent> {
        self.0.started_event(r, call)
    }

    pub fn settled(&mut self, r: &ScreenTargetRef, call: &CallKey) -> Option<CursorPhaseEvent> {
        self.0.settled_event(r, call)
    }

    pub fn end_cell(&mut self, r: &ScreenTargetRef, cell_id: &str) -> Option<CursorPhaseEvent> {
        self.0.end_cell_event(r, cell_id)
    }

    pub fn ended(
        &mut self,
        r: &ScreenTargetRef,
        reason: CursorHideReason,
    ) -> Option<CursorPhaseEvent> {
        self.0.ended_event(r, reason)
    }

    pub fn finish_turn(&mut self, run_id: &str, turn_id: &str) {
        self.0.finish_turn(run_id, turn_id);
    }

    pub fn generation_of(&self, r: &ScreenTargetRef, call: Option<&CallKey>) -> u64 {
        self.0.generation_of(r, call)
    }
}

fn lock(phases: &Mutex<ScreenCursorPhases>) -> std::sync::MutexGuard<'_, ScreenCursorPhases> {
    // The shared paths (track, the guard, shared) never run the sink under this lock, and each
    // transition completes before its event is built, so a poisoned lock still holds consistent
    // state; keep serving cursor updates.
    phases
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Settles its host call on drop (see [`ScreenCursorPhases::track`]).
pub struct HostCallGuard {
    phases: Arc<Mutex<ScreenCursorPhases>>,
    target: ScreenTargetRef,
    call: CallKey,
    armed: bool,
}

impl Drop for HostCallGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let dispatch = {
            let mut locked = lock(&self.phases);
            if let Some(event) = locked.settled_event(&self.target, &self.call) {
                locked.dispatch.push(event);
            }
            locked.dispatch.clone()
        };
        dispatch.drain();
    }
}

#[cfg(test)]
mod tests {
    //! v1 `apps/server/src/cua/ScreenCursorPhases.test.ts:5-67`, same scenarios and expectations.
    use std::sync::{Arc, Mutex};

    use super::*;

    fn target(id: &str, generation: u64) -> ScreenTargetRef {
        ScreenTargetRef {
            id: id.into(),
            kind: ScreenTargetKind::App,
            environment_id: "environment".into(),
            run_id: "run".into(),
            turn_id: "turn".into(),
            generation,
        }
    }

    fn recorder(
        format: fn(&CursorPhaseEvent) -> String,
    ) -> (ScreenCursorPhases, Arc<Mutex<Vec<String>>>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        (
            ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(format(&e))),
            events,
        )
    }

    fn phase(e: &CursorPhaseEvent) -> &str {
        e.snapshot.phase.as_str()
    }

    #[test]
    fn rearms_thinking_for_each_host_call_and_never_emits_resting_after_end() {
        let (mut p, events) =
            recorder(|e| format!("{}:{}", phase(e), e.snapshot.identity.sequence));
        let r = target("target", 1);
        p.host_call_started(&r, 1.into());
        p.host_call_settled(&r, &1.into());
        p.host_call_started(&r, 2.into());
        p.ended(&r, CursorHideReason::Ended);
        p.host_call_settled(&r, &2.into());
        assert_eq!(
            *events.lock().unwrap(),
            ["thinking:1", "resting:2", "thinking:3", "hidden:4"]
        );
        // An ended generation stays down: a new call on it shows nothing.
        p.host_call_started(&r, 3.into());
        assert_eq!(events.lock().unwrap().len(), 4);
    }

    #[test]
    fn ignores_a_late_previous_generation_settle() {
        let (mut p, events) =
            recorder(|e| format!("{}:{}", e.snapshot.identity.generation, phase(e)));
        p.host_call_started(&target("target", 1), 1.into());
        p.host_call_started(&target("target", 2), 2.into());
        p.host_call_settled(&target("target", 1), &1.into());
        assert_eq!(*events.lock().unwrap(), ["1:thinking", "2:thinking"]);
    }

    #[test]
    fn end_cell_settles_only_the_cut_cell_and_a_to_b_to_a_bumps_the_generation() {
        let (mut p, events) = recorder(|e| {
            format!(
                "{}:{}:{}",
                e.snapshot.identity.target_id,
                e.snapshot.identity.generation,
                phase(e)
            )
        });
        let a = target("a", 1);
        let b = target("b", 2);
        p.host_call_started(&a, "c1\u{0}1".into());
        p.end_cell(&a, "c1");
        p.host_call_settled(&a, &"c1\u{0}1".into());
        p.host_call_started(&b, "c2\u{0}1".into());
        p.host_call_settled(&b, &"c2\u{0}1".into());
        p.host_call_started(&a, "c2\u{0}2".into());
        assert_eq!(p.generation_of(&a, Some(&"c2\u{0}2".into())), 3);
        p.host_call_settled(&a, &"c2\u{0}2".into());
        assert_eq!(
            *events.lock().unwrap(),
            [
                "a:1:thinking",
                "a:1:resting",
                "b:2:thinking",
                "b:2:resting",
                "a:3:thinking",
                "a:3:resting"
            ]
        );
    }

    #[test]
    fn takeover_yields_with_its_reason_and_finish_turn_forgets_the_turn() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let mut p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
        let r = target("target", 1);
        p.host_call_started(&r, 1.into());
        p.ended(&r, CursorHideReason::Takeover);
        {
            let events = events.lock().unwrap();
            let last = events.last().unwrap();
            assert_eq!(last.snapshot.phase, AgentCursorPhase::Yielded);
            assert_eq!(last.hide_reason, Some(CursorHideReason::Takeover));
            assert_eq!(last.snapshot.point, None);
        }
        p.finish_turn("run", "turn");
        // The turn is forgotten, so its ended generation no longer blocks a new call.
        p.host_call_started(&r, 2.into());
        assert_eq!(
            events.lock().unwrap().last().unwrap().snapshot.phase,
            AgentCursorPhase::Thinking
        );
    }

    #[test]
    fn a_tracked_call_settles_even_when_it_fails() {
        let (p, events) = recorder(|e| phase(e).to_owned());
        let p = Arc::new(Mutex::new(p));
        let r = target("target", 1);
        fn click(
            p: &Arc<Mutex<ScreenCursorPhases>>,
            r: &ScreenTargetRef,
        ) -> Result<(), &'static str> {
            let _call = ScreenCursorPhases::track(p, r, 1.into());
            Err("click refused")
        }
        assert!(click(&p, &r).is_err());
        assert_eq!(*events.lock().unwrap(), ["thinking", "resting"]);
    }

    #[test]
    fn a_stale_ref_and_a_second_pending_call_keep_thinking() {
        let (mut p, events) =
            recorder(|e| format!("{}:{}", e.snapshot.identity.generation, phase(e)));
        p.host_call_started(&target("target", 2), 1.into());
        p.host_call_started(&target("target", 2), 2.into());
        // A call on an older ref is ignored; the first settle leaves call 2 in flight.
        p.host_call_started(&target("target", 1), 3.into());
        p.host_call_settled(&target("target", 2), &1.into());
        p.host_call_settled(&target("target", 2), &2.into());
        assert_eq!(
            *events.lock().unwrap(),
            ["2:thinking", "2:thinking", "2:resting"]
        );
    }
    #[test]
    fn a_sink_may_call_back_into_the_phases_it_listens_to() {
        let cell: Arc<std::sync::OnceLock<Arc<Mutex<ScreenCursorPhases>>>> = Arc::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (back, out) = (cell.clone(), seen.clone());
        let r = target("target", 1);
        let probe = r.clone();
        let p = Arc::new(Mutex::new(ScreenCursorPhases::new(move |e| {
            // Re-enters the shared phases from inside the sink: deadlocks if the sink ran under the lock.
            let generation = lock(back.get().unwrap()).generation_of(&probe, None);
            out.lock()
                .unwrap()
                .push(format!("{}:{generation}", e.snapshot.phase.as_str()));
        })));
        cell.set(p.clone()).ok();
        drop(ScreenCursorPhases::track(&p, &r, 1.into()));
        assert_eq!(*seen.lock().unwrap(), ["thinking:1", "resting:1"]);
    }

    #[test]
    fn a_panicking_sink_still_settles_the_tracked_call() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let out = seen.clone();
        let p = Arc::new(Mutex::new(ScreenCursorPhases::new(move |e| {
            if e.snapshot.phase == AgentCursorPhase::Thinking {
                panic!("sink failed");
            }
            out.lock()
                .unwrap()
                .push(e.snapshot.phase.as_str().to_owned());
        })));
        let r = target("target", 1);
        let shared = p.clone();
        let target_ref = r.clone();
        let result = std::panic::catch_unwind(move || {
            let _call = ScreenCursorPhases::track(&shared, &target_ref, 1.into());
        });
        assert!(result.is_err());
        assert_eq!(*seen.lock().unwrap(), ["resting"]);
        assert!(!p.is_poisoned(), "the sink ran outside the lock");
        // The call is settled: nothing is pending, so ending the target hides it at once.
        lock(&p).ended(&r, CursorHideReason::Ended);
        assert_eq!(*seen.lock().unwrap(), ["resting", "hidden"]);
    }

    #[test]
    fn a_sink_that_panics_on_every_event_does_not_abort_while_unwinding() {
        let p = Arc::new(Mutex::new(ScreenCursorPhases::new(|_| {
            panic!("sink failed")
        })));
        let r = target("target", 1);
        let shared = p.clone();
        let target_ref = r.clone();
        // The start event panics; the guard's settle event panics again during unwinding. Without
        // the catch in Drop this aborts the test binary instead of returning Err.
        let result = std::panic::catch_unwind(move || {
            let _call = ScreenCursorPhases::track(&shared, &target_ref, 1.into());
        });
        assert!(result.is_err());
        assert!(!p.is_poisoned());
        assert_eq!(
            lock(&p).generation_of(&r, Some(&1.into())),
            1,
            "call 1 is no longer pending"
        );
        assert!(
            lock(&p).settled_event(&r, &1.into()).is_none(),
            "already settled"
        );
    }

    #[test]
    fn shared_publishes_after_the_lock_so_the_sink_can_re_enter() {
        let cell: Arc<std::sync::OnceLock<Arc<Mutex<ScreenCursorPhases>>>> = Arc::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (back, out) = (cell.clone(), seen.clone());
        let p = Arc::new(Mutex::new(ScreenCursorPhases::new(move |e| {
            let _reentered = lock(back.get().unwrap());
            out.lock()
                .unwrap()
                .push(e.snapshot.phase.as_str().to_owned());
        })));
        cell.set(p.clone()).ok();
        let r = target("target", 1);
        ScreenCursorPhases::shared(&p, |ops| ops.started(&r, 1.into()));
        ScreenCursorPhases::shared(&p, |ops| ops.ended(&r, CursorHideReason::Takeover));
        assert_eq!(*seen.lock().unwrap(), ["thinking", "yielded"]);
    }
    #[test]
    fn a_refused_duplicate_track_never_settles_the_original_call() {
        let (p, events) = recorder(|e| phase(e).to_owned());
        let p = Arc::new(Mutex::new(p));
        let r = target("target", 1);
        let original = ScreenCursorPhases::track(&p, &r, 1.into());
        // Same call already in flight: refused, so its guard is inert.
        drop(ScreenCursorPhases::track(&p, &r, 1.into()));
        assert_eq!(*events.lock().unwrap(), ["thinking"]);
        assert_eq!(lock(&p).generation_of(&r, Some(&1.into())), 1);
        drop(original);
        assert_eq!(*events.lock().unwrap(), ["thinking", "resting"]);
    }

    #[test]
    fn an_event_raised_inside_the_sink_is_delivered_after_the_current_one() {
        let cell: Arc<std::sync::OnceLock<Arc<Mutex<ScreenCursorPhases>>>> = Arc::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (back, out) = (cell.clone(), seen.clone());
        let r = target("target", 1);
        let inner = r.clone();
        let p = Arc::new(Mutex::new(ScreenCursorPhases::new(move |e| {
            if e.snapshot.phase == AgentCursorPhase::Thinking {
                // Hide from inside the sink, before this event is recorded.
                ScreenCursorPhases::shared(back.get().unwrap(), |ops| {
                    ops.ended(&inner, CursorHideReason::Takeover)
                });
            }
            out.lock().unwrap().push(format!(
                "{}:{}",
                e.snapshot.phase.as_str(),
                e.snapshot.identity.sequence
            ));
        })));
        cell.set(p.clone()).ok();
        drop(ScreenCursorPhases::track(&p, &r, 1.into()));
        // Delivered in sequence order: the nested hide waits for the thinking event to finish, and
        // the guard's settle is a no-op on the ended generation.
        assert_eq!(*seen.lock().unwrap(), ["thinking:1", "yielded:2"]);
    }
}
