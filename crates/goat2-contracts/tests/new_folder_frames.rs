//! New folder frames: `workspace_create_directory` (the Files tree) and `create_directory` (Add
//! project's folder browser) are closed, bounded and keyed like every command.

use goat2_contracts::{ClientFrame, CommandValue};
use serde_json::{Value, json};

fn parse(frame: Value) -> Result<ClientFrame, serde_json::Error> {
    serde_json::from_value(frame)
}

#[test]
fn a_workspace_new_folder_names_its_thread_and_a_bounded_path() {
    let ok = json!({"type":"workspace_create_directory","reqId":"r","clientRequestId":"c",
        "cwd":"/repo","threadId":"t1","relativePath":"src/new"});
    let frame = parse(ok.clone()).unwrap();
    assert_eq!(frame.client_request_id(), Some("c"));
    assert_eq!(serde_json::to_value(&frame).unwrap(), ok, "round trip");
    let mut remote = ok.clone();
    remote["machine"] = json!({"nodeId":"cc-07","name":"cc-07"});
    assert!(parse(remote).is_ok());
    for (field, value) in [
        ("relativePath", json!("")),
        ("relativePath", json!("a\u{0}b")),
        ("relativePath", json!("x".repeat(5000))),
        ("extra", json!(true)),
        ("threadId", Value::Null),
    ] {
        let mut bad = ok.clone();
        bad[field] = value;
        assert!(parse(bad).is_err(), "{field}");
    }
    let mut no_thread = ok;
    no_thread.as_object_mut().unwrap().remove("threadId");
    assert!(
        parse(no_thread).is_err(),
        "a save's rule: the thread picks the folder"
    );
}

#[test]
fn a_browsed_new_folder_takes_a_trimmed_parent_and_one_bounded_name() {
    let ok = json!({"type":"create_directory","reqId":"r","clientRequestId":"c",
        "parentPath":"  ~/Developer/  ","name":"new-app","machine":{"nodeId":"cc-07","name":"Studio"}});
    let frame = parse(ok.clone()).unwrap();
    assert_eq!(frame.client_request_id(), Some("c"));
    let ClientFrame::CreateDirectory {
        parent_path,
        name,
        machine,
        ..
    } = frame
    else {
        panic!("create_directory");
    };
    assert_eq!(parent_path, "~/Developer/");
    assert_eq!(name, "new-app");
    assert_eq!(machine.unwrap().node_id, "cc-07");
    for (field, value) in [
        ("parentPath", json!("   ")),
        ("parentPath", json!("x".repeat(600))),
        ("name", json!("")),
        ("name", json!("n".repeat(256))),
        ("name", json!("a\u{0}")),
        ("partialPath", json!("~/")),
    ] {
        let mut bad = ok.clone();
        bad[field] = value;
        assert!(parse(bad).is_err(), "{field}");
    }
    let mut no_name = ok;
    no_name.as_object_mut().unwrap().remove("name");
    assert!(parse(no_name).is_err());
}

#[test]
fn the_answers_carry_the_made_folder() {
    let value: CommandValue = serde_json::from_value(json!({
        "workspaceDirectoryCreated": {"relativePath": "src/new"},
        "directoryCreated": {"name": "new-app", "fullPath": "/Users/dev/new-app"}
    }))
    .unwrap();
    assert_eq!(
        value.workspace_directory_created.unwrap().relative_path,
        "src/new"
    );
    assert_eq!(
        value.directory_created.unwrap().full_path,
        "/Users/dev/new-app"
    );
}
