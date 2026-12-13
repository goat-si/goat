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
#[test]
fn turning_the_overlay_off_changes_only_the_overlay_flag_and_surfaces_keep_every_phase() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
    let r = target("target", 1);
    let other = ScreenTargetRef {
        run_id: "other".into(),
        ..target("b", 1)
    };
    let call = p.track(&r, 1.into());
    p.pointed(&r, AgentCursorPoint { fx: 0.25, fy: 0.5 }, false);
    p.host_call_started(&other, 1.into());
    let before = events.lock().unwrap().len();

    p.set_enabled("run", false);
    p.set_enabled("run", false); // already off: nothing more
    {
        let events = events.lock().unwrap();
        assert_eq!(events.len(), before + 1);
        let toggle = events.last().unwrap();
        assert!(toggle.overlay_only && !toggle.overlay_enabled);
        assert_eq!(toggle.snapshot.phase, AgentCursorPhase::Moving);
        assert_eq!(
            toggle.snapshot.identity.sequence, 2,
            "no new sequence for a toggle"
        );
    }
    assert_eq!(
        p.view("run"),
        CursorView {
            enabled: false,
            visible: false
        }
    );

    // Phases go on for the surfaces while the overlay is off; another run is untouched.
    p.pointed(&r, AgentCursorPoint { fx: 0.75, fy: 0.5 }, false);
    p.host_call_settled(&other, &1.into());
    {
        let events = events.lock().unwrap();
        let moved = &events[events.len() - 2];
        assert!(!moved.overlay_only && !moved.overlay_enabled);
        assert_eq!(
            moved.snapshot.point,
            Some(AgentCursorPoint { fx: 0.75, fy: 0.5 })
        );
        let others = events.last().unwrap();
        assert!(others.overlay_enabled && others.snapshot.identity.run_id.0 == "other");
    }

    p.set_enabled("run", true);
    assert_eq!(
        p.view("run"),
        CursorView {
            enabled: true,
            visible: true
        }
    );
    drop(call);
    let events = events.lock().unwrap();
    let toggles: Vec<_> = events
        .iter()
        .filter(|e| e.overlay_only)
        .map(|e| e.overlay_enabled)
        .collect();
    assert_eq!(toggles, [false, true]);
    // The surfaces' view: every non-toggle event of this run is accepted, ending on resting.
    let surface: Vec<_> = events
        .iter()
        .filter(|e| !e.overlay_only && e.snapshot.identity.run_id.0 == "run")
        .cloned()
        .collect();
    let held = replay(&surface);
    assert_eq!(held.phase, AgentCursorPhase::Resting);
    assert_eq!(held.point, Some(AgentCursorPoint { fx: 0.75, fy: 0.5 }));
}

#[test]
fn finishing_a_run_hides_its_cursor_on_the_surfaces_even_with_the_overlay_off() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
    let r = target("target", 1);
    let _call = p.track(&r, 1.into());
    p.pointed(&r, AgentCursorPoint { fx: 0.5, fy: 0.5 }, false);
    p.set_enabled("run", false);
    p.finish_run("run");
    let events = events.lock().unwrap();
    let surface: Vec<_> = events.iter().filter(|e| !e.overlay_only).cloned().collect();
    assert_eq!(replay(&surface).phase, AgentCursorPhase::Hidden);
}

/// Lifts target a's published generation above its ref generation with v1's A -> B -> A bump.
fn a_to_b_to_a(p: &ScreenCursorPhases) {
    p.host_call_started(&target("a", 1), 1.into());
    p.host_call_started(&target("b", 2), 2.into());
    p.host_call_started(&target("a", 1), 3.into()); // a now publishes generation 3
}

#[test]
fn after_a_to_b_to_a_a_newer_ref_still_publishes_above_what_surfaces_hold() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
    a_to_b_to_a(&p);
    p.host_call_started(&target("a", 2), 4.into()); // a newer ref for a
    p.ended(&target("a", 2), CursorHideReason::Ended);
    let a: Vec<_> = events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.snapshot.identity.target_id == "a")
        .cloned()
        .collect();
    let last = replay(&a);
    assert_eq!(last.phase, AgentCursorPhase::Hidden);
    assert!(
        last.identity.generation > 3,
        "generation {}",
        last.identity.generation
    );
}

#[test]
fn a_target_ended_and_reopened_never_goes_below_the_published_generation() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
    a_to_b_to_a(&p);
    p.ended(&target("a", 1), CursorHideReason::Ended); // hidden at generation 3
    p.host_call_started(&target("a", 2), 5.into()); // reopened with a ref generation 2
    let a: Vec<_> = events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.snapshot.identity.target_id == "a")
        .cloned()
        .collect();
    let shown = replay(&a);
    assert_eq!(shown.phase, AgentCursorPhase::Thinking);
    assert!(
        shown.identity.generation > 3,
        "generation {}",
        shown.identity.generation
    );
}

