//! Cases from v1 PlacementReservations.test.ts:71-260 and PlacementAdmission.test.ts:132-165 @ 916b5ccc1b2,
//! with full and cordoned fenced (GOAT 2 difference, docs/parity/placement-refusal.md).

use super::*;

const T0: u64 = 1_790_000_000_000;
const DAY: u64 = 24 * 60 * 60 * 1000;

fn key(owner: &str) -> PlacementKey {
    key_at(owner, T0)
}

fn key_at(owner: &str, issued_at_ms: u64) -> PlacementKey {
    PlacementKey {
        owner_key: owner.to_owned(),
        attempt: 1,
        issued_at_ms,
        fence: 7,
    }
}

fn ctx() -> AdmitContext {
    AdmitContext {
        now_ms: T0,
        watermark_ms: 0,
        placer_rows: 0,
        cordoned: false,
        pending: 0,
        live: 0,
        max_threads: None,
    }
}

fn admitted(k: PlacementKey, c: &AdmitContext) -> Reservation {
    match admit(None, k, "node-a", "digest-1", c) {
        AdmitDecision::Admitted(row) => row,
        other => panic!("expected admitted, got {other:?}"),
    }
}

/// The fenced row a full or cordoned target writes for k.
fn fenced(k: PlacementKey, c: &AdmitContext, refusal: FencedRefusal) -> Reservation {
    match admit(None, k, "node-a", "digest-1", c) {
        AdmitDecision::RefusedFenced(row) => {
            assert_eq!(row.state, ReservationState::Fenced);
            assert_eq!(row.refused, Some(refusal));
            assert_eq!(
                row.answer(),
                TargetAnswer::NotStarted {
                    thread_id: None,
                    reason: refusal.classification().to_owned(),
                    refused: Some(refusal),
                }
            );
            row
        }
        other => panic!("expected a fenced refusal, got {other:?}"),
    }
}

fn row(
    owner: &str,
    state: ReservationState,
    thread: Option<&str>,
    run: Option<&str>,
) -> Reservation {
    Reservation {
        state,
        thread_id: thread.map(str::to_owned),
        run_id: run.map(str::to_owned),
        reason: (state == ReservationState::Fenced).then(|| "failed".to_owned()),
        ..admitted(key(owner), &ctx())
    }
}

#[test]
fn a_key_at_or_below_the_watermark_is_expired_whatever_the_clock_reads() {
    let c = AdmitContext {
        watermark_ms: T0,
        ..ctx()
    };
    for issued in [T0, T0 - 1] {
        assert_eq!(
            admit(None, key_at("w", issued), "node-a", "digest-1", &c),
            AdmitDecision::Refused(AdmitRefusal::Expired)
        );
    }
    admitted(key_at("above", T0 + 1), &c);
}

#[test]
fn ten_minutes_ahead_is_the_future_limit_and_25_days_back_the_expiry() {
    let c = ctx();
    assert_eq!(
        admit(None, key_at("f", T0 + FUTURE_MS + 1), "node-a", "d", &c),
        AdmitDecision::Refused(AdmitRefusal::Future)
    );
    assert_eq!(
        admit(
            None,
            key_at("o", T0 - ADMIT_WINDOW_MS - 1),
            "node-a",
            "d",
            &c
        ),
        AdmitDecision::Refused(AdmitRefusal::Expired)
    );
    admitted(key_at("edge-future", T0 + FUTURE_MS), &c);
    admitted(key_at("edge-old", T0 - ADMIT_WINDOW_MS), &c);
}

#[test]
fn an_admitted_key_is_pending_with_a_five_minute_lease() {
    let r = admitted(key("lease"), &ctx());
    assert_eq!(r.state, ReservationState::Pending);
    assert_eq!(r.admitted_at_ms, T0);
    assert_eq!(r.lease_until_ms, T0 + LEASE_MS);
    assert_eq!(r.refused, None);
    assert_eq!(r.answer(), TargetAnswer::Pending);
}

