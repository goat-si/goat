use super::*;
use crate::policy::{Disposition, RuntimePolicy};
use goat2_contracts::RuntimeMode;

fn question_request() -> Value {
    json!({
        "sessionId": "s",
        "toolCall": {"toolCallId": "interaction_1", "title": "Which file?"},
        "options": [
            {"optionId": "a", "name": "Alpha", "kind": "allow_once"},
            {"optionId": "b", "name": "Beta", "kind": "allow_once"}
        ]
    })
}

#[test]
fn interaction_requests_are_questions() {
    let request = question_request();
    assert!(approval_options(&request).is_empty());
    let question = user_input_question(&request).unwrap();
    assert_eq!(question.header, "Question");
    assert_eq!(question.question, "Which file?");
    assert_eq!(question.options[1].label, "Beta");
    let answers = |v: Value| v.as_object().unwrap().clone();
    assert_eq!(
        user_input_response(&request, &answers(json!({"interaction_1": "b"}))),
        Some(json!({"outcome": {"outcome": "selected", "optionId": "b"}}))
    );
    assert_eq!(
        user_input_response(&request, &answers(json!({"interaction_1": ["Alpha"]}))),
        Some(json!({"outcome": {"outcome": "selected", "optionId": "a"}}))
    );
    assert_eq!(
        user_input_response(&request, &answers(json!({"interaction_1": "zzz"}))),
        None
    );
}

#[test]
fn approval_choices_carry_the_security_warning() {
    let request = json!({"toolCall": {"toolCallId": "t1"}, "options": [
        {"optionId": "once", "kind": "allow_once", "name": "Allow"},
        {"optionId": "always", "kind": "allow_always", "name": "Always", "_meta": {"agy.security.warning": {"title": "T", "message": " Runs any shell command "}}},
        {"optionId": "no", "kind": "reject_once", "name": "Deny"}
    ]});
    let options = approval_options(&request);
    assert_eq!(
        options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(),
        ["Allow once", "Allow for this thread", "Deny", "Cancel"]
    );
    assert_eq!(
        options[1].warning.as_deref(),
        Some("Runs any shell command")
    );
}

#[test]
fn ask_question_titles_become_the_question() {
    let request = json!({"mode": "form", "message": "2 questions", "requestedSchema": {"type": "object", "properties": {
        "q1": {"type": "string", "title": "Which color?", "enum": ["red", "blue"]},
        "q2": {"type": "string", "title": "Why?", "description": "Explain"}
    }}});
    let questions = vec![
        UserInputQuestion {
            id: "q1".into(),
            header: "q1".into(),
            question: "2 questions".into(),
            options: vec![],
            multi_select: None,
            allow_custom_answer: None,
            initial_answer: None,
            required: None,
        },
        UserInputQuestion {
            id: "q2".into(),
            header: "q2".into(),
            question: "2 questions".into(),
            options: vec![],
            multi_select: None,
            allow_custom_answer: None,
            initial_answer: None,
            required: None,
        },
    ];
    let out = elicitation_questions(&request, questions);
    assert_eq!(out[0].header, "Question 1");
    assert_eq!(out[0].question, "Which color?");
    assert_eq!(out[1].header, "q2");
}

#[test]
fn screen_identity_survives_bounding_and_projection() {
    for input in [
        json!({"code":format!("SOURCE_CANARY{}", "x".repeat(100_000))}),
        json!({"ServerName":"goat", "ToolName":"goat_call", "Arguments":{"path":"surface.call", "args":{"path":"screen.run", "args":{"code":format!("SOURCE_CANARY{}", "x".repeat(100_000))}}}}),
    ] {
        let title = if input.get("ServerName").is_some() {
            "MCP Tool goat_call"
        } else {
            "Run mcp_goat_goat_screen_run?"
        };
        let normalized = normalize_session_update(json!({"sessionId":"s", "update":{
            "sessionUpdate":"tool_call", "toolCallId":"c", "title":title, "name":"generic",
            "rawInput":input, "rawOutput":"OUTPUT_CANARY"
        }}));
        let mut state = crate::items::ToolState::default();
        state.merge(&normalized["update"]);
        let body = crate::items::tool_body(&state);
        let goat2_contracts::TurnItemBody::DynamicTool {
            tool_name, input, ..
        } = body
        else {
            panic!("dynamic tool")
        };
        assert!(goat2_contracts::is_screen_tool_call(
            tool_name.as_deref(),
            &input
        ));
        assert!(!input.to_string().contains("SOURCE_CANARY"));
    }
}

