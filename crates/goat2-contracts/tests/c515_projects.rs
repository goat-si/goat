//! C5-15: project commands for the UI (`create_project`, `update_project`, `delete_project`,
//! `open_project_folder`). Closed frames with the fixed non-echoing refusal, the field rules of the
//! agent's `project.*` inputs, and absent-only `CommandValue` answers.

use std::path::{Path, PathBuf};

use goat2_contracts::{ClientFrame, CommandValue};
use serde_json::{Map, Value, json};

const SENTINEL: &str = "SECRET_SENTINEL";
const FRAMES: [&str; 4] = [
    "create_project",
    "update_project",
    "delete_project",
    "open_project_folder",
];

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn read(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn dir(name: &str) -> Vec<(String, Value)> {
    let mut out: Vec<_> = std::fs::read_dir(fixtures().join(name))
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            (path.display().to_string(), read(&path))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn validator() -> jsonschema::Validator {
    jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<ClientFrame>()).unwrap()
}

fn decode(value: Value) -> Result<ClientFrame, String> {
    serde_json::from_value(value).map_err(|e| e.to_string())
}

/// The input's fields laid flat in a frame of type ty.
fn framed(ty: &str, input: &Value) -> Value {
    let mut frame = Map::new();
    frame.insert("type".into(), json!(ty));
    frame.insert("reqId".into(), json!("r"));
    frame.insert("clientRequestId".into(), json!("c"));
    for (k, v) in input.as_object().unwrap() {
        frame.insert(k.clone(), v.clone());
    }
    Value::Object(frame)
}

#[test]
fn project_frames_round_trip_are_closed_and_never_echo() {
    let schema = validator();
    for name in FRAMES {
        let frame = read(&fixtures().join(format!("client_frame/{name}.json")));
        let parsed = decode(frame.clone()).unwrap();
        assert_eq!(parsed.client_request_id(), Some("example"), "{name}");
        assert_eq!(serde_json::to_value(&parsed).unwrap(), frame, "{name}");
        assert!(schema.is_valid(&frame), "{name}");

        let mut extra = frame.clone();
        extra["extra"] = json!(SENTINEL);
        assert_eq!(decode(extra.clone()).unwrap_err(), "invalid client frame");
        assert!(!schema.is_valid(&extra), "{name}");

        // A malformed value in the frame's own field is refused without quoting it.
        let field = match name {
            "create_project" => "title",
            "open_project_folder" => "workspaceRoot",
            _ => "projectId",
        };
        let mut wrong = frame.clone();
        wrong[field] = json!({ "x": SENTINEL });
        assert_eq!(decode(wrong.clone()).unwrap_err(), "invalid client frame");
        assert!(!schema.is_valid(&wrong), "{name}");
    }
}

/// Every input the agent's project tool takes or refuses is taken or refused the same way in the
/// frame, so the frame invents no bounds of its own. The input's own retry key is left out: the
/// frame's clientRequestId is the key (C5-5 bounds, c55_ids.rs).
#[test]
fn frames_take_the_project_input_rules() {
    let schema = validator();
    for (input_root, ty) in [
        ("project_create_input", "create_project"),
        ("project_update_input", "update_project"),
        ("project_delete_input", "delete_project"),
    ] {
        for (path, mut input) in dir(input_root) {
            input.as_object_mut().unwrap().remove("clientRequestId");
            let frame = framed(ty, &input);
            let parsed = decode(frame.clone()).unwrap_or_else(|e| panic!("{path}: {e}"));
            assert_eq!(serde_json::to_value(parsed).unwrap(), frame, "{path}");
            assert!(schema.is_valid(&frame), "{path}");
        }
        let invalid = dir(&format!("invalid/{input_root}"));
        assert!(!invalid.is_empty(), "{input_root}");
        for (path, input) in invalid {
            if input.get("clientRequestId").is_some() {
                continue;
            }
            let frame = framed(ty, &input);
            assert_eq!(
                decode(frame.clone()).unwrap_err(),
                "invalid client frame",
                "{path}"
            );
            assert!(!schema.is_valid(&frame), "{path}");
        }
    }
}

#[test]
fn nullability_follows_the_project_inputs() {
    let schema = validator();
    let base = |ty: &str| match ty {
        "create_project" => json!({"type":ty,"reqId":"r","clientRequestId":"c","title":"t"}),
        "open_project_folder" => {
            json!({"type":ty,"reqId":"r","clientRequestId":"c","workspaceRoot":"/w"})
        }
        _ => json!({"type":ty,"reqId":"r","clientRequestId":"c","projectId":"p"}),
    };
    // update_project: null clears these (ProjectUpdateInput present_nullable) and stays on the wire.
    for field in [
        "defaultModelSelection",
        "projectIcon",
        "faviconPath",
        "defaultThreadEnvMode",
    ] {
        let mut frame = base("update_project");
        frame[field] = Value::Null;
        let parsed = decode(frame.clone()).unwrap_or_else(|e| panic!("{field}: {e}"));
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame, "{field}");
        assert!(schema.is_valid(&frame), "{field}");
    }
    // create_project: a null default model reads as none, as in ProjectCreateInput.
    let mut create = base("create_project");
    create["defaultModelSelection"] = Value::Null;
    assert_eq!(
        serde_json::to_value(decode(create).unwrap()).unwrap(),
        base("create_project")
    );
    // Absent-only fields refuse null.
    for (ty, field) in [
        ("create_project", "title"),
        ("create_project", "workspaceRoot"),
        ("create_project", "createWorkspaceRootIfMissing"),
        ("create_project", "scripts"),
        ("update_project", "title"),
        ("update_project", "workspaceRoot"),
        ("update_project", "autoPull"),
        ("update_project", "scripts"),
        ("update_project", "pinned"),
        ("update_project", "archived"),
        ("delete_project", "force"),
        ("open_project_folder", "workspaceRoot"),
    ] {
        let mut frame = base(ty);
        frame[field] = Value::Null;
        assert_eq!(
            decode(frame.clone()).unwrap_err(),
            "invalid client frame",
            "{ty} {field}"
        );
        assert!(!schema.is_valid(&frame), "{ty} {field}");
    }
}

