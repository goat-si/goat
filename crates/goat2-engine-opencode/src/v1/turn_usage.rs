//! OpenCode step-finish token accounting.
use serde_json::{Value, json};

/// Port of `apps/engine-helper/src/engines/opencode/turnUsage.ts:8-15`.
pub(super) fn context_usage(step: &Value) -> Option<Value> {
    const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
    let tokens = step.get("tokens")?;
    let cache = tokens.get("cache")?;
    let count =
        |value: &Value, key: &str| value.get(key)?.as_u64().filter(|v| *v <= MAX_SAFE_INTEGER);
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
    Some(
        json!({"usedTokens": used_tokens, "inputTokens": input_tokens,
        "cachedInputTokens": read, "outputTokens": output, "reasoningOutputTokens": reasoning}),
    )
}

#[cfg(test)]
#[path = "turn_usage_tests.rs"]
mod tests;