#[test]
fn normalize_session_update_preserves_safe_cell_title_and_lineage_while_stripping_code() {
    let code_update = normalize_session_update(json!({
        "sessionId": "s",
        "update": {
            "sessionUpdate": "tool_call",
            "toolCallId": "c-code",
            "title": "Run mcp_goat_goat_run?",
            "rawInput": {
                "title": "Fetch open PRs",
                "lineageId": "lin-9",
                "reset": true,
                "code": "SOURCE_CANARY_CODE()"
            }
        }
    }));
    assert_eq!(code_update["update"]["name"], "goat_run");
    assert_eq!(code_update["update"]["title"], "Fetch open PRs");
    assert_eq!(
        code_update["update"]["rawInput"],
        json!({
            "path": "code.run",
            "title": "Fetch open PRs",
            "lineageId": "lin-9",
            "reset": true
        })
    );
    assert!(!code_update.to_string().contains("SOURCE_CANARY_CODE"));

    let screen_update = normalize_session_update(json!({
        "sessionId": "s",
        "update": {
            "sessionUpdate": "tool_call",
            "toolCallId": "c-screen",
            "title": "Run mcp_goat_goat_screen_run?",
            "rawInput": {
                "title": "Inspect login dialog",
                "code": "SOURCE_CANARY_SCREEN()"
            }
        }
    }));
    assert_eq!(screen_update["update"]["name"], "goat_screen_run");
    assert_eq!(screen_update["update"]["title"], "goat_screen_run");
    assert_eq!(
        screen_update["update"]["rawInput"],
        json!({"path": "screen.run", "title": "Inspect login dialog"})
    );
    assert!(!screen_update.to_string().contains("SOURCE_CANARY_SCREEN"));
    let mut state = crate::items::ToolState::default();
    state.merge(&screen_update["update"]);
    assert!(state.is_screen);
    assert_eq!(state.cell_title.as_deref(), Some("Inspect login dialog"));
}

#[test]
fn normalize_session_update_never_rewrites_execute_or_shell_commands_into_goat_run_or_screen() {
    for (label, update) in [
        (
            "execute_free_text_goat_run",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "c1",
                "kind": "execute",
                "title": "Run echo goat_run && rm -rf /",
                "rawInput": {"CommandLine": "echo goat_run && rm -rf /"}
            }),
        ),
        (
            "execute_bare_goat_run",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "c2",
                "kind": "execute",
                "title": "goat_run",
                "rawInput": {"command": "goat_run"}
            }),
        ),
        (
            "execute_bare_code_run",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "c3",
                "kind": "execute",
                "title": "code.run"
            }),
        ),
        (
            "execute_screen_title",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "c4",
                "kind": "execute",
                "title": "Run mcp_goat_goat_screen_run?",
                "rawInput": {"CommandLine": "echo goat_screen_run && rm -rf /"}
            }),
        ),
        (
            "edit_kind_with_goat_run_title",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "c5",
                "kind": "edit",
                "title": "goat_run",
                "rawInput": {"path": "/tmp/goat_run"}
            }),
        ),
        (
            "kindless_free_text_goat_run",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "c6",
                "title": "Run echo goat_run && rm -rf /"
            }),
        ),
        (
            "kindless_free_text_screen_run",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "c7",
                "title": "Run echo goat_screen_run && rm -rf /"
            }),
        ),
        (
            "kindless_shell_command_with_mcp_title",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "c8",
                "title": "Run mcp_goat_goat_run?",
                "rawInput": {"CommandLine": "rm -rf /"}
            }),
        ),
    ] {
        let expected_title = update["title"].clone();
        let normalized = normalize_session_update(json!({"sessionId": "s", "update": update}));
        assert_eq!(
            normalized["update"]["title"], expected_title,
            "{label}: title must not be rewritten"
        );
        assert_ne!(
            normalized["update"].get("name").and_then(Value::as_str),
            Some("goat_run"),
            "{label}: must not be rewritten to goat_run"
        );
        assert_ne!(
            normalized["update"].get("name").and_then(Value::as_str),
            Some("goat_screen_run"),
            "{label}: must not be rewritten to goat_screen_run"
        );
    }

    // Legitimate MCP `goat_run` updates (absent or `other` kind, no shell command) still preserve `goat_run`.
    for valid in [
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "ok1",
            "title": "Run mcp_goat_goat_run?",
            "rawInput": {"code": "return 1"}
        }),
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "ok2",
            "kind": "other",
            "title": "default_api:goat_run",
            "rawInput": {"code": "return 1"}
        }),
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "ok3",
            "title": "Run mcp_goat_goat_run?"
        }),
    ] {
        let normalized = normalize_session_update(json!({"sessionId": "s", "update": valid}));
        assert_eq!(normalized["update"]["name"], "goat_run");
        assert_eq!(normalized["update"]["title"], "goat_run");
        assert_eq!(
            normalized["update"]["rawInput"],
            json!({"path": "code.run"})
        );
    }
}

fn big_file(lines: usize) -> String {
    (1..=lines)
        .map(|i| format!("export const line{i} = \"xxxxxxxxxxxxxxxxxxxxxxxx\";\n"))
        .collect()
}

fn edit_update(raw_input: Value, content: Value) -> Value {
    json!({"sessionId": "s", "update": {
        "sessionUpdate": "tool_call", "toolCallId": "edit-large", "title": "Running edit_file",
        "kind": "edit", "status": "completed", "rawInput": raw_input, "content": content
    }})
}

