use super::*;
use serde_json::json;

#[test]
fn an_api_retry_is_classed_and_counted_as_v1_does() {
    let (failure, retry) = api_retry(&json!({"type": "system", "subtype": "api_retry",
            "attempt": 2, "max_retries": 10, "retry_delay_ms": 1500.7,
            "error_status": 529, "error": "overloaded_error"}));
    assert_eq!(
        failure.class,
        goat2_contracts::ProviderFailureClass::ProviderError
    );
    assert_eq!(failure.message, "Claude API overloaded error.");
    assert_eq!(failure.code.as_deref(), Some("api_error_529"));
    assert_eq!(
        (retry.attempt, retry.max_attempts, retry.retry_delay_ms),
        (2, Some(10), Some(1500))
    );
    let (failure, _) = api_retry(
        &json!({"attempt": 1, "max_retries": 10, "retry_delay_ms": 0,
            "error_status": null, "error": "connection_error"}),
    );
    assert_eq!(
        failure.class,
        goat2_contracts::ProviderFailureClass::TransportError
    );
    assert_eq!(failure.code.as_deref(), Some("connection_error"));
    let (failure, _) =
        api_retry(&json!({"attempt": 1, "error_status": 429, "error": "rate_limit_error"}));
    assert_eq!(
        failure.class,
        goat2_contracts::ProviderFailureClass::UsageLimit
    );
    // An error this build does not know is never passed on (it is provider text).
    let secret = "sk-ant-api03-SECRETSECRETSECRET";
    let (failure, _) = api_retry(&json!({"attempt": 1, "error_status": null, "error": secret}));
    assert_eq!(failure.code.as_deref(), Some("unknown_error"));
    assert_eq!(failure.message, "Claude API unknown error.");
    assert!(!format!("{failure:?}").contains("SECRET"));
}
