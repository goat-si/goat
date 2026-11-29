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

use goat2_contracts::{
    AgentCursorOwner, AgentCursorPhase, AgentCursorPoint, AgentCursorSnapshot, RunId,
};

/// v1 `ScreenTargetRef.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScreenTargetKind {
    App,
    Tab,
}

/// v1 `ScreenTargetRef`: one tab or app window a turn acts on, at a target generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenTargetRef {
    /// GOAT 2: the thread whose surfaces draw this cursor (v1 passed it beside the event,
    /// `ScreenCursorPublisher.ts:10-14` ScreenCursorRoute.threadId); the `agent_cursor` frame
    /// goes to that thread's subscribers.
    pub thread_id: goat2_contracts::ThreadId,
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
    /// GOAT 2: the agent turned its cursor off for this run (`set_enabled(false)`; v1 hid it inside
    /// the helper, `ComputerUseCursorTools.ts:110-120`, without a wire reason).
    Disabled,
}

/// What the host publishes: the wire snapshot, plus why it hides (v1 `AgentCursorEvent` show/hide).
#[derive(Debug, Clone, PartialEq)]
pub struct CursorPhaseEvent {
    /// The thread whose surfaces draw it (from the target ref).
    pub thread_id: goat2_contracts::ThreadId,
    pub snapshot: AgentCursorSnapshot,
    pub hide_reason: Option<CursorHideReason>,
}

/// The owner without its sequence (v1 `Omit<AgentCursorOwner, "sequence">`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Owner {
    thread_id: goat2_contracts::ThreadId,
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
    /// The phase of the last event built for this target, delivered or not (for re-enable and
    /// the cursor state).
    last_phase: Option<AgentCursorPhase>,
    /// Where the cursor stands on this target (PRD part3/cursor.md 3-5: the host owns the point).
    /// Every event carries it, so a surface that dropped the cursor (a hide) draws it again where it
    /// was on the next show.
    point: Option<AgentCursorPoint>,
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
        thread_id: r.thread_id.clone(),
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
        last_phase: None,
        point: None,
    }
}

/// v1 `HelperCursor.view` (ComputerUseCursorTools.ts:16-21): what `screen.cursor.state()` answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorView {
    pub enabled: bool,
    pub visible: bool,
}

/// Phases that draw something (the host's own rule, matching the surfaces' phaseLook).
fn visible(phase: Option<&AgentCursorPhase>) -> bool {
    matches!(
        phase,
        Some(
            AgentCursorPhase::Moving
                | AgentCursorPhase::Acting
                | AgentCursorPhase::Thinking
                | AgentCursorPhase::Resting
        )
    )
}

/// Where events go. Runs after the state lock is released, one event at a time, in sequence
/// order. A sink should not panic (push to a channel); if it does, that event's delivery is not
/// guaranteed, a warning is logged and delivery continues.
pub type CursorSink = Arc<dyn Fn(CursorPhaseEvent) + Send + Sync>;

/// The transition state (v1 `ScreenCursorPhases` fields). Only reachable under [`Inner::state`].
struct PhaseState {
    targets: HashMap<TargetKey, State>,
    terminal_generations: HashMap<TargetKey, u64>,
    turn_generations: HashMap<TurnKey, (String, u64)>,
    /// The latest start of each call on each target: a [`HostCallGuard`] settles only the start it
    /// made, never a later start that reuses the same call key (after `end_cell` or `finish_turn`).
    call_tokens: HashMap<(TargetKey, CallKey), u64>,
    next_token: u64,
    /// Runs whose agent turned the cursor off: their transitions still happen, nothing is delivered.
    disabled_runs: std::collections::HashSet<String>,
    /// The highest generation published for a target whose state was removed (ended). A later
    /// state for the same target starts above it, so surfaces never see a generation they already
    /// passed (GOAT 2; toggles and A -> B -> A lift the generation above the ref's own).
    published_floor: HashMap<TargetKey, u64>,
}

struct Inner {
    state: Mutex<PhaseState>,
    dispatch: Dispatch,
}

/// Host-owned phase port (v1 `ScreenCursorPhases`): a cheap cloneable handle. A guest can request a
/// host call but cannot publish cursor state.
///
/// Every operation changes the state and queues its event under one private lock, then delivers
/// queued events after releasing it. Callers never hold that lock, so a sink may call back into the
/// handle; events reach the sink one at a time in sequence order across threads (a nested event
/// waits for the current one), so no report overtakes an earlier one and a late report from an
/// earlier owner never re-shows a cursor the host has since hidden.
#[derive(Clone)]
pub struct ScreenCursorPhases {
    inner: Arc<Inner>,
}

/// The next event of a state: bumps its sequence. Callers finish every map update first.
fn next_event(
    state: &mut State,
    phase: AgentCursorPhase,
    hide_reason: Option<CursorHideReason>,
) -> CursorPhaseEvent {
    state.sequence += 1;
    state.last_phase = Some(phase.clone());
    let o = &state.owner;
    CursorPhaseEvent {
        thread_id: o.thread_id.clone(),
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
            point: state.point,
            label: None,
            needs_you: None,
        },
        hide_reason,
    }
}

