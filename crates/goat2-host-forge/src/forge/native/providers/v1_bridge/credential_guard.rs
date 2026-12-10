//! Credential scanning for helper-shaped results (`apps/forge-helper/src/server.ts`).

use serde_json::Value;

/// `containsCredential`: reject tokens in object keys as well as string values.
pub(crate) fn contains_credential(value: &Value, token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    match value {
        Value::String(value) => value.contains(token),
        Value::Array(values) => values.iter().enumerate().any(|(index, value)| {
            index.to_string().contains(token) || contains_credential(value, token)
        }),
        Value::Object(values) => values
            .iter()
            .any(|(key, value)| key.contains(token) || contains_credential(value, token)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_nested_credentials_in_keys_and_values() {
        assert!(contains_credential(
            &json!({"nested":[{"prefix-secret-suffix":1}]}),
            "secret"
        ));
        assert!(contains_credential(
            &json!({"nested":[{"text":"prefix-secret-suffix"}]}),
            "secret"
        ));
        assert!(!contains_credential(
            &json!({"nested":[{"text":"other"}]}),
            "secret"
        ));
        assert!(!contains_credential(&json!({"any": "value"}), ""));
        assert!(contains_credential(&json!([null]), "0"));
    }
}
