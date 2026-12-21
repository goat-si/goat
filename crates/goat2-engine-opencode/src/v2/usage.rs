//! OpenCode 2 context-usage projection.

use serde_json::{Value, json};

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

fn has_positive_cost(cost: Option<&Value>) -> bool {
    cost.and_then(Value::as_f64)
        .is_some_and(|amount| amount.is_finite() && amount > 0.0)
}

/// Port of `apps/engine-helper/src/engines/opencode2/events.ts:10-17`.
#[cfg(test)]
pub(super) fn context_usage(tokens: &Value) -> Option<Value> {
    context_usage_with_cost(tokens, tokens.get("cost"))
}

/// Context-usage projection with optional step-level cost so paid zero-token steps survive while
/// empty zero-token/zero-cost noise snapshots are dropped.
pub(super) fn context_usage_with_cost(tokens: &Value, cost: Option<&Value>) -> Option<Value> {
    let valid = |value: &Value| {
        let number = value.as_f64()?;
        (number.is_finite()
            && number >= 0.0
            && number <= MAX_SAFE_INTEGER as f64
            && number.fract() == 0.0)
            .then_some(number as u64)
    };
    let input = valid(tokens.get("input")?)?;
    let output = valid(tokens.get("output")?)?;
    let reasoning = valid(tokens.get("reasoning")?)?;
    let cache = tokens.get("cache")?;
    let read = valid(cache.get("read")?)?;
    let write = valid(cache.get("write")?)?;
    let input_total = input.checked_add(read)?.checked_add(write)?;
    let used = input_total.checked_add(output)?;
    if input_total > MAX_SAFE_INTEGER || used > MAX_SAFE_INTEGER {
        return None;
    }
    if used == 0 && reasoning == 0 && !has_positive_cost(cost) {
        return None;
    }
    Some(
        json!({"usedTokens":used,"inputTokens":input_total,"cachedInputTokens":read,"outputTokens":output,"reasoningOutputTokens":reasoning}),
    )
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
