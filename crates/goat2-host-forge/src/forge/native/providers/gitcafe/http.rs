//! GitCafe's API transport, shared by the provider's reads and writes.

use serde_json::Value;

use super::super::super::{ForgeAuth, ForgeHttpError, ForgeMethod, ForgeRequest};
use super::super::v1_bridge::{Call, ClientPool, Failure, FailureReason, V1Error, V1Result};

/// GitCafeApi.ts:156-179 reads the complete response without a provider-specific limit.
/// Unlike v1, the shared client bounds buffering; the provider must configure its pool with this
/// 32 MiB limit. Oversized responses become a sanitized `failed` provider error.
pub(crate) const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

/// Send a GitCafe API request and decode its JSON answer.
///
/// GitCafeApi.ts:121-210 returns text; JSON decoding is performed by its callers. Here invalid
/// JSON is a sanitized provider failure. Use `request_raw` for empty or non-JSON answers.
pub(super) async fn request(
    pool: &ClientPool,
    call: &Call,
    method: ForgeMethod,
    path: &str,
    body: Option<Value>,
) -> V1Result<Value> {
    let text = request_raw(pool, call, method, path, body).await?;
    serde_json::from_str(&text).map_err(|_| failed())
}

/// Send a request and return its response text, including an empty successful response.
///
/// Port of GitCafeApi.ts:121-210. The shared client never follows redirects, whereas v1 follows
/// up to three validated same-origin API redirects; redirected reads fail and mutations with an
/// unknown outcome fail. The client may also retry reads, unlike this v1 request layer.
pub(super) async fn request_raw(
    pool: &ClientPool,
    call: &Call,
    method: ForgeMethod,
    path: &str,
    body: Option<Value>,
) -> V1Result<String> {
    let host = call.host.trim().to_ascii_lowercase();
    if !matches!(host.as_str(), "git.cafe" | "staging.git.cafe") || !path.starts_with('/') {
        return Err(failed());
    }
    let client = pool.client(&format!("https://{host}"))?;
    let url = client.url(&format!("/api{path}")).map_err(|_| failed())?;
    // URL parsing normalizes dot segments. Refuse a path that would leave the API prefix.
    if !url.path().starts_with("/api/") {
        return Err(failed());
    }
    let mut request = ForgeRequest::new(method, url)
        .auth(ForgeAuth::bearer(&call.token))
        .header("accept", "application/json")
        .header("user-agent", "goat");
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = call
        .send(&client, request)
        .await?
        .map_err(transport_failure)?;
    if !response.is_success() {
        let retry_at = if response.status() == 429 {
            let now = chrono::DateTime::parse_from_rfc3339(&call.now_iso())
                .ok()
                .and_then(|time| u64::try_from(time.timestamp_millis()).ok());
            now.and_then(|now| retry_after(response.header("retry-after"), now))
        } else {
            None
        };
        return Err(Failure {
            reason: reason_for_status(response.status()),
            retry_at,
        }
        .into());
    }
    // Fetch's response.text() replaces invalid UTF-8, rather than rejecting the response.
    Ok(String::from_utf8_lossy(response.body()).into_owned())
}

/// GitCafeApi.ts:69-78, without returning provider-controlled error text.
fn reason_for_status(status: u16) -> FailureReason {
    match status {
        401 => FailureReason::Unauthenticated,
        403 => FailureReason::Forbidden,
        404 => FailureReason::NotFound,
        429 => FailureReason::RateLimited,
        _ => FailureReason::Failed,
    }
}

/// SourceControlRateLimit.ts:89-99. HTTP dates and RFC 3339 timestamps cover standard
/// Retry-After values; JavaScript Date.parse accepts additional nonstandard date formats.
fn retry_after(header: Option<&str>, now: u64) -> Option<u64> {
    const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
    let value = header?.trim();
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        return value
            .parse::<u64>()
            .ok()?
            .checked_mul(1_000)?
            .checked_add(now)
            .filter(|retry| *retry <= MAX_SAFE_INTEGER);
    }
    let date = chrono::DateTime::parse_from_rfc2822(value)
        .or_else(|_| chrono::DateTime::parse_from_rfc3339(value))
        .ok()?;
    u64::try_from(date.timestamp_millis())
        .ok()
        .filter(|retry| *retry > now)
}

/// GitCafeApi.ts:181-186 maps transport and response-reading failures to `failed`.
fn transport_failure(error: ForgeHttpError) -> V1Error {
    match error {
        ForgeHttpError::RateLimited { retry_at } => Failure {
            reason: FailureReason::RateLimited,
            retry_at,
        }
        .into(),
        ForgeHttpError::Unauthorized => Failure::new(FailureReason::Unauthenticated).into(),
        ForgeHttpError::Forbidden => Failure::new(FailureReason::Forbidden).into(),
        ForgeHttpError::NotFound => Failure::new(FailureReason::NotFound).into(),
        _ => failed(),
    }
}