#[test]
fn a_cordoned_target_fences_a_new_key() {
    let c = AdmitContext {
        cordoned: true,
        ..ctx()
    };
    fenced(key("after"), &c, FencedRefusal::Cordoned);
}

#[test]
fn pending_plus_live_work_at_max_threads_is_full_and_a_retry_of_the_last_slot_joins() {
    let free = AdmitContext {
        max_threads: Some(2),
        live: 1,
        ..ctx()
    };
    let first = admitted(key("first"), &free);
    let taken = AdmitContext { pending: 1, ..free };
    fenced(key("second"), &taken, FencedRefusal::Full);
    assert_eq!(
        admit(Some(&first), key("first"), "node-a", "digest-1", &taken),
        AdmitDecision::Known(first.clone())
    );
    // Counted: the run now counts through the live work instead; still full for a new key.
    let counted = AdmitContext {
        pending: 0,
        live: 2,
        ..free
    };
    fenced(key("third"), &counted, FencedRefusal::Full);
}

#[test]
fn a_late_copy_of_a_refused_key_never_starts_even_once_there_is_room() {
    let full = AdmitContext {
        max_threads: Some(1),
        live: 1,
        ..ctx()
    };
    let refused = fenced(key("late"), &full, FencedRefusal::Full);
    let room = AdmitContext {
        live: 0,
        now_ms: T0 + 60_000,
        ..full
    };
    let again = admit(Some(&refused), key("late"), "node-a", "digest-1", &room);
    assert_eq!(again, AdmitDecision::Known(refused.clone()));
    assert!(matches!(
        refused.answer(),
        TargetAnswer::NotStarted {
            refused: Some(FencedRefusal::Full),
            ..
        }
    ));
}

#[test]
fn max_threads_zero_takes_nothing_new() {
    let c = AdmitContext {
        max_threads: Some(0),
        ..ctx()
    };
    fenced(key("any"), &c, FencedRefusal::Full);
}

#[test]
fn with_no_limit_set_256_pending_reservations_make_the_target_full() {
    let c = AdmitContext {
        pending: DEFAULT_PENDING_LIMIT - 1,
        live: 10_000,
        ..ctx()
    };
    admitted(key("p255"), &c);
    let c = AdmitContext {
        pending: DEFAULT_PENDING_LIMIT,
        ..c
    };
    fenced(key("p256"), &c, FencedRefusal::Full);
}

#[test]
fn the_4097th_key_from_one_placer_is_refused_and_its_retries_still_answer() {
    let young = admitted(key("young"), &ctx());
    let c = AdmitContext {
        placer_rows: PLACER_BOUND,
        ..ctx()
    };
    assert_eq!(
        admit(None, key("one-more"), "node-a", "digest-1", &c),
        AdmitDecision::Refused(AdmitRefusal::PlacerBound)
    );
    assert_eq!(
        admit(Some(&young), key("young"), "node-a", "digest-1", &c),
        AdmitDecision::Known(young.clone())
    );
}

#[test]
fn the_same_digest_is_answered_from_the_row_in_every_state_before_capacity_or_cordon() {
    let closed = AdmitContext {
        cordoned: true,
        max_threads: Some(0),
        watermark_ms: T0 + DAY,
        ..ctx()
    };
    let rows = [
        row("pending", ReservationState::Pending, None, None),
        row(
            "counted",
            ReservationState::Counted,
            Some("t-c"),
            Some("r-c"),
        ),
        row("fenced", ReservationState::Fenced, Some("t-f"), None),
    ];
    let answers: Vec<TargetAnswer> = rows
        .iter()
        .map(
            |r| match admit(Some(r), r.key.clone(), "node-a", "digest-1", &closed) {
                AdmitDecision::Known(known) => known.answer(),
                other => panic!("expected known, got {other:?}"),
            },
        )
        .collect();
    assert_eq!(
        answers,
        [
            TargetAnswer::Pending,
            TargetAnswer::Started {
                thread_id: "t-c".to_owned(),
                run_id: Some("r-c".to_owned()),
            },
            TargetAnswer::NotStarted {
                thread_id: Some("t-f".to_owned()),
                reason: "failed".to_owned(),
                refused: None,
            },
        ]
    );
}

