//! OpenCode step-finish token accounting.
use serde_json::{Value, json};

/// Port of `apps/engine-helper/src/engines/opencode/turnUsage.ts:8-15`.
pub(super) fn context_usage(step: &Value) -> Option<Value> {
    const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
    let tokens = step.get("tokens")?;
    let cache = tokens.get("cache")?;
    let count = |value: &Value, key: &str| {
        let number = value.get(key)?;
        if let Some(integer) = number.as_u64() {
            return (integer <= MAX_SAFE_INTEGER).then_some(integer);
        }
        let float = number.as_f64()?;
        (float.is_finite()
            && float >= 0.0
            && float <= MAX_SAFE_INTEGER as f64
            && float.fract() == 0.0)
            .then_some(float as u64)
    };
    let input = count(tokens, "input")?;
    let output = count(tokens, "output")?;
    let reasoning = count(tokens, "reasoning")?;
    let read = count(cache, "read")?;
    let write = count(cache, "write")?;
    let input_tokens = input.checked_add(read)?.checked_add(write)?;
    let used_tokens = input_tokens.checked_add(output)?;
    if input_tokens > MAX_SAFE_INTEGER || used_tokens > MAX_SAFE_INTEGER {
        return None;
    }
    let has_positive_cost = step
        .get("cost")
        .or_else(|| tokens.get("cost"))
        .and_then(Value::as_f64)
        .is_some_and(|amount| amount.is_finite() && amount > 0.0);
    if used_tokens == 0 && reasoning == 0 && !has_positive_cost {
        return None;
    }
    Some(
        json!({"usedTokens": used_tokens, "inputTokens": input_tokens,
        "cachedInputTokens": read, "outputTokens": output, "reasoningOutputTokens": reasoning}),
    )
}

#[cfg(test)]
#[path = "turn_usage_tests.rs"]
mod tests;
