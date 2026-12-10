//! GitCafe principal lookup.

use serde::Deserialize;
use serde_json::{Value, json};

use super::{http, json::NonBlank};
use crate::forge::native::{
    ForgeMethod,
    providers::v1_bridge::{Call, ClientPool, Failure, FailureReason, V1Result},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Principal {
    actor_id: NonBlank,
    handle: NonBlank,
}

/// `getViewer`, GitCafePullRequestProvider.ts:753-760.
pub(super) async fn viewer(pool: &ClientPool, call: &Call) -> V1Result<String> {
    let value = http::request(pool, call, ForgeMethod::Get, "/auth/principal", None).await?;
    let principal: Principal =
        serde_json::from_value(value).map_err(|_| Failure::new(FailureReason::Failed))?;
    let _ = principal.actor_id;
    Ok(principal.handle.0)
}

/// `status`, apps/forge-helper/src/drivers/gitcafe.ts:61-67.
pub(super) async fn status(pool: &ClientPool, call: Option<&Call>) -> V1Result<Value> {
    let auth = match call {
        Some(call) => {
            json!({"status": "authenticated", "account": viewer(pool, call).await?, "host": call.host, "detail": null})
        }
        None => json!({"status": "unknown", "account": null, "host": null, "detail": null}),
    };
    Ok(
        json!({"kind": "gitcafe", "label": "GitCafe", "status": "available", "version": null, "installHint": "Configure a GitCafe token.", "detail": null, "auth": auth}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::{
        ForgeHttpConfig,
        providers::v1_bridge::Clock,
        replay::{Exchange, ReplayServer},
    };
    use crate::secrets::SecretValue;
    use serde_json::json;

    #[tokio::test]
    async fn viewer_decodes_principal_and_rejects_missing_actor() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/auth/principal", 200)
                    .expect_header("authorization", "Bearer test-token")
                    .json(json!({"actorId":"actor", "handle":"  viewer  "})),
                Exchange::new("GET", "/api/auth/principal", 200).json(json!({"handle":"viewer"})),
            ],
            "test-token",
        )
        .await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let call = Call {
            cwd: String::new(),
            host: "git.cafe".into(),
            repository: String::new(),
            origin: "https://git.cafe".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::fixed("2026-01-01T00:00:00.000Z"),
        };
        assert_eq!(viewer(&pool, &call).await, Ok("viewer".into()));
        assert_eq!(
            viewer(&pool, &call).await,
            Err(Failure::new(FailureReason::Failed).into())
        );
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn status_without_credentials_is_unknown() {
        let pool = ClientPool::new(ForgeHttpConfig::default());
        let result = status(&pool, None).await.unwrap();
        assert_eq!(result["kind"], "gitcafe");
        assert_eq!(
            result["auth"],
            json!({"status":"unknown", "account":null, "host":null, "detail":null})
        );
    }

    #[tokio::test]
    async fn status_with_credentials_uses_principal() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/auth/principal", 200)
                    .json(json!({"actorId":"actor", "handle":"viewer"})),
            ],
            "test-token",
        )
        .await;
        let pool = ClientPool::new(ForgeHttpConfig {
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let call = Call {
            cwd: String::new(),
            host: "git.cafe".into(),
            repository: String::new(),
            origin: "https://git.cafe".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::fixed("2026-01-01T00:00:00.000Z"),
        };
        assert_eq!(
            status(&pool, Some(&call)).await.unwrap()["auth"],
            json!({"status":"authenticated", "account":"viewer", "host":"git.cafe", "detail":null})
        );
        server.finish().unwrap();
    }
}
