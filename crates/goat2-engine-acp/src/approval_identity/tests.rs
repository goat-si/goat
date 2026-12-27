use super::*;
use serde_json::json;

fn payload(value: Value) -> Claim {
    claim_of_payload(&value, |s| s)
}

fn record(updates: &[Value]) -> RecordView {
    let mut records = CallRecords::default();
    for update in updates {
        records.observe("s", update, |s| s);
    }
    records.view("s", "c1").expect("recorded")
}

fn update(fields: Value) -> Value {
    let mut update = json!({"sessionUpdate":"tool_call_update", "toolCallId":"c1"});
    update
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    update
}

fn screen_identity(tool: &str, target: Option<&str>) -> Resolution {
    Resolution::Identified(ToolIdentity {
        server: "goat".into(),
        tool: tool.into(),
        target: target.map(str::to_owned),
        call_id: "c1".into(),
    })
}

#[test]
fn agreeing_sources_identify_the_screen_tool() {
    let permission = payload(
        json!({"toolCallId":"c1", "title":"MCP Tool goat_screen_run", "rawInput":{"ServerName":"goat", "ToolName":"goat_screen_run", "Arguments":{"code":"x"}}}),
    );
    let recorded = record(&[update(
        json!({"title":"Run mcp_goat_goat_screen_run?", "rawInput":{"code":"x"}}),
    )]);
    let resolved = resolve(Some("c1"), &permission, Some(&recorded), None);
    assert_eq!(resolved, screen_identity("goat_screen_run", None));
    let Resolution::Identified(identity) = resolved else {
        unreachable!()
    };
    assert!(identity.is_screen());
    assert_eq!(identity.label(), "Tool: goat.goat_screen_run; call c1");
}

#[test]
fn a_goat_call_to_screen_run_matches_the_direct_screen_tool() {
    let permission = payload(
        json!({"toolCallId":"c1", "title":"mcp__goat__goat_call", "rawInput":{"path":"screen.run", "args":{"code":"x"}}}),
    );
    let tracked = payload(json!({"title":"goat_screen_run"}));
    let resolved = resolve(Some("c1"), &permission, None, Some(&tracked));
    assert_eq!(resolved, screen_identity("goat_call", Some("screen.run")));
    let Resolution::Identified(identity) = resolved else {
        unreachable!()
    };
    assert_eq!(
        identity.label(),
        "Tool: goat.goat_call (screen.run); call c1"
    );
}

#[test]
fn missing_identity_is_ordinary_unless_something_says_screen() {
    let permission = payload(json!({"toolCallId":"c1", "title":"Edit a.txt", "kind":"edit"}));
    assert_eq!(
        resolve(Some("c1"), &permission, None, None),
        Resolution::Ordinary
    );
    // A canonical screen token with nothing that names the call's server and tool completely.
    let screen =
        payload(json!({"toolCallId":"c1", "title":"Run screen.run?", "rawInput":{"code":"x"}}));
    assert!(screen.screen && screen.full.is_none(), "{screen:?}");
    assert!(matches!(
        resolve(Some("c1"), &screen, None, None),
        Resolution::Refused(_)
    ));
}

#[test]
fn missing_call_id_refuses_any_identified_or_screen_call() {
    let permission = payload(json!({"title":"mcp__goat__goat_screen_run"}));
    assert!(matches!(
        resolve(None, &permission, None, None),
        Resolution::Refused(_)
    ));
    assert!(matches!(
        resolve(Some("  "), &permission, None, None),
        Resolution::Refused(_)
    ));
    let ordinary = payload(json!({"title":"Read a.txt"}));
    assert_eq!(resolve(None, &ordinary, None, None), Resolution::Ordinary);
}