#[test]
fn paused_hides_or_yields_and_allows_same_generation_resume_at_higher_published_generation() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
    let t = target("win-1", 1);

    {
        let _g = p.track(&t, 1.into());
        p.pointed(&t, AgentCursorPoint { fx: 0.4, fy: 0.5 }, true);
    }
    p.paused(&t, CursorHideReason::HumanInput);

    // Same generation resumes cleanly at a strictly higher published generation.
    {
        let _g = p.track(&t, 2.into());
        p.pointed(&t, AgentCursorPoint { fx: 0.6, fy: 0.2 }, true);
    }
    p.paused(&t, CursorHideReason::Takeover);
    p.host_call_started(&t, 3.into());

    let log = events.lock().unwrap();
    let hidden = log
        .iter()
        .find(|e| e.snapshot.phase == AgentCursorPhase::Hidden)
        .expect("human-input pause emits hidden");
    let yielded = log
        .iter()
        .find(|e| e.snapshot.phase == AgentCursorPhase::Yielded)
        .expect("takeover pause emits yielded");
    let final_state = replay(&log);
    assert_eq!(final_state.phase, AgentCursorPhase::Thinking);
    assert!(yielded.snapshot.identity.generation > hidden.snapshot.identity.generation);
    assert!(final_state.identity.generation > yielded.snapshot.identity.generation);
}

#[test]
fn multi_run_overlay_disable_holds_until_disabling_run_finishes() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
    let run_a = ScreenTargetRef {
        run_id: "run-a".into(),
        ..target("win-a", 1)
    };
    let run_b = ScreenTargetRef {
        run_id: "run-b".into(),
        ..target("win-b", 1)
    };
    let _ga = p.track(&run_a, 1.into());
    let _gb = p.track(&run_b, 2.into());
    p.pointed(&run_a, AgentCursorPoint { fx: 0.2, fy: 0.2 }, false);
    p.pointed(&run_b, AgentCursorPoint { fx: 0.8, fy: 0.8 }, false);

    assert!(p.native_overlay_enabled());
    p.set_enabled("run-a", false);
    assert!(!p.native_overlay_enabled());

    // Run B toggling off then on while Run A still suppresses the overlay must never emit
    // an overlay_only event claiming overlay_enabled=true.
    p.set_enabled("run-b", false);
    p.set_enabled("run-b", true);
    assert!(!p.native_overlay_enabled());
    let overlay_only_events: Vec<bool> = events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.overlay_only)
        .map(|e| e.overlay_enabled)
        .collect();
    assert!(
        overlay_only_events.iter().all(|enabled| !*enabled),
        "no overlay_only event may advertise overlay_enabled=true while run-a is disabled: {overlay_only_events:?}"
    );

    // Once Run A finishes, native_overlay_enabled restores to true cleanly.
    p.finish_run("run-a");
    assert!(p.native_overlay_enabled());
}

#[test]
fn track_with_action_and_pointed_with_meta_preserve_and_clear_on_settle() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let p = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
    let t = target("tab-meta", 1);

    {
        let _guard = p.track_with_action(&t, 1.into(), Some(AgentCursorAction::Looking));
        // Positionless Looking must not invent a point (view().visible stays false).
        assert!(!p.view(&t.run_id).visible);
        let first = events.lock().unwrap().last().unwrap().snapshot.clone();
        assert_eq!(first.phase, AgentCursorPhase::Thinking);
        assert_eq!(first.point, None);
        assert_eq!(first.action, Some(AgentCursorAction::Looking));

        let bounds = AgentCursorBounds {
            fx: 0.1,
            fy: 0.2,
            fw: 0.3,
            fh: 0.2,
        };
        let trail = AgentCursorTrail {
            from: AgentCursorPoint { fx: 0.1, fy: 0.2 },
            to: AgentCursorPoint { fx: 0.4, fy: 0.4 },
        };
        p.pointed_with_meta(
            &t,
            AgentCursorPoint { fx: 0.4, fy: 0.4 },
            true,
            CursorPointMeta {
                action: Some(AgentCursorAction::Swiping),
                target_bounds: Some(bounds),
                swipe_trail: Some(trail),
            },
        );
        assert!(p.view(&t.run_id).visible);

        // Overlay-only toggle preserves active action, target_bounds, and swipe_trail.
        p.set_enabled(&t.run_id, false);
        let toggled = events.lock().unwrap().last().unwrap().snapshot.clone();
        assert_eq!(toggled.action, Some(AgentCursorAction::Swiping));
        assert_eq!(toggled.target_bounds, Some(bounds));
        assert_eq!(toggled.swipe_trail, Some(trail));
    }

    // Dropping the guard settles to Resting and clears action, target_bounds, and swipe_trail.
    let settled = events.lock().unwrap().last().unwrap().snapshot.clone();
    assert_eq!(settled.phase, AgentCursorPhase::Resting);
    assert_eq!(settled.action, None);
    assert_eq!(settled.target_bounds, None);
    assert_eq!(settled.swipe_trail, None);
}