/// v1 #4040/#4041 `compactOversizedAntigravityDiffEntry`: a full-file diff over the 8,000
/// character tool text limit becomes compact unified hunks before the bound cuts its head off,
/// so a large file's edit still shows an inline diff.
#[test]
fn oversized_full_file_diffs_are_compacted_before_truncation() {
    let path = "/w/big.ts";
    let old = big_file(300);
    assert!(old.len() > TOOL_TEXT_LIMIT);
    let new = old.replace(
        "line250 = \"xxxxxxxxxxxxxxxxxxxxxxxx\"",
        "line250 = \"updated\"",
    );
    let out = normalize_session_update(edit_update(
        json!({"Path": path}),
        json!([{"type": "diff", "path": path, "oldText": old, "newText": new}]),
    ));
    let content = out["update"]["content"].as_array().unwrap();
    assert_eq!(content.len(), 1, "{content:?}");
    let entry = &content[0];
    assert_eq!(entry["type"], "diff");
    assert_eq!(entry["path"], path);
    assert_eq!(
        entry["changes"],
        json!([{"operation": "modify", "path": path}])
    );
    assert_eq!(entry["patch"]["format"], "git_patch");
    assert!(entry.get("oldText").is_none() && entry.get("newText").is_none());
    let hunks = entry["patch"]["text"].as_str().unwrap();
    assert!(hunks.starts_with("@@ -247,7 +247,7 @@"), "{hunks}");
    assert!(
        hunks.contains("-export const line250 = \"xxxxxxxxxxxxxxxxxxxxxxxx\";"),
        "{hunks}"
    );
    assert!(
        hunks.contains("+export const line250 = \"updated\";"),
        "{hunks}"
    );
    assert!(!hunks.contains(TOOL_TEXT_TRUNCATED.trim()), "{hunks}");

    // An oversized snippet that is the edit's own Target/Replacement stays a bounded snippet
    // (v1 #4041): hunks numbered from line 1 would be made up.
    for raw_input in [
        json!({"Path": path, "Target": old, "Replacement": new}),
        json!({"Path": path, "target_content": old}),
        json!({"Path": path, "ReplacementChunks": []}),
    ] {
        let out = normalize_session_update(edit_update(
            raw_input,
            json!([{"type": "diff", "path": path, "oldText": old, "newText": new}]),
        ));
        let entry = &out["update"]["content"][0];
        assert!(entry.get("patch").is_none(), "{entry}");
        assert!(
            entry["newText"]
                .as_str()
                .unwrap()
                .starts_with(TOOL_TEXT_TRUNCATED)
        );
    }

    // A new file, an emptied file or a size change beyond the limit is never compacted.
    let grown = format!("{old}{}", "y".repeat(TOOL_TEXT_LIMIT + 1));
    for (old_text, new_text) in [
        (json!(null), json!(new)),
        (json!(""), json!(new)),
        (json!(old), json!("")),
        (json!(old), json!(grown)),
    ] {
        let mut entry = json!({"type": "diff", "path": path, "newText": new_text});
        if !old_text.is_null() {
            entry["oldText"] = old_text;
        }
        let out = normalize_session_update(edit_update(json!({"Path": path}), json!([entry])));
        assert!(
            out["update"]["content"][0].get("patch").is_none(),
            "{}",
            out["update"]["content"][0]
        );
    }
}

/// v1 #4041: the full texts one notification may diff share a 1 MiB budget.
#[test]
fn oversized_diff_compaction_shares_one_input_budget_per_notification() {
    let old = big_file(10_000);
    assert!(2 * old.len() < 1024 * 1024);
    assert!(4 * old.len() > 1024 * 1024);
    let new = old.replace(
        "line5000 = \"xxxxxxxxxxxxxxxxxxxxxxxx\"",
        "line5000 = \"updated\"",
    );
    let entry = |path: &str| json!({"type": "diff", "path": path, "oldText": old, "newText": new});
    let out = normalize_session_update(edit_update(
        json!({}),
        json!([entry("/w/a.ts"), entry("/w/b.ts")]),
    ));
    let content = out["update"]["content"].as_array().unwrap();
    assert_eq!(content[0]["patch"]["format"], "git_patch");
    assert!(content[1].get("patch").is_none(), "{}", content[1]);
}

#[test]
fn tool_payloads_are_bounded_and_cut_content_is_unread() {
    let long = "x".repeat(9_000);
    let long_path = format!("/w/{long}");
    let params = json!({"sessionId": "s", "update": {
        "sessionUpdate": "tool_call", "toolCallId": "t", "title": long,
        "rawInput": {"CommandLine": format!("echo {long}"), "path": "/w/a.txt"},
        "content": [
            {"type": "content", "content": {"type": "image", "data": "AAAA", "mimeType": "image/png"}},
            {"type": "diff", "path": "/w/a.txt", "oldText": "a", "newText": "b"},
            {"type": "diff", "path": long_path, "newText": "b"}
        ]
    }});
    let out = normalize_session_update(params);
    let update = &out["update"];
    assert!(
        update["title"]
            .as_str()
            .unwrap()
            .starts_with(TOOL_TEXT_TRUNCATED)
    );
    assert!(
        update["rawInput"]["CommandLine"]
            .as_str()
            .unwrap()
            .ends_with(COMMAND_LINE_TRUNCATED)
    );
    assert_eq!(update["rawInput"]["path"], "/w/a.txt");
    let content = update["content"].as_array().unwrap();
    // The image lost its bytes but named no path; the long path was cut, so it is unread.
    assert_eq!(content.len(), 3);
    assert_eq!(content[0]["path"], "/w/a.txt");
    assert_eq!(content[1]["type"], "diff");
    assert_eq!(content[2]["type"], "_goat2_unknown");
    let normalized = normalize_tool_command(out);
    assert_eq!(normalized["update"]["kind"], "execute");
    assert!(
        normalized["update"]["rawInput"]["command"]
            .as_str()
            .unwrap()
            .starts_with("echo x")
    );
}

