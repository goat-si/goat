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

    let frame = HostFrame::TerminalStatus {
        sub_id: "sub".to_owned(),
        terminal_id: "t1".to_owned(),
        status: TerminalWireStatus::Exited,
        live: false,
        exit_code: Some(0),
        signal: None,
    };
    let value = serde_json::to_value(&frame).expect("frame");
    assert_eq!(value["type"], "terminal_status");
    assert_eq!(value["subId"], "sub");
    assert_eq!(value["exitCode"], 0);
    assert!(value.get("signal").is_none());
    let back: HostFrame = serde_json::from_value(value).expect("frame back");
    assert_eq!(back, frame);

    let frame = HostFrame::TerminalResume {
        sub_id: "sub".to_owned(),
        terminal_id: "t1".to_owned(),
        cursor: TerminalCursor {
            epoch: 3,
            position: 40,
        },
        resumed: true,
    };
    let value = serde_json::to_value(&frame).expect("resume frame");
    assert_eq!(value["type"], "terminal_resume");
    let back: HostFrame = serde_json::from_value(value).expect("resume frame back");
    assert_eq!(back, frame);
}