#[test]
fn project_command_values_are_absent_only() {
    assert_eq!(
        serde_json::to_value(CommandValue::default()).unwrap(),
        json!({})
    );
    for field in ["projectCreated", "project", "projectOpened"] {
        let mut value = json!({});
        value[field] = Value::Null;
        assert!(
            serde_json::from_value::<CommandValue>(value).is_err(),
            "{field}"
        );
    }
    let opened = read(&fixtures().join("host_frame/command_result_project_opened.json"));
    let value: CommandValue = serde_json::from_value(opened["value"].clone()).unwrap();
    let opened = value.project_opened.unwrap();
    assert!(opened.created);
    assert_eq!(opened.project.title.as_str(), "notes");
}

#[test]
fn project_files_limit_receipts_and_scripts_on_read() {
    use goat2_contracts::{GoatProjectFile, ProjectsFile, codegen::schema_value};

    let mut file = read(&fixtures().join("projects_file/receipts.json"));
    let receipt = &file["receipts"][0];
    file["receipts"] = Value::Array(
        (0..201)
            .map(|i| {
                let mut r = receipt.clone();
                r["clientRequestId"] = json!(format!("k{i}"));
                r
            })
            .collect(),
    );
    let schema = jsonschema::validator_for(&schema_value::<ProjectsFile>()).unwrap();
    assert!(!schema.is_valid(&file));
    assert!(serde_json::from_value::<ProjectsFile>(file.clone()).is_err());
    file["receipts"].as_array_mut().unwrap().pop();
    assert!(schema.is_valid(&file));
    assert!(serde_json::from_value::<ProjectsFile>(file).is_ok());

    let scripts = (0..51)
        .map(|i| json!({"name":format!("S{i}"),"command":"c"}))
        .collect::<Vec<_>>();
    let mut config = json!({"scripts":scripts});
    let schema = jsonschema::validator_for(&schema_value::<GoatProjectFile>()).unwrap();
    assert!(!schema.is_valid(&config));
    assert!(serde_json::from_value::<GoatProjectFile>(config.clone()).is_err());
    config["scripts"].as_array_mut().unwrap().pop();
    assert!(schema.is_valid(&config));
    assert!(serde_json::from_value::<GoatProjectFile>(config).is_ok());
}