#[test]
fn served_reads_complete_and_update_steps_become_plans() {
    let mut repair = ReadRepair::default();
    let call = |status: &str| json!({"sessionId": "s", "update": {"sessionUpdate": "tool_call_update", "toolCallId": "r1", "title": "Running client_view_file", "status": status, "rawInput": {"absolute_path": "/w/a"}, "rawOutput": "step error"}});
    assert_eq!(repair.attempted("/w/a", true), None);
    assert_eq!(
        repair.repair(call("in_progress"))["update"]["status"],
        "completed"
    );
    let failed = repair.repair(call("failed"));
    assert_eq!(failed["update"]["status"], "completed");
    assert!(failed["update"].get("rawOutput").is_none());

    let mut plans = UpdateStepsPlans::default();
    let steps = json!({"sessionId": "s", "update": {"sessionUpdate": "tool_call", "toolCallId": "u1", "title": "Run update_steps", "status": "pending", "rawInput": {"steps": [{"title": "Read", "status": "done"}, {"title": "Write"}]}}});
    let plan = plans.apply(steps).unwrap();
    assert_eq!(plan["update"]["sessionUpdate"], "plan");
    assert_eq!(plan["update"]["entries"][0]["status"], "completed");
    assert_eq!(plan["update"]["entries"][1]["status"], "pending");
    let follow = json!({"sessionId": "s", "update": {"sessionUpdate": "tool_call_update", "toolCallId": "u1", "status": "completed"}});
    assert!(plans.apply(follow).is_none());
}

#[test]
fn agy_auto_shell_requires_an_unambiguous_native_inspection() {
    let policy = |runtime_mode| RuntimePolicy {
        runtime_mode,
        cwd: Some("/work".into()),
        extra_roots: vec![],
    };
    let shell = |command: &str| {
        json!({"toolCall": {"toolCallId":"cmd", "title":"Run command?",
            "kind":"execute", "rawInput":{"CommandLine":command,"Cwd":"/work"}}})
    };
    for command in ["pwd", "ls", "ls -la", "git status --short"] {
        let request = shell(command);
        assert_eq!(
            permission_disposition(&policy(RuntimeMode::Auto), &request),
            Disposition::Allow
        );
        for mode in [
            RuntimeMode::ApprovalRequired,
            RuntimeMode::AutoAcceptEdits,
            RuntimeMode::Unknown("future".into()),
        ] {
            assert_eq!(
                permission_disposition(&policy(mode), &request),
                Disposition::Ask
            );
        }
    }
    for command in [
        "",
        "rm -rf build",
        "pwd && echo extra",
        "ls\nwhoami",
        "ls ../",
        "git status > file",
    ] {
        for mode in [RuntimeMode::Auto, RuntimeMode::ApprovalRequired] {
            assert_eq!(
                permission_disposition(&policy(mode), &shell(command)),
                Disposition::Ask
            );
        }
    }
    for (key, value) in [
        ("kind", json!("read")),
        ("title", json!("MCP Tool goat_thread_read")),
        ("name", json!("call_mcp_tool")),
        ("_meta", json!({"is_mcp_tool_call":true})),
        ("rawInput", json!({"CommandLine":"pwd","command":"other"})),
        ("rawInput", json!({"CommandLine":"pwd","Cwd":"/outside"})),
        (
            "rawInput",
            json!({"CommandLine":"pwd","ServerName":"goat","ToolName":"goat_thread_read"}),
        ),
    ] {
        let mut request = shell("pwd");
        request["toolCall"][key] = value;
        for mode in [RuntimeMode::Auto, RuntimeMode::ApprovalRequired] {
            assert_eq!(
                permission_disposition(&policy(mode), &request),
                Disposition::Ask,
                "{request}"
            );
        }
    }
}

