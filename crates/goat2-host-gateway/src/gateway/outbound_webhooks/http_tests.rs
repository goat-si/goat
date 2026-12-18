//! The outbound webhook subscription API (B-07) over a real socket: bearer auth, value-free errors,
//! no secrets or URL paths in responses, `Cache-Control: no-store`, and the production policy
//! refusing private targets.

use std::sync::Arc;

use serde_json::{Value, json};

use super::super::test_support::Receiver;
use super::super::{
    DispatcherConfig, NetGuard, OutboundWebhookDispatcher, OutboundWebhookStore,
    dispatcher::system_clock,
};
use super::router;
use crate::secrets::store::FileSecretStore;

fn store_in(dir: &std::path::Path) -> Arc<OutboundWebhookStore> {
    let secrets = FileSecretStore::open(dir.join("owh-secrets")).unwrap();
    Arc::new(OutboundWebhookStore::open(dir.join("owh.sqlite"), Arc::new(secrets)).unwrap())
}

struct Api {
    base: String,
    client: reqwest::Client,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Api {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn serve(dispatcher: Arc<OutboundWebhookDispatcher>) -> Api {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = router(dispatcher, "ui-token".into());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Api {
        base,
        client: reqwest::Client::builder().no_proxy().build().unwrap(),
        server,
    }
}

impl Api {
    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        auth: bool,
    ) -> (u16, Value) {
        let mut req = self
            .client
            .request(method, format!("{}{}", self.base, path));
        if auth {
            req = req.bearer_auth("ui-token");
        }
        if let Some(body) = body {
            req = req.body(body.to_string());
        }
        let resp = req.send().await.unwrap();
        assert_eq!(
            resp.headers()
                .get("cache-control")
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn subscription_api_is_authenticated_and_secret_free() {
    use reqwest::Method;
    let receiver = Receiver::start().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (dispatcher, _rx) = OutboundWebhookDispatcher::new(
        store_in(dir.path()),
        NetGuard::isolated_test_loopback(),
        system_clock(),
        DispatcherConfig::default(),
    )
    .unwrap();
    let api = serve(dispatcher).await;
    let path = "/api/gateway/outbound-webhooks";

    let (status, _) = api.call(Method::GET, path, None, false).await;
    assert_eq!(status, 401);
    let (status, _) = api
        .call(
            Method::POST,
            path,
            Some(json!({"url": receiver.url("/x"), "events": ["run.completed"]})),
            false,
        )
        .await;
    assert_eq!(status, 401);

    let url = receiver.url("/services/T0/B0/pathsecret?token=querysecret");
    let (status, created) = api
        .call(
            Method::POST,
            path,
            Some(json!({"name": "ci", "url": url, "events": ["run.completed", "routine.fired"]})),
            true,
        )
        .await;
    assert_eq!(status, 201, "{created}");
    let id = created["subscription"]["id"].as_str().unwrap().to_owned();
    let secret = created["secret"].as_str().unwrap().to_owned();
    assert!(secret.starts_with("whsec_"));
    assert_eq!(
        created["subscription"]["url"],
        format!("http://{}", receiver.addr())
    );
    assert_eq!(
        created["subscription"]["events"],
        json!(["run.completed", "routine.fired"])
    );

    let (status, listed) = api.call(Method::GET, path, None, true).await;
    assert_eq!(status, 200);
    let text = listed.to_string();
    assert!(text.contains(&id));
    for needle in [secret.as_str(), "pathsecret", "querysecret"] {
        assert!(!text.contains(needle), "{needle} leaked: {text}");
    }

    let (status, body) = api
        .call(
            Method::POST,
            path,
            Some(json!({"url": receiver.url("/x"), "events": ["run.started"]})),
            true,
        )
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("unknown_event"))
    );
    let (status, body) = api
        .call(
            Method::POST,
            path,
            Some(json!({"url": receiver.url("/x"), "events": ["run.completed"], "extra": 1})),
            true,
        )
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("invalid_body"))
    );