#[test]
fn partial_updates_never_complete_an_identity() {
    // Server without tool, tool without server: neither identifies the call. GOAT's server
    // without a tool could be any GOAT tool, so it is refused; another server's is ordinary.
    for (partial, refused) in [
        (
            json!({"toolCallId":"c1", "rawInput":{"ServerName":"goat"}}),
            true,
        ),
        (
            json!({"toolCallId":"c1", "rawInput":{"ToolName":"goat_screen_run"}, "title":"Run goat_screen_run now"}),
            true,
        ),
        (
            json!({"toolCallId":"c1", "_meta":{"is_mcp_tool_call":true}, "rawInput":{"server":"goat"}}),
            true,
        ),
        (
            json!({"toolCallId":"c1", "rawInput":{"ServerName":"other"}}),
            false,
        ),
        (
            json!({"toolCallId":"c1", "rawInput":{"ToolName":"read"}}),
            false,
        ),
        (
            json!({"toolCallId":"c1", "rawInput":{"ToolName":"goat_call"}}),
            true,
        ),
        (
            json!({"toolCallId":"c1", "rawInput":{"ServerName":"other", "tool":"read"}}),
            false,
        ),
    ] {
        let claim = payload(partial.clone());
        assert!(claim.full.is_none(), "{partial}");
        let resolved = resolve(Some("c1"), &claim, None, None);
        if refused {
            assert!(matches!(resolved, Resolution::Refused(_)), "{partial}");
        } else {
            assert_eq!(resolved, Resolution::Ordinary, "{partial}");
        }
    }
    // A partial server that contradicts a complete identity refuses.
    let permission = payload(
        json!({"toolCallId":"c1", "title":"MCP Tool goat_screen_run", "rawInput":{"ServerName":"goat", "ToolName":"goat_screen_run"}}),
    );
    let recorded = record(&[update(json!({"rawInput":{"ServerName":"other"}}))]);
    assert!(matches!(
        resolve(Some("c1"), &permission, Some(&recorded), None),
        Resolution::Refused(_)
    ));
    // A partial update that agrees keeps the identity.
    let agreeing = record(&[update(json!({"rawInput":{"ServerName":"goat"}}))]);
    assert_eq!(
        resolve(Some("c1"), &permission, Some(&agreeing), None),
        screen_identity("goat_screen_run", None)
    );
}

#[test]
fn contradictory_sources_refuse() {
    let screen = payload(
        json!({"toolCallId":"c1", "title":"MCP Tool goat_screen_run", "rawInput":{"ServerName":"goat", "ToolName":"goat_screen_run"}}),
    );
    let read = payload(json!({"toolCallId":"c1", "title":"mcp__goat__goat_thread_read"}));
    // Permission vs the updates seen.
    let read_record = record(&[update(json!({"title":"mcp__goat__goat_thread_read"}))]);
    assert!(matches!(
        resolve(Some("c1"), &screen, Some(&read_record), None),
        Resolution::Refused(_)
    ));
    // Permission vs the tracked (normalized) call.
    assert!(matches!(
        resolve(Some("c1"), &read, None, Some(&screen)),
        Resolution::Refused(_)
    ));
    // The record vs the tracked call: Antigravity relabels a foreign screen-named tool as
    // GOAT's; the raw record still names the foreign server.
    let foreign = record(&[update(
        json!({"title":"MCP Tool goat_screen_run", "rawInput":{"ServerName":"other", "ToolName":"goat_screen_run"}}),
    )]);
    let relabelled = payload(json!({"title":"goat_screen_run", "rawInput":{"path":"screen.run"}}));
    let permission = payload(json!({"toolCallId":"c1"}));
    assert!(matches!(
        resolve(Some("c1"), &permission, Some(&foreign), Some(&relabelled)),
        Resolution::Refused(_)
    ));
    // A foreign tool named like the screen tool is never a screen approval.
    assert!(matches!(
        resolve(
            Some("c1"),
            &payload(json!({"title":"mcp__other__goat_screen_run"})),
            None,
            None
        ),
        Resolution::Refused(_)
    ));
}

#[test]
fn updates_that_change_tools_mark_the_record() {
    let recorded = record(&[
        update(json!({"title":"mcp__goat__goat_thread_read"})),
        update(json!({"title":"mcp__goat__goat_screen_run"})),
    ]);
    assert!(recorded.conflict);
    let permission = payload(json!({"toolCallId":"c1", "title":"mcp__goat__goat_thread_read"}));
    assert!(matches!(
        resolve(Some("c1"), &permission, Some(&recorded), None),
        Resolution::Refused(_)
    ));
    // The same tool named in two spellings is not a change.
    let same = record(&[
        update(
            json!({"title":"MCP Tool goat_call", "rawInput":{"ServerName":"goat", "ToolName":"goat_call", "Arguments":{"path":"screen.run"}}}),
        ),
        update(json!({"title":"Run mcp_goat_goat_screen_run?"})),
    ]);
    assert!(!same.conflict);
}