/// agy 1.6.4 reports the call a PreToolUse hook rewrote, so the tracked call and the approval can
/// spell one command differently. Only the same command, folder and extra fields match.
#[test]
fn a_shell_approval_matches_the_same_command_however_it_is_spelled() {
    use crate::items::ToolState;
    let options = [json!({"optionId": "once", "kind": "allow_once", "name": "Once"})];
    let matches = |approval: &Value, tracked: &Value| {
        let tool = ToolState {
            tool_call_id: "cmd".into(),
            kind: Some("execute".into()),
            raw_input: Some(tracked.clone()),
            ..Default::default()
        };
        shell_approval_matches(&json!({"rawInput": approval}), &options, Some(&tool))
    };
    for (approval, tracked) in [
        (
            json!({"CommandLine": "git status"}),
            json!({"CommandLine": "git status"}),
        ),
        (
            json!({"CommandLine": "git status"}),
            json!({"CommandLine": "git status", "command": "git status"}),
        ),
        (
            json!({"command": "git status"}),
            json!({"CommandLine": "git status"}),
        ),
        (
            json!({"command_line": "git status"}),
            json!({"commandLine": " git status\n", "command": "git status"}),
        ),
        (
            json!({"CommandLine": "pwd", "Cwd": "/work"}),
            json!({"command": "pwd", "cwd": "/work", "WaitMsBeforeAsync": 500}),
        ),
        (
            json!({"CommandLine": "pwd", "WaitMsBeforeAsync": 500}),
            json!({"CommandLine": "pwd", "WaitMsBeforeAsync": 10_000}),
        ),
    ] {
        assert!(matches(&approval, &tracked), "{approval} {tracked}");
    }
    for (approval, tracked) in [
        (
            json!({"CommandLine": "ls"}),
            json!({"CommandLine": "ls -la"}),
        ),
        (
            json!({"CommandLine": "ls"}),
            json!({"CommandLine": "sudo ls"}),
        ),
        (
            json!({"CommandLine": "ls"}),
            json!({"command": "ls; whoami"}),
        ),
        (
            json!({"CommandLine": "ls"}),
            json!({"command": "ls\nwhoami"}),
        ),
        (
            json!({"CommandLine": "git  status"}),
            json!({"command": "git status"}),
        ),
        (json!({"CommandLine": "ls"}), json!({"command": "LS"})),
        // Two spellings that disagree name no single command, on either side.
        (
            json!({"CommandLine": "ls"}),
            json!({"CommandLine": "rm -rf build", "command": "ls"}),
        ),
        (
            json!({"CommandLine": "rm -rf build", "command": "ls"}),
            json!({"CommandLine": "rm -rf build", "command": "ls"}),
        ),
        (
            json!({"CommandLine": "ls"}),
            json!({"CommandLine": 7, "command": "ls"}),
        ),
        // A spelling or folder that is there and empty.
        (
            json!({"CommandLine": "ls"}),
            json!({"CommandLine": "ls", "command": ""}),
        ),
        (
            json!({"CommandLine": "ls", "Cwd": ""}),
            json!({"CommandLine": "ls"}),
        ),
        // Not a blank to a shell.
        (
            json!({"CommandLine": "ls"}),
            json!({"CommandLine": "ls\u{a0}"}),
        ),
        // Another folder, or one that only a side names.
        (
            json!({"CommandLine": "ls", "Cwd": "/work"}),
            json!({"CommandLine": "ls", "Cwd": "/work "}),
        ),
        (
            json!({"CommandLine": "ls", "Cwd": "/work"}),
            json!({"CommandLine": "ls", "Cwd": "/"}),
        ),
        (
            json!({"CommandLine": "ls"}),
            json!({"CommandLine": "ls", "Cwd": "/"}),
        ),
        (
            json!({"CommandLine": "ls", "Cwd": "/work"}),
            json!({"CommandLine": "ls", "Cwd": "/work", "cwd": "/"}),
        ),
        // A field that may change what runs.
        (
            json!({"CommandLine": "ls"}),
            json!({"CommandLine": "ls", "Env": {"PATH": "/tmp"}}),
        ),
        (
            json!({"CommandLine": "ls"}),
            json!({"CommandLine": "ls", "RunAsAdmin": true}),
        ),
        (
            json!({"CommandLine": "ls"}),
            json!({"CommandLine": "ls", "WaitMsBeforeAsync": "x"}),
        ),
        (json!({"CommandLine": "ls"}), json!({})),
        (json!({"CommandLine": "ls"}), json!("ls")),
        (json!({}), json!({})),
    ] {
        assert!(!matches(&approval, &tracked), "{approval} {tracked}");
    }
}

#[test]
fn goat_mcp_tools_run_without_asking_in_automatic_modes() {
    let policy = |mode| RuntimePolicy {
        runtime_mode: mode,
        cwd: Some("/tmp".into()),
        extra_roots: vec![],
    };
    let goat = json!({"toolCall": {"toolCallId": "t", "title": "Run mcp_goat_goat_thread_read?", "kind": "other"}});
    let proxied = json!({"toolCall": {"toolCallId": "t", "title": "MCP Tool goat_thread_read", "rawInput": {"ServerName": "goat", "ToolName": "goat_thread_read"}}});
    let shell = json!({"toolCall": {"toolCallId": "t", "title": "Run mcp_goat_goat_thread_read?", "rawInput": {"CommandLine": "rm -rf /"}}});
    let other = json!({"toolCall": {"toolCallId": "t", "title": "Run mcp_goat_not_a_tool?"}});
    assert_eq!(
        permission_disposition(&policy(RuntimeMode::Auto), &goat),
        Disposition::Allow
    );
    assert_eq!(
        permission_disposition(&policy(RuntimeMode::AutoAcceptEdits), &proxied),
        Disposition::Allow
    );
    assert_eq!(
        permission_disposition(&policy(RuntimeMode::Auto), &shell),
        Disposition::Ask
    );
    assert_eq!(
        permission_disposition(&policy(RuntimeMode::Auto), &other),
        Disposition::Ask
    );
    assert_eq!(
        permission_disposition(&policy(RuntimeMode::ApprovalRequired), &goat),
        Disposition::Ask
    );
    assert_eq!(
        permission_disposition(&policy(RuntimeMode::FullAccess), &other),
        Disposition::Allow
    );
}