    let item = format!("{path}/{id}");
    let (status, view) = api
        .call(Method::PATCH, &item, Some(json!({"enabled": false})), true)
        .await;
    assert_eq!(status, 200);
    assert_eq!(view["enabled"], false);
    let (status, body) = api
        .call(Method::PATCH, &item, Some(json!({"enabled": "no"})), true)
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("invalid_body"))
    );
    let (status, body) = api
        .call(
            Method::GET,
            &format!("{item}/deliveries?limit=5"),
            None,
            true,
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(body["deliveries"], json!([]));
    let (status, _) = api
        .call(
            Method::GET,
            &format!("{item}/deliveries?bogus=1"),
            None,
            true,
        )
        .await;
    assert_eq!(status, 400);
    let (status, _) = api.call(Method::DELETE, &item, None, true).await;
    assert_eq!(status, 204);
    let (status, body) = api.call(Method::DELETE, &item, None, true).await;
    assert_eq!((status, body["error"].as_str()), (404, Some("not_found")));
    let (status, _) = api
        .call(Method::GET, &format!("{item}/deliveries"), None, true)
        .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn production_policy_refuses_private_targets_through_the_api() {
    use reqwest::Method;
    let dir = tempfile::tempdir().unwrap();
    let (dispatcher, _rx) = OutboundWebhookDispatcher::new(
        store_in(dir.path()),
        NetGuard::strict(),
        system_clock(),
        DispatcherConfig::default(),
    )
    .unwrap();
    let api = serve(dispatcher).await;
    let path = "/api/gateway/outbound-webhooks";
    for (url, code) in [
        ("http://example.com/hook", "scheme_not_allowed"),
        ("https://127.0.0.1/hook", "ssrf_blocked"),
        ("https://169.254.169.254/latest/meta-data", "ssrf_blocked"),
        ("https://192.168.1.10/hook", "ssrf_blocked"),
        ("https://[::1]/hook", "ssrf_blocked"),
        ("https://localhost/hook", "ssrf_blocked"),
        ("https://user:pw@example.com/hook", "credentials_in_url"),
    ] {
        let (status, body) = api
            .call(
                Method::POST,
                path,
                Some(json!({"url": url, "events": ["run.failed"]})),
                true,
            )
            .await;
        assert_eq!((status, body["error"].as_str()), (400, Some(code)), "{url}");
    }
    let (status, listed) = api.call(Method::GET, path, None, true).await;
    assert_eq!(status, 200);
    assert_eq!(listed["subscriptions"], json!([]));
}

#[tokio::test]
async fn the_api_takes_and_shows_the_payload_mode() {
    use reqwest::Method;
    let receiver = Receiver::start().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (dispatcher, _rx) = OutboundWebhookDispatcher::new(
        store_in(dir.path()),
        NetGuard::isolated_test_loopback(),
        system_clock(),
        DispatcherConfig::default(),
    )
    .unwrap();
    let api = serve(dispatcher).await;
    let path = "/api/gateway/outbound-webhooks";
    let body = |payload: Value| json!({"url": receiver.url("/t"), "events": ["thread.needs_input", "pr.updated"], "payload": payload});
    let (status, created) = api
        .call(Method::POST, path, Some(body(json!("safe_generic"))), true)
        .await;
    assert_eq!(status, 201, "{created}");
    assert_eq!(created["subscription"]["payload"], "safe_generic");
    assert_eq!(
        created["subscription"]["events"],
        json!(["thread.needs_input", "pr.updated"])
    );
    let (status, listed) = api.call(Method::GET, path, None, true).await;
    assert_eq!(status, 200);
    assert_eq!(listed["subscriptions"][0]["payload"], "safe_generic");
    // Without the field the payload is full; an unknown mode is refused.
    let (status, created) = api
        .call(
            Method::POST,
            path,
            Some(json!({"url": receiver.url("/f"), "events": ["thread.completed"]})),
            true,
        )
        .await;
    assert_eq!(status, 201);
    assert_eq!(created["subscription"]["payload"], "full");
    let (status, refused) = api
        .call(Method::POST, path, Some(body(json!("everything"))), true)
        .await;
    assert_eq!(
        (status, refused["error"].as_str()),
        (400, Some("invalid_body"))
    );
}
