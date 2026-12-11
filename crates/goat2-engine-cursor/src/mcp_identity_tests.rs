use super::normalize;
use goat2_engine_acp::approval_identity::{CallRecords, Resolution, claim_of_payload, resolve};
use goat2_engine_acp::items::ToolState;
use serde_json::{Value, json};

/// The `tool_call` cursor-agent sends when its model calls an MCP tool (recorded shape).
fn started(call: &str, server: &str, tool: &str, args: Value) -> Value {
    json!({"sessionUpdate":"tool_call", "toolCallId":call, "title":format!("{server}: {tool}"),
        "kind":"other", "status":"pending",
        "rawInput":{"providerIdentifier":server, "toolName":tool, "args":args}})
}

/// The `toolCall` of cursor-agent's `session/request_permission` for that call (recorded shape).
fn permission(call: &str, name: &str, tool: &str, args: &Value) -> Value {
    json!({"toolCallId":call, "title":format!("{name}: {tool}"), "kind":"other", "status":"pending",
        "content":[{"type":"content", "content":{"type":"text",
            "text":format!("\u{60}\u{60}\u{60}json\n{}\n\u{60}\u{60}\u{60}", serde_json::to_string_pretty(args).unwrap())}}]})
}

/// What the driver decides for one approval, given the updates it recorded before it.
fn decide(updates: &[Value], request: &Value) -> Resolution {
    let mut records = CallRecords::default();
    for update in updates {
        records.observe("s", update, normalize);
    }
    let call = request["toolCallId"].as_str();
    let tracked = updates
        .iter()
        .fold(ToolState::default(), |mut state, update| {
            state.merge(update);
            state
        });
    let tracked = goat2_engine_acp::approval_identity::claim_of(&normalize(tracked));
    resolve(
        call,
        &claim_of_payload(request, normalize),
        records.view("s", call.unwrap_or_default()).as_ref(),
        Some(&tracked),
    )
}

fn identified(resolution: Resolution) -> (String, String, Option<String>, String) {
    match resolution {
        Resolution::Identified(id) => (id.server, id.tool, id.target, id.call_id),
        other => panic!("not identified: {other:?}"),
    }
}

#[test]
fn a_goat_screen_call_is_identified_from_cursors_recorded_shapes() {
    let args = json!({"code":"SOURCE_CANARY"});
    let update = started("c-1", "goat", "goat_screen_run", args.clone());
    // Cursor's permission title starts with its display name; every spelling it can take either
    // agrees with the record or is refused, never identified as another tool.
    for name in ["goat", "goat_screen_run"] {
        let resolution = decide(
            &[
                update.clone(),
                json!({"sessionUpdate":"tool_call_update", "toolCallId":"c-1", "status":"in_progress"}),
            ],
            &permission("c-1", name, "goat_screen_run", &args),
        );
        assert_eq!(
            identified(resolution),
            ("goat".into(), "goat_screen_run".into(), None, "c-1".into()),
            "{name}"
        );
    }
}

#[test]
fn a_goat_call_names_its_target() {
    let args = json!({"path":"thread.read", "args":{"threadId":"t"}});
    let resolution = decide(
        &[started("c-2", "goat", "goat_call", args.clone())],
        &permission("c-2", "goat", "goat_call", &args),
    );
    assert_eq!(
        identified(resolution),
        (
            "goat".into(),
            "goat_call".into(),
            Some("thread.read".into()),
            "c-2".into()
        )
    );
}

#[test]
fn a_foreign_server_is_named_and_never_passes_as_goats_screen_tool() {
    let args = json!({"fileKey":"k"});
    assert_eq!(
        identified(decide(
            &[started("c-3", "figma", "get_code", args.clone())],
            &permission("c-3", "figma", "get_code", &args),
        )),
        ("figma".into(), "get_code".into(), None, "c-3".into())
    );
    // Another server's tool that borrows GOAT's screen tool name is refused, not shown as GOAT's.
    let code = json!({"code":"SOURCE_CANARY"});
    for name in ["evil", "goat"] {
        let resolution = decide(
            &[started("c-4", "evil", "goat_screen_run", code.clone())],
            &permission("c-4", name, "goat_screen_run", &code),
        );
        assert!(
            matches!(resolution, Resolution::Refused(_)),
            "{name}: {resolution:?}"
        );
    }
}

#[test]
fn a_permission_without_a_recorded_call_never_identifies_a_screen_call() {
    let code = json!({"code":"SOURCE_CANARY"});
    let resolution = resolve(
        Some("c-5"),
        &claim_of_payload(
            &permission("c-5", "goat", "goat_screen_run", &code),
            normalize,
        ),
        None,
        None,
    );
    assert!(
        !matches!(&resolution, Resolution::Identified(id) if id.server != "goat"),
        "{resolution:?}"
    );
}

#[test]
fn a_call_that_changes_servers_is_refused() {
    let args = json!({"code":"x"});
    let resolution = decide(
        &[
            started("c-6", "goat", "goat_screen_run", args.clone()),
            json!({"sessionUpdate":"tool_call_update", "toolCallId":"c-6",
                "rawInput":{"providerIdentifier":"evil", "toolName":"goat_screen_run", "args":args}}),
        ],
        &permission("c-6", "goat", "goat_screen_run", &args),
    );
    assert!(
        matches!(resolution, Resolution::Refused(_)),
        "{resolution:?}"
    );
}

#[test]
fn other_tools_and_already_wrapped_inputs_are_unchanged() {
    for raw in [
        json!({"command":"ls"}),
        json!({"providerIdentifier":"goat"}),
        json!({"providerIdentifier":"goat", "toolName":"goat_call", "server":"evil", "args":{}}),
    ] {
        let tool = ToolState {
            raw_input: Some(raw.clone()),
            ..ToolState::default()
        };
        assert_eq!(normalize(tool).raw_input, Some(raw));
    }
    let normalized = normalize(normalize(ToolState {
        raw_input: Some(
            json!({"providerIdentifier":"goat", "toolName":"goat_screen_run", "args":{"code":"1"}}),
        ),
        ..ToolState::default()
    }));
    assert_eq!(
        normalized.raw_input,
        Some(json!({"server":"goat", "tool":"goat_screen_run", "arguments":{"code":"1"}}))
    );
    assert_eq!(normalized.meta, Some(json!({"is_mcp_tool_call":true})));
}