#[test]
fn a_different_digest_is_conflicting_in_every_state() {
    for r in [
        row("pending", ReservationState::Pending, None, None),
        row("counted", ReservationState::Counted, Some("t"), Some("r")),
        row("fenced", ReservationState::Fenced, None, None),
    ] {
        assert_eq!(
            admit(Some(&r), r.key.clone(), "node-a", "digest-2", &ctx()),
            AdmitDecision::Conflicting(r.clone())
        );
    }
}

#[test]
fn a_counted_row_without_its_run_still_reads_pending() {
    let r = row("half", ReservationState::Counted, Some("t"), None);
    assert_eq!(r.answer(), TargetAnswer::Pending);
}

#[test]
fn answers_carry_v1_classifications_text_and_may_have_started() {
    let not_started = |refused| TargetAnswer::NotStarted {
        thread_id: None,
        reason: "launch interrupted".to_owned(),
        refused,
    };
    let cases = [
        (
            not_started(Some(FencedRefusal::Full)),
            Some("placement_full"),
            false,
            "This machine is at its thread limit.",
        ),
        (
            not_started(Some(FencedRefusal::Cordoned)),
            Some("placement_cordoned"),
            false,
            "This machine is cordoned and takes no new placements.",
        ),
        (
            not_started(None),
            Some("placement_not_started"),
            false,
            "This placement did not start here: launch interrupted.",
        ),
        (
            TargetAnswer::Refused(AdmitRefusal::PlacerBound),
            Some("placement_placer_bound"),
            false,
            "This placer has too many unexpired placements on this machine.",
        ),
        (
            TargetAnswer::Refused(AdmitRefusal::Future),
            Some("placement_future"),
            false,
            "This placement key is from the future by this machine's clock.",
        ),
        (
            TargetAnswer::Refused(AdmitRefusal::Expired),
            Some("placement_expired"),
            true,
            "This placement key has expired here; its outcome is not known on this machine.",
        ),
        (
            TargetAnswer::Conflicting,
            Some("placement_conflicting"),
            true,
            "This placement key was already used here for a different launch.",
        ),
        (
            TargetAnswer::Pending,
            Some("placement_pending"),
            true,
            "This placement is still being launched here; retry the same key to learn its outcome.",
        ),
        (
            TargetAnswer::StoreUnavailable("disk".to_owned()),
            Some("placement_store_unavailable"),
            true,
            "This machine cannot read its placement records now.",
        ),
        (
            TargetAnswer::NoAnswer("timed out".to_owned()),
            None,
            true,
            "timed out",
        ),
    ];
    for (answer, classification, may_have_started, message) in cases {
        assert_eq!(answer.classification(), classification, "{answer:?}");
        assert_eq!(answer.may_have_started(), may_have_started, "{answer:?}");
        assert_eq!(answer.message(), message, "{answer:?}");
    }
}

