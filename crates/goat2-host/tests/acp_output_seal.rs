//! The ACP driver's scrubbed tool output passes the store's seal unchanged: the session token's
//! `[redacted]` and the shared ruleset's `[REDACTED]` are both fixed points of the real
//! `goat2_thread_store::seal_tool_output` (the ACP crate's own test restates the store's rules,
//! as it does not depend on the store).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use goat2_contracts::TurnItemBody;
use goat2_engine_acp::tool_redaction::ToolRedaction;
use serde_json::json;

#[test]
fn the_store_seal_keeps_the_acp_scrubbed_output() {
    let token = "goat-mcp-TOKEN-0123456789";
    let redaction = ToolRedaction::new(token, None);

    let text =
        format!("said {token}\napiKey={token}\nAuthorization: Bearer sk-abcdefghijklmnopqrstuvwx");
    let scrubbed = redaction.scrub_output_text(&text);
    assert!(!scrubbed.contains(token));
    let mut command = TurnItemBody::CommandExecution {
        input: "echo".into(),
        command_actions: None,
        output: Some(scrubbed.clone()),
        output_omitted: None,
        output_indicates_failure: None,
        exit_code: Some(0),
    };
    goat2_thread_store::seal_tool_output(&mut command);
    let TurnItemBody::CommandExecution { output, .. } = &command else {
        unreachable!()
    };
    assert_eq!(output.as_deref(), Some(scrubbed.as_str()));

    let mut value = json!({
        "plain": format!("said {token}"),
        "assignment": format!("apiKey={token}"),
        "password": "hunter2-plain",
        token: "key is the token",
    });
    redaction.scrub_output_value(&mut value);
    assert!(!value.to_string().contains(token));
    let mut dynamic = TurnItemBody::DynamicTool {
        tool_name: Some("mcp".into()),
        input: json!({}),
        output: Some(value.clone()),
        output_omitted: None,
        tool_summary: None,
        output_meta: None,
    };
    goat2_thread_store::seal_tool_output(&mut dynamic);
    let TurnItemBody::DynamicTool { output, .. } = &dynamic else {
        unreachable!()
    };
    assert_eq!(output.as_ref(), Some(&value));
}