impl PhaseState {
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
        if self
            .targets
            .get(&key)
            .is_some_and(|s| s.ref_generation < r.generation)
        {
            // A newer ref replaces the target's state below; its calls' tokens go with it.
            self.call_tokens.retain(|(k, _), _| *k != key);
        }
        let floor = self.published_floor.get(&key).copied();
        let state = self.targets.entry(key).or_insert_with(|| {
            let mut state = fresh(r, false);
            if let Some(floor) = floor {
                state.owner.generation = state.owner.generation.max(floor + 1);
            }
            state
        });
        if state.ref_generation > r.generation {
            return Some(state);
        }
        if state.ref_generation != r.generation {
            // GOAT 2: keep the published generation rising. Re-enabling (set_enabled) and A -> B -> A
            // can put the owner above the ref's own generation; a newer ref must not publish below
            // what surfaces already hold, or they would drop its show and a later hide
            // (CursorStateOrdering.ts:21-38). v1 rebuilt the state at the ref's generation.
            let floor = state.owner.generation + 1;
            *state = fresh(r, false);
            state.owner.generation = state.owner.generation.max(floor);
        }
        Some(state)
    }

    fn generation_of(&self, r: &ScreenTargetRef, call: Option<&CallKey>) -> u64 {
        match self.targets.get(&target_key(r)) {
            Some(state) if !state.ended && state.ref_generation == r.generation => call
                .and_then(|c| state.pending.get(c).copied())
                .unwrap_or(state.owner.generation),
            _ => r.generation,
        }
    }

    /// v1 `hostCallStarted` (`ScreenCursorPhases.ts:79-98`).
    fn started(&mut self, r: &ScreenTargetRef, call: CallKey) -> Option<CursorPhaseEvent> {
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
        state.pending.insert(call.clone(), generation);
        self.next_token += 1;
        self.call_tokens
            .insert((target_key(r), call), self.next_token);
        let turn_generation = active.map_or(0, |(_, g)| g).max(generation);
        self.turn_generations
            .insert(tkey, (r.id.clone(), turn_generation));
        let state = self.targets.get_mut(&target_key(r))?;
        Some(next_event(state, AgentCursorPhase::Thinking, None))
    }

    /// v1 `hostCallSettled` (`ScreenCursorPhases.ts:100-114`).
    fn settled(&mut self, r: &ScreenTargetRef, call: &CallKey) -> Option<CursorPhaseEvent> {
        let key = target_key(r);
        let state = self.targets.get_mut(&key)?;
        if state.ended || state.ref_generation != r.generation {
            return None;
        }
        let call_generation = state.pending.remove(call)?;
        self.call_tokens.remove(&(key, call.clone()));
        if call_generation != state.owner.generation
            || state.pending.values().any(|g| *g == state.owner.generation)
        {
            return None;
        }
        // v1 keeps "resting" as the shipped six-phase wire name.
        Some(next_event(state, AgentCursorPhase::Resting, None))
    }

    /// v1 `endCell` (`ScreenCursorPhases.ts:123-143`).
    fn end_cell(&mut self, r: &ScreenTargetRef, cell_id: &str) -> Option<CursorPhaseEvent> {
        let state = self.targets.get_mut(&target_key(r))?;
        if state.ended || state.ref_generation != r.generation {
            return None;
        }
        let prefix = format!("{cell_id}\u{0}");
        let is_cut =
            |call: &CallKey| matches!(call, CallKey::Text(text) if text.starts_with(&prefix));
        let current = state.owner.generation;
        let mut removed_current = false;
        state.pending.retain(|call, generation| {
            let cut = is_cut(call);
            if cut && *generation == current {
                removed_current = true;
            }
            !cut
        });
        let key = target_key(r);
        self.call_tokens
            .retain(|(k, call), _| *k != key || !is_cut(call));
        let state = self.targets.get_mut(&key)?;
        if !removed_current || state.pending.values().any(|g| *g == current) {
            return None;
        }
        Some(next_event(state, AgentCursorPhase::Resting, None))
    }

    /// v1 `ended` (`ScreenCursorPhases.ts:145-159`). The whole transition (mark ended, clear pending,
    /// remove the target, record the terminal generation) completes before the event is built.
    fn ended(&mut self, r: &ScreenTargetRef, reason: CursorHideReason) -> Option<CursorPhaseEvent> {
        let key = target_key(r);
        match self.targets.get(&key) {
            Some(state) if !state.ended && state.ref_generation == r.generation => {}
            _ => return None,
        }
        let mut state = self.targets.remove(&key)?;
        state.ended = true;
        state.pending.clear();
        self.call_tokens.retain(|(k, _), _| *k != key);
        self.published_floor
            .insert(key.clone(), state.owner.generation);
        self.terminal_generations.insert(key, r.generation);
        let phase = if reason == CursorHideReason::Takeover {
            AgentCursorPhase::Yielded
        } else {
            AgentCursorPhase::Hidden
        };
        Some(next_event(&mut state, phase, Some(reason)))
    }

    /// Whether an event reaches the surfaces: not while its run has the cursor turned off.
    fn delivers(&self, event: &CursorPhaseEvent) -> bool {
        !self
            .disabled_runs
            .contains(&event.snapshot.identity.run_id.0)
    }

    /// Turn a run's cursor on or off (v1 `set_agent_cursor_enabled`, ComputerUseCursorTools.ts:
    /// 101-130). Off: every live target of the run hides now with reason Disabled and later
    /// transitions are not delivered. On: each live target starts a new generation (surfaces keep a
    /// hidden cursor down for the rest of its generation, CursorStateOrdering.ts:21-33) with its
    /// in-flight calls carried over, and shows its current phase again. Returns the events to deliver.
    fn set_enabled(&mut self, run_id: &str, enabled: bool) -> Vec<CursorPhaseEvent> {
        let currently = !self.disabled_runs.contains(run_id);
        if currently == enabled {
            return Vec::new();
        }
        let mut events = Vec::new();
        if !enabled {
            for state in self.targets.values_mut() {
                if state.owner.run_id == run_id
                    && !state.ended
                    && visible(state.last_phase.as_ref())
                {
                    // Keep the phase to show again on enable; the hide only goes to the surfaces.
                    let shown = state.last_phase.clone();
                    events.push(next_event(
                        state,
                        AgentCursorPhase::Hidden,
                        Some(CursorHideReason::Disabled),
                    ));
                    state.last_phase = shown;
                }
            }
            self.disabled_runs.insert(run_id.to_owned());
            return events;
        }
        self.disabled_runs.remove(run_id);
        let mut bumped: Vec<(TurnKey, String, u64)> = Vec::new();
        for state in self.targets.values_mut() {
            if state.owner.run_id != run_id || state.ended {
                continue;
            }
            let old = state.owner.generation;
            state.owner.generation = old + 1;
            state.sequence = 0;
            for generation in state.pending.values_mut() {
                if *generation == old {
                    *generation = old + 1;
                }
            }
            bumped.push((
                (
                    state.owner.environment_id.clone(),
                    state.owner.run_id.clone(),
                    state.owner.turn_id.clone(),
                    ScreenTargetKind::App,
                ),
                state.owner.target_id.clone(),
                state.owner.generation,
            ));
            if let Some(phase) = state.last_phase.clone().filter(|p| visible(Some(p))) {
                events.push(next_event(state, phase, None));
            }
        }
        // Keep the turn's latest generation ahead of every target, so an A -> B switch after the
        // re-enable still bumps (ScreenCursorPhases.ts:82-91).
        for ((env, run, turn, _), target, generation) in bumped {
            for kind in [ScreenTargetKind::App, ScreenTargetKind::Tab] {
                if let Some(entry) =
                    self.turn_generations
                        .get_mut(&(env.clone(), run.clone(), turn.clone(), kind))
                    && entry.0 == target
                {
                    entry.1 = entry.1.max(generation);
                }
            }
        }
        events
    }

    /// v1 `HelperCursor.view`: enabled for the run, and visible when a live target shows a phase.
    fn view(&self, run_id: &str) -> CursorView {
        let enabled = !self.disabled_runs.contains(run_id);
        let shown = self.targets.values().any(|s| {
            s.owner.run_id == run_id
                && !s.ended
                && visible(s.last_phase.as_ref())
                && s.point.is_some()
        });
        CursorView {
            enabled,
            visible: enabled && shown,
        }
    }

    /// The agent acted at a point on a live target: `moving` (or `acting` for a press) at that point.
    /// Refused for an ended, stale or unknown target: the host only places a cursor it already shows.
    fn pointed(
        &mut self,
        r: &ScreenTargetRef,
        point: AgentCursorPoint,
        acting: bool,
    ) -> Option<CursorPhaseEvent> {
        let state = self.targets.get_mut(&target_key(r))?;
        if state.ended || state.ref_generation != r.generation {
            return None;
        }
        state.point = Some(point);
        let phase = if acting {
            AgentCursorPhase::Acting
        } else {
            AgentCursorPhase::Moving
        };
        Some(next_event(state, phase, None))
    }

    /// Forget a run that ended: first hide every live target it still shows (reason Ended; nothing
    /// for a run whose cursor is off, it is hidden already), then drop its cursor-off flag and state.
    /// Returns the hides to deliver.
    fn finish_run(&mut self, run_id: &str) -> Vec<CursorPhaseEvent> {
        let mut hides = Vec::new();
        if !self.disabled_runs.contains(run_id) {
            for state in self.targets.values_mut() {
                if state.owner.run_id == run_id
                    && !state.ended
                    && visible(state.last_phase.as_ref())
                {
                    state.ended = true;
                    state.pending.clear();
                    hides.push(next_event(
                        state,
                        AgentCursorPhase::Hidden,
                        Some(CursorHideReason::Ended),
                    ));
                }
            }
        }
        self.disabled_runs.remove(run_id);
        self.targets.retain(|(_, run, _, _), _| run != run_id);
        self.terminal_generations
            .retain(|(_, run, _, _), _| run != run_id);
        self.turn_generations
            .retain(|(_, run, _, _), _| run != run_id);
        self.call_tokens
            .retain(|((_, run, _, _), _), _| run != run_id);
        self.published_floor
            .retain(|(_, run, _, _), _| run != run_id);
        hides
    }

    /// v1 `finishTurn` (`ScreenCursorPhases.ts:161-168`).
    fn finish_turn(&mut self, run_id: &str, turn_id: &str) {
        let same = |run: &str, turn: &str| run == run_id && turn == turn_id;
        self.targets.retain(|(_, run, turn, _), _| !same(run, turn));
        self.terminal_generations
            .retain(|(_, run, turn, _), _| !same(run, turn));
        self.turn_generations
            .retain(|(_, run, turn, _), _| !same(run, turn));
        self.call_tokens
            .retain(|((_, run, turn, _), _), _| !same(run, turn));
        self.published_floor
            .retain(|(_, run, turn, _), _| !same(run, turn));
    }
}

