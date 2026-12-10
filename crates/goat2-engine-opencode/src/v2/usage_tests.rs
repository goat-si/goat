use super::context_usage;
use serde_json::json;

#[test]
fn validates_context_usage_and_safe_integer_sums() {
    assert!(
        context_usage(
            &json!({"input":1.0,"output":1.0,"reasoning":0.0,"cache":{"read":0.0,"write":0.0}})
        )
        .is_some()
    );
    assert_eq!(
        context_usage(&json!({"input":10,"output":3,"reasoning":2,"cache":{"read":4,"write":5}})),
        Some(
            json!({"usedTokens":22,"inputTokens":19,"cachedInputTokens":4,"outputTokens":3,"reasoningOutputTokens":2})
        )
    );
    for value in [
        json!({"input":1,"output":1,"reasoning":1}),
        json!({"input":-1,"output":1,"reasoning":1,"cache":{"read":0,"write":0}}),
        json!({"input":9007199254740991u64,"output":1,"reasoning":0,"cache":{"read":0,"write":0}}),
        json!({"input":1.5,"output":1,"reasoning":1,"cache":{"read":0,"write":0}}),
    ] {
        assert!(context_usage(&value).is_none());
    }
}
