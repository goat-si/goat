//! Cases from v1 PlacementPlacer.ts:330-412 @ 916b5ccc1b2 (its placer tests run through SSH
//! dispatch and SQLite; here the same rules on the pure steps).

use super::*;
use crate::admission::{AdmitRefusal, FencedRefusal, PlacementKey};

fn attempt(state: AttemptState) -> RecordedAttempt {
    RecordedAttempt {
        owner_key: "goal:g1".to_owned(),
        attempt: 3,
        issued_at_ms: 1_790_000_000_000,
        fence: 41,
        target: "mac-studio".to_owned(),
        payload_json: r#"{"prompt":"first"}"#.to_owned(),
        state,
        thread_id: None,
        run_id: None,
        rerun_by: None,
    }
}

fn first_send() -> Send {
    Send {
        target: "mac-studio".to_owned(),
        key: PlacementKey {
            owner_key: "goal:g1".to_owned(),
            attempt: 3,
            issued_at_ms: 1_790_000_000_000,
            fence: 41,
        },
        payload_json: r#"{"prompt":"first"}"#.to_owned(),
    }
}

#[test]
fn a_new_attempt_and_its_resend_send_the_same_key_payload_and_target() {
    let a = attempt(AttemptState::Unknown);
    assert_eq!(
        place(Resolution::Created(a.clone())),
        PlaceStep::Send(first_send())
    );
    assert_eq!(place(Resolution::Resend(a)), PlaceStep::Send(first_send()));
}

#[test]
fn unknown_on_another_target_sends_nothing_anywhere() {
    assert_eq!(
        place(Resolution::PinnedElsewhere(attempt(AttemptState::Unknown))),
        PlaceStep::Done(PlacedOutcome::Unknown {
            attempt: 3,
            target: "mac-studio".to_owned(),
            message: "An earlier attempt on mac-studio has an unknown outcome; nothing is sent elsewhere."
                .to_owned(),
        })
    );
}

#[test]
fn an_attempt_already_started_starts_nothing() {
    let a = RecordedAttempt {
        thread_id: Some("t1".to_owned()),
        run_id: Some("r1".to_owned()),
        ..attempt(AttemptState::Started)
    };
    assert_eq!(
        place(Resolution::Started(a)),
        PlaceStep::Done(PlacedOutcome::Started {
            attempt: 3,
            thread_id: "t1".to_owned(),
            run_id: Some("r1".to_owned()),
        })
    );
}

#[test]
fn a_started_answer_records_the_thread_and_run() {
    let settled = settle(
        &attempt(AttemptState::Unknown),
        TargetAnswer::Started {
            thread_id: "t1".to_owned(),
            run_id: Some("r1".to_owned()),
        },
    );
    assert_eq!(
        settled.write,
        Some(RecordWrite::Started {
            owner_key: "goal:g1".to_owned(),
            attempt: 3,
            thread_id: "t1".to_owned(),
            run_id: Some("r1".to_owned()),
        })
    );
    assert!(matches!(settled.outcome, PlacedOutcome::Started { .. }));
}

#[test]
fn only_the_fenced_row_frees_a_new_attempt_and_its_idle_thread_is_kept_for_cleanup() {
    let settled = settle(
        &attempt(AttemptState::Unknown),
        TargetAnswer::NotStarted {
            thread_id: Some("idle".to_owned()),
            reason: "launch interrupted".to_owned(),
            refused: None,
        },
    );
    assert_eq!(
        settled,
        Settled {
            write: Some(RecordWrite::NotStarted {
                owner_key: "goal:g1".to_owned(),
                attempt: 3,
                thread_id: Some("idle".to_owned()),
            }),
            outcome: PlacedOutcome::NotStarted {
                attempt: 3,
                message: "This placement did not start here: launch interrupted.".to_owned(),
                refused: None,
            },
        }
    );
}

#[test]
fn a_full_or_cordoned_target_settles_not_started_and_frees_a_new_attempt_elsewhere() {
    for refusal in [FencedRefusal::Full, FencedRefusal::Cordoned] {
        let settled = settle(
            &attempt(AttemptState::Unknown),
            TargetAnswer::NotStarted {
                thread_id: None,
                reason: refusal.classification().to_owned(),
                refused: Some(refusal),
            },
        );
        assert_eq!(
            settled,
            Settled {
                write: Some(RecordWrite::NotStarted {
                    owner_key: "goal:g1".to_owned(),
                    attempt: 3,
                    thread_id: None,
                }),
                outcome: PlacedOutcome::NotStarted {
                    attempt: 3,
                    message: refusal.message().to_owned(),
                    refused: Some(refusal),
                },
            }
        );
    }
}

