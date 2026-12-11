use goat2_parity::{
    compare::compare,
    scenario::{LoadedScenario, Scenario, SupportStatus},
    trace::{ObservedTrace, Outcome},
};
use std::collections::BTreeMap;
fn fixture() -> (LoadedScenario, ObservedTrace) {
    let parts: Vec<_> = include_str!("../README.md")
        .split("```json\n")
        .skip(1)
        .map(|s| s.split("\n```").next().unwrap())
        .collect();
    let mut scenario: Scenario = serde_json::from_str(parts[0]).unwrap();
    scenario.targets.get_mut("v1").unwrap().status = SupportStatus::Supported;
    let observed: ObservedTrace = serde_json::from_str(parts[1]).unwrap();
    (
        LoadedScenario {
            dir: Default::default(),
            scenario,
            outbound_counts: BTreeMap::from([("main".into(), 1)]),
            outbound_may_skip: BTreeMap::new(),
        },
        observed,
    )
}
#[test]
fn matching_and_pending_status() {
    let (mut s, o) = fixture();
    assert!(compare(&s, &o).passed());
    s.scenario.targets.get_mut("v1").unwrap().status = SupportStatus::Pending;
    assert!(matches!(
        compare(&s, &o).outcome,
        Outcome::PendingExpectation { .. }
    ));
    s.scenario.targets.get_mut("v1").unwrap().status = SupportStatus::Supported;
    s.scenario.expect.complete = false;
    assert!(!compare(&s, &o).passed());
}
#[test]
fn mismatch_and_stream_failures() {
    let (s, mut o) = fixture();
    o.events.clear();
    assert!(!compare(&s, &o).passed());
    let (_, mut o) = fixture();
    o.events.push(o.events[0].clone());
    assert!(!compare(&s, &o).passed());
    let (_, mut o) = fixture();
    if let goat2_parity::trace::TraceEvent::InputAccepted { text, .. } = &mut o.events[0].event {
        *text = Some("wrong".into());
    }
    assert!(!compare(&s, &o).passed());
    let (_, mut o) = fixture();
    o.streams.get_mut("main").unwrap().outbound_checked = 0;
    assert!(!compare(&s, &o).passed());
    o.streams.get_mut("main").unwrap().outbound_checked = 1;
    o.streams.get_mut("main").unwrap().consumed_all = false;
    assert!(!compare(&s, &o).passed());
    o.streams.get_mut("main").unwrap().consumed_all = true;
    o.streams
        .get_mut("main")
        .unwrap()
        .outbound_mismatches
        .push("wrong".into());
    assert!(!compare(&s, &o).passed());
}
#[test]
fn non_ok_and_unknown_never_pass() {
    let (s, mut o) = fixture();
    for outcome in [
        Outcome::Unsupported { reason: "x".into() },
        Outcome::Error { reason: "x".into() },
        Outcome::Incomplete { reason: "x".into() },
        Outcome::PendingExpectation { reason: "x".into() },
    ] {
        o.outcome = outcome;
        assert!(!compare(&s, &o).passed());
    }
    o.outcome = Outcome::Ok;
    o.incomplete = true;
    assert!(matches!(
        compare(&s, &o).outcome,
        Outcome::Incomplete { .. }
    ));
}

#[test]
fn ordering_override_and_happens_before() {
    use goat2_parity::trace::{ExpectedEvent, ObservedEvent, TraceEvent};
    let (mut s, mut o) = fixture();
    let first = s.scenario.expect.threads["main"][0].clone();
    let second = ExpectedEvent {
        id: "e2".into(),
        event: TraceEvent::HostRestarted {
            thread: "main".into(),
        },
    };
    s.scenario
        .expect
        .exhaustive
        .insert(goat2_parity::trace::TraceKind::HostRestarted);
    s.scenario
        .expect
        .threads
        .get_mut("main")
        .unwrap()
        .push(second.clone());
    s.scenario
        .expect
        .happens_before
        .push((first.id.clone(), second.id.clone()));
    o.events.push(ObservedEvent {
        seq: 2,
        event: second.event.clone(),
    });
    assert!(compare(&s, &o).passed());
    o.events[1].seq = 0;
    assert!(!compare(&s, &o).passed());
    o.events[1].seq = 2;
    // Array order is not observation order; only the sequence numbers are.
    o.events.swap(0, 1);
    assert!(compare(&s, &o).passed());
    o.events.swap(0, 1);
    o.events.pop();
    let mut replacement = s.scenario.expect.clone();
    replacement.threads.get_mut("main").unwrap().pop();
    replacement.happens_before.clear();
    s.scenario.targets.get_mut("v1").unwrap().expect = Some(replacement);
    assert!(compare(&s, &o).passed());
}

