//! Host-owned cursor phases per screen target.
//!
//! Ported from GOAT v1 `apps/server/src/cua/ScreenCursorPhases.ts:1-169` @ 916b5ccc1b2 with the same
//! rules: a host call shows `thinking`, the last settled call of the current generation shows
//! `resting`, an ended target hides (`yielded` on takeover) and stays down for that generation, and
//! switching targets inside one turn (A -> B -> A) bumps the generation so a surface drops reports
//! from the earlier owner. `ScreenTargetRef` is v1 `packages/contracts/src/screenCode.ts:157-165`;
//! it stays host-internal (the wire carries only the snapshot).

use std::collections::HashMap;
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

/// Host-owned phase port (v1 `ScreenCursorPhases`). A guest can request a host call but cannot
/// publish cursor state.
pub struct ScreenCursorPhases {
    targets: HashMap<TargetKey, State>,
    terminal_generations: HashMap<TargetKey, u64>,
    turn_generations: HashMap<TurnKey, (String, u64)>,
    publish: Box<dyn FnMut(CursorPhaseEvent) + Send>,
}

impl ScreenCursorPhases {
    pub fn new(publish: impl FnMut(CursorPhaseEvent) + Send + 'static) -> Self {
        Self {
            targets: HashMap::new(),
            terminal_generations: HashMap::new(),
            turn_generations: HashMap::new(),
            publish: Box::new(publish),
        }
    }

    fn emit(
        publish: &mut (dyn FnMut(CursorPhaseEvent) + Send),
        state: &mut State,
        phase: AgentCursorPhase,
        hide_reason: Option<CursorHideReason>,
    ) {
        state.sequence += 1;
        let o = &state.owner;
        publish(CursorPhaseEvent {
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
        });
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
        let tkey = turn_key(r);
        let active = self.turn_generations.get(&tkey).cloned();
        let Some(state) = self.state(r) else { return };
        if state.ended || state.ref_generation != r.generation || state.pending.contains_key(&call)
        {
            return;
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
        // Re-borrow: `state` borrows self.targets; publish is a separate field.
        let key = target_key(r);
        self.turn_generations
            .insert(tkey, (r.id.clone(), turn_generation));
        let state = self.targets.get_mut(&key).expect("state was just stored");
        Self::emit(
            self.publish.as_mut(),
            state,
            AgentCursorPhase::Thinking,
            None,
        );
    }

    /// v1 `hostCallSettled`: `resting` once the current generation has no call in flight.
    pub fn host_call_settled(&mut self, r: &ScreenTargetRef, call: &CallKey) {
        let Some(state) = self.targets.get_mut(&target_key(r)) else {
            return;
        };
        if state.ended || state.ref_generation != r.generation {
            return;
        }
        let Some(call_generation) = state.pending.remove(call) else {
            return;
        };
        if call_generation != state.owner.generation {
            return;
        }
        if state.pending.values().any(|g| *g == state.owner.generation) {
            return;
        }
        // v1 keeps "resting" as the shipped six-phase wire name.
        Self::emit(
            self.publish.as_mut(),
            state,
            AgentCursorPhase::Resting,
            None,
        );
    }

    /// v1 `endCell`: settles a finished or failed cell's in-flight calls to `resting` without
    /// hiding the target.
    pub fn end_cell(&mut self, r: &ScreenTargetRef, cell_id: &str) {
        let Some(state) = self.targets.get_mut(&target_key(r)) else {
            return;
        };
        if state.ended || state.ref_generation != r.generation {
            return;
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
            return;
        }
        Self::emit(
            self.publish.as_mut(),
            state,
            AgentCursorPhase::Resting,
            None,
        );
    }

    /// v1 `ended`: hide (`yielded` on takeover) and keep this generation down.
    pub fn ended(&mut self, r: &ScreenTargetRef, reason: CursorHideReason) {
        let key = target_key(r);
        let Some(state) = self.targets.get_mut(&key) else {
            return;
        };
        if state.ended || state.ref_generation != r.generation {
            return;
        }
        state.ended = true;
        state.pending.clear();
        let phase = if reason == CursorHideReason::Takeover {
            AgentCursorPhase::Yielded
        } else {
            AgentCursorPhase::Hidden
        };
        Self::emit(self.publish.as_mut(), state, phase, Some(reason));
        self.targets.remove(&key);
        self.terminal_generations.insert(key, r.generation);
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

    /// v1 `track` (`ScreenCursorPhases.ts:116-121`): start the call now and settle it when the
    /// returned guard drops, so a call that fails, panics or is cancelled (its future dropped) still
    /// settles, as v1's `Effect.ensuring` does.
    pub fn track(phases: &Arc<Mutex<Self>>, r: &ScreenTargetRef, call: CallKey) -> HostCallGuard {
        lock(phases).host_call_started(r, call.clone());
        HostCallGuard {
            phases: phases.clone(),
            target: r.clone(),
            call,
        }
    }
}

fn lock(phases: &Mutex<ScreenCursorPhases>) -> std::sync::MutexGuard<'_, ScreenCursorPhases> {
    // A panic inside a publish sink must not stop later cursor updates: every method finishes its
    // map updates before it publishes, so the state stays consistent.
    phases
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Settles its host call on drop (see [`ScreenCursorPhases::track`]).
pub struct HostCallGuard {
    phases: Arc<Mutex<ScreenCursorPhases>>,
    target: ScreenTargetRef,
    call: CallKey,
}

impl Drop for HostCallGuard {
    fn drop(&mut self) {
        lock(&self.phases).host_call_settled(&self.target, &self.call);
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
}