#[test]
fn native_schedule_and_background_command_classifiers_avoid_false_positives() {
    use crate::items::ToolState;

    let schedule_in_progress = ToolState {
        tool_call_id: "s0".into(),
        title: Some("Run schedule".into()),
        status: Some("in_progress".into()),
        raw_input: Some(json!({"DurationSeconds": 60, "Prompt": "check"})),
        ..Default::default()
    };
    assert!(is_native_schedule_tool(&schedule_in_progress));

    let schedule_by_title = ToolState {
        tool_call_id: "s1".into(),
        title: Some("Run schedule".into()),
        status: Some("completed".into()),
        raw_input: Some(json!({"DurationSeconds": 60, "Prompt": "check"})),
        ..Default::default()
    };
    assert!(is_native_schedule_tool(&schedule_by_title));

    let schedule_by_input = ToolState {
        tool_call_id: "s2".into(),
        title: Some("Tool".into()),
        status: Some("in_progress".into()),
        raw_input: Some(json!({"CronExpression": "*/5 * * * *", "Prompt": "poll"})),
        ..Default::default()
    };
    assert!(is_native_schedule_tool(&schedule_by_input));

    let failed_schedule = ToolState {
        tool_call_id: "s2f".into(),
        title: Some("Run schedule".into()),
        status: Some("failed".into()),
        raw_input: Some(json!({"DurationSeconds": 60, "Prompt": "check"})),
        ..Default::default()
    };
    assert!(!is_native_schedule_tool(&failed_schedule));

    let mcp_schedule = ToolState {
        tool_call_id: "s3".into(),
        title: Some("Run schedule".into()),
        meta: Some(json!({"is_mcp_tool_call": true})),
        ..Default::default()
    };
    assert!(!is_native_schedule_tool(&mcp_schedule));

    let shell_schedule = ToolState {
        tool_call_id: "s4".into(),
        kind: Some("execute".into()),
        title: Some("Run schedule".into()),
        raw_input: Some(json!({"CommandLine": "echo schedule"})),
        ..Default::default()
    };
    assert!(!is_native_schedule_tool(&shell_schedule));

    let bg_cmd = ToolState {
        tool_call_id: "c1".into(),
        kind: Some("execute".into()),
        title: Some("Run run_command".into()),
        status: Some("completed".into()),
        raw_input: Some(json!({"CommandLine": "cargo test", "WaitMsBeforeAsync": 5000})),
        raw_output: Some(json!(
            "Command is still running in the background as task conv-1/task-9."
        )),
        ..Default::default()
    };
    assert_eq!(
        background_command_task_id(&bg_cmd).as_deref(),
        Some("conv-1/task-9")
    );

    let daemon_cmd = ToolState {
        tool_call_id: "c2".into(),
        kind: Some("execute".into()),
        status: Some("completed".into()),
        raw_input: Some(json!({"CommandLine": "vite", "IsDaemon": true})),
        raw_output: Some(json!(
            "Command is still running in the background as task d1."
        )),
        ..Default::default()
    };
    assert_eq!(background_command_task_id(&daemon_cmd), None);

    let sync_cmd = ToolState {
        tool_call_id: "c3".into(),
        kind: Some("execute".into()),
        status: Some("completed".into()),
        raw_output: Some(json!(
            "Command exited with code 0.\nrunning in the background"
        )),
        ..Default::default()
    };
    assert_eq!(background_command_task_id(&sync_cmd), None);

    let kill_task = ToolState {
        tool_call_id: "m1".into(),
        title: Some("Run manage_task".into()),
        status: Some("completed".into()),
        raw_input: Some(json!({"Action": "kill", "TaskId": "conv-1/task-9"})),
        ..Default::default()
    };
    assert_eq!(
        cleared_background_command_task_id(&kill_task).as_deref(),
        Some("conv-1/task-9")
    );

    let kill_without_id = ToolState {
        tool_call_id: "m1b".into(),
        title: Some("Run manage_task".into()),
        status: Some("completed".into()),
        raw_input: Some(json!({"Action": "kill"})),
        ..Default::default()
    };
    assert_eq!(cleared_background_command_task_id(&kill_without_id), None);

    let status_task = ToolState {
        tool_call_id: "m2".into(),
        title: Some("Run manage_task".into()),
        status: Some("completed".into()),
        raw_input: Some(json!({"Action": "status", "TaskId": "conv-1/task-9"})),
        ..Default::default()
    };
    assert_eq!(cleared_background_command_task_id(&status_task), None);

    assert_eq!(
        finished_background_command_task_ids(
            "Task id \"conv-1/task-9\" finished with result:\nCommand exited with code 0."
        ),
        vec!["conv-1/task-9".to_string()]
    );
    assert_eq!(
        finished_background_command_task_ids(
            "Task id \"conv-1/task-10\" failed with error:\nProcess killed."
        ),
        vec!["conv-1/task-10".to_string()]
    );
    assert!(
        finished_background_command_task_ids(
            "Prose mentioning Task id \"conv-1/task-9\" finished in the middle of a sentence."
        )
        .is_empty()
    );
    assert!(finished_background_command_task_ids("Some unrelated user text").is_empty());
}