#[test]
fn cross_thread_happens_before_uses_global_sequence() {
    use goat2_parity::trace::{ExpectedEvent, ObservedEvent, TraceEvent, TraceKind};
    let (mut s, mut o) = fixture();
    s.scenario
        .expect
        .exhaustive
        .insert(TraceKind::HostRestarted);
    s.scenario.expect.threads.insert(
        "other".into(),
        vec![ExpectedEvent {
            id: "other-event".into(),
            event: TraceEvent::HostRestarted {
                thread: "other".into(),
            },
        }],
    );
    s.scenario
        .expect
        .happens_before
        .push(("e1".into(), "other-event".into()));
    o.events.push(ObservedEvent {
        seq: 2,
        event: TraceEvent::HostRestarted {
            thread: "other".into(),
        },
    });
    assert!(compare(&s, &o).passed());
    o.events[0].seq = 3;
    assert!(!compare(&s, &o).passed());
}
#[test]
fn wrong_reordered_position_is_a_mismatch() {
    use goat2_parity::trace::{ExpectedEvent, ObservedEvent, QueueOp, TraceEvent, TraceKind};
    let (mut s, mut o) = fixture();
    let event = TraceEvent::QueueChanged {
        thread: "main".into(),
        input: "i1".into(),
        op: QueueOp::Reordered,
        text: None,
        position: Some(1),
    };
    s.scenario.expect.exhaustive.insert(TraceKind::QueueChanged);
    s.scenario
        .expect
        .threads
        .get_mut("main")
        .unwrap()
        .push(ExpectedEvent {
            id: "e2".into(),
            event: event.clone(),
        });
    o.events.push(ObservedEvent { seq: 2, event });
    assert!(compare(&s, &o).passed());
    if let TraceEvent::QueueChanged { position, .. } = &mut o.events[1].event {
        *position = Some(2);
    }
    assert!(!compare(&s, &o).passed());
}
#[test]
fn supported_and_pending_same_trace() {
    let (mut s, mut o) = fixture();
    s.scenario.targets.get_mut("v1").unwrap().status = SupportStatus::Pending;
    assert!(matches!(
        compare(&s, &o).outcome,
        Outcome::PendingExpectation { .. }
    ));
    s.scenario.targets.get_mut("v1").unwrap().status = SupportStatus::Supported;
    assert!(compare(&s, &o).passed());
    o.events.clear();
    assert!(!compare(&s, &o).passed());
}
#[test]
fn wrong_observed_version_is_rejected() {
    let (s, mut o) = fixture();
    o.v = 2;
    assert!(matches!(compare(&s, &o).outcome, Outcome::Error { .. }));
}
#[test]
fn goat2_override_replaces_default_only_for_goat2() {
    let (mut s, mut o) = fixture();
    let mut target = s.scenario.targets["v1"].clone();
    let mut replacement = s.scenario.expect.clone();
    replacement.threads.get_mut("main").unwrap().clear();
    target.expect = Some(replacement);
    s.scenario.targets.insert("goat2".into(), target);
    assert!(compare(&s, &o).passed());
    o.target = "goat2".into();
    assert!(!compare(&s, &o).passed());
    o.events.clear();
    assert!(compare(&s, &o).passed());
    o.target = "v1".into();
    assert!(!compare(&s, &o).passed());
}

