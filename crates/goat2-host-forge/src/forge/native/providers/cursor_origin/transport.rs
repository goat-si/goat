//! Cursor Origin's admitted REST transport.

use serde::de::DeserializeOwned;
use serde_json::Value;

use super::super::v1_bridge::{Call, ClientPool, Failure, FailureReason, V1Result};
use super::response;
use crate::forge::native::{ForgeAuth, ForgeHttpError, ForgeMethod, ForgeRequest};

/// `OriginCli.ts:27`: the lead configures the provider pool with this buffering limit.
pub(crate) const MAX_BODY_BYTES: usize = 8_000_000;

/// `OriginCli.ts:266-330`: send using the admitted credential, classify, and decode JSON.
pub(super) async fn api<T: DeserializeOwned>(
    pool: &ClientPool,
    call: &Call,
    method: ForgeMethod,
    path: &str,
    body: Option<&Value>,
) -> V1Result<T> {
    let client = pool.client("https://api.cursor.com")?;
    let url = client
        .url(path)
        .map_err(|_| Failure::new(FailureReason::Failed))?;
    let mut request = ForgeRequest::new(method, url)
        .auth(ForgeAuth::bearer(&call.token))
        .header("accept", "application/json");
    if let Some(body) = body {
        request = request.json(body);
    }
    // Redirects are refused by the shared transport (its credential isolation rule), and
    // uncertain write outcomes remain failures. Oversized responses also map to v1 `failed`.
    let answer =
        call.send(&client, request)
            .await?
            .map_err(|error: ForgeHttpError| match error {
                ForgeHttpError::RateLimited { retry_at } => Failure {
                    reason: FailureReason::RateLimited,
                    retry_at,
                },
                _ => Failure::new(FailureReason::Failed),
            })?;
    if !answer.is_success() {
        let now = chrono::DateTime::parse_from_rfc3339(&call.now_iso())
            .ok()
            .and_then(|value| u64::try_from(value.timestamp_millis()).ok())
            .unwrap_or(0);
        return Err(response::classify(
            answer.status(),
            answer.header("retry-after"),
            answer.header("x-ratelimit-reset"),
            now,
        )
        .into());
    }
    let body = answer.body();
    // String.trim() also accepts BOM but, unlike Rust's Unicode whitespace, not NEL.
    let body = if std::str::from_utf8(body).is_ok_and(|text| {
        text.chars()
            .all(|ch| ch == '\u{feff}' || (ch.is_whitespace() && ch != '\u{85}'))
    }) {
        b"{}".as_slice()
    } else {
        body
    };
    serde_json::from_slice(body).map_err(|_| Failure::new(FailureReason::Failed).into())
}