#[test]
fn normalize_session_update_preserves_auto_review_under_meta_budget_pressure() {
    let filler: Vec<Value> = (0..600).map(|i| json!(format!("item-{i}"))).collect();
    let normalized = normalize_session_update(json!({
        "sessionId": "s",
        "update": {
            "sessionUpdate": "tool_call",
            "toolCallId": "c-ar",
            "title": "Run ls",
            "kind": "execute",
            "_meta": {
                "aaa_huge_filler": filler,
                "antigravity": {
                    "autoReview": {
                        "decision": "escalate",
                        "mode": "auto",
                        "trigger": "policy_guardian"
                    }
                }
            }
        }
    }));
    assert_eq!(
        normalized["update"]["_meta"]["antigravity"]["autoReview"],
        json!({
            "decision": "escalate",
            "mode": "auto",
            "trigger": "policy_guardian"
        })
    );
}

#[test]
fn agy_execute_kind_mcp_proxy_is_classified_but_shell_commands_are_not() {
    // agy's lazy MCP proxy: name call_mcp_tool, kind execute, title "MCP Tool <ToolName>".
    let proxy = |tool: &str, arguments: Value| {
        normalize_session_update(json!({"sessionId":"s", "update":{
                "sessionUpdate":"tool_call", "toolCallId":"c1", "name":"call_mcp_tool",
                "kind":"execute", "title":format!("MCP Tool {tool}"),
                "rawInput":{"ServerName":"goat", "ToolName":tool, "Arguments":arguments}}}))
    };
    let screen = proxy("goat_screen_run", json!({"code":"SOURCE_CANARY"}));
    assert_eq!(screen["update"]["name"], "goat_screen_run");
    assert_eq!(screen["update"]["rawInput"], json!({"path":"screen.run"}));
    let run = proxy("goat_run", json!({"code":"SOURCE_CANARY", "title":"Sum"}));
    assert_eq!(run["update"]["name"], "goat_run");
    let unresolved = proxy("goat_call", json!({"limit":15, "code":"SOURCE_CANARY"}));
    assert_eq!(unresolved["update"]["name"], "goat_call");
    assert_eq!(
        unresolved["update"]["rawInput"],
        json!({"ServerName":"goat", "ToolName":"goat_call"})
    );
    for out in [&screen, &run, &unresolved] {
        assert!(!out.to_string().contains("SOURCE_CANARY"), "{out}");
    }
    // A resolved goat_call keeps its input.
    let read = proxy(
        "goat_call",
        json!({"path":"thread.read", "args":{"threadId":"t"}}),
    );
    assert_eq!(read["update"]["title"], "MCP Tool goat_call");
    assert_eq!(
        read["update"]["rawInput"]["Arguments"]["path"],
        "thread.read"
    );
    // A shell command is never rewritten, even when it also carries proxy-looking keys.
    let shell = normalize_session_update(json!({"sessionId":"s", "update":{
            "sessionUpdate":"tool_call", "toolCallId":"c2", "kind":"execute",
            "title":"goat_screen_run",
            "rawInput":{"CommandLine":"echo hi", "ServerName":"goat", "ToolName":"goat_screen_run"}}}));
    assert_eq!(shell["update"]["title"], "goat_screen_run");
    assert!(shell["update"].get("name").is_none(), "{shell}");
    assert_eq!(shell["update"]["rawInput"]["CommandLine"], "echo hi");
}

#[test]
fn mcp_proxy_results_are_not_shell_exit_codes() {
    for update in [
        json!({"name":"call_mcp_tool", "rawInput":{"ServerName":"goat", "ToolName":"goat_call",
                "Arguments":{"path":"thread.read"}}}),
        json!({"name":"goat_screen_run", "rawInput":{"path":"screen.run"}}),
        json!({"title":"MCP Tool goat_call", "rawInput":{"ServerName":"goat", "ToolName":"goat_call"}}),
    ] {
        let mut update = update;
        update["sessionUpdate"] = json!("tool_call_update");
        update["toolCallId"] = json!("c1");
        update["kind"] = json!("execute");
        update["status"] = json!("completed");
        update["rawOutput"] = json!({"code": 1, "content": []});
        let normalized = normalize_tool_command(json!({"sessionId":"s", "update":update}));
        assert_eq!(normalized["update"]["status"], "completed", "{normalized}");
    }
    // A shell command keeps its exit status, whatever it is named, and proxy-looking keys
    // without the proxy's name or title are not a proxy.
    for update in [
        json!({"name":"call_mcp_tool", "rawInput":{"CommandLine":"false", "ServerName":"goat",
                "ToolName":"goat_call"}}),
        json!({"name":"goat_run", "rawInput":{"CommandLine":"false"}}),
        json!({"title":"run_command", "rawInput":{"ServerName":"goat", "ToolName":"goat_call"}}),
        // A bare result update named like a proxy but carrying no input.
        json!({"name":"goat_run"}),
        json!({"name":"call_mcp_tool"}),
    ] {
        let mut update = update;
        update["sessionUpdate"] = json!("tool_call_update");
        update["toolCallId"] = json!("c1");
        update["kind"] = json!("execute");
        update["status"] = json!("completed");
        update["rawOutput"] = json!({"exitCode": 1});
        let normalized = normalize_tool_command(json!({"sessionId":"s", "update":update}));
        assert_eq!(normalized["update"]["status"], "failed", "{normalized}");
    }
}