macro_rules! compare_failure {
    ($name:ident, |$s:ident, $o:ident| $body:block) => {
        #[test] #[allow(unused_mut)] fn $name() { let (mut $s, mut $o) = fixture(); $body assert!(!compare(&$s, &$o).passed()); }
    };
}
compare_failure!(missing_event, |s, o| {
    o.events.clear();
});
compare_failure!(extra_exhaustive_event, |s, o| {
    o.events.push(o.events[0].clone());
});
compare_failure!(wrong_input_text, |s, o| {
    if let goat2_parity::trace::TraceEvent::InputAccepted { text, .. } = &mut o.events[0].event {
        *text = Some("wrong".into());
    } else {
        panic!("unexpected fixture");
    }
});
compare_failure!(outcome_unsupported_never_passes, |s, o| {
    o.outcome = Outcome::Unsupported { reason: "x".into() };
});
compare_failure!(outcome_error_never_passes, |s, o| {
    o.outcome = Outcome::Error { reason: "x".into() };
});
compare_failure!(outcome_incomplete_never_passes, |s, o| {
    o.outcome = Outcome::Incomplete { reason: "x".into() };
});
compare_failure!(pending_when_expect_incomplete, |s, o| {
    s.scenario.expect.complete = false;
    assert!(matches!(
        compare(&s, &o).outcome,
        Outcome::PendingExpectation { .. }
    ));
});
compare_failure!(stream_not_consumed_fails, |s, o| {
    o.streams.get_mut("main").unwrap().consumed_all = false;
});
compare_failure!(outbound_mismatch_fails, |s, o| {
    o.streams
        .get_mut("main")
        .unwrap()
        .outbound_mismatches
        .push("wrong".into());
});
compare_failure!(outbound_count_mismatch_fails, |s, o| {
    o.streams.get_mut("main").unwrap().outbound_checked = 0;
});
#[test]
fn reordered_events() {
    use goat2_parity::trace::{ExpectedEvent, ObservedEvent, TraceEvent, TraceKind};
    let (mut s, mut o) = fixture();
    let event = TraceEvent::HostRestarted {
        thread: "main".into(),
    };
    s.scenario
        .expect
        .exhaustive
        .insert(TraceKind::HostRestarted);
    s.scenario
        .expect
        .threads
        .get_mut("main")
        .unwrap()
        .push(ExpectedEvent {
            id: "e2".into(),
            event: event.clone(),
        });
    o.events.push(ObservedEvent { seq: 2, event });
    assert!(compare(&s, &o).passed());
    // Array order carries no meaning: the same sequence numbers in a different array order still pass.
    o.events.swap(0, 1);
    assert!(compare(&s, &o).passed());
    // Swapping the sequence numbers reverses the observed order and must fail.
    let (a, b) = (o.events[0].seq, o.events[1].seq);
    o.events[0].seq = b;
    o.events[1].seq = a;
    assert!(!compare(&s, &o).passed());
}

