//! backlog P1.md:318 (marker half): `TurnCheckpoint.reverted` and host status
//! `checkpointRevertMarkers` are omitted when false, so older hosts and clients read the same wire.

use goat2_contracts::TurnCheckpoint;
use serde_json::json;

#[test]
fn reverted_is_omitted_when_false_and_round_trips_when_true() {
    let base = json!({"turn": 2, "runId": "run-2", "status": "ready", "capturedAt": "2026-12-05T00:00:00Z"});
    let plain: TurnCheckpoint = serde_json::from_value(base.clone()).unwrap();
    assert!(
        !plain.reverted,
        "a host before the field sends none: not reverted"
    );
    assert_eq!(serde_json::to_value(&plain).unwrap(), base);

    let mut marked = base.clone();
    marked["reverted"] = json!(true);
    let parsed: TurnCheckpoint = serde_json::from_value(marked.clone()).unwrap();
    assert!(parsed.reverted);
    assert_eq!(serde_json::to_value(&parsed).unwrap(), marked);
}

#[test]
fn host_status_checkpoint_revert_markers_is_omitted_when_false() {
    let files = goat2_contracts::codegen::render_typescript().unwrap();
    let turn = &files["packages/contracts-rs/src/generated/TurnCheckpoint.ts"];
    assert!(turn.contains("reverted?: boolean"), "{turn}");
    let frame = &files["packages/contracts-rs/src/generated/HostFrame.ts"];
    assert!(
        frame.contains("checkpointRevertMarkers?: boolean"),
        "{frame}"
    );
}