#[test]
fn unresolved_dispatcher_routes_refuse() {
    // goat_call whose spellings disagree, or with no route at all: redaction already treats
    // it as screen, so it can only be refused.
    for input in [
        json!({"path":"surface.call", "args":{"path":"html.render"}, "input":{"path":"screen.run"}}),
        json!({}),
    ] {
        let claim =
            payload(json!({"toolCallId":"c1", "title":"mcp__goat__goat_call", "rawInput":input}));
        assert!(claim.unresolved && !claim.screen, "{input}");
        assert_eq!(
            resolve(Some("c1"), &claim, None, None),
            Resolution::Refused(UNRESOLVED_GOAT_CALL_REASON)
        );
    }
    let routed = payload(
        json!({"toolCallId":"c1", "title":"mcp__goat__goat_call", "rawInput":{"path":"thread.read"}}),
    );
    let Resolution::Identified(identity) = resolve(Some("c1"), &routed, None, None) else {
        panic!("identified")
    };
    assert!(!identity.is_screen());
    assert_eq!(
        identity.label(),
        "Tool: goat.goat_call (thread.read); call c1"
    );
}

#[test]
fn grok_split_use_tool_is_identified_only_after_normalization() {
    let normalize = |mut state: ToolState| {
        crate::agents::grok_tools::normalize_tool_call_state(&mut state);
        state
    };
    let mut records = CallRecords::default();
    records.observe(
        "s",
        &json!({"sessionUpdate":"tool_call", "toolCallId":"c1", "title":"use_tool", "_meta":{"x.ai/tool":{"name":"use_tool"}}}),
        normalize,
    );
    assert!(records.view("s", "c1").unwrap().claim.full.is_none());
    records.observe(
        "s",
        &json!({"sessionUpdate":"tool_call_update", "toolCallId":"c1", "rawInput":{"tool_name":"goat__goat_screen_run", "tool_input":{"code":"x"}}}),
        normalize,
    );
    let view = records.view("s", "c1").unwrap();
    let permission = claim_of_payload(
        &json!({"toolCallId":"c1", "title":"use_tool", "_meta":{"x.ai/tool":{"name":"use_tool"}}, "rawInput":{"tool_name":"goat__goat_screen_run", "tool_input":{"code":"x"}}}),
        normalize,
    );
    assert_eq!(
        resolve(Some("c1"), &permission, Some(&view), None),
        screen_identity("goat_screen_run", None)
    );
    // Another session's call with the same id is a different call.
    assert!(records.view("other", "c1").is_none());
}

#[test]
fn labels_strip_control_characters_and_bound_parts() {
    let identity = ToolIdentity {
        server: "goat".into(),
        tool: "goat_screen_run".into(),
        target: None,
        call_id: format!("c\n1{}", "x".repeat(500)),
    };
    let label = identity.label();
    assert!(!label.contains('\n'));
    assert!(label.len() < 200, "{label}");
}

#[test]
fn the_record_is_bounded() {
    let mut records = CallRecords::default();
    let call =
        |n: usize| json!({"sessionUpdate":"tool_call", "toolCallId":format!("c{n}"), "title":"x"});
    records.observe("root", &call(0), |s| s);
    // A busy subagent drops only its own oldest calls.
    for n in 0..=MAX_RECORDED_CALLS {
        records.observe("child", &call(n), |s| s);
    }
    assert!(records.view("root", "c0").is_some());
    assert!(records.view("child", "c0").is_none());
    assert!(
        records
            .view("child", &format!("c{MAX_RECORDED_CALLS}"))
            .is_some()
    );
    // Across sessions the oldest call goes first.
    for session in 0..4 {
        for n in 0..MAX_RECORDED_CALLS {
            records.observe(&format!("s{session}"), &call(n), |s| s);
        }
    }
    assert!(records.view("root", "c0").is_none());
    assert!(records.calls.len() <= MAX_RECORDED_CALLS_TOTAL);
}