#[test]
fn reversed_sequence_numbers_in_expected_array_order_fail() {
    use goat2_parity::trace::{ExpectedEvent, ObservedEvent, TraceEvent, TraceKind};
    let (mut s, mut o) = fixture();
    let event = TraceEvent::HostRestarted {
        thread: "main".into(),
    };
    s.scenario
        .expect
        .exhaustive
        .insert(TraceKind::HostRestarted);
    s.scenario
        .expect
        .threads
        .get_mut("main")
        .unwrap()
        .push(ExpectedEvent {
            id: "e2".into(),
            event: event.clone(),
        });
    o.events.push(ObservedEvent { seq: 2, event });
    assert!(compare(&s, &o).passed());
    // Keep the array in expected order but number it backwards (the reviewer's 3,2,1 case).
    let n = o.events.len() as u64;
    for (i, e) in o.events.iter_mut().enumerate() {
        e.seq = n - i as u64;
    }
    assert!(!compare(&s, &o).passed());
}
#[test]
fn complete_scenarios_reject_any_extra_semantic_event() {
    use goat2_parity::scenario::{LoadedScenario, SupportStatus};
    use goat2_parity::trace::{ObservedEvent, ObservedTrace, Outcome, StreamReport, TraceEvent};
    use std::collections::BTreeMap;
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scenarios");
    let mut checked = Vec::new();
    for entry in std::fs::read_dir(&root).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.join("scenario.json").exists() {
            continue;
        }
        let mut s = LoadedScenario::load(&dir).unwrap();
        if !s.scenario.expect.complete || !s.scenario.expect.happens_before.is_empty() {
            continue;
        }
        s.scenario.targets.get_mut("v1").unwrap().status = SupportStatus::Supported;
        let mut seq = 0;
        let mut events = Vec::new();
        for list in s.scenario.expect.threads.values() {
            for e in list {
                seq += 1;
                events.push(ObservedEvent {
                    seq,
                    event: e.event.clone(),
                });
            }
        }
        let streams: BTreeMap<_, _> = s
            .outbound_counts
            .iter()
            .map(|(k, n)| {
                (
                    k.clone(),
                    StreamReport {
                        consumed_all: true,
                        outbound_checked: *n as u32,
                        outbound_mismatches: vec![],
                    },
                )
            })
            .collect();
        let mut o = ObservedTrace {
            v: 1,
            target: "v1".into(),
            scenario: s.scenario.name.clone(),
            outcome: Outcome::Ok,
            events,
            streams,
            incomplete: false,
        };
        assert!(
            compare(&s, &o).passed(),
            "{} should pass its own expectation",
            s.scenario.name
        );
        let thread = s.scenario.expect.threads.keys().next().unwrap().clone();
        o.events.push(ObservedEvent {
            seq: seq + 1,
            event: TraceEvent::SteerApplied {
                thread,
                run: "r1".into(),
                input: "i_extra".into(),
            },
        });
        assert!(
            !compare(&s, &o).passed(),
            "{} accepted an extra steer.applied",
            s.scenario.name
        );
        checked.push(s.scenario.name.clone());
    }
    assert!(
        checked.contains(&"steer_refused_at_admission".to_string()),
        "{checked:?}"
    );
}

/// The goat2 expectation of a committed scenario as an observed trace, events in `order` (ids).
fn observed_from(name: &str, order: &[&str]) -> (LoadedScenario, ObservedTrace) {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("scenarios")
        .join(name);
    let mut loaded = LoadedScenario::load(&dir).unwrap();
    let target = loaded.scenario.targets.get_mut("goat2").unwrap();
    target.status = SupportStatus::Supported;
    let expect = target
        .expect
        .clone()
        .unwrap_or(loaded.scenario.expect.clone());
    let by_id: BTreeMap<_, _> = expect
        .threads
        .values()
        .flatten()
        .map(|e| (e.id.as_str(), e.event.clone()))
        .collect();
    assert_eq!(by_id.len(), order.len(), "order names every expected event");
    let events = order
        .iter()
        .enumerate()
        .map(|(i, id)| goat2_parity::trace::ObservedEvent {
            seq: i as u64 + 1,
            event: by_id[id].clone(),
        })
        .collect();
    let observed = ObservedTrace {
        v: 1,
        target: "goat2".into(),
        scenario: name.into(),
        outcome: Outcome::Ok,
        events,
        streams: loaded
            .outbound_counts
            .iter()
            .map(|(name, n)| {
                (
                    name.clone(),
                    goat2_parity::trace::StreamReport {
                        consumed_all: true,
                        outbound_checked: *n as u32,
                        outbound_mismatches: Vec::new(),
                    },
                )
            })
            .collect(),
        incomplete: false,
    };
    loaded.outbound_counts = loaded.outbound_counts.clone();
    (loaded, observed)
}

