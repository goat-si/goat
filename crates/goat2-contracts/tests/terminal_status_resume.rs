//! Round-trip for the terminal status and resume frames (Part 8-03 §3.3).

use goat2_contracts::HostFrame;
use goat2_contracts::terminal::{
    TerminalCursor, TerminalResumeEvent, TerminalStatusEvent, TerminalWireStatus,
};

#[test]
fn status_and_resume_events_roundtrip_on_the_wire() {
    let status = TerminalStatusEvent {
        terminal_id: "t1".to_owned(),
        status: TerminalWireStatus::Running,
        live: true,
        exit_code: None,
        signal: None,
        program_state: None,
    };
    let value = serde_json::to_value(&status).expect("status");
    assert_eq!(value["terminalId"], "t1");
    assert_eq!(value["status"], "running");
    assert!(value.get("exitCode").is_none());
    let back: TerminalStatusEvent = serde_json::from_value(value).expect("status back");
    assert_eq!(back, status);

    let resume = TerminalResumeEvent {
        terminal_id: "t1".to_owned(),
        cursor: TerminalCursor {
            epoch: 3,
            position: 40,
        },
        resumed: true,
    };
    let value = serde_json::to_value(&resume).expect("resume");
    assert_eq!(value["cursor"]["epoch"], 3);
    assert_eq!(value["resumed"], true);
    let back: TerminalResumeEvent = serde_json::from_value(value).expect("resume back");
    assert_eq!(back, resume);
}

#[test]
fn terminal_protocol_optional_snapshots_round_trip() {
    use serde_json::json;
    for value in [
        json!({"type":"terminal_resized","subId":"s","terminalId":"t1","cols":80,"rows":24}),
        json!({"type":"terminal_resized","subId":"s","terminalId":"t1","cols":80,"rows":24,"leads":false}),
        json!({"type":"terminal_status","subId":"s","terminalId":"t1","status":"running","live":true}),
        json!({"type":"terminal_status","subId":"s","terminalId":"t1","status":"running","live":true,
            "programState":{"state":"blocked","blockedKind":"auth","revision":3,"title":"Login","message":"Continue"}}),
    ] {
        let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(frame).unwrap(), value);
    }
}
