//! Lane RP (owner P0 2026-12-07): Add project on another machine. `browse_directory`,
//! `open_project_folder` and `create_project` take an optional closed `machine`; the relaying host fills in
//! `MachineNewThreadOptions.addProject`.

use goat2_contracts::{ClientFrame, MachineNewThreadOptions, MachineRef};
use serde_json::json;

fn machine() -> MachineRef {
    serde_json::from_value(json!({ "nodeId": "cc-07", "name": "cc-07" })).unwrap()
}

fn parse(value: serde_json::Value) -> Result<ClientFrame, serde_json::Error> {
    serde_json::from_value(value)
}

#[test]
fn browse_open_and_create_carry_an_optional_machine_and_round_trip() {
    let frames = [
        json!({"type":"browse_directory","reqId":"r","clientRequestId":"c","partialPath":"~/","machine":{"nodeId":"cc-07","name":"cc-07"}}),
        json!({"type":"open_project_folder","reqId":"r","clientRequestId":"c","workspaceRoot":"/home/u/app","machine":{"nodeId":"cc-07","name":"cc-07"}}),
        json!({"type":"create_project","reqId":"r","clientRequestId":"c","title":"app","workspaceRoot":"/home/u/app","createWorkspaceRootIfMissing":true,"machine":{"nodeId":"cc-07","name":"cc-07"}}),
    ];
    for raw in frames {
        let frame = parse(raw.clone()).unwrap_or_else(|e| panic!("{raw}: {e}"));
        let got = match &frame {
            ClientFrame::BrowseDirectory { machine, .. }
            | ClientFrame::OpenProjectFolder { machine, .. }
            | ClientFrame::CreateProject { machine, .. } => machine.clone(),
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(got, Some(machine()));
        assert_eq!(serde_json::to_value(&frame).unwrap(), raw);
    }
}

#[test]
fn without_machine_the_frames_are_unchanged_for_this_host() {
    let frame =
        parse(json!({"type":"create_project","reqId":"r","clientRequestId":"c","title":"app"}))
            .unwrap();
    let ClientFrame::CreateProject {
        machine,
        workspace_root,
        ..
    } = frame
    else {
        panic!()
    };
    assert_eq!(machine, None);
    assert_eq!(workspace_root, None);
    let frame = parse(json!({"type":"open_project_folder","reqId":"r","clientRequestId":"c","workspaceRoot":"/a"})).unwrap();
    assert!(matches!(
        frame,
        ClientFrame::OpenProjectFolder { machine: None, .. }
    ));
    let frame = parse(
        json!({"type":"browse_directory","reqId":"r","clientRequestId":"c","partialPath":"~/"}),
    )
    .unwrap();
    assert!(matches!(
        frame,
        ClientFrame::BrowseDirectory { machine: None, .. }
    ));
}

#[test]
fn a_malformed_machine_is_refused_like_any_closed_field() {
    for machine in [
        json!(null),
        json!({"nodeId":"cc-07"}),
        json!({"nodeId":"cc-07","name":"x","extra":1}),
        json!("cc-07"),
    ] {
        for mut raw in [
            json!({"type":"browse_directory","reqId":"r","clientRequestId":"c","partialPath":"~/"}),
            json!({"type":"open_project_folder","reqId":"r","clientRequestId":"c","workspaceRoot":"/a"}),
            json!({"type":"create_project","reqId":"r","clientRequestId":"c","title":"a"}),
        ] {
            raw["machine"] = machine.clone();
            assert!(parse(raw.clone()).is_err(), "{raw} must be refused");
        }
    }
    // update_project and delete_project stay this host's only.
    assert!(parse(json!({"type":"update_project","reqId":"r","clientRequestId":"c","projectId":"p","machine":{"nodeId":"cc-07","name":"cc-07"}})).is_err());
}

#[test]
fn new_thread_options_read_without_add_project_and_carry_it_when_relayed() {
    let older: MachineNewThreadOptions =
        serde_json::from_value(json!({"projects":[],"providers":[],"worktreeProjectIds":[]}))
            .unwrap();
    assert!(!older.add_project);
    let relayed: MachineNewThreadOptions = serde_json::from_value(
        json!({"projects":[],"providers":[],"worktreeProjectIds":[],"addProject":true}),
    )
    .unwrap();
    assert!(relayed.add_project);
    assert_eq!(
        serde_json::to_value(&older).unwrap(),
        json!({"projects":[],"providers":[],"worktreeProjectIds":[]})
    );
}
