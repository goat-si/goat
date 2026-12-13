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
    AgentCursorAction, AgentCursorBounds, AgentCursorOwner, AgentCursorPhase, AgentCursorPoint,
    AgentCursorSnapshot, AgentCursorTrail, RunId,
};

/// Optional live-mirroring metadata attached to a cursor pointer update.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CursorPointMeta {
    pub action: Option<AgentCursorAction>,
    pub target_bounds: Option<AgentCursorBounds>,
    pub swipe_trail: Option<AgentCursorTrail>,
}

/// v1 `ScreenTargetRef.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScreenTargetKind {
    App,
    Tab,
    Phone,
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
}

/// What the host publishes: the wire snapshot, plus why it hides (v1 `AgentCursorEvent` show/hide).
#[derive(Debug, Clone, PartialEq)]
pub struct CursorPhaseEvent {
    /// The thread whose surfaces draw it (from the target ref).
    pub thread_id: goat2_contracts::ThreadId,
    pub snapshot: AgentCursorSnapshot,
    pub hide_reason: Option<CursorHideReason>,
    /// Whether the native on-screen overlay draws this run's cursor (`screen.cursor.setEnabled`;
    /// v1 `set_agent_cursor_enabled` toggled only the helper overlay). Panels, mirrors and the phone
    /// draw every event regardless (owner parity decision 2026-11-29).
    pub overlay_enabled: bool,
    /// A toggle of the overlay only, carrying the current snapshot (no new sequence): for the native
    /// overlay, never sent to the WebSocket surfaces.
    pub overlay_only: bool,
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
    /// The phase of the last event built for this target (for the overlay toggle and the cursor
    /// state).
    last_phase: Option<AgentCursorPhase>,
    /// Where the cursor stands on this target (PRD part3/cursor.md 3-5: the host owns the point).
    /// Every event carries it, so a surface that dropped the cursor (a hide) draws it again where it
    /// was on the next show.
    point: Option<AgentCursorPoint>,
    /// Active semantic verb (`Looking`, `Clicking`, `Typing`, `Scrolling`, `Swiping`, `Navigating`)
    /// cleared when the cursor settles to `Resting` or hides.
    action: Option<AgentCursorAction>,
    /// Normalized target element bounding box highlighted while acting; cleared on `Resting`/hide.
    target_bounds: Option<AgentCursorBounds>,
    /// Normalized drag/swipe vector; cleared on `Resting`/hide.
    swipe_trail: Option<AgentCursorTrail>,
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
        action: None,
        target_bounds: None,
        swipe_trail: None,
    }
}