/// Side chat archive cascade: one shared stamp, side chats before the main thread, and nothing
/// more; each wrong variant fails.
#[test]
fn archive_cascade_stamps_order_and_extras_are_compared() {
    use goat2_parity::trace::TraceEvent;
    let order = [
        "c1", "c5", "c10", "c11", "c6", "c2", "c7", "c3", "c8", "c4", "c9",
    ];
    let (s, o) = observed_from("side_chat_archive_cascade", &order);
    assert!(compare(&s, &o).passed(), "{:?}", compare(&s, &o));
    // The directly archived side chat must keep its own stamp, not the cascade's.
    let mut wrong = o.clone();
    if let TraceEvent::ThreadArchived { stamp, .. } = &mut wrong.events[3].event {
        *stamp = Some("a2".into());
    }
    assert!(!compare(&s, &wrong).passed());
    // The main thread archived before its side chat violates the cascade order.
    let mut swapped = order;
    swapped.swap(4, 5);
    let (_, late) = observed_from("side_chat_archive_cascade", &swapped);
    let report = compare(&s, &late);
    assert!(
        report.mismatches.iter().any(|m| m.contains("c6 -> c2")),
        "{report:?}"
    );
    // An extra unarchive of the directly archived side chat is one event too many.
    let mut extra = o.clone();
    extra.events.push(goat2_parity::trace::ObservedEvent {
        seq: 99,
        event: TraceEvent::ThreadArchived {
            thread: "side2".into(),
            archived: false,
            stamp: None,
        },
    });
    assert!(!compare(&s, &extra).passed());
}

/// Side chat guards: the refusal code and the inherited engine settings are compared.
#[test]
fn side_chat_refusal_codes_and_inheritance_are_compared() {
    use goat2_parity::trace::TraceEvent;
    let order = [
        "g1", "g4", "g7", "g8", "g9", "g10", "g5", "g2", "g11", "g6", "g3", "g12",
    ];
    let (s, o) = observed_from("side_chat_create_guards", &order);
    assert!(compare(&s, &o).passed(), "{:?}", compare(&s, &o));
    let position = |id: &str| order.iter().position(|x| *x == id).unwrap();
    let mut wrong_code = o.clone();
    if let TraceEvent::CommandRefused { code, .. } = &mut wrong_code.events[position("g8")].event {
        *code = "not_allowed".into();
    }
    assert!(!compare(&s, &wrong_code).passed());
    let mut not_inherited = o.clone();
    if let TraceEvent::ThreadCreated { runtime_mode, .. } =
        &mut not_inherited.events[position("g12")].event
    {
        *runtime_mode = Some(goat2_parity::scenario::RuntimeMode::FullAccess);
    }
    assert!(!compare(&s, &not_inherited).passed());
    // The host's fallback for a parent mode it does not know is not the main thread's mode.
    let mut fallback = o.clone();
    if let TraceEvent::ThreadCreated { runtime_mode, .. } =
        &mut fallback.events[position("g4")].event
    {
        *runtime_mode = Some(goat2_parity::scenario::RuntimeMode::ApprovalRequired);
    }
    assert!(!compare(&s, &fallback).passed());
    let mut wrong_cwd = o.clone();
    if let TraceEvent::ThreadCreated { cwd, .. } = &mut wrong_cwd.events[position("g12")].event {
        *cwd = Some("/elsewhere".into());
    }
    assert!(!compare(&s, &wrong_cwd).passed());
    let mut no_cwd = o.clone();
    if let TraceEvent::ThreadCreated { cwd, .. } = &mut no_cwd.events[position("g4")].event {
        *cwd = None;
    }
    assert!(!compare(&s, &no_cwd).passed());
    let mut wrong_provider = o.clone();
    if let TraceEvent::ThreadCreated { provider, .. } =
        &mut wrong_provider.events[position("g1")].event
    {
        *provider = Some("claude".into());
    }
    assert!(!compare(&s, &wrong_provider).passed());
    let mut created = o.clone();
    created.events.push(goat2_parity::trace::ObservedEvent {
        seq: 99,
        event: TraceEvent::ThreadCreated {
            thread: "side_of_side".into(),
            thread_kind: goat2_parity::scenario::ThreadKind::User,
            side_chat_of: Some("side".into()),
            parent: None,
            model: None,
            runtime_mode: None,
            provider: None,
            cwd: None,
        },
    });
    assert!(!compare(&s, &created).passed());
}

