//! Arguments are checked against the schema the server listed before a call leaves, and one unusable tool does not
//! take the others with it.

use super::session_loss::{talk, tool_call};
use super::*;

fn tools() -> Value {
    json!([
        {"name": "strict", "inputSchema": {
            "type": "object", "additionalProperties": false, "required": ["threadId", "text"],
            "properties": {"threadId": {"type": "string"}, "text": {"type": "string"}, "replyTo": {"type": "string"}}}},
        {"name": "open", "inputSchema": {"type": "object", "properties": {"q": {"type": "string"}}, "required": ["q"]}},
        {"name": "owns_summary", "inputSchema": {"type": "object", "properties": {"toolSummary": {"type": "string"}}}},
        {"name": "broken", "inputSchema": {"type": "object", "properties": {"a": {}}, "required": ["a", "ghost"]}}
    ])
}

async fn listed(driver: &str) -> (Env, Gateway, Value) {
    let e = env().await;
    signed_in(&e).await;
    *e.fake.mcp_tools.lock().unwrap() = Some(tools());
    let g = session(&e, driver, "thr-1").await.unwrap();
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let (status, _, body) = talk(&g, None, list).await;
    assert_eq!(status, 200, "{body}");
    (e, g, body)
}

fn calls(e: &Env) -> usize {
    e.fake.upstream_auth_seen.lock().unwrap().len()
}

fn sent_arguments(e: &Env) -> Value {
    let body: Value = serde_json::from_str(&e.fake.last_mcp_body.lock().unwrap()).unwrap();
    body["params"]["arguments"].clone()
}

#[tokio::test]
async fn missing_and_unknown_arguments_are_refused_by_name_before_anything_leaves() {
    let (e, g, _) = listed("codex").await;
    let before = calls(&e);
    let (status, _, body) = talk(&g, None, tool_call(2, "strict", json!({"text": "a"}))).await;
    assert_eq!(status, 200);
    assert_eq!(body["id"], 2);
    assert_eq!(body["error"]["code"], -32602, "{body}");
    assert_eq!(body["error"]["data"]["reason"], "invalid_arguments");
    assert_eq!(body["error"]["data"]["missing"], json!(["threadId"]));
    assert_eq!(body["error"]["data"]["nothingSent"], true);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("'threadId'")
    );

    let arguments = json!({"threadId": "t", "text": "a", "REPLY_TO": "x", "colour": 1});
    let (_, _, body) = talk(&g, None, tool_call(3, "strict", arguments)).await;
    assert_eq!(
        body["error"]["data"]["unknown"],
        json!([{"name": "REPLY_TO", "didYouMean": "replyTo"}, {"name": "colour"}])
    );
    // No arguments at all.
    let bare =
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "open"}});
    let (_, _, body) = talk(&g, None, bare).await;
    assert_eq!(body["error"]["data"]["missing"], json!(["q"]));
    // A batch goes out whole or not at all.
    let batch = json!([
        tool_call(5, "open", json!({"q": "a"})),
        tool_call(6, "strict", json!({}))
    ]);
    let (_, _, body) = talk(&g, None, batch).await;
    assert_eq!(body[0]["id"], 5);
    assert_eq!(
        body[1]["error"]["data"]["missing"],
        json!(["threadId", "text"])
    );
    assert_eq!(calls(&e), before, "nothing reached the server");

    // The tool that takes more than it lists still does.
    let (status, _, body) = talk(&g, None, tool_call(7, "open", json!({"q": "a", "z": 1}))).await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["ok"], true, "{body}");
    assert_eq!(calls(&e), before + 1);
}

#[tokio::test]
async fn the_check_uses_the_whole_schema_when_the_engine_got_a_short_list() {
    let mut many = tools().as_array().unwrap().clone();
    let mut wide = serde_json::Map::new();
    for n in 0..40 {
        wide.insert(format!("p{n:02}"), json!({"description": "x".repeat(200)}));
    }
    for n in 0..13 {
        many.push(json!({"name": format!("wide_{n}"), "inputSchema": {
            "type": "object", "additionalProperties": false, "properties": wide}}));
    }
    let e = env().await;
    signed_in(&e).await;
    *e.fake.mcp_tools.lock().unwrap() = Some(json!(many));
    let g = session(&e, "opencode", "thr-1").await.unwrap();
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    talk(&g, None, list).await;
    let (_, _, body) = talk(&g, None, tool_call(2, "wide_3", json!({"p39": 1}))).await;
    assert_eq!(body["result"]["ok"], true, "{body}");
    let (_, _, body) = talk(&g, None, tool_call(3, "wide_3", json!({"p-3-9": 1}))).await;
    assert_eq!(
        body["error"]["data"]["unknown"],
        json!([{"name": "p-3-9", "didYouMean": "p39"}])
    );
}

#[tokio::test]
async fn internal_keys_stay_here_unless_the_tool_declares_them() {
    let (e, g, _) = listed("codex").await;
    let arguments = json!({"q": "a", "toolSummary": "looks for a"});
    talk(&g, None, tool_call(2, "open", arguments)).await;
    assert_eq!(sent_arguments(&e), json!({"q": "a"}));
    let arguments = json!({"threadId": "t", "text": "a", "toolSummary": "s"});
    let (_, _, body) = talk(&g, None, tool_call(3, "strict", arguments)).await;
    assert_eq!(body["result"]["ok"], true, "{body}");
    assert_eq!(sent_arguments(&e), json!({"threadId": "t", "text": "a"}));
    let arguments = json!({"toolSummary": "mine"});
    talk(&g, None, tool_call(4, "owns_summary", arguments.clone())).await;
    assert_eq!(sent_arguments(&e), arguments);
}

#[tokio::test]
async fn one_tool_with_an_impossible_schema_is_left_out_alone() {
    for driver in ["codex", "opencode"] {
        let (e, g, body) = listed(driver).await;
        let names: Vec<&str> = body["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(names, ["strict", "open", "owns_summary"], "{driver}");
        let before = calls(&e);
        let (_, _, body) = talk(&g, None, tool_call(2, "broken", json!({"a": 1}))).await;
        assert_eq!(body["error"]["data"]["reason"], "tool_quarantined");
        assert_eq!(calls(&e), before);
    }
}