fn clear_live_meta(state: &mut State) {
    state.action = None;
    state.target_bounds = None;
    state.swipe_trail = None;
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
    /// Runs whose agent turned the cursor off: only the native overlay stops drawing them (events
    /// carry overlay_enabled = false); every other surface still gets every event (owner parity).
    disabled_runs: std::collections::HashSet<String>,
    /// The highest generation published for a target whose state was removed (ended). A later
    /// state for the same target starts above it, so surfaces never see a generation they already
    /// passed (GOAT 2; A -> B -> A lifts the generation above the ref's own).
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
            action: state.action.clone(),
            target_bounds: state.target_bounds,
            swipe_trail: state.swipe_trail,
        },
        hide_reason,
        overlay_enabled: true,
        overlay_only: false,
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
            // GOAT 2: keep the published generation rising. A -> B -> A can put the owner above the
            // ref's own generation; a newer ref must not publish below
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

    /// v1 `hostCallStarted` (`ScreenCursorPhases.ts:79-98`), optionally attaching a live-mirroring
    /// action verb (`Looking`, `Navigating`, `Typing`, ...) without inventing a fake point.
    fn started(
        &mut self,
        r: &ScreenTargetRef,
        call: CallKey,
        action: Option<AgentCursorAction>,
    ) -> Option<CursorPhaseEvent> {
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
        state.action = action;
        state.target_bounds = None;
        state.swipe_trail = None;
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
        clear_live_meta(state);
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
        clear_live_meta(state);
        Some(next_event(state, AgentCursorPhase::Resting, None))
    }

    /// v1 `ended` (`ScreenCursorPhases.ts:145-159`). The whole transition (mark ended, clear pending,
    /// remove the target, record the terminal generation) completes before the event is built.
    fn ended(&mut self, r: &ScreenTargetRef, reason: CursorHideReason) -> Option<CursorPhaseEvent> {
        self.hide_target(r, reason, true)
    }

    /// Temporary hide/yield (e.g. human-input pause or browser tab takeover) that raises the
    /// published generation floor without marking `r.generation` terminal, so resuming in the same
    /// turn can re-show the cursor with a strictly higher published generation.
    fn paused(
        &mut self,
        r: &ScreenTargetRef,
        reason: CursorHideReason,
    ) -> Option<CursorPhaseEvent> {
        self.hide_target(r, reason, false)
    }

    fn hide_target(
        &mut self,
        r: &ScreenTargetRef,
        reason: CursorHideReason,
        terminal: bool,
    ) -> Option<CursorPhaseEvent> {
        let key = target_key(r);
        match self.targets.get(&key) {
            Some(state) if !state.ended && state.ref_generation == r.generation => {}
            _ => return None,
        }
        let mut state = self.targets.remove(&key)?;
        state.ended = true;
        state.pending.clear();
        clear_live_meta(&mut state);
        self.call_tokens.retain(|(k, _), _| *k != key);
        self.published_floor
            .insert(key.clone(), state.owner.generation);
        if terminal {
            self.terminal_generations.insert(key, r.generation);
        }
        let phase = if reason == CursorHideReason::Takeover {
            AgentCursorPhase::Yielded
        } else {
            AgentCursorPhase::Hidden
        };
        Some(next_event(&mut state, phase, Some(reason)))
    }

    /// Mark whether the native overlay draws this event's run (every surface gets every event).
    fn stamp(&self, mut event: CursorPhaseEvent) -> CursorPhaseEvent {
        event.overlay_enabled = !self
            .disabled_runs
            .contains(&event.snapshot.identity.run_id.0);
        event
    }

    /// Turn the run's native on-screen overlay cursor on or off (v1 `set_agent_cursor_enabled`,
    /// ComputerUseCursorTools.ts:27-30,101-130: "GOAT's own live view keeps showing where you act
    /// either way"). Only the overlay flag changes: phases, sequences and generations go on, and
    /// panels, mirrors and the phone keep drawing every event (owner parity decision 2026-11-29).
    /// Returns overlay-only events carrying each live target's current snapshot.
    fn set_enabled(&mut self, run_id: &str, enabled: bool) -> Vec<CursorPhaseEvent> {
        let currently = !self.disabled_runs.contains(run_id);
        if currently == enabled {
            return Vec::new();
        }
        if enabled {
            self.disabled_runs.remove(run_id);
        } else {
            self.disabled_runs.insert(run_id.to_owned());
        }
        // Tell the native overlay at once, with each live target's current snapshot (no new
        // sequence, nothing for the surfaces): it hides or draws again where the cursor is.
        // Carry the effective shared native overlay state (`enabled && disabled_runs.is_empty()`)
        // so another active run's disable is never overridden by an overlay-only listener.
        let effective_overlay_enabled = enabled && self.disabled_runs.is_empty();
        self.targets
            .values()
            .filter(|s| s.owner.run_id == run_id && !s.ended)
            .filter_map(|state| {
                let phase = state.last_phase.clone()?;
                let o = &state.owner;
                Some(CursorPhaseEvent {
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
                        action: state.action.clone(),
                        target_bounds: state.target_bounds,
                        swipe_trail: state.swipe_trail,
                    },
                    hide_reason: None,
                    overlay_enabled: effective_overlay_enabled,
                    overlay_only: true,
                })
            })
            .collect()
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
        meta: CursorPointMeta,
    ) -> Option<CursorPhaseEvent> {
        let state = self.targets.get_mut(&target_key(r))?;
        if state.ended || state.ref_generation != r.generation {
            return None;
        }
        state.point = Some(point);
        state.action = meta.action;
        state.target_bounds = meta.target_bounds;
        state.swipe_trail = meta.swipe_trail;
        let phase = if acting {
            AgentCursorPhase::Acting
        } else {
            AgentCursorPhase::Moving
        };
        Some(next_event(state, phase, None))
    }

    /// Forget a run that ended: first hide every live target it still shows (reason Ended, also when
    /// its overlay is off: the other surfaces still show it), then drop its cursor-off flag and state.
    /// Returns the hides to deliver.
    fn finish_run(&mut self, run_id: &str) -> Vec<CursorPhaseEvent> {
        let mut hides = Vec::new();
        for state in self.targets.values_mut() {
            if state.owner.run_id == run_id && !state.ended && visible(state.last_phase.as_ref()) {
                state.ended = true;
                state.pending.clear();
                clear_live_meta(state);
                hides.push(next_event(
                    state,
                    AgentCursorPhase::Hidden,
                    Some(CursorHideReason::Ended),
                ));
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
                    let event = state.stamp(event);
                    self.inner.dispatch.push(event);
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
        self.apply(|s| s.started(r, call, None));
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

    /// Temporary hide (`yielded` on takeover, `hidden` on human input pause) that keeps the
    /// generation resumable within the same turn with a strictly rising published generation.
    pub fn paused(&self, r: &ScreenTargetRef, reason: CursorHideReason) {
        self.apply(|s| s.paused(r, reason));
    }

    /// Turn the run's native overlay cursor on or off (`screen.cursor.setEnabled` in a `screen_run`
    /// cell; owner decisions 2026-11-29: cell API, not MCP tools, and like v1 it toggles only the
    /// on-screen overlay — panels, mirrors and the phone keep showing where the agent acts).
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
        self.pointed_with_meta(r, point, acting, CursorPointMeta::default());
    }

    /// Like [`Self::pointed`], attaching optional live-mirroring action, target bounds, and swipe trail.
    pub fn pointed_with_meta(
        &self,
        r: &ScreenTargetRef,
        point: AgentCursorPoint,
        acting: bool,
        meta: CursorPointMeta,
    ) {
        self.apply(|s| s.pointed(r, point, acting, meta));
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

    /// True when no active run has disabled the native cursor overlay.
    pub fn native_overlay_enabled(&self) -> bool {
        self.state().disabled_runs.is_empty()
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
        self.track_with_action(r, call, None)
    }

    /// Like [`Self::track`], carrying a live-mirroring action verb (`Looking`, `Navigating`,
    /// `Typing`, ...) on the initial `Thinking` snapshot without inventing a fake cursor point.
    pub fn track_with_action(
        &self,
        r: &ScreenTargetRef,
        call: CallKey,
        action: Option<AgentCursorAction>,
    ) -> HostCallGuard {
        let token = {
            let mut state = self.state();
            state.started(r, call.clone(), action).map(|event| {
                let event = state.stamp(event);
                self.inner.dispatch.push(event);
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
mod tests;
