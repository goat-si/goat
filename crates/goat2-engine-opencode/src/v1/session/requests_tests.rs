use serde_json::{Value, json};

use super::{approval_body, format_approval};

/// The card body of a permission request, with the tool call it names.
fn body(request: Value, tracked: Option<Value>) -> Value {
    let approval = format_approval(&request, tracked.as_ref());
    Value::Object(approval_body("key", &request, &approval))
}

fn tool(name: &str, input: Value) -> Option<Value> {
    Some(json!({"type": "tool", "callID": "call-7", "tool": name, "state": {"input": input}}))
}

fn decisions(body: &Value) -> Vec<&str> {
    body["options"]
        .as_array()
        .map(|options| {
            options
                .iter()
                .filter_map(|option| option["decision"].as_str())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_command_approval_shows_the_whole_command_and_its_answers() {
    let request = json!({"id": "per_1", "permission": "bash", "patterns": ["rm *"], "metadata": {}, "tool": {"callID": "call-7"}});
    let body = body(request, tool("bash", json!({"command": "rm -rf /secret"})));
    assert_eq!(body["requestKind"], "command");
    assert_eq!(body["prompt"], "rm -rf /secret");
    assert_eq!(body["reason"], "Tool: bash; call call-7");
    assert_eq!(body["exact"], true);
    assert_eq!(decisions(&body), ["accept", "acceptForSession", "decline"]);
}

#[test]
fn a_file_approval_shows_its_target() {
    let edit = json!({"id": "per_1", "permission": "edit", "patterns": ["src/a.rs"], "tool": {"callID": "call-7"}});
    let shown = body(
        edit,
        tool(
            "edit",
            json!({"filePath": "/w/src/a.rs", "oldString": "a", "newString": "b"}),
        ),
    );
    assert_eq!(shown["requestKind"], "file-change");
    assert_eq!(shown["prompt"], "Edit /w/src/a.rs");
    assert_eq!(shown["exact"], true);
    // A request of a session without a tracked call has only its patterns.
    let read = json!({"id": "per_2", "permission": "read", "patterns": [".env"]});
    let shown = body(read, None);
    assert_eq!(shown["requestKind"], "file-read");
    assert_eq!(shown["prompt"], "Read .env");
}

#[test]
fn an_opaque_permission_keeps_its_fixed_copy_and_is_never_exact() {
    let body = body(
        json!({"id": "per_2", "permission": "edit", "patterns": ["*"]}),
        None,
    );
    assert_eq!(body["prompt"], "OpenCode edit approval");
    assert!(body.get("reason").is_none());
    assert!(body.get("exact").is_none());
}

#[test]
fn goat_screen_runners_get_fixed_copy_and_are_never_cached() {
    let direct = format_approval(
        &json!({"id": "per_3", "permission": "goat_goat_screen_run", "metadata": {}}),
        None,
    );
    assert!(direct.is_screen && direct.non_cacheable);
    assert_eq!(direct.summary, "Screen tool");
    assert_eq!(
        direct.reason.as_deref(),
        Some("Tool: goat.goat_screen_run; call per_3")
    );
    let dispatched = format_approval(
        &json!({"id": "per_4", "permission": "goat_goat_call", "metadata": {"toolName": "goat_goat_call", "path": "screen.run"}}),
        None,
    );
    assert!(dispatched.is_screen);
    assert_eq!(
        dispatched.reason.as_deref(),
        Some("Tool: goat.goat_call (screen.run); call per_4")
    );
    let other = format_approval(
        &json!({"id": "per_5", "permission": "goat_goat_run", "metadata": {"toolName": "goat_goat_run"}}),
        None,
    );
    assert!(!other.is_screen && other.non_cacheable);
}

#[test]
fn goat_tools_never_show_their_input_nor_offer_a_session_grant() {
    for (permission, input) in [
        ("goat_goat_screen_run", json!({"code": "secret plan"})),
        (
            "goat_goat_run",
            json!({"command": "secret plan", "path": "secret plan"}),
        ),
    ] {
        let request = json!({"id": "per_6", "permission": permission, "patterns": ["secret plan"], "tool": {"callID": "call-7"}});
        let body = body(request, tool(permission, input));
        assert!(!body.to_string().contains("secret plan"), "{body}");
        assert!(body.get("exact").is_none());
        assert_eq!(decisions(&body), ["accept", "decline"]);
    }
}

#[test]
fn an_unknown_permission_name_is_cleaned_before_it_is_shown() {
    let name = format!("x\u{1b}[2K\n{}", "long ".repeat(500));
    let body = body(json!({"id": "per_7", "permission": name}), None);
    let prompt = body["prompt"].as_str().unwrap();
    assert!(
        !prompt.contains(['\u{1b}', '\n']) && prompt.len() < 200,
        "{prompt:?}"
    );
}