fn failed() -> V1Error {
    Failure::new(FailureReason::Failed).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::ForgeHttpConfig;
    use crate::forge::native::providers::v1_bridge::Clock;
    use crate::forge::native::replay::{Exchange, ReplayServer};
    use crate::secrets::SecretValue;
    use serde_json::json;

    fn call() -> Call {
        Call {
            cwd: String::new(),
            host: "git.cafe".into(),
            repository: "owner/repo".into(),
            origin: "https://git.cafe".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::fixed("2026-01-01T00:00:00.000Z"),
        }
    }

    fn pool(server: &ReplayServer) -> ClientPool {
        ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            max_body_bytes: MAX_BODY_BYTES,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin())
    }

    #[tokio::test]
    async fn sends_json_and_accepts_empty_response() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("POST", "/api/repos/a?x=1", 200)
                    .expect_header("authorization", "Bearer test-token")
                    .expect_header("accept", "application/json")
                    .expect_header("user-agent", "goat")
                    .expect_header("content-type", "application/json")
                    .expect_json(json!({"title":"hello"}))
                    .json(json!({"ok":true})),
                Exchange::new("DELETE", "/api/repos/a", 204),
            ],
            "test-token",
        )
        .await;
        let pool = pool(&server);
        assert_eq!(
            request(
                &pool,
                &call(),
                ForgeMethod::Post,
                "/repos/a?x=1",
                Some(json!({"title":"hello"}))
            )
            .await,
            Ok(json!({"ok":true}))
        );
        assert_eq!(
            request_raw(&pool, &call(), ForgeMethod::Delete, "/repos/a", None).await,
            Ok(String::new())
        );
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn maps_http_errors_and_rejects_invalid_json_and_redirects() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/x", 401),
                Exchange::new("GET", "/api/x", 403),
                Exchange::new("GET", "/api/x", 404),
                Exchange::new("GET", "/api/x", 429).header("retry-after", "10"),
                Exchange::new("GET", "/api/x", 500),
                Exchange::new("GET", "/api/x", 200).body_text("invalid json"),
                Exchange::new("GET", "/api/x", 302).header("location", "/api/other"),
            ],
            "test-token",
        )
        .await;
        let pool = pool(&server);
        for reason in [
            FailureReason::Unauthenticated,
            FailureReason::Forbidden,
            FailureReason::NotFound,
        ] {
            assert_eq!(
                request(&pool, &call(), ForgeMethod::Get, "/x", None).await,
                Err(Failure::new(reason).into())
            );
        }
        assert_eq!(
            request(&pool, &call(), ForgeMethod::Get, "/x", None).await,
            Err(Failure {
                reason: FailureReason::RateLimited,
                retry_at: Some(1_767_225_610_000)
            }
            .into())
        );
        for _ in 0..3 {
            assert_eq!(
                request(&pool, &call(), ForgeMethod::Get, "/x", None).await,
                Err(failed())
            );
        }
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn refuses_host_and_path_escape_without_sending() {
        let server = ReplayServer::start(vec![], "test-token").await;
        let pool = pool(&server);
        let mut other = call();
        other.host = "elsewhere.example".into();
        assert_eq!(
            request_raw(&pool, &other, ForgeMethod::Get, "/x", None).await,
            Err(failed())
        );
        assert_eq!(
            request_raw(&pool, &call(), ForgeMethod::Get, "/../outside", None).await,
            Err(failed())
        );
        server.finish().unwrap();
    }

    #[test]
    fn status_classification() {
        for (status, reason) in [
            (401, FailureReason::Unauthenticated),
            (403, FailureReason::Forbidden),
            (404, FailureReason::NotFound),
            (429, FailureReason::RateLimited),
            (500, FailureReason::Failed),
        ] {
            assert_eq!(reason_for_status(status), reason);
        }
        assert_eq!(transport_failure(ForgeHttpError::BodyTooLarge), failed());
        assert_eq!(
            transport_failure(ForgeHttpError::Redirected { status: 302 }),
            failed()
        );
        assert_eq!(transport_failure(ForgeHttpError::UnknownOutcome), failed());
    }

    #[test]
    fn retry_after_seconds_dates_and_invalid_values() {
        let now = 1_000;
        assert_eq!(retry_after(Some(" 3 "), now), Some(4_000));
        assert_eq!(retry_after(Some("0"), now), Some(now));
        assert_eq!(
            retry_after(Some("Thu, 01 Jan 1970 00:00:05 GMT"), now),
            Some(5_000)
        );
        assert_eq!(retry_after(Some("1970-01-01T00:00:05Z"), now), Some(5_000));
        assert_eq!(
            retry_after(Some("Thu, 01 Jan 1970 00:00:01 GMT"), now),
            None
        );
        assert_eq!(retry_after(Some("9007199254741"), now), None);
        assert_eq!(retry_after(Some("nonsense"), now), None);
        assert_eq!(retry_after(None, now), None);
    }
}
