use goat2_contracts::{ClientFrame, HostFrame};
use serde_json::{Value, json};

fn subscription(request: Value) -> Value {
    json!({
        "type": "subscribe_cards", "subId": "s", "after": null,
        "includeRemote": true, "projectPage": request
    })
}

#[test]
fn project_page_is_a_top_level_opt_in_on_the_existing_subscription() {
    for request in [
        json!({"kind":"initial"}),
        json!({"kind":"initial","sort":"settled"}),
        json!({"kind":"next","projectId":null,"before":null,"sort":"created_at"}),
        json!({"kind":"next","projectId":"p","nodeId":"machine-2","before":"opaque"}),
        json!({"kind":"initial","foldDescendants":true}),
        json!({"kind":"children","parentThreadId":"a","before":null}),
        json!({"kind":"children","parentThreadId":"a","nodeId":"machine-2","before":"opaque","subagents":true}),
        json!({"kind":"children","parentThreadId":"a","before":null,"unreadOnly":true}),
        json!({"kind":"lookup","threadIds":["a","b"],"nodeId":"machine-2"}),
        json!({"kind":"lookup","threadIds":vec!["a"; 20]}),
        json!({"kind":"search","query":"가".repeat(256)}),
        json!({"kind":"search","query":"p","before":"anchor"}),
        json!({"kind":"search","query":"fix","scopes":[{"projectId":"a"},{"projectId":"b","nodeId":"peer"}]}),
    ] {
        let wire = subscription(request);
        let parsed: ClientFrame = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), wire);
    }
}

#[test]
fn page_reply_preserves_scope_and_explicit_end_cursor() {
    for wire in [
        json!({"type":"card_page","subId":"s","pages":[]}),
        json!({"type":"card_page","subId":"s","pages":[
            {"projectId":"p","before":"opaque","totalCount":1000,"remaining":990},
            {"projectId":null,"before":null,"totalCount":10,"remaining":0}
        ]}),
        json!({"type":"card_page","subId":"s","nodeId":"machine-2","pages":[
            {"projectId":"p","nodeId":"machine-2","before":null,"totalCount":30,"remaining":0}
        ]}),
        json!({"type":"card_page","subId":"s","update":true,"pages":[
            {"projectId":null,"before":"opaque","totalCount":40,"remaining":30,"parentThreadId":"a","unreadCount":2},
            {"projectId":null,"before":"opaque","totalCount":3,"remaining":3,"parentThreadId":"a","subagents":true}
        ]}),
    ] {
        let parsed: HostFrame = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), wire);
    }
}

#[test]
fn legacy_subscriptions_still_omit_new_fields_and_ignore_future_opt_ins() {
    let wire = r#"{"type":"subscribe_cards","subId":"s","after":null}"#;
    let mut future: Value = serde_json::from_str(wire).unwrap();
    future["futureOptIn"] = json!({"kind":"initial"});
    let parsed: ClientFrame = serde_json::from_value(future).unwrap();
    assert_eq!(serde_json::to_string(&parsed).unwrap(), wire);
}

#[test]
fn malformed_and_oversized_requests_are_rejected() {
    for request in [
        Value::Null,
        json!({"kind":"initial","sort":null}),
        json!({"kind":"next","before":null}),
        json!({"kind":"next","projectId":null}),
        json!({"kind":"next","projectId":null,"before":null,"nodeId":null}),
        json!({"kind":"lookup","threadIds":["a"],"nodeId":"bad node"}),
        json!({"kind":"lookup","threadIds":vec!["a"; 21]}),
        json!({"kind":"search","query":"가".repeat(257)}),
        json!({"kind":"search","query":"x","scopes":[]}),
        json!({"kind":"search","query":"x","before":null}),
        json!({"kind":"search","query":"x","scopes":[{"projectId":""}]}),
        json!({"kind":"search","query":"x","scopes":vec![json!({"projectId":"p"});201]}),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(subscription(request.clone())).is_err(),
            "{request}"
        );
    }
}
