//! Mistral Vibe (`mistral-vibe`, local `vibe` / `mistral-vibe` / `vibe-acp`). v1
//! `packages/provider-acp-registry/src/server/adapter.ts@916b5ccc1b2` (100-145).

use goat2_contracts::{ProviderFailure, ProviderFailureClass, ProviderRetry};
use serde_json::Value;

use crate::flavor::FlavorEvent;

/// Mistral Vibe (v2.25.5) reports SDK backoff through this ACP extension.
pub const MISTRAL_VIBE_RETRYING: &str = "_session/retrying";

/// v1 `registerMistralVibeAcpExtensions` (:109-129): a provider failure Vibe retries, reported on the run. Vibe
/// numbers no attempts and announces no delay. A rate limit it waits out is a provider error: a spent
/// usage limit would end the wait.
pub fn mistral_vibe_retry(params: &Value) -> Option<FlavorEvent> {
    let text = |key: &str| params.get(key).and_then(Value::as_str);
    let (session_id, category, detail) = (text("sessionId")?, text("category")?, text("detail")?);
    let class = match category {
        "rate_limited" | "server_error" => ProviderFailureClass::ProviderError,
        "timed_out" | "connection" => ProviderFailureClass::TransportError,
        "unknown" => ProviderFailureClass::KnownUnknown,
        _ => return None,
    };
    Some(FlavorEvent::ProviderRetry {
        session_id: session_id.to_owned(),
        failure: ProviderFailure {
            class,
            message: detail.to_owned(),
            code: Some(category.to_owned()),
            retryable: Some(true),
            reset_at: None,
            log: None,
        },
        retry: ProviderRetry {
            attempt: 0,
            max_attempts: None,
            retry_delay_ms: None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_known_retry_of_a_session_is_reported() {
        let class = |params: Value| match mistral_vibe_retry(&params) {
            Some(FlavorEvent::ProviderRetry { failure, .. }) => Some(failure.class),
            _ => None,
        };
        let of =
            |category: &str| class(json!({"sessionId": "s", "category": category, "detail": "d"}));
        assert_eq!(
            of("rate_limited"),
            Some(ProviderFailureClass::ProviderError)
        );
        assert_eq!(
            of("server_error"),
            Some(ProviderFailureClass::ProviderError)
        );
        assert_eq!(of("timed_out"), Some(ProviderFailureClass::TransportError));
        assert_eq!(of("connection"), Some(ProviderFailureClass::TransportError));
        assert_eq!(of("unknown"), Some(ProviderFailureClass::KnownUnknown));
        assert_eq!(of("other"), None);
        assert_eq!(class(json!({"category": "unknown", "detail": "d"})), None);
        assert_eq!(
            class(json!({"sessionId": "s", "category": "unknown"})),
            None
        );
    }
}
