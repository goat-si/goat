//! Wave 21-R R1: when a start hold ends, and resend cards after an unknown outcome.

use super::*;

const HOLD_CARD: &str = r#"{"type":"card_changed","card":{"id":"t","status":"running","activeRunId":"r1","startHold":{"runId":"r1","reason":"unowned_turn","nativeTurnId":"nt-1"}}}"#;
const STARTED: &str =
    r#"{"type":"run.started","runId":"r1","inputIds":["i1"],"at":"2026-12-22T01:00:00Z"}"#;

fn projector(events: &[&str]) -> ThreadControlFoldProjector {
    let mut projector = ThreadControlFoldProjector::new();
    for event in events {
        projector.apply_event_json(event).expect("event");
    }
    projector
}

#[test]
fn run_started_for_the_held_run_keeps_the_hold_in_either_arrival_order() {
    for events in [[STARTED, HOLD_CARD], [HOLD_CARD, STARTED]] {
        let snapshot = projector(&events).snapshot();
        let hold = snapshot.start_hold.expect("the run still waits");
        assert!(hold.is_active);
        assert_eq!(hold.stoppable_native_turn_id.as_deref(), Some("nt-1"));
        assert_eq!(
            snapshot.switch_blocker.primary_kind,
            SwitchBlockerKind::StartHold
        );
    }
}

#[test]
fn run_started_for_another_run_clears_the_hold() {
    let snapshot = projector(&[
        HOLD_CARD,
        r#"{"type":"run.started","runId":"r2","inputIds":[],"at":"2026-12-22T01:00:01Z"}"#,
    ])
    .snapshot();
    assert!(snapshot.start_hold.is_none());
}

#[test]
fn the_hold_ends_when_the_engine_takes_the_held_run() {
    for ended in [
        r#"{"type":"run.accepted","runId":"r1"}"#,
        r#"{"type":"input.delivered","inputId":"i1","runId":"r1","as":"turn","outcome":"accepted"}"#,
        r#"{"type":"run.finished","runId":"r1","outcome":"interrupted","at":"2026-12-22T01:00:02Z"}"#,
    ] {
        let snapshot = projector(&[STARTED, HOLD_CARD, ended]).snapshot();
        assert!(snapshot.start_hold.is_none(), "{ended}");
    }
    for unrelated in [
        r#"{"type":"run.accepted","runId":"r0"}"#,
        r#"{"type":"input.delivered","inputId":"s1","runId":"r1","as":"steer","outcome":"accepted"}"#,
    ] {
        let snapshot = projector(&[STARTED, HOLD_CARD, unrelated]).snapshot();
        assert!(snapshot.start_hold.is_some(), "{unrelated}");
    }
}

#[test]
fn unknown_outcome_after_the_engine_took_the_run_keeps_one_resend_card() {
    for outcome in ["unknown", "known_unknown", "some_future_outcome"] {
        let finished = format!(
            r#"{{"type":"run.finished","runId":"r1","outcome":"{outcome}","at":"2026-12-22T01:00:02Z"}}"#
        );
        let mut projector = projector(&[
            r#"{"type":"input.accepted","inputId":"i1","text":"ship","mode":"followup","from":{"kind":"user"}}"#,
            STARTED,
            r#"{"type":"run.accepted","runId":"r1"}"#,
            &finished,
        ]);
        let snapshot = projector.snapshot();
        assert_eq!(snapshot.open_resend_items.len(), 1, "{outcome}");
        let card = &snapshot.open_resend_items[0];
        assert_eq!(card.request_id, "resend:r1");
        assert_eq!(card.run_id.as_deref(), Some("r1"));
        assert!(card.held_inputs.is_empty(), "the engine already has i1");
        assert!(snapshot.visible_queued_inputs.is_empty());
        assert_eq!(
            snapshot.switch_blocker.primary_kind,
            SwitchBlockerKind::UnconfirmedResend
        );

        // The next run does not remove the card. Only the answer does.
        projector
            .apply_event_json(
                r#"{"type":"run.started","runId":"r2","inputIds":[],"at":"2026-12-22T01:00:03Z"}"#,
            )
            .unwrap();
        assert_eq!(projector.snapshot().open_resend_items.len(), 1);
        projector
            .apply_event_json(
                r#"{"type":"request.resolved","requestId":"resend:r1","outcome":"drop"}"#,
            )
            .unwrap();
        assert!(projector.snapshot().open_resend_items.is_empty());
    }
    for outcome in ["completed", "failed", "interrupted"] {
        let finished = format!(
            r#"{{"type":"run.finished","runId":"r1","outcome":"{outcome}","at":"2026-12-22T01:00:02Z"}}"#
        );
        let snapshot = projector(&[
            STARTED,
            r#"{"type":"run.accepted","runId":"r1"}"#,
            &finished,
        ])
        .snapshot();
        assert!(snapshot.open_resend_items.is_empty(), "{outcome}");
    }
}
