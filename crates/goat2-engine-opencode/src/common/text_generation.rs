//! apps/engine-helper/src/textGeneration.ts structured reply helpers.
use serde_json::Value;

/// apps/engine-helper/src/textGeneration.ts:8: extract the first balanced JSON object.
pub(crate) fn extract_json_object(raw: &str) -> &str {
    let trimmed = raw.trim();
    let Some(start) = trimmed.find('{') else {
        return trimmed;
    };
    let (mut depth, mut in_string, mut escaping) = (0usize, false, false);
    for (offset, ch) in trimmed[start..].char_indices() {
        if in_string {
            if escaping {
                escaping = false;
            } else if ch == '\\' {
                escaping = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else if ch == '"' {
            in_string = true;
        } else if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                return &trimmed[start..start + offset + 1];
            }
        }
    }
    &trimmed[start..]
}
/// apps/engine-helper/src/textGeneration.ts:56: parse without disclosing output on error.
pub(crate) fn parse_json_reply(raw: &str, provider: &str) -> Result<Value, String> {
    let candidate = extract_json_object(raw);
    if candidate.is_empty() {
        return Err(format!("{provider} returned empty output."));
    }
    serde_json::from_str(candidate)
        .map_err(|_| format!("{provider} returned invalid structured output."))
}