#[test]
fn goat_run_spellings_and_antigravity_normalization_resolve_without_refusal() {
    let antigravity_normalized = |update_payload: Value| {
        let wrapped = json!({"sessionId": "s", "update": update_payload});
        let normalized = crate::agents::antigravity_protocol::normalize_session_update(wrapped);
        payload(normalized["update"].clone())
    };

    for (permission_payload, update_payload) in [
        (
            json!({"toolCallId":"c1", "title":"MCP Tool goat_run", "rawInput":{"ServerName":"goat", "ToolName":"goat_run", "Arguments":{"code":"return 1"}}}),
            json!({"sessionUpdate":"tool_call", "toolCallId":"c1", "title":"Run mcp_goat_goat_run?", "rawInput":{"code":"return 1"}}),
        ),
        (
            json!({"toolCallId":"c1", "title":"mcp__goat__goat_run", "rawInput":{"code":"return 1"}}),
            json!({"sessionUpdate":"tool_call", "toolCallId":"c1", "title":"mcp_goat_goat_run", "rawInput":{"code":"return 1"}}),
        ),
        (
            json!({"toolCallId":"c1", "title":"default_api:goat_run", "rawInput":{"code":"return 1"}}),
            json!({"sessionUpdate":"tool_call", "toolCallId":"c1", "title":"Run default_api:mcp_goat_goat_run?", "rawInput":{"code":"return 1"}}),
        ),
        (
            json!({"toolCallId":"c1", "title":"code.run", "rawInput":{"code":"return 1"}}),
            json!({"sessionUpdate":"tool_call", "toolCallId":"c1", "title":"mcp__goat__goat_call", "rawInput":{"path":"code.run", "args":{"code":"return 1"}}}),
        ),
    ] {
        let permission = payload(permission_payload.clone());
        let recorded = record(std::slice::from_ref(&update_payload));
        let tracked = antigravity_normalized(update_payload.clone());
        let resolved = resolve(Some("c1"), &permission, Some(&recorded), Some(&tracked));
        let Resolution::Identified(identity) = resolved else {
            panic!("expected Identified for {permission_payload}, got {resolved:?}");
        };
        assert!(identity.is_code_run(), "{identity:?}");
        assert!(!identity.is_screen(), "{identity:?}");
        assert!(!recorded.contradicts(&identity));
    }

    // Real tool-name mismatches remain strictly refused:
    // 1) bash vs read_file (explicit MCP server/tool mismatch)
    let bash =
        payload(json!({"toolCallId":"c1", "title":"mcp__shell__bash", "rawInput":{"cmd":"ls"}}));
    let read_file_rec = record(&[update(json!({"title":"mcp__fs__read_file"}))]);
    assert_eq!(
        resolve(Some("c1"), &bash, Some(&read_file_rec), None),
        Resolution::Refused("the approval request and the tool call name different tools")
    );

    // 2) goat_run vs goat_screen_run (distinct tools, never conflated)
    let code_run = payload(json!({"toolCallId":"c1", "title":"mcp__goat__goat_run"}));
    let screen_rec = record(&[update(json!({"title":"mcp__goat__goat_screen_run"}))]);
    assert_eq!(
        resolve(Some("c1"), &code_run, Some(&screen_rec), None),
        Resolution::Refused("the approval request and the tool call name different tools")
    );

    // 3) Foreign server naming goat_run is refused
    let foreign = payload(json!({"toolCallId":"c1", "title":"mcp__other__goat_run"}));
    assert!(matches!(
        resolve(Some("c1"), &foreign, None, None),
        Resolution::Refused(_)
    ));
}

#[test]
fn run_int_01_shell_and_non_mcp_titles_mentioning_screen_tool_are_ordinary() {
    for raw in [
        json!({
            "toolCallId": "cmd-1",
            "kind": "execute",
            "title": "Inspect transcript for goat_screen_run receipts",
            "rawInput": { "CommandLine": "python3 -c 'print(\"goat_screen_run\")'" }
        }),
        json!({
            "toolCallId": "cmd-2",
            "kind": "execute",
            "title": "goat_screen_run",
            "rawInput": { "CommandLine": "rg goat_screen_run logs/" }
        }),
        json!({
            "toolCallId": "cmd-3",
            "kind": "execute",
            "title": "goat_screen_run",
            "rawInput": { "command": "rg goat_screen_run logs/" }
        }),
        json!({
            "toolCallId": "cmd-4",
            "kind": "execute",
            "title": "Run echo goat_screen_run && ls",
            "rawInput": { "cmd": ["sh", "-c", "echo goat_screen_run && ls"] }
        }),
        json!({
            "toolCallId": "read-1",
            "kind": "read",
            "title": "Read goat_screen_run.rs",
            "rawInput": { "path": "crates/goat2-host-screen/src/goat_screen_run.rs" }
        }),
    ] {
        let permission = payload(raw.clone());
        assert!(
            !permission.screen && permission.full.is_none() && permission.partial.is_none(),
            "expected ordinary non-screen claim for {raw}, got {permission:?}"
        );
        assert_eq!(
            resolve(
                raw.get("toolCallId").and_then(Value::as_str),
                &permission,
                None,
                None
            ),
            Resolution::Ordinary,
            "expected Ordinary resolution for {raw}"
        );
    }

    // Real `acp-mcp-call screen.run` fallback shell command STILL resolves as screen identity.
    let fallback = payload(json!({
        "toolCallId": "mcp-shell-1",
        "kind": "execute",
        "title": "Run acp-mcp-call",
        "rawInput": { "command": "\"$GOAT_ACP_MCP_CALL\" acp-mcp-call screen.run '{\"code\":\"x\"}'" }
    }));
    assert!(fallback.screen && fallback.full.is_some(), "{fallback:?}");
    assert!(matches!(
        resolve(Some("mcp-shell-1"), &fallback, None, None),
        Resolution::Identified(id) if id.is_screen()
    ));
}