impl ScreenCursorPhases {
    pub fn new(sink: impl Fn(CursorPhaseEvent) + Send + Sync + 'static) -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(PhaseState {
                    targets: HashMap::new(),
                    terminal_generations: HashMap::new(),
                    turn_generations: HashMap::new(),
                    call_tokens: HashMap::new(),
                    next_token: 0,
                    disabled_runs: std::collections::HashSet::new(),
                    published_floor: HashMap::new(),
                }),
                dispatch: Dispatch::new(Arc::new(sink)),
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, PhaseState> {
        // The sink never runs under this lock and every transition completes before its event is
        // built, so a poisoned lock still holds consistent state.
        self.inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// One transition: change the state and queue its event under the lock, deliver after it.
    /// Returns whether an event was queued.
    fn apply(&self, op: impl FnOnce(&mut PhaseState) -> Option<CursorPhaseEvent>) -> bool {
        let queued = {
            let mut state = self.state();
            match op(&mut state) {
                Some(event) => {
                    if state.delivers(&event) {
                        self.inner.dispatch.push(event);
                    }
                    true
                }
                None => false,
            }
        };
        self.inner.dispatch.drain();
        queued
    }

    /// The cursor generation captured for a call on this target ref, including after an A -> B -> A
    /// switch (v1 `generationOf`, `ScreenCursorPhases.ts:72-77`).
    pub fn generation_of(&self, r: &ScreenTargetRef, call: Option<&CallKey>) -> u64 {
        self.state().generation_of(r, call)
    }

    /// v1 `hostCallStarted`: show `thinking` for this call.
    pub fn host_call_started(&self, r: &ScreenTargetRef, call: CallKey) {
        self.apply(|s| s.started(r, call));
    }

    /// v1 `hostCallSettled`: `resting` once the current generation has no call in flight.
    pub fn host_call_settled(&self, r: &ScreenTargetRef, call: &CallKey) {
        self.apply(|s| s.settled(r, call));
    }

    /// v1 `endCell`: settles a finished or failed cell's in-flight calls to `resting` without
    /// hiding the target.
    pub fn end_cell(&self, r: &ScreenTargetRef, cell_id: &str) {
        self.apply(|s| s.end_cell(r, cell_id));
    }

    /// v1 `ended`: hide (`yielded` on takeover) and keep this generation down.
    pub fn ended(&self, r: &ScreenTargetRef, reason: CursorHideReason) {
        self.apply(|s| s.ended(r, reason));
    }

    /// Turn the agent cursor of a run on or off (`screen.cursor.setEnabled` in a `screen_run` cell;
    /// owner decision 2026-11-29: the cursor tools are cell API, not separate MCP tools). It starts
    /// on. Off hides it everywhere at once; on shows it again where it was.
    pub fn set_enabled(&self, run_id: &str, enabled: bool) {
        {
            let mut state = self.state();
            for event in state.set_enabled(run_id, enabled) {
                self.inner.dispatch.push(event);
            }
        }
        self.inner.dispatch.drain();
    }

    /// The agent acted at `point` (a fraction of the target) on a live target: delivered as `moving`,
    /// or `acting` for a press, with the point. The surfaces glide there (P3-S / P3-U call this).
    pub fn pointed(&self, r: &ScreenTargetRef, point: AgentCursorPoint, acting: bool) {
        self.apply(|s| s.pointed(r, point, acting));
    }

    /// The run ended: hide every cursor it still shows, then drop its cursor-off flag and state.
    pub fn finish_run(&self, run_id: &str) {
        {
            let mut state = self.state();
            for event in state.finish_run(run_id) {
                self.inner.dispatch.push(event);
            }
        }
        self.inner.dispatch.drain();
    }

    /// The agent cursor of a run (`screen.cursor.state()`): enabled, and visible on a surface now.
    pub fn view(&self, run_id: &str) -> CursorView {
        self.state().view(run_id)
    }

    /// v1 `finishTurn`: forget every target of a finished turn.
    pub fn finish_turn(&self, run_id: &str, turn_id: &str) {
        self.state().finish_turn(run_id, turn_id);
    }

    /// v1 `track` (`ScreenCursorPhases.ts:116-121`): start the call now and settle it when the
    /// returned guard drops, so a call that fails, panics or is cancelled (its future dropped) still
    /// settles, as v1's `Effect.ensuring` does. A call the host refused (ended generation, stale
    /// ref, or the same call already in flight) gets an inert guard, so dropping it never settles
    /// another guard's call.
    pub fn track(&self, r: &ScreenTargetRef, call: CallKey) -> HostCallGuard {
        let token = {
            let mut state = self.state();
            state.started(r, call.clone()).map(|event| {
                if state.delivers(&event) {
                    self.inner.dispatch.push(event);
                }
                state.call_tokens[&(target_key(r), call.clone())]
            })
        };
        // The guard exists before the start event is delivered.
        let guard = HostCallGuard {
            phases: self.clone(),
            target: r.clone(),
            call,
            token,
        };
        self.inner.dispatch.drain();
        guard
    }
}