/// Inbox approval: the ask count must go 1 then 0 around the answer.
#[test]
fn needs_count_and_request_outcome_are_compared() {
    use goat2_parity::trace::{RequestEnd, TraceEvent};
    let order = ["e1", "e2", "e3", "e4", "e5", "e6", "e7"];
    let (s, o) = observed_from("inbox_approval_counted_then_answered", &order);
    assert!(compare(&s, &o).passed(), "{:?}", compare(&s, &o));
    let mut stuck = o.clone();
    if let TraceEvent::NeedsCount { asks, .. } = &mut stuck.events[5].event {
        *asks = 1;
    }
    assert!(!compare(&s, &stuck).passed());
    let mut declined = o.clone();
    if let TraceEvent::RequestResolved { outcome, .. } = &mut declined.events[4].event {
        *outcome = RequestEnd::Decline;
    }
    assert!(!compare(&s, &declined).passed());
    let mut early = o.clone();
    early.events.swap(3, 4);
    early.events[3].seq = 4;
    early.events[4].seq = 5;
    assert!(!compare(&s, &early).passed());
}

/// Terminal frame bounds: each refusal's step, code and named terminal are compared, in step order,
/// and a missing or extra refusal fails.
#[test]
fn terminal_refusals_are_compared() {
    use goat2_parity::trace::{TerminalRefusal, TraceEvent};
    let order: Vec<String> = (1..=18).map(|i| format!("f{i}")).collect();
    let order: Vec<&str> = order.iter().map(String::as_str).collect();
    let (s, o) = observed_from("terminal_frame_bounds", &order);
    assert!(compare(&s, &o).passed(), "{:?}", compare(&s, &o));
    let edit = |f: &dyn Fn(&mut TraceEvent)| {
        let mut t = o.clone();
        f(&mut t.events[0].event);
        t
    };
    // A bound that let the empty input through shows up as the next layer's refusal.
    let wrong_code = edit(&|e| {
        if let TraceEvent::TerminalRefused { code, .. } = e {
            *code = TerminalRefusal::UnknownTerminal;
        }
    });
    assert!(!compare(&s, &wrong_code).passed());
    let other_terminal = edit(&|e| {
        if let TraceEvent::TerminalRefused { terminal, .. } = e {
            *terminal = Some("t2".into());
        }
    });
    assert!(!compare(&s, &other_terminal).passed());
    // An error frame that does not name its terminal.
    let unnamed = edit(&|e| {
        if let TraceEvent::TerminalRefused { terminal, .. } = e {
            *terminal = None;
        }
    });
    assert!(!compare(&s, &unnamed).passed());
    // A frame the host did not answer.
    let mut missing = o.clone();
    missing.events.remove(0);
    let report = compare(&s, &missing);
    assert!(
        report
            .mismatches
            .iter()
            .any(|m| m.contains("expected 18 events, got 17")),
        "{report:?}"
    );
    // Two answers to one frame.
    let mut twice = o.clone();
    twice.events.push(goat2_parity::trace::ObservedEvent {
        seq: 99,
        event: o.events[0].event.clone(),
    });
    assert!(!compare(&s, &twice).passed());
    let mut swapped = o.clone();
    swapped.events[0].seq = 2;
    swapped.events[1].seq = 1;
    assert!(!compare(&s, &swapped).passed());
    // The expectation leaves out the terminal of a frame refused as unreadable: GOAT 2's bad_frame
    // names none, a v1 RPC failure answers the call that named it.
    let mut named_bad_frame = o.clone();
    if let TraceEvent::TerminalRefused { terminal, code, .. } = &mut named_bad_frame.events[5].event
    {
        assert_eq!(*code, TerminalRefusal::BadFrame);
        *terminal = Some("t1".into());
    }
    assert!(compare(&s, &named_bad_frame).passed());
}
