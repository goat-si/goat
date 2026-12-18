//! Outbound webhooks on the live host (B-07): the publish path and the board effect hub reach a
//! subscriber, and the subscription API is authenticated and never returns secrets. Deliveries go
//! to a loopback receiver under the isolated test policy; waits are bounded polls.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    BoardEpoch, BoardEvent, BoardEventId, BoardEventKind, BoardPostResult, BoardPrincipal,
    BoardProvenance, LogEvent, RequestId, RequestKind, RequestOpened, RequestOrigin, RunFinished,
    RunId, RunOutcome, RunStarted,
};
use goat2_host_gateway::gateway::outbound_webhooks::test_support::Receiver;
use goat2_host_gateway::gateway::outbound_webhooks::{
    EVENT_HEADER, NetGuard, OutboundWebhookDispatcher, OutboundWebhookStore, SIGNATURE_HEADER,
    TIMESTAMP_HEADER, dispatcher::system_clock, verify_signature,
};
use goat2_host_ports::board::{BoardEffects, PostOutcome};
use serde_json::{Value, json};

use super::*;
use crate::api::WsHost as _;
use crate::core::test_hosts::{make_host_with, selection};
use crate::gateway::webhooks::WebhookSecret;

const SECRET: &str = "host-test-signing-secret-01";
const WAIT: Duration = Duration::from_secs(10);

fn store_in(dir: &std::path::Path) -> Arc<OutboundWebhookStore> {
    let secrets = crate::secrets::FileSecretStore::open(dir.join("owh-secrets")).unwrap();
    Arc::new(OutboundWebhookStore::open(dir.join(OUTBOUND_WEBHOOKS_DB), Arc::new(secrets)).unwrap())
}

fn approval(id: &str, summary: &str) -> RequestOpened {
    RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        code_cell_approval: None,
        opened_at: None,
        request_id: RequestId::new(id),
        run_id: None,
        item_id: None,
        kind: RequestKind::Approval,
        summary: summary.into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Agent),
        expires_at: None,
        secret: None,
        handoff: None,
    }
}

fn board_post(kind: BoardEventKind, replayed: bool) -> PostOutcome {
    PostOutcome {
        result: BoardPostResult {
            event: BoardEvent {
                channel: None,
                outcome_id: None,
                board_id: goat2_contracts::BoardId::new("brd_test"),
                epoch: BoardEpoch::new("epoch"),
                seq: 3,
                event_id: BoardEventId::new(if replayed { "bev_replayed" } else { "bev_new" }),
                author: BoardPrincipal::Person,
                kind,
                text: "deploy is blocked".into(),
                to: vec![],
                broadcast: false,
                reply_to: None,
                root_event_id: BoardEventId::new("bev_new"),
                hop: 0,
                membership_generation: 1,
                urgent: false,
                attachment_ids: vec![],
                provenance: BoardProvenance::Trusted,
                created_at: "2026-12-18T00:00:00Z".into(),
                client_request_id: None,
                system: None,
            },
            replayed,
            unwoken: vec![],
        },
        deliveries: vec![],
        woken: vec![],
        wake_owner: false,
    }
}

#[tokio::test]
async fn live_publish_path_and_board_hub_reach_the_subscriber() {
    let receiver = Receiver::start().await.unwrap();
    let (host, dir, _fake) = make_host_with(|_| {}, Default::default()).await;
    // Nothing installed yet: the publish path is a no-op.
    assert!(host.outbound_webhooks().is_none());
    let dispatcher = install_with(
        &host,
        store_in(dir.path()),
        NetGuard::isolated_test_loopback(),
        system_clock(),
        DispatcherConfig::default(),
    )
    .unwrap();
    // One bus per host.
    assert!(
        install_with(
            &host,
            store_in(&dir.path().join("second")),
            NetGuard::isolated_test_loopback(),
            system_clock(),
            DispatcherConfig::default(),
        )
        .is_err()
    );
    dispatcher
        .create_subscription(CreateSubscription {
            name: None,
            url: receiver.url("/hook"),
            events: vec![
                "run.completed".into(),
                "approval.requested".into(),
                "board.alert".into(),
            ],
            secret: Some(SECRET.into()),
            enabled: true,
        })
        .unwrap();
    assert!(host.outbound_webhooks().unwrap().is_active());

    let id = host
        .command(
            serde_json::from_value(json!({
                "type": "start_thread", "reqId": "create", "clientRequestId": "create",
                "kind": "user", "modelSelection": selection(), "cwd": dir.path()
            }))
            .unwrap(),
        )
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.append(
        &id,
        vec![LogEvent::RequestOpened(approval(
            "req_out",
            "deploy to prod",
        ))],
    )
    .unwrap();
    let run = RunId::new("run_out");
    host.append(
        &id,
        vec![
            LogEvent::RunStarted(RunStarted {
                run_id: run.clone(),
                generation: 1,
                input_ids: vec![],
                engine_ref: None,
            }),
            LogEvent::RunFinished(RunFinished {
                run_id: run.clone(),
                stopped_by: None,
                outcome: RunOutcome::Completed,
                reason: None,
                model_unavailable: None,
                token_usage: None,
            }),
        ],
    )
    .unwrap();
    // A replayed board post and a routine one send nothing; an escalation does.
    let hub = host.board().effects();
    hub.post_committed(
        &goat2_contracts::BoardId::new("brd_test"),
        &board_post(BoardEventKind::Blocked, true),
    );
    hub.post_committed(
        &goat2_contracts::BoardId::new("brd_test"),
        &board_post(BoardEventKind::Progress, false),
    );
    hub.post_committed(
        &goat2_contracts::BoardId::new("brd_test"),
        &board_post(BoardEventKind::Blocked, false),
    );

    let seen = receiver.wait_for(3, WAIT).await;
    let mut kinds: Vec<_> = seen
        .iter()
        .map(|r| r.header(EVENT_HEADER).unwrap_or_default().to_owned())
        .collect();
    kinds.sort();
    assert_eq!(
        kinds,
        ["approval.requested", "board.alert", "run.completed"]
    );
    let secret = WebhookSecret::new(SECRET).unwrap();
    for req in &seen {
        let ts: u64 = req.header(TIMESTAMP_HEADER).unwrap().parse().unwrap();
        assert!(verify_signature(
            &secret,
            ts,
            &req.body,
            req.header(SIGNATURE_HEADER).unwrap(),
            ts,
            0
        ));
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        match body["type"].as_str().unwrap() {
            "run.completed" => {
                assert_eq!(body["data"]["threadId"], id.as_str());
                assert_eq!(body["data"]["runId"], "run_out");
            }
            "approval.requested" => {
                assert_eq!(body["data"]["requestId"], "req_out");
                assert_eq!(body["data"]["summary"], "deploy to prod");
            }
            "board.alert" => {
                assert_eq!(body["data"]["eventId"], "bev_new");
                assert_eq!(body["data"]["kind"], "blocked");
            }
            other => panic!("unexpected {other}"),
        }
    }
    // The replayed and the routine board post were never queued: three deliveries in all.
    let subscription = &dispatcher.list_subscriptions().unwrap()[0].id;
    assert_eq!(dispatcher.deliveries(subscription, 10).unwrap().len(), 3);
    // Host shutdown stops the worker: the bus turns publishers away afterwards.
    host.shutdown().await;
    assert!(!host.outbound_webhooks().unwrap().is_active());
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