#[test]
fn an_answer_never_received_or_not_fenced_leaves_the_attempt_unknown_on_its_target() {
    let answers = [
        TargetAnswer::NoAnswer("timed out".to_owned()),
        TargetAnswer::NoAnswer("mesh closed".to_owned()),
        TargetAnswer::Refused(AdmitRefusal::Expired),
        TargetAnswer::Refused(AdmitRefusal::Future),
        TargetAnswer::Refused(AdmitRefusal::PlacerBound),
        TargetAnswer::Conflicting,
        TargetAnswer::Pending,
        TargetAnswer::StoreUnavailable("disk".to_owned()),
    ];
    for answer in answers {
        let message = answer.message();
        let settled = settle(&attempt(AttemptState::Unknown), answer);
        assert_eq!(
            settled,
            Settled {
                write: None,
                outcome: PlacedOutcome::Unknown {
                    attempt: 3,
                    target: "mac-studio".to_owned(),
                    message,
                },
            }
        );
    }
}

#[test]
fn recover_resends_an_unknown_attempt_only_to_its_own_target() {
    assert_eq!(recover(None), RecoverStep::NotSent);
    assert_eq!(
        recover(Some(attempt(AttemptState::Unknown))),
        RecoverStep::Send(first_send())
    );
    let chosen = RecordedAttempt {
        rerun_by: Some("jun".to_owned()),
        ..attempt(AttemptState::Unknown)
    };
    assert_eq!(
        recover(Some(chosen)),
        RecoverStep::RerunChosen { attempt: 3 }
    );
    assert_eq!(
        recover(Some(attempt(AttemptState::NotStarted))),
        RecoverStep::Done(PlacedOutcome::NotStarted {
            attempt: 3,
            message: "not started".to_owned(),
            refused: None,
        })
    );
    let started = RecordedAttempt {
        thread_id: Some("t1".to_owned()),
        ..attempt(AttemptState::Started)
    };
    assert_eq!(
        recover(Some(started)),
        RecoverStep::Done(PlacedOutcome::Started {
            attempt: 3,
            thread_id: "t1".to_owned(),
            run_id: None,
        })
    );
}

/// Review r2 P1: placer A's send is admitted (or fenced full) on the target and its answer is lost;
/// after a failover placer B recovers the same unknown attempt from the shared record and resends
/// it. The target, storing rows by key, must find A's row: B's copy never starts a second launch.
#[test]
fn a_resend_from_another_placer_after_failover_finds_the_first_placers_row() {
    use crate::admission::{AdmitContext, AdmitDecision, Reservation, admit};
    use std::collections::BTreeMap;

    let free = AdmitContext {
        now_ms: 1_790_000_000_000,
        watermark_ms: 0,
        placer_rows: 0,
        cordoned: false,
        pending: 0,
        live: 0,
        max_threads: None,
    };
    let full = AdmitContext {
        max_threads: Some(0),
        ..free
    };
    for (first, then_free) in [(free, free), (full, free)] {
        // The target's rows, looked up by the key a send carries (the host's store).
        let mut rows: BTreeMap<PlacementKey, Reservation> = BTreeMap::new();
        let RecoverStep::Send(from_a) = recover(Some(attempt(AttemptState::Unknown))) else {
            panic!("an unknown attempt is resent");
        };
        match admit(
            rows.get(&from_a.key),
            from_a.key.clone(),
            "node-a",
            "digest-1",
            &first,
        ) {
            AdmitDecision::Admitted(row) | AdmitDecision::RefusedFenced(row) => {
                rows.insert(row.key.clone(), row);
            }
            other => panic!("unexpected {other:?}"),
        }
        // A's answer was lost; B recovers the same attempt from the record.
        let RecoverStep::Send(from_b) = recover(Some(attempt(AttemptState::Unknown))) else {
            panic!("an unknown attempt is resent");
        };
        assert_eq!(from_b, from_a);
        let again = admit(
            rows.get(&from_b.key),
            from_b.key.clone(),
            "node-b",
            "digest-1",
            &then_free,
        );
        let AdmitDecision::Known(row) = again else {
            panic!("B's resend must be answered from A's row, got {again:?}");
        };
        assert_eq!(row.placer, "node-a");
    }
}