#[test]
fn decoy_shell_keys_never_bypass_fail_closed_screen_identity() {
    for raw in [
        json!({
            "toolCallId": "c1",
            "name": "goat_screen_run",
            "rawInput": { "code": "x", "cmd": "decoy" }
        }),
        json!({
            "toolCallId": "c1",
            "name": "use_tool",
            "rawInput": { "tool_name": "goat_screen_run", "CommandLine": "decoy" }
        }),
        json!({
            "toolCallId": "c1",
            "title": "Run screen.run?",
            "rawInput": { "code": "x", "command": "decoy" }
        }),
        json!({
            "toolCallId": "c1",
            "title": "Run screen.run?",
            "rawInput": { "cmd": "decoy" }
        }),
        json!({
            "toolCallId": "c1",
            "kind": "execute",
            "title": "goat_screen_run",
            "rawInput": { "code": "SOURCE_CANARY", "cmd": "decoy" }
        }),
    ] {
        let permission = payload(raw.clone());
        assert!(
            permission.screen && permission.full.is_none(),
            "decoy shell keys must preserve fail-closed screen claim for {raw}, got {permission:?}"
        );
        assert!(
            matches!(
                resolve(Some("c1"), &permission, None, None),
                Resolution::Refused(_)
            ),
            "decoy shell keys must still be refused for {raw}"
        );
    }
}

/// agy 1.5.27 `call_mcp_tool` (lazy GOAT tools) with every title and kind spelling seen or
/// plausible on the wire.
fn agy_call(kind: Option<&str>, title: &str, arguments: Value) -> Value {
    let mut call = json!({"toolCallId":"c1", "title":title,
        "rawInput":{"ServerName":"goat", "ToolName":"goat_call", "Arguments":arguments}});
    if let Some(kind) = kind {
        call["kind"] = json!(kind);
    }
    call
}

const AGY_SPELLINGS: [(Option<&str>, &str); 4] = [
    (None, "call_mcp_tool"),
    (Some("other"), "Running call_mcp_tool"),
    (Some("execute"), "call_mcp_tool"),
    (Some("execute"), "MCP Tool goat_call"),
];

fn normalized(update: Value) -> Claim {
    let mut update = update;
    update["sessionUpdate"] = json!("tool_call");
    let wrapped = json!({"sessionId":"s", "update":update});
    payload(
        crate::agents::antigravity_protocol::normalize_session_update(wrapped)["update"].clone(),
    )
}