#[test]
fn drain_state_transitions_and_string_roundtrip() {
    assert_eq!(DrainState::default(), DrainState::Active);
    for (state, text, accepting) in [
        (DrainState::Active, "active", true),
        (DrainState::Cordoned, "cordoned", false),
        (DrainState::Draining, "draining", false),
        (DrainState::Drained, "drained", false),
    ] {
        assert_eq!(state.as_str(), text);
        assert_eq!(state.to_string(), text);
        assert_eq!(DrainState::parse(text), Some(state));
        assert_eq!(text.parse::<DrainState>(), Ok(state));
        assert_eq!(state.is_accepting_placements(), accepting);
        assert_eq!(state.is_cordoned(), !accepting);
    }
    assert_eq!(DrainState::parse("unknown"), None);
    assert!("unknown".parse::<DrainState>().is_err());

    // cordon preserves non-active states.
    assert_eq!(DrainState::Active.cordon(), DrainState::Cordoned);
    assert_eq!(DrainState::Cordoned.cordon(), DrainState::Cordoned);
    assert_eq!(DrainState::Draining.cordon(), DrainState::Draining);
    assert_eq!(DrainState::Drained.cordon(), DrainState::Drained);

    // begin_drain settles immediately at 0 runs, otherwise enters Draining.
    assert_eq!(DrainState::Active.begin_drain(0), DrainState::Drained);
    assert_eq!(DrainState::Cordoned.begin_drain(0), DrainState::Drained);
    assert_eq!(DrainState::Active.begin_drain(3), DrainState::Draining);
    assert_eq!(DrainState::Cordoned.begin_drain(1), DrainState::Draining);

    // observe_active_runs only transitions Draining -> Drained at 0.
    assert_eq!(
        DrainState::Draining.observe_active_runs(2),
        DrainState::Draining
    );
    assert_eq!(
        DrainState::Draining.observe_active_runs(0),
        DrainState::Drained
    );
    assert_eq!(
        DrainState::Cordoned.observe_active_runs(0),
        DrainState::Cordoned
    );
    assert_eq!(
        DrainState::Active.observe_active_runs(0),
        DrainState::Active
    );

    // complete_drain validates strictly and fails closed.
    assert_eq!(
        DrainState::Active.complete_drain(0),
        Err(DrainTransitionError::NotDraining)
    );
    assert_eq!(
        DrainState::Cordoned.complete_drain(0),
        Err(DrainTransitionError::NotDraining)
    );
    assert_eq!(
        DrainState::Drained.complete_drain(0),
        Err(DrainTransitionError::AlreadyDrained)
    );
    assert_eq!(
        DrainState::Draining.complete_drain(2),
        Err(DrainTransitionError::ActiveRunsRemaining { active_runs: 2 })
    );
    assert_eq!(
        DrainState::Draining.complete_drain(0),
        Ok(DrainState::Drained)
    );

    // uncordon returns every state back to Active.
    for state in [
        DrainState::Active,
        DrainState::Cordoned,
        DrainState::Draining,
        DrainState::Drained,
    ] {
        assert_eq!(state.uncordon(), DrainState::Active);
    }
}

#[test]
fn admit_with_drain_state_fences_all_non_active_states_and_preserves_known_retries() {
    let base = ctx();
    let first = match admit_with_drain_state(
        None,
        key("active-k"),
        "node-a",
        "digest-1",
        &base,
        DrainState::Active,
    ) {
        AdmitDecision::Admitted(r) => r,
        other => panic!("expected admitted while active, got {other:?}"),
    };

    for state in [
        DrainState::Cordoned,
        DrainState::Draining,
        DrainState::Drained,
    ] {
        let decision = admit_with_drain_state(
            None,
            key(&format!("blocked-{}", state.as_str())),
            "node-a",
            "digest-1",
            &base,
            state,
        );
        match decision {
            AdmitDecision::RefusedFenced(refused_row) => {
                assert_eq!(refused_row.state, ReservationState::Fenced);
                assert_eq!(refused_row.refused, Some(FencedRefusal::Cordoned));
            }
            other => panic!("expected RefusedFenced(Cordoned) for {state:?}, got {other:?}"),
        }

        // Retrying an already-admitted key still answers Known even while cordoned/draining/drained.
        assert_eq!(
            admit_with_drain_state(
                Some(&first),
                first.key.clone(),
                "node-a",
                "digest-1",
                &base,
                state,
            ),
            AdmitDecision::Known(first.clone())
        );
    }
}
