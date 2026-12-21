use super::context_usage;
use serde_json::json;

#[test]
fn accounts_for_cache_and_reasoning() {
    let step = json!({"tokens":{"input":10,"output":4,"reasoning":2,"cache":{"read":3,"write":5}}});
    assert_eq!(
        context_usage(&step),
        Some(
            json!({"usedTokens":22,"inputTokens":18,"cachedInputTokens":3,"outputTokens":4,"reasoningOutputTokens":2})
        )
    );
}
#[test]
fn rejects_missing_negative_fractional_and_unsafe_counts_and_sums() {
    for input in [
        json!({}),
        json!({"tokens":{"input":-1,"output":1,"reasoning":1,"cache":{"read":1,"write":1}}}),
        json!({"tokens":{"input":1.5,"output":1,"reasoning":1,"cache":{"read":1,"write":1}}}),
        json!({"tokens":{"input":9007199254740991u64,"output":1,"reasoning":1,"cache":{"read":1,"write":1}}}),
    ] {
        assert_eq!(context_usage(&input), None);
    }
}

#[test]
fn accepts_json_numbers_with_integral_fractional_notation() {
    let step = json!({"tokens":{"input":1.0,"output":2.0,"reasoning":0.0,"cache":{"read":0.0,"write":0.0}}});
    assert_eq!(context_usage(&step).unwrap()["usedTokens"], 3);
}

#[test]
fn drops_empty_zero_token_zero_cost_noise_but_keeps_paid_or_reasoning_snapshots() {
    let empty =
        json!({"tokens":{"input":0,"output":0,"reasoning":0,"cache":{"read":0,"write":0}}});
    assert_eq!(context_usage(&empty), None);

    let zero_cost = json!({"cost":0.0,"tokens":{"input":0,"output":0,"reasoning":0,"cache":{"read":0,"write":0}}});
    assert_eq!(context_usage(&zero_cost), None);

    let paid = json!({"cost":0.02,"tokens":{"input":0,"output":0,"reasoning":0,"cache":{"read":0,"write":0}}});
    assert_eq!(context_usage(&paid).unwrap()["usedTokens"], 0);

    let reasoning_only =
        json!({"tokens":{"input":0,"output":0,"reasoning":4,"cache":{"read":0,"write":0}}});
    assert_eq!(
        context_usage(&reasoning_only).unwrap()["reasoningOutputTokens"],
        4
    );
}