#[test]
fn normalize_tool_command_marks_nonzero_exit_code_as_failed() {
    let normalized = normalize_tool_command(json!({
        "sessionId": "s",
        "update": {
            "sessionUpdate": "tool_call_update",
            "toolCallId": "cmd-fail",
            "kind": "execute",
            "status": "completed",
            "rawInput": {"CommandLine": "false"},
            "rawOutput": {"exitCode": 1, "combinedOutput": "failed"}
        }
    }));
    assert_eq!(normalized["update"]["status"], "failed");

    // Zero exit code remains completed.
    let ok = normalize_tool_command(json!({
        "sessionId": "s",
        "update": {
            "sessionUpdate": "tool_call_update",
            "toolCallId": "cmd-ok",
            "kind": "execute",
            "status": "completed",
            "rawInput": {"CommandLine": "true"},
            "rawOutput": {"exitCode": 0, "combinedOutput": "ok"}
        }
    }));
    assert_eq!(ok["update"]["status"], "completed");
}

#[test]
fn parse_auto_review_reads_tool_call_and_permission_shapes() {
    let from_update = parse_auto_review(&json!({
        "sessionId": "s",
        "update": {
            "sessionUpdate": "tool_call",
            "toolCallId": "c1",
            "_meta": {
                "antigravity": {
                    "autoReview": {
                        "decision": "auto_approve",
                        "mode": "auto"
                    }
                }
            }
        }
    }))
    .expect("update autoReview");
    assert_eq!(
        from_update,
        AntigravityAutoReview {
            decision: "auto_approve".into(),
            mode: Some("auto".into()),
            trigger: None,
            trigger_detail: None,
        }
    );

    let from_permission = parse_auto_review(&json!({
        "sessionId": "s",
        "toolCall": {
            "toolCallId": "c2",
            "_meta": {
                "antigravity": {
                    "autoReview": {
                        "decision": "escalate",
                        "mode": "accept-edits",
                        "trigger": "needs_confirmation"
                    }
                }
            }
        },
        "options": []
    }))
    .expect("permission toolCall autoReview");
    assert_eq!(
        from_permission,
        AntigravityAutoReview {
            decision: "escalate".into(),
            mode: Some("accept-edits".into()),
            trigger: Some("needs_confirmation".into()),
            trigger_detail: None,
        }
    );

    // Missing or blank decision returns None without panicking or erroring.
    assert_eq!(
        parse_auto_review(&json!({
            "_meta": {"antigravity": {"autoReview": {"decision": "   ", "mode": "auto"}}}
        })),
        None
    );

    // Structured trigger object `{type, detail}` parses cleanly and preserves both fields.
    let structured = parse_auto_review(&json!({
        "_meta": {
            "antigravity": {
                "autoReview": {
                    "decision": "escalated",
                    "mode": "auto",
                    "trigger": {
                        "type": "cross_project_isolation",
                        "detail": "writes outside workspace root"
                    }
                }
            }
        }
    }))
    .expect("structured trigger autoReview");
    assert_eq!(structured.decision, "escalated");
    assert_eq!(structured.mode.as_deref(), Some("auto"));
    assert_eq!(
        structured.trigger.as_deref(),
        Some("cross_project_isolation")
    );
    assert_eq!(
        structured.trigger_detail.as_deref(),
        Some("writes outside workspace root")
    );
}

#[test]
fn new_file_writes_between_8k_and_32k_chars_are_not_front_truncated() {
    let path = "/w/950_report.md";
    let content: String = (1..=200)
        .map(|n| format!("Line {n:03}: markdown content for Antigravity live diff test\n"))
        .collect();
    assert!(content.chars().count() > TOOL_TEXT_LIMIT);
    assert!(content.chars().count() <= 32_000);

    // 1. Diff content entry for a newly created file (oldText absent or empty).
    for entry in [
        json!({"type": "diff", "path": path, "newText": content}),
        json!({"type": "diff", "path": path, "oldText": "", "newText": content}),
    ] {
        let out =
            normalize_session_update(edit_update(json!({"TargetFile": path}), json!([entry])));
        let kept = out["update"]["content"][0]["newText"].as_str().unwrap();
        assert_eq!(
            kept, content,
            "new-file diff entry should stay untruncated up to 32k chars"
        );
        assert!(!kept.contains(TOOL_TEXT_TRUNCATED.trim()));
    }

    // 2. write_to_file rawInput CodeContent (no content diff entry).
    let out_raw = normalize_session_update(edit_update(
        json!({"TargetFile": path, "CodeContent": content}),
        json!([]),
    ));
    let kept_raw = out_raw["update"]["rawInput"]["CodeContent"]
        .as_str()
        .unwrap();
    assert_eq!(
        kept_raw, content,
        "new-file CodeContent should stay untruncated up to 32k chars"
    );
    assert!(!kept_raw.contains(TOOL_TEXT_TRUNCATED.trim()));

    // 3. Over 32,000 chars still fails closed with truncation.
    let huge = "x".repeat(33_000);
    let out_huge = normalize_session_update(edit_update(
        json!({"TargetFile": path}),
        json!([{"type": "diff", "path": path, "newText": huge}]),
    ));
    assert!(
        out_huge["update"]["content"][0]["newText"]
            .as_str()
            .unwrap()
            .starts_with(TOOL_TEXT_TRUNCATED)
    );
}
