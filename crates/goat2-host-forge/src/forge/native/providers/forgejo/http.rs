//! Admitted HTTP transport for the Forgejo provider.

use serde_json::Value;

use super::super::super::super::{
    ForgeAuth, ForgeHttpError, ForgeMethod, ForgeRequest, ForgeResponse,
};
use super::super::v1_bridge::{Call, ClientPool, Failure, FailureReason, V1Error, V1Result};

/// `requestFj`, `ForgejoCli.ts:374-461`: bound the stream before buffering.
/// The lead configures the provider's `ClientPool` with this limit.
pub(crate) const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// `requestFj` status-to-reason mapping. Redirects are deliberately not followed: the shared
/// client refuses them to keep credentials on the admitted origin. Unfollowable redirects and
/// oversized responses are v1 `failed`; mutation unknown outcomes remain failures as well.
fn failure(error: ForgeHttpError) -> V1Error {
    let reason = match error {
        ForgeHttpError::Unauthorized => FailureReason::Unauthenticated,
        ForgeHttpError::Forbidden => FailureReason::Forbidden,
        ForgeHttpError::NotFound => FailureReason::NotFound,
        ForgeHttpError::RateLimited { .. } => FailureReason::RateLimited,
        _ => FailureReason::Failed,
    };
    Failure::new(reason).into()
}

/// `api`/`requestFj`, `ForgejoCli.ts:374-461,723-747`. Caller supplies a relative API path.
pub(super) async fn request(
    pool: &ClientPool,
    call: &Call,
    method: ForgeMethod,
    path: &str,
    body: Option<&Value>,
) -> V1Result<ForgeResponse> {
    let client = pool.client(&call.origin)?;
    let path = path.trim_start_matches('/');
    let url = client.url(&format!("/api/v1/{path}")).map_err(failure)?;
    // URL parsing resolves dot segments; the v1 client confines paths under this API prefix.
    if !url.path().starts_with("/api/v1/") {
        return Err(Failure::new(FailureReason::Failed).into());
    }
    let mut request = ForgeRequest::new(method, url).auth(ForgeAuth::token(&call.token));
    if let Some(body) = body {
        request = request.json(body);
    }
    let response = call.send(&client, request).await?.map_err(failure)?;
    // Unlike ForgeResponse::error_for_status, Forgejo treats every 403 as forbidden, even if
    // the response has quota headers. Do not copy provider-supplied text or retry time.
    let reason = match response.status() {
        200..=299 => None,
        401 => Some(FailureReason::Unauthenticated),
        403 => Some(FailureReason::Forbidden),
        404 => Some(FailureReason::NotFound),
        429 => Some(FailureReason::RateLimited),
        _ => Some(FailureReason::Failed),
    };
    if let Some(reason) = reason {
        return Err(Failure::new(reason).into());
    }
    if std::str::from_utf8(response.body()).is_err() {
        return Err(Failure::new(FailureReason::Failed).into());
    }
    Ok(response)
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

    fn call(origin: &str) -> Call {
        Call {
            cwd: "/".into(),
            host: "example.test".into(),
            repository: "o/r".into(),
            origin: origin.into(),
            token: SecretValue::new("fixture-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        }
    }

    #[tokio::test]
    async fn admitted_write_sends_token_and_body() {
        let exchange = Exchange::new("POST", "/api/v1/repos/o/r/issues/1/comments", 201)
            .expect_header("authorization", "token fixture-token")
            .expect_json(json!({"body":"hello"}))
            .json(json!({"id":1}));
        let server = ReplayServer::start(vec![exchange], "fixture-token").await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let result = request(
            &pool,
            &call(server.origin()),
            ForgeMethod::Post,
            "repos/o/r/issues/1/comments",
            Some(&json!({"body":"hello"})),
        )
        .await;
        assert!(result.is_ok());
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn forgejo_statuses_map_without_provider_text() {
        for (status, reason) in [
            (401, FailureReason::Unauthenticated),
            (403, FailureReason::Forbidden),
            (404, FailureReason::NotFound),
            (429, FailureReason::RateLimited),
            (500, FailureReason::Failed),
        ] {
            let server = ReplayServer::start(
                vec![
                    Exchange::new("GET", "/api/v1/user", status)
                        .expect_header("authorization", "token fixture-token")
                        .body_text("sensitive provider response"),
                ],
                "fixture-token",
            )
            .await;
            let config = ForgeHttpConfig {
                read_retries: 0,
                ..ForgeHttpConfig::default()
            };
            let pool = ClientPool::new(config).with_transport(server.origin());
            let result = request(
                &pool,
                &call(server.origin()),
                ForgeMethod::Get,
                "user",
                None,
            )
            .await;
            assert_eq!(result.err(), Some(V1Error::Provider(Failure::new(reason))));
            server.finish().unwrap();
        }
    }
}