/// Settles its host call on drop (see [`ScreenCursorPhases::track`]).
pub struct HostCallGuard {
    phases: ScreenCursorPhases,
    target: ScreenTargetRef,
    call: CallKey,
    /// The start this guard made; `None` when the host refused it (an inert guard).
    token: Option<u64>,
}

impl Drop for HostCallGuard {
    fn drop(&mut self) {
        let Some(token) = self.token else { return };
        let (target, call) = (&self.target, &self.call);
        self.phases.apply(|s| {
            let key = (target_key(target), call.clone());
            if s.call_tokens.get(&key) != Some(&token) {
                return None; // a later start reused this call key; it is not ours to settle
            }
            s.call_tokens.remove(&key);
            s.settled(target, call)
        });
    }
}

/// Hands queued events to the sink one at a time, in queue order, by whichever caller is not
/// already delivering. Each sink call is isolated: after a sink panic (with unwinding, the default
/// profile) delivery continues with the next event, so none is stranded behind a failed one and a
/// panic while already unwinding does not abort. The panicking event may be partly delivered: the
/// sink's effects before the panic stay.
struct Dispatch {
    sink: CursorSink,
    queue: Mutex<VecDeque<CursorPhaseEvent>>,
    draining: AtomicBool,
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
            loop {
                let next = self.queue().pop_front();
                let Some(event) = next else { break };
                let sink = &self.sink;
                if let Err(payload) =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sink(event)))
                {
                    tracing::warn!(
                        "agent cursor sink panicked; that event may not have been delivered"
                    );
                    // A payload whose destructor panics again is leaked rather than unwinding here.
                    if let Err(again) =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                            drop(payload)
                        }))
                    {
                        std::mem::forget(again);
                    }
                }
            }
            self.draining.store(false, Ordering::Release);
            // An event queued between the last pop and clearing the flag would otherwise wait.
            if self.queue().is_empty() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! v1 `apps/server/src/cua/ScreenCursorPhases.test.ts:5-67` (the first three tests, same
    //! scenarios and expectations), then GOAT 2 cases for the handle, guard and dispatch.
    use std::sync::OnceLock;

    use super::*;

    fn target(id: &str, generation: u64) -> ScreenTargetRef {
        ScreenTargetRef {
            thread_id: goat2_contracts::ThreadId::new("thread"),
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

    fn phase(e: &CursorPhaseEvent) -> String {
        e.snapshot.phase.as_str().to_owned()
    }

    fn seq(e: &CursorPhaseEvent) -> String {
        format!(
            "{}:{}",
            e.snapshot.phase.as_str(),
            e.snapshot.identity.sequence
        )
    }

    #[test]
    fn rearms_thinking_for_each_host_call_and_never_emits_resting_after_end() {
        let (p, events) = recorder(seq);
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
        let (p, events) = recorder(|e| {
            format!(
                "{}:{}",
                e.snapshot.identity.generation,
                e.snapshot.phase.as_str()
            )
        });
        p.host_call_started(&target("target", 1), 1.into());
        p.host_call_started(&target("target", 2), 2.into());
        p.host_call_settled(&target("target", 1), &1.into());
        assert_eq!(*events.lock().unwrap(), ["1:thinking", "2:thinking"]);
    }

    #[test]
    fn end_cell_settles_only_the_cut_cell_and_a_to_b_to_a_bumps_the_generation() {
        let (p, events) = recorder(|e| {
            let i = &e.snapshot.identity;
            format!(
                "{}:{}:{}",
                i.target_id,
                i.generation,
                e.snapshot.phase.as_str()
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
        let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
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
    fn a_stale_ref_and_a_second_pending_call_keep_thinking() {
        let (p, events) = recorder(|e| {
            format!(
                "{}:{}",
                e.snapshot.identity.generation,
                e.snapshot.phase.as_str()
            )
        });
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
    fn a_tracked_call_settles_even_when_it_fails() {
        let (p, events) = recorder(phase);
        let r = target("target", 1);
        fn click(p: &ScreenCursorPhases, r: &ScreenTargetRef) -> Result<(), &'static str> {
            let _call = p.track(r, 1.into());
            Err("click refused")
        }
        assert!(click(&p, &r).is_err());
        assert_eq!(*events.lock().unwrap(), ["thinking", "resting"]);
    }

    #[test]
    fn a_refused_duplicate_track_never_settles_the_original_call() {
        let (p, events) = recorder(phase);
        let r = target("target", 1);
        let original = p.track(&r, 1.into());
        drop(p.track(&r, 1.into()));
        assert_eq!(*events.lock().unwrap(), ["thinking"]);
        drop(original);
        assert_eq!(*events.lock().unwrap(), ["thinking", "resting"]);
    }

    /// A sink that calls back into the handle it listens to, given that handle after creation.
    fn reentrant(
        on_event: impl Fn(&ScreenCursorPhases, &CursorPhaseEvent) + Send + Sync + 'static,
    ) -> (ScreenCursorPhases, Arc<Mutex<Vec<String>>>) {
        let cell: Arc<OnceLock<ScreenCursorPhases>> = Arc::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (back, out) = (cell.clone(), seen.clone());
        let p = ScreenCursorPhases::new(move |e| {
            on_event(back.get().unwrap(), &e);
            out.lock().unwrap().push(seq(&e));
        });
        cell.set(p.clone()).ok();
        (p, seen)
    }

    #[test]
    fn a_sink_may_call_back_into_the_phases_it_listens_to() {
        let r = target("target", 1);
        let probe = r.clone();
        let (p, seen) = reentrant(move |p, _| {
            // Deadlocks if the sink ran under the state lock.
            assert_eq!(p.generation_of(&probe, None), 1);
        });
        p.host_call_started(&r, 1.into());
        p.host_call_settled(&r, &1.into());
        assert_eq!(*seen.lock().unwrap(), ["thinking:1", "resting:2"]);
    }

    #[test]
    fn an_event_raised_inside_the_sink_is_delivered_after_the_current_one() {
        let r = target("target", 1);
        let inner = r.clone();
        let (p, seen) = reentrant(move |p, e| {
            if e.snapshot.phase == AgentCursorPhase::Thinking {
                p.ended(&inner, CursorHideReason::Takeover);
            }
        });
        drop(p.track(&r, 1.into()));
        // The nested hide waits for the thinking event; the guard's settle is a no-op once ended.
        assert_eq!(*seen.lock().unwrap(), ["thinking:1", "yielded:2"]);
    }

    #[test]
    fn a_panicking_sink_loses_only_its_event_and_delivery_continues() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let out = seen.clone();
        let p = ScreenCursorPhases::new(move |e| {
            if e.snapshot.phase == AgentCursorPhase::Thinking {
                panic!("sink failed");
            }
            out.lock().unwrap().push(phase(&e));
        });
        let r = target("target", 1);
        drop(p.track(&r, 1.into())); // thinking panics inside the sink and is dropped
        p.ended(&r, CursorHideReason::Ended);
        assert_eq!(*seen.lock().unwrap(), ["resting", "hidden"]);
    }

    #[test]
    fn a_sink_that_panics_on_every_event_never_aborts_while_unwinding() {
        let p = ScreenCursorPhases::new(|_| panic!("sink failed"));
        let r = target("target", 1);
        let shared = p.clone();
        let target_ref = r.clone();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _call = shared.track(&target_ref, 1.into());
            panic!("the call itself fails");
        }));
        assert!(result.is_err());
        // The guard settled during unwinding even though its event's sink call panicked too.
        assert_eq!(p.generation_of(&r, Some(&1.into())), 1);
        assert!(
            p.state().settled(&r, &1.into()).is_none(),
            "already settled"
        );
    }

    #[test]
    fn events_from_many_threads_reach_the_sink_in_sequence_order() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let out = seen.clone();
        let p = ScreenCursorPhases::new(move |e| {
            // Widen the window between taking an event and recording it.
            std::thread::yield_now();
            out.lock().unwrap().push(e.snapshot.identity.sequence);
        });
        let r = target("target", 1);
        let threads: Vec<_> = (0..8u64)
            .map(|t| {
                let (p, r) = (p.clone(), r.clone());
                std::thread::spawn(move || {
                    for i in 0..50u64 {
                        let call = CallKey::Num(t * 1000 + i);
                        let _guard = p.track(&r, call);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let seen = seen.lock().unwrap();
        assert!(!seen.is_empty());
        assert!(
            seen.windows(2).all(|w| w[0] < w[1]),
            "out of order: {seen:?}"
        );
    }
    #[test]
    fn a_guard_never_settles_a_later_start_that_reuses_its_call_key() {
        let (p, events) = recorder(phase);
        let r = target("target", 1);
        let call: CallKey = "c1\u{0}1".into();
        let old = p.track(&r, call.clone());
        p.end_cell(&r, "c1"); // the cut cell's call settles without its guard
        let new = p.track(&r, call.clone()); // the same key starts again
        drop(old); // must not settle the new start
        assert_eq!(*events.lock().unwrap(), ["thinking", "resting", "thinking"]);
        drop(new);
        assert_eq!(
            *events.lock().unwrap(),
            ["thinking", "resting", "thinking", "resting"]
        );
    }
    #[test]
    fn every_path_that_removes_a_call_drops_its_token() {
        let (p, _events) = recorder(phase);
        let tokens = |p: &ScreenCursorPhases| p.state().call_tokens.len();
        let r = target("target", 1);
        let direct = p.track(&r, 1.into());
        p.host_call_settled(&r, &1.into()); // settled without its guard
        assert_eq!(tokens(&p), 0);
        drop(direct);
        let cell = p.track(&r, "c1\u{0}1".into());
        p.end_cell(&r, "c1");
        assert_eq!(tokens(&p), 0);
        drop(cell);
        let old = p.track(&r, 2.into());
        let newer = p.track(&target("target", 2), 3.into()); // a newer ref replaces the state
        assert_eq!(tokens(&p), 1);
        p.ended(&target("target", 2), CursorHideReason::Ended);
        assert_eq!(tokens(&p), 0);
        drop((old, newer));
    }
    #[test]
    fn turning_the_cursor_off_hides_it_now_and_on_shows_it_again_in_a_new_generation() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
        let r = target("target", 1);
        let call = p.track(&r, 1.into()); // thinking, still in flight
        p.pointed(&r, AgentCursorPoint { fx: 0.5, fy: 0.5 }, false); // drawable from here on
        assert_eq!(
            p.view("run"),
            CursorView {
                enabled: true,
                visible: true
            }
        );

        p.set_enabled("run", false);
        p.set_enabled("run", false); // already off: nothing more
        {
            let events = events.lock().unwrap();
            let last = events.last().unwrap();
            assert_eq!(events.len(), 3);
            assert_eq!(last.snapshot.phase, AgentCursorPhase::Hidden);
            assert_eq!(last.hide_reason, Some(CursorHideReason::Disabled));
            assert_eq!(last.snapshot.identity.generation, 1);
        }
        assert_eq!(
            p.view("run"),
            CursorView {
                enabled: false,
                visible: false
            }
        );
        // Transitions while off are not delivered.
        p.host_call_started(&r, 2.into());
        assert_eq!(events.lock().unwrap().len(), 3);

        p.set_enabled("run", true);
        {
            let events = events.lock().unwrap();
            let shown = events.last().unwrap();
            assert_eq!(shown.snapshot.phase, AgentCursorPhase::Thinking);
            assert_eq!(
                (
                    shown.snapshot.identity.generation,
                    shown.snapshot.identity.sequence
                ),
                (2, 1)
            );
        }
        assert_eq!(
            p.view("run"),
            CursorView {
                enabled: true,
                visible: true
            }
        );
        // Calls started before the re-enable still settle, in the new generation.
        p.host_call_settled(&r, &2.into());
        drop(call);
        let events = events.lock().unwrap();
        let last = events.last().unwrap();
        assert_eq!(last.snapshot.phase, AgentCursorPhase::Resting);
        assert_eq!(last.snapshot.identity.generation, 2);
    }

    #[test]
    fn turning_the_cursor_off_touches_only_that_run() {
        let (p, events) = recorder(|e| {
            format!(
                "{}:{}",
                e.snapshot.identity.run_id.0,
                e.snapshot.phase.as_str()
            )
        });
        let mine = target("a", 1);
        let other = ScreenTargetRef {
            run_id: "other".into(),
            ..target("b", 1)
        };
        p.host_call_started(&mine, 1.into());
        p.host_call_started(&other, 1.into());
        p.set_enabled("run", false);
        p.host_call_settled(&other, &1.into());
        assert_eq!(
            *events.lock().unwrap(),
            [
                "run:thinking",
                "other:thinking",
                "run:hidden",
                "other:resting"
            ]
        );
        assert!(p.view("other").enabled);
    }
    /// The surfaces' acceptance rule (packages/agent-cursor ordering.ts = v1 CursorStateOrdering.ts:16-39).
    fn surface_accepts(previous: Option<&AgentCursorSnapshot>, next: &AgentCursorSnapshot) -> bool {
        let gone = |s: &AgentCursorSnapshot| {
            matches!(
                s.phase,
                AgentCursorPhase::Hidden | AgentCursorPhase::Yielded
            )
        };
        let Some(previous) = previous else {
            return true;
        };
        let (a, b) = (&previous.identity, &next.identity);
        let same = a.environment_id == b.environment_id
            && a.run_id == b.run_id
            && a.turn_id == b.turn_id
            && a.target_id == b.target_id
            && a.generation == b.generation;
        if same {
            b.sequence > a.sequence && (!gone(previous) || gone(next))
        } else {
            gone(previous) || b.generation > a.generation
        }
    }

    #[test]
    fn after_toggles_a_newer_ref_still_publishes_above_what_surfaces_hold_and_off_still_hides() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
        let first = target("target", 1);
        p.host_call_started(&first, 1.into());
        for _ in 0..2 {
            p.set_enabled("run", false);
            p.set_enabled("run", true); // shows again at generation 2, then 3
        }
        p.host_call_started(&target("target", 2), 2.into()); // a newer ref for the same target
        p.set_enabled("run", false);
        // Replay everything through the surface rule: every event is accepted and the cursor ends hidden.
        let mut held: Option<AgentCursorSnapshot> = None;
        for event in events.lock().unwrap().iter() {
            assert!(
                surface_accepts(held.as_ref(), &event.snapshot),
                "surface dropped {:?}",
                event.snapshot
            );
            held = Some(event.snapshot.clone());
        }
        let last = held.unwrap();
        assert_eq!(last.phase, AgentCursorPhase::Hidden);
        assert!(
            last.identity.generation > 3,
            "generation {}",
            last.identity.generation
        );
    }
    /// Replays every delivered event through the surface rule; returns the snapshot left on screen.
    fn replay(events: &[CursorPhaseEvent]) -> AgentCursorSnapshot {
        let mut held: Option<AgentCursorSnapshot> = None;
        for event in events {
            assert!(
                surface_accepts(held.as_ref(), &event.snapshot),
                "surface dropped {:?}",
                event.snapshot
            );
            held = Some(event.snapshot.clone());
        }
        held.expect("some event")
    }

    #[test]
    fn a_target_ended_while_off_and_reopened_shows_again_above_the_generation_surfaces_hold() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
        p.host_call_started(&target("target", 1), 1.into());
        for _ in 0..2 {
            p.set_enabled("run", false);
            p.set_enabled("run", true); // generation 3 on screen
        }
        p.set_enabled("run", false); // hide at generation 3
        p.ended(&target("target", 1), CursorHideReason::Ended); // removed while off: nothing delivered
        p.host_call_started(&target("target", 2), 2.into()); // reopened while off
        p.set_enabled("run", true);
        let shown = replay(&events.lock().unwrap());
        assert_eq!(shown.phase, AgentCursorPhase::Thinking);
        assert!(
            shown.identity.generation > 3,
            "generation {}",
            shown.identity.generation
        );
        p.set_enabled("run", false);
        assert_eq!(
            replay(&events.lock().unwrap()).phase,
            AgentCursorPhase::Hidden
        );
    }

    #[test]
    fn a_target_ended_and_reopened_while_on_never_goes_below_the_published_generation() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
        p.host_call_started(&target("target", 1), 1.into());
        p.set_enabled("run", false);
        p.set_enabled("run", true); // generation 2 on screen
        p.ended(&target("target", 1), CursorHideReason::Ended); // hidden at generation 2
        p.host_call_started(&target("target", 2), 2.into()); // a ref generation equal to the published one
        let shown = replay(&events.lock().unwrap());
        assert_eq!(shown.phase, AgentCursorPhase::Thinking);
        assert!(
            shown.identity.generation > 2,
            "generation {}",
            shown.identity.generation
        );
    }
    #[test]
    fn turning_the_cursor_back_on_shows_it_where_it_was() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
        let r = target("target", 1);
        let point = AgentCursorPoint { fx: 0.25, fy: 0.75 };
        let _call = p.track(&r, 1.into());
        p.pointed(&r, point, false);
        p.set_enabled("run", false);
        p.set_enabled("run", true);
        let shown = replay(&events.lock().unwrap());
        assert_eq!(shown.phase, AgentCursorPhase::Moving);
        // The surfaces dropped the cursor on the hide; the show must carry the point to draw it again.
        assert_eq!(shown.point, Some(point));
        assert_eq!(
            p.view("run"),
            CursorView {
                enabled: true,
                visible: true
            }
        );
    }

    #[test]
    fn a_point_on_an_ended_or_unknown_target_is_refused_and_finish_run_forgets_the_off_flag() {
        let (p, events) = recorder(phase);
        let r = target("target", 1);
        p.pointed(&r, AgentCursorPoint { fx: 0.5, fy: 0.5 }, true); // nothing shown there yet
        p.host_call_started(&r, 1.into());
        p.pointed(&r, AgentCursorPoint { fx: 0.5, fy: 0.5 }, true);
        p.ended(&r, CursorHideReason::Ended);
        p.pointed(&r, AgentCursorPoint { fx: 0.1, fy: 0.1 }, false);
        assert_eq!(*events.lock().unwrap(), ["thinking", "acting", "hidden"]);
        p.set_enabled("run", false);
        p.finish_run("run");
        assert!(
            p.view("run").enabled,
            "a new run with the same id starts with the cursor on"
        );
    }
    #[test]
    fn the_cursor_counts_as_visible_only_once_it_has_a_point() {
        let (p, _events) = recorder(phase);
        let r = target("target", 1);
        p.host_call_started(&r, 1.into()); // thinking, nowhere to draw it yet
        assert_eq!(
            p.view("run"),
            CursorView {
                enabled: true,
                visible: false
            }
        );
        p.pointed(&r, AgentCursorPoint { fx: 0.5, fy: 0.5 }, false);
        assert_eq!(
            p.view("run"),
            CursorView {
                enabled: true,
                visible: true
            }
        );
    }

    #[test]
    fn finishing_a_run_hides_what_it_still_shows_and_a_late_guard_stays_quiet() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
        let r = target("target", 1);
        let call = p.track(&r, 1.into());
        p.pointed(&r, AgentCursorPoint { fx: 0.5, fy: 0.5 }, false);
        p.finish_run("run");
        let left = replay(&events.lock().unwrap());
        assert_eq!(left.phase, AgentCursorPhase::Hidden);
        let count = events.lock().unwrap().len();
        drop(call); // the call ends after the run: nothing more is drawn
        assert_eq!(events.lock().unwrap().len(), count);
        assert_eq!(
            p.view("run"),
            CursorView {
                enabled: true,
                visible: false
            }
        );
    }
}