#[derive(serde::Deserialize)]
struct NamespaceList {
    namespaces: Option<Vec<NamespaceEntry>>,
}
#[derive(serde::Deserialize)]
struct NamespaceEntry {
    namespace: Namespace,
}
#[derive(serde::Deserialize)]
struct Namespace {
    slug: String,
    #[serde(rename = "type")]
    kind: String,
}
/// `OriginCli.ts:362`: choose the first user namespace and reject a missing or empty slug.
pub(super) async fn personal_namespace(pool: &ClientPool, call: &Call) -> V1Result<String> {
    let list: NamespaceList =
        api(pool, call, ForgeMethod::Get, "/v1/origin/namespaces", None).await?;
    list.namespaces
        .unwrap_or_default()
        .into_iter()
        .find(|entry| entry.namespace.kind == "user")
        .map(|entry| entry.namespace.slug)
        .filter(|slug| !slug.is_empty())
        .ok_or_else(|| Failure::new(FailureReason::NotFound).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::providers::v1_bridge::Clock;
    use crate::forge::native::{
        ForgeHttpConfig,
        replay::{Exchange, ReplayServer},
    };
    use crate::secrets::SecretValue;
    use serde_json::json;

    #[tokio::test]
    async fn origin_transport_sends_bearer_and_json() {
        let exchange = Exchange::new("POST", "/v1/origin/repos/a/b/pulls/1/comments", 200)
            .expect_header("authorization", "Bearer test-token")
            .expect_header("accept", "application/json")
            .expect_json(json!({"body": "hello"}))
            .json(json!({"id": "1"}));
        let server = ReplayServer::start(vec![exchange], "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            cwd: ".".into(),
            host: "origin.cursor.com".into(),
            repository: "a/b".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::fixed("2026-01-01T00:00:00.000Z"),
        };
        let value: Value = api(
            &pool,
            &call,
            ForgeMethod::Post,
            "/v1/origin/repos/a/b/pulls/1/comments",
            Some(&json!({"body": "hello"})),
        )
        .await
        .unwrap();
        assert_eq!(value, json!({"id": "1"}));
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn origin_transport_classifies_replies_and_empty_body() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/empty", 200).body_text("\u{2003}"),
                Exchange::new("GET", "/bom", 200).body_text("\u{feff}"),
                Exchange::new("GET", "/nel", 200).body_text("\u{85}"),
                Exchange::new("GET", "/invalid", 200).body_text("not json"),
                Exchange::new("GET", "/auth", 401).body_text("private provider error"),
                Exchange::new("GET", "/limit", 429).header("retry-after", "120"),
            ],
            "test-token",
        )
        .await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            cwd: ".".into(),
            host: "origin.cursor.com".into(),
            repository: "a/b".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::fixed("2026-01-01T00:00:00.000Z"),
        };
        let empty: Value = api(&pool, &call, ForgeMethod::Get, "/empty", None)
            .await
            .unwrap();
        assert_eq!(empty, json!({}));
        let bom: Value = api(&pool, &call, ForgeMethod::Get, "/bom", None)
            .await
            .unwrap();
        assert_eq!(bom, json!({}));
        for (path, reason) in [
            ("/nel", FailureReason::Failed),
            ("/invalid", FailureReason::Failed),
            ("/auth", FailureReason::Unauthenticated),
        ] {
            let result: V1Result<Value> = api(&pool, &call, ForgeMethod::Get, path, None).await;
            assert!(
                matches!(result, Err(super::super::super::v1_bridge::V1Error::Provider(Failure { reason: actual, .. })) if actual == reason)
            );
        }
        let result: V1Result<Value> = api(&pool, &call, ForgeMethod::Get, "/limit", None).await;
        assert!(matches!(
            result,
            Err(super::super::super::v1_bridge::V1Error::Provider(Failure {
                reason: FailureReason::RateLimited,
                retry_at: Some(1767225720000)
            }))
        ));
        server.finish().unwrap();
    }
    #[tokio::test]
    async fn personal_namespace_uses_first_user_and_validates_schema() {
        let server = ReplayServer::start(vec![
            Exchange::new("GET", "/v1/origin/namespaces", 200).expect_header("authorization", "Bearer test-token").json(json!({"namespaces":[{"namespace":{"type":"team","slug":"group"}},{"namespace":{"type":"user","slug":"alice"}}]})),
            Exchange::new("GET", "/v1/origin/namespaces", 200).json(json!({"namespaces":[]})),
            Exchange::new("GET", "/v1/origin/namespaces", 200).json(json!({"namespaces":[{"namespace":{"type":"user","slug":42}}]})),
        ], "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            cwd: ".".into(),
            host: "origin.cursor.com".into(),
            repository: "a/b".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        assert_eq!(personal_namespace(&pool, &call).await.unwrap(), "alice");
        assert!(matches!(
            personal_namespace(&pool, &call).await,
            Err(super::super::super::v1_bridge::V1Error::Provider(Failure {
                reason: FailureReason::NotFound,
                ..
            }))
        ));
        assert!(matches!(
            personal_namespace(&pool, &call).await,
            Err(super::super::super::v1_bridge::V1Error::Provider(Failure {
                reason: FailureReason::Failed,
                ..
            }))
        ));
        server.finish().unwrap();
    }
    #[tokio::test]
    async fn oversized_and_redirected_replies_fail_closed() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/oversized", 200).body_text("12345678901234567"),
                Exchange::new("GET", "/redirect", 302)
                    .header("location", "https://example.invalid/"),
            ],
            "test-token",
        )
        .await;
        let config = ForgeHttpConfig {
            max_body_bytes: 16,
            read_retries: 0,
            ..Default::default()
        };
        let pool = ClientPool::new(config).with_transport(server.origin());
        let call = Call {
            cwd: ".".into(),
            host: "origin.cursor.com".into(),
            repository: "a/b".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        for path in ["/oversized", "/redirect"] {
            let result: V1Result<Value> = api(&pool, &call, ForgeMethod::Get, path, None).await;
            assert!(matches!(
                result,
                Err(super::super::super::v1_bridge::V1Error::Provider(Failure {
                    reason: FailureReason::Failed,
                    ..
                }))
            ));
        }
        server.finish().unwrap();
    }
}