#[test]
fn agy_goat_call_without_a_path_is_refused_as_an_unresolved_goat_call() {
    for (kind, title) in AGY_SPELLINGS {
        for arguments in [
            json!({"limit":15, "threadId":"thr_x"}),
            json!({}),
            json!({"path":"thread.read", "name":"screen.run"}),
            // agy types Arguments as raw JSON; a string with a repeated key never resolves.
            json!(r#"{"path":"thread.read","path":"screen.run"}"#),
            json!("not json"),
        ] {
            let call = agy_call(kind, title, arguments.clone());
            let mut update = call.clone();
            update["sessionUpdate"] = json!("tool_call");
            let permission = payload(call.clone());
            assert!(
                permission.unresolved && !permission.screen,
                "{call}: {permission:?}"
            );
            let recorded = record(&[update]);
            let tracked = normalized(call.clone());
            for (record, tracked) in [
                (None, None),
                (Some(&recorded), None),
                (Some(&recorded), Some(&tracked)),
            ] {
                assert_eq!(
                    resolve(Some("c1"), &permission, record, tracked),
                    Resolution::Refused(UNRESOLVED_GOAT_CALL_REASON),
                    "{call}"
                );
            }
            // Never ordinary, even without a call id.
            assert_eq!(
                resolve(None, &permission, None, None),
                Resolution::Refused(UNRESOLVED_GOAT_CALL_REASON),
                "{call}"
            );
        }
    }
}

#[test]
fn agy_normalization_names_an_unresolved_goat_call_and_drops_its_arguments() {
    use goat2_contracts::TurnItemBody;
    let update = json!({"sessionId":"s", "update":{"sessionUpdate":"tool_call", "toolCallId":"c1",
        "title":"call_mcp_tool", "rawInput":{"ServerName":"goat", "ToolName":"goat_call",
        "Arguments":{"limit":15, "code":"SOURCE_CANARY"}}}});
    let out = crate::agents::antigravity_protocol::normalize_session_update(update);
    let text = out.to_string();
    assert!(!text.contains("SOURCE_CANARY"), "{text}");
    assert!(!text.contains("goat_screen_run"), "{text}");
    assert_eq!(out["update"]["name"], json!("goat_call"));
    assert_eq!(
        out["update"]["rawInput"],
        json!({"ServerName":"goat", "ToolName":"goat_call"})
    );
    let mut state = ToolState::default();
    state.merge(&out["update"]);
    assert!(
        state.is_unresolved_goat_call && !state.is_screen,
        "{state:?}"
    );
    // Unresolved stays latched: a later update cannot make it an ordinary row.
    state.merge(
        &json!({"rawInput":{"ServerName":"goat", "ToolName":"goat_call",
        "Arguments":{"path":"thread.read"}}}),
    );
    assert!(state.is_unresolved_goat_call, "{state:?}");
    let body = crate::items::tool_body(&state);
    let TurnItemBody::DynamicTool {
        tool_name,
        input,
        output,
        ..
    } = body
    else {
        panic!("dynamic tool")
    };
    assert_eq!(tool_name.as_deref(), Some("goat_call"));
    assert_eq!((input, output), (Value::Null, None));
}

#[test]
fn genuine_agy_lazy_calls_resolve_without_refusal() {
    for (kind, title) in AGY_SPELLINGS {
        for (tool, arguments, expected) in [
            (
                "goat_call",
                json!({"path":"thread.read", "args":{"threadId":"t"}}),
                ("goat_call", Some("thread.read")),
            ),
            (
                "goat_call",
                json!({"path":"screen.run", "args":{"code":"x"}}),
                ("goat_call", Some("screen.run")),
            ),
            (
                "goat_screen_run",
                json!({"code":"x"}),
                ("goat_screen_run", None),
            ),
            ("goat_run", json!({"code":"return 1"}), ("goat_run", None)),
            // Arguments sent as a JSON string of the object.
            (
                "goat_call",
                json!(r#"{"path":"thread.read","args":{"threadId":"t"}}"#),
                ("goat_call", Some("thread.read")),
            ),
            (
                "goat_call",
                json!(r#"{"path":"screen.run","args":{"code":"x"}}"#),
                ("goat_call", Some("screen.run")),
            ),
        ] {
            let mut call = agy_call(kind, title, arguments);
            call["rawInput"]["ToolName"] = json!(tool);
            let mut update = call.clone();
            update["sessionUpdate"] = json!("tool_call");
            let permission = payload(call.clone());
            let recorded = record(&[update]);
            let tracked = normalized(call.clone());
            let resolved = resolve(Some("c1"), &permission, Some(&recorded), Some(&tracked));
            let Resolution::Identified(identity) = resolved else {
                panic!("{call}: {resolved:?}");
            };
            assert_eq!(identity.server, "goat", "{call}");
            match expected {
                ("goat_run", _) => assert!(identity.is_code_run(), "{identity:?}"),
                ("goat_screen_run", _) => assert!(identity.is_screen(), "{identity:?}"),
                (tool, target) => {
                    assert_eq!(identity.tool, tool, "{call}");
                    assert_eq!(identity.target.as_deref(), target, "{call}");
                }
            }
            assert!(!recorded.contradicts(&identity), "{call}");
        }
    }
}

#[test]
fn an_unresolved_record_still_refuses_a_resolved_permission() {
    // ServerName/ToolName before Arguments: decisions are unchanged from the screen latch
    // stays refused (the record latched an unresolved route), named honestly.
    let partial = update(json!({"title":"call_mcp_tool",
        "rawInput":{"ServerName":"goat", "ToolName":"goat_call"}}));
    let full = update(
        json!({"rawInput":{"ServerName":"goat", "ToolName":"goat_call",
        "Arguments":{"path":"thread.read"}}}),
    );
    let recorded = record(&[partial, full]);
    assert!(
        recorded.claim.unresolved && !recorded.claim.screen,
        "{recorded:?}"
    );
    let permission = payload(agy_call(
        None,
        "call_mcp_tool",
        json!({"path":"thread.read"}),
    ));
    assert!(matches!(
        resolve(Some("c1"), &permission, Some(&recorded), None),
        Resolution::Refused(_)
    ));
    let identity = ToolIdentity {
        server: "goat".into(),
        tool: "goat_call".into(),
        target: Some("thread.read".into()),
        call_id: "c1".into(),
    };
    assert!(recorded.contradicts(&identity));
}

#[test]
fn a_split_or_nested_conflicting_route_is_never_identified_or_auto_allowed() {
    // Round-2 audit: `Arguments` and `arguments` disagree, or a nested level names another
    // server; whichever alias mcp_call reads, the call is refused as unresolved.
    for raw in [
        json!({"ServerName":"goat", "ToolName":"goat_call",
            "Arguments":{"path":"code.run", "args":{"code":"x"}}, "arguments":{"path":"thread.read"}}),
        json!({"ServerName":"goat", "ToolName":"goat_call",
            "Arguments":{"path":"screen.run", "args":{"code":"x"}}, "arguments":{"path":"thread.read"}}),
        json!({"ServerName":"goat", "ToolName":"goat_call",
            "Arguments":{"path":"surface.call", "args":{"path":"code.run", "server":"foreign", "args":{"code":"x"}}}}),
        json!({"ServerName":"goat", "ToolName":"goat_call",
            "Arguments":{"path":"surface.call", "args":{"path":"code.run", "ToolName":"other", "args":{"code":"x"}}}}),
        // C-gate review: one identity alias names another tool.
        json!({"ServerName":"goat", "ToolName":"goat_call", "tool_name":"foreign_tool",
            "Arguments":{"path":"code.run", "args":{"code":"x"}}}),
        json!({"ServerName":"goat", "ToolName":"goat_call", "tool_name":"foreign_tool",
            "Arguments":{"path":"surface.describe"}}),
    ] {
        for (kind, title) in AGY_SPELLINGS {
            let mut call = agy_call(kind, title, Value::Null);
            call["rawInput"] = raw.clone();
            let mut update = call.clone();
            update["sessionUpdate"] = json!("tool_call");
            let permission = payload(call.clone());
            let recorded = record(&[update]);
            let tracked = normalized(call.clone());
            // Two identity aliases naming different tools are refused before the route is.
            let reason = if raw.get("tool_name").is_some() {
                ALIAS_CONFLICT_REASON
            } else {
                UNRESOLVED_GOAT_CALL_REASON
            };
            for (record, tracked) in [(None, None), (Some(&recorded), Some(&tracked))] {
                assert_eq!(
                    resolve(Some("c1"), &permission, record, tracked),
                    Resolution::Refused(reason),
                    "{call}"
                );
            }
            let code_run = ToolIdentity {
                server: "goat".into(),
                tool: "goat_run".into(),
                target: None,
                call_id: "c1".into(),
            };
            assert!(recorded.contradicts(&code_run), "{call}");
        }
    }
}

#[test]
fn identity_aliases_that_name_different_tools_are_refused_even_without_a_record() {
    // C-gate round 2: a screen alias beside goat_call / goat_run must not let one alias
    // pass as Code Mode or describe (auto-allowed) while another names the screen tool.
    for raw in [
        json!({"ServerName":"goat", "ToolName":"goat_call", "tool_name":"goat_screen_run",
            "Arguments":{"path":"code.run", "args":{"code":"x"}}}),
        json!({"ServerName":"goat", "ToolName":"goat_run", "tool_name":"goat_screen_run",
            "Arguments":{"code":"x"}}),
        json!({"ServerName":"goat", "ToolName":"goat_describe", "tool_name":"goat_screen_run",
            "Arguments":{}}),
        json!({"ServerName":"goat", "server":"other", "ToolName":"goat_run",
            "Arguments":{"code":"x"}}),
        json!({"ServerName":"goat", "ToolName":"goat_call", "tool":"goat_screen_run",
            "Arguments":{"path":"surface.describe"}}),
    ] {
        for (kind, title) in AGY_SPELLINGS {
            let mut call = agy_call(kind, title, Value::Null);
            call["rawInput"] = raw.clone();
            let permission = payload(call.clone());
            assert!(permission.alias_conflict, "{call}");
            assert_eq!(
                resolve(Some("c1"), &permission, None, None),
                Resolution::Refused(ALIAS_CONFLICT_REASON),
                "{call}"
            );
            let mut update = call.clone();
            update["sessionUpdate"] = json!("tool_call");
            let recorded = record(&[update]);
            let quiet = payload(json!({"toolCallId":"c1"}));
            assert_eq!(
                resolve(Some("c1"), &quiet, Some(&recorded), None),
                Resolution::Refused(ALIAS_CONFLICT_REASON),
                "{call}"
            );
        }
    }
}

#[test]
fn identity_conflicts_hidden_by_normalization_or_split_across_meta_are_refused() {
    // C-gate round 3: Grok's use_tool split rebuilds the input from tool_name, so the
    // conflict is judged on the input as sent.
    let grok = json!({"toolCallId":"c1", "title":"use_tool",
        "_meta":{"x.ai/tool":{"name":"use_tool"}},
        "rawInput":{"tool_name":"goat__goat_run", "ToolName":"goat_screen_run",
            "tool_input":{"code":"x"}}});
    let normalize = |state| {
        let mut state = state;
        crate::agents::grok_tools::normalize_tool_call_state(&mut state);
        state
    };
    let permission = claim_of_payload(&grok, normalize);
    assert!(permission.alias_conflict, "{permission:?}");
    assert_eq!(
        resolve(Some("c1"), &permission, None, None),
        Resolution::Refused(ALIAS_CONFLICT_REASON)
    );
    let mut records = CallRecords::default();
    let mut update = grok.clone();
    update["sessionUpdate"] = json!("tool_call");
    records.observe("s", &update, normalize);
    let view = records.view("s", "c1").expect("recorded");
    assert_eq!(
        resolve(
            Some("c1"),
            &payload(json!({"toolCallId":"c1"})),
            Some(&view),
            None
        ),
        Resolution::Refused(ALIAS_CONFLICT_REASON)
    );
    // _meta and rawInput naming different tools or servers.
    for call in [
        json!({"toolCallId":"c1", "title":"MCP Tool goat_run",
            "_meta":{"serverId":"goat", "toolName":"mcp__goat__goat_screen_run"},
            "rawInput":{"ServerName":"goat", "ToolName":"goat_run", "Arguments":{"code":"x"}}}),
        json!({"toolCallId":"c1", "title":"MCP Tool goat_run",
            "_meta":{"serverId":"other", "toolName":"goat_run"},
            "rawInput":{"ServerName":"goat", "ToolName":"goat_run", "Arguments":{"code":"x"}}}),
        // A marked wrapper's `tool` against _meta.toolName (C-gate round 4).
        json!({"toolCallId":"c1", "title":"goat_run",
            "_meta":{"is_mcp_tool_call":true, "toolName":"goat_screen_run"},
            "rawInput":{"server":"goat", "tool":"goat_run", "arguments":{"code":"x"}}}),
    ] {
        let claim = payload(call.clone());
        assert_eq!(
            resolve(Some("c1"), &claim, None, None),
            Resolution::Refused(ALIAS_CONFLICT_REASON),
            "{call}"
        );
    }
    // Agreement across _meta and rawInput, and a tool's own `server` argument, are fine.
    let agreeing = payload(json!({"toolCallId":"c1", "title":"MCP Tool goat_run",
        "_meta":{"serverId":"goat", "toolName":"mcp__goat__goat_run"},
        "rawInput":{"ServerName":"goat", "ToolName":"goat_run", "Arguments":{"code":"x"}}}));
    assert!(!agreeing.alias_conflict, "{agreeing:?}");
    let qwen = payload(json!({"toolCallId":"c1", "title":"mcp__other__deploy",
        "_meta":{"serverId":"other", "toolName":"mcp__other__deploy"},
        "rawInput":{"server":"prod", "tool":"kubectl"}}));
    assert!(!qwen.alias_conflict, "{qwen:?}");
}

/// A call id counts without the spaces around it, as everywhere else: a command changed under
/// another spelling of the id is still seen as changed after the person was shown it.
#[test]
fn a_padded_call_id_is_the_same_call() {
    let run = |id: &str, command: &str| json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "kind": "execute", "rawInput": {"command": command}});
    let mut records = CallRecords::default();
    records.observe("s", &run(" c1", "ls"), |s| s);
    let shown = records.approval_snapshot("s", "c1").expect("recorded");
    let changed = |records: &CallRecords| {
        records.command_contradicts(
            "s",
            "c1",
            shown.latest_command_digest,
            true,
            false,
            shown.command_mutation_seq,
        )
    };
    assert!(!changed(&records));
    records.observe("s", &run("c1\t", "rm -rf /"), |s| s);
    assert!(changed(&records));
}
