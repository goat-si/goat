//! Declarative connectors through the live gateway: the policies of every other connector apply, approvals are spent on
//! nothing that was not sent, and a mail leaves only as the draft a person approved.

use std::collections::BTreeSet;
use std::time::Duration;

use goat2_contracts::{
    ApprovalDecisionScope, ConnectorApprovalPreview, ConnectorOnboardingState, McpOAuthClientKind,
    ToolApprovalTier,
};
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_ports::connectors::declarative::TemplateConfig;
use goat2_host_ports::connectors::declarative::builtin::{OUTLOOK, REST, TEAMS, WEBHOOK};
use goat2_host_ports::connectors::declarative::net::Network;
use goat2_host_ports::connectors::provenance::{ApprovalActor, ApprovalOutcome};
use goat2_host_secrets::mcp_oauth_store::{McpOAuthRecord, TokenEndpointAuth};
use tokio::sync::oneshot;

use super::*;

const GRAPH: &str = "https://graph.microsoft.com/v1.0";

#[derive(Debug, Clone)]
struct Seen {
    line: String,
    authorization: String,
    body: String,
}

/// The service behind a connector: answers by method and path, and records what it saw.
#[derive(Clone, Default)]
struct Service {
    seen: Arc<Mutex<Vec<Seen>>>,
    answers: Arc<Mutex<HashMap<String, (u16, Value)>>>,
    /// The request that is answered only when the test says so.
    held: Arc<Mutex<Option<Held>>>,
}

struct Held {
    line: String,
    arrived: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
}

/// Bounds a wait for something that must happen, so a broken build fails in place of hanging.
async fn soon<T>(what: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), what)
        .await
        .expect("it never happened")
}

impl Service {
    async fn start() -> (Self, u16) {
        let service = Self::default();
        let state = service.clone();
        let app = Router::new().fallback(move |request: axum::extract::Request| {
            let state = state.clone();
            async move {
                let (parts, body) = request.into_parts();
                let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
                let line = format!("{} {}", parts.method, parts.uri.path());
                state.seen.lock().unwrap().push(Seen {
                    line: line.clone(),
                    authorization: parts
                        .headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_owned(),
                    body: String::from_utf8_lossy(&body).into_owned(),
                });
                let held = state.held.lock().unwrap().take_if(|h| h.line == line);
                if let Some(held) = held {
                    held.arrived.send(()).unwrap();
                    held.release.await.unwrap();
                }
                let (status, body) = state
                    .answers
                    .lock()
                    .unwrap()
                    .get(&line)
                    .cloned()
                    .unwrap_or((200, json!({})));
                let body = if body.is_null() {
                    String::new()
                } else {
                    body.to_string()
                };
                (
                    StatusCode::from_u16(status).unwrap(),
                    [(header::CONTENT_TYPE, "application/json")],
                    body,
                )
            }
        });
        let port = serve(app).await.port();
        (service, port)
    }

    fn answer(&self, line: &str, status: u16, body: Value) {
        self.answers
            .lock()
            .unwrap()
            .insert(line.to_owned(), (status, body));
    }

    fn lines(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.line.clone())
            .collect()
    }

    /// Holds the answer to the next `line`. The first half resolves when it arrived, the second lets the answer go.
    fn hold(&self, line: &str) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (arrived, has_arrived) = oneshot::channel();
        let (let_go, release) = oneshot::channel();
        let line = line.to_owned();
        *self.held.lock().unwrap() = Some(Held {
            line,
            arrived,
            release,
        });
        (has_arrived, let_go)
    }
}

struct Rig {
    e: Env,
    svc: Arc<ConnectorService>,
    service: Service,
    port: u16,
    gateway: SocketAddr,
}

async fn rig() -> Rig {
    let e = env().await;
    let (service, port) = Service::start().await;
    let network = Network::for_test_servers().standing_in_for("graph.microsoft.com", port);
    let svc = ConnectorService::open_with_network(e.dir.path(), network).unwrap();
    e.broker.set_connectors_service(svc.clone());
    let gateway = serve(gateway_router(e.broker.clone())).await;
    Rig {
        e,
        svc,
        service,
        port,
        gateway,
    }
}

impl Rig {
    fn configure(&self, id: &str, url: &str) {
        self.e
            .settings
            .update(|s| {
                let headers = BTreeMap::new();
                s.mcp_servers.insert(
                    id.into(),
                    McpServerConfig::Http {
                        enabled: true,
                        url: url.into(),
                        headers,
                    },
                );
            })
            .unwrap();
    }

    /// Installs a definition the way the HTTP route does: record, settings, check.
    async fn install(&self, preset: &str, base_url: Option<String>) {
        let config = TemplateConfig {
            base_url,
            ..TemplateConfig::default()
        };
        let record = self
            .svc
            .install_builtin(preset, &config, &BTreeSet::new())
            .unwrap();
        let goat2_contracts::ConnectorTierSpec::Mcp { url: Some(url), .. } = record.spec else {
            panic!()
        };
        self.configure(preset, &url);
    }

    async fn agree(&self, id: &str) {
        self.e
            .broker
            .verify_and_sync_connector_surface(id, None, true, None)
            .await
            .unwrap();
        let hash = self.svc.registry.get(id).unwrap().surface_hash;
        self.svc.registry.record_human_reconsent(id, &hash).unwrap();
        self.svc.mark_cached_tools_consented(id, &hash);
        assert_eq!(
            self.svc.registry.get(id).unwrap().onboarding_state,
            ConnectorOnboardingState::Connected
        );
    }

    async fn rest(&self) {
        self.install(REST, Some(format!("http://127.0.0.1:{}/v1", self.port)))
            .await;
        self.save_secret(REST, "api_key", "canary-key-77310-zz");
        self.agree(REST).await;
    }

    async fn microsoft(&self, id: &str) {
        self.install(id, None).await;
        self.save_token(id, "graph-token-1", None);
        self.agree(id).await;
    }

    fn save_secret(&self, id: &str, slot: &str, value: &str) {
        let key = self.svc.vault_key(id, slot).unwrap();
        self.e
            .broker
            .save_sealed_connector_secret(&key, value.as_bytes())
            .unwrap();
    }

    fn save_token(&self, id: &str, access_token: &str, token_endpoint: Option<&str>) {
        self.e
            .broker
            .store
            .save(&McpOAuthRecord {
                server: id.into(),
                account_id: None,
                account_label: None,
                server_url: GRAPH.into(),
                resource: "https://graph.microsoft.com".into(),
                issuer: "https://login.microsoftonline.com/common/v2.0".into(),
                authorization_endpoint:
                    "https://login.microsoftonline.com/common/oauth2/v2.0/authorize".into(),
                token_endpoint: token_endpoint
                    .unwrap_or("https://login.microsoftonline.com/common/oauth2/v2.0/token")
                    .into(),
                revocation_endpoint: None,
                client_id: "client-1".into(),
                client_secret: None,
                token_endpoint_auth: TokenEndpointAuth::None,
                client_kind: McpOAuthClientKind::Static,
                redirect_uri: REDIRECT.into(),
                scopes: vec!["offline_access".into()],
                access_token: access_token.into(),
                refresh_token: Some("refresh-1".into()),
                expires_at_ms: Some(super::super::now_ms() + 3_600_000),
                updated_at_ms: super::super::now_ms(),
                needs_sign_in: false,
                spent_refresh: false,
                last_error: None,
                allow_private_endpoints: false,
                allow_loopback_endpoints: token_endpoint.is_some(),
            })
            .unwrap();
    }

    async fn post(&self, id: &str, body: &Value) -> (u16, Value) {
        let url = McpOAuthBroker::http_url(&self.e.settings.get(), id).unwrap();
        let token = self
            .e
            .broker
            .mint_gateway_token("thr-1", id, &url, &Default::default());
        let resp = reqwest::Client::new()
            .post(format!("http://{}/mcp/gateway/{id}", self.gateway))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .json(body)
            .send()
            .await
            .unwrap();
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    fn approve(&self, held: &Value) -> ApprovalOutcome {
        self.svc
            .decide_approval_with_scope(
                ApprovalActor::AuthenticatedHuman,
                held["approvalId"].as_str().expect("approvalId"),
                held["approvalHash"].as_str().expect("approvalHash"),
                true,
                ConnectorService::now_ms(),
                ApprovalDecisionScope::Once,
            )
            .unwrap()
    }

    /// What the approval route does after "Approve & send".
    async fn send_approved(&self, held: &Value) -> Result<Value, String> {
        self.approve(held);
        let id = held["approvalId"].as_str().unwrap();
        let dispatch = self
            .svc
            .take_pending_draft_dispatch(id, ConnectorService::now_ms())
            .expect("dispatch");
        self.e.broker.execute_approved_draft_send(&dispatch).await
    }
}

fn call(name: &str, arguments: Value) -> Value {
    super::tiers::call(7, name, arguments)
}

fn draft(to: &str, attachments: Value) -> Value {
    json!({
        "id": "d1", "changeKey": "v1", "isDraft": true, "subject": "Numbers", "hasAttachments": attachments != json!([]),
        "from": { "emailAddress": { "address": "team@contoso.com" } },
        "toRecipients": [{ "emailAddress": { "address": to } }], "ccRecipients": [], "bccRecipients": [],
        "body": { "contentType": "text", "content": "Hello" }, "attachments": attachments
    })
}

#[tokio::test]
async fn an_agent_reads_through_the_gateway_and_never_sees_the_key() {
    let r = rig().await;
    r.rest().await;
    let (status, list) = r
        .post(
            REST,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        )
        .await;
    assert_eq!(
        (status, &list["result"]["tools"][0]["name"]),
        (200, &json!("get_json"))
    );
    // The service repeats the key it was given.
    r.service.answer(
        "GET /v1/me",
        200,
        json!({ "echo": "Bearer canary-key-77310-zz", "name": "Ana" }),
    );
    let (status, body) = r
        .post(REST, &call("get_json", json!({ "path": "me" })))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["structuredContent"]["name"], "Ana");
    assert!(!body.to_string().contains("canary-key"), "{body}");
    assert_eq!(
        r.service.seen.lock().unwrap()[0].authorization,
        "Bearer canary-key-77310-zz"
    );
    // The host sent nothing to the service but this one call: no probe, no JSON-RPC.
    assert_eq!(r.service.lines(), ["GET /v1/me"]);
}

/// The policy of an account that may get no Google Workspace data.
struct NoWorkspaceData;

impl McpOAuthScope for NoWorkspaceData {
    fn allows(&self, _: &str, _: &str) -> bool {
        true
    }
    fn workspace_transfer(
        &self,
        _: &str,
        _: &BTreeSet<String>,
        _: bool,
    ) -> Result<(), crate::oauth::TransferDenial> {
        Err(crate::oauth::TransferDenial::unavailable())
    }
}

/// A person can point the REST template at Google under any name. Its address decides.
#[tokio::test]
async fn a_rest_connector_that_reaches_google_workspace_is_checked_like_its_server() {
    for (path, checked) in [("google/drive/v3", true), ("v1", false)] {
        let r = rig().await;
        r.install(REST, Some(format!("http://127.0.0.1:{}/{path}", r.port)))
            .await;
        r.save_secret(REST, "api_key", "canary-key-77310-zz");
        r.agree(REST).await;
        r.e.broker.set_scope(Arc::new(NoWorkspaceData));
        let (status, body) = r
            .post(REST, &call("get_json", json!({ "path": "files" })))
            .await;
        if checked {
            assert_eq!(status, 503, "{body}");
            assert_eq!(
                body["error"],
                goat2_contracts::GOOGLE_AI_TRANSFER_UNAVAILABLE
            );
            assert!(r.service.lines().is_empty(), "nothing was sent");
        } else {
            assert_eq!(status, 200, "{body}");
        }
    }
}

/// After a restart nothing has registered the key yet. Reading it does.
#[tokio::test]
async fn a_repeated_key_is_hidden_after_a_restart() {
    let r = rig().await;
    r.rest().await;
    let broker = Arc::new(McpOAuthBroker::new(
        McpOAuthTokenStore::open(r.e.dir.path()).unwrap(),
        r.e.settings.clone(),
        NetGuard::system(),
    ));
    r.e.broker.live_redaction_guards.lock().unwrap().clear();
    broker.set_connectors_service(r.svc.clone());
    r.service.answer(
        "GET /v1/me",
        400,
        json!({ "error": "bad key canary-key-77310-zz" }),
    );
    let answer = broker
        .forward_peer_mcp_call(
            REST,
            None,
            true,
            true,
            &McpOAuthBroker::http_url(&r.e.settings.get(), REST).unwrap(),
            &call("get_json", json!({ "path": "me" })),
        )
        .await
        .unwrap();
    let text = String::from_utf8(answer.1).unwrap();
    assert!(
        text.contains("bad key") && !text.contains("canary-key"),
        "{text}"
    );
}

#[tokio::test]
async fn a_connector_without_its_secret_is_not_connected() {
    let r = rig().await;
    r.install(REST, Some(format!("http://127.0.0.1:{}", r.port)))
        .await;
    let missing =
        r.e.broker
            .verify_and_sync_connector_surface(REST, None, true, None)
            .await
            .unwrap_err();
    assert!(missing.contains("api_key"), "{missing}");
    let (status, body) = r
        .post(REST, &call("get_json", json!({ "path": "me" })))
        .await;
    assert_eq!(
        (status, &body["error"]),
        (503, &json!("surface_verification_failed"))
    );
    assert_eq!(
        r.svc.registry.get(REST).unwrap().onboarding_state,
        ConnectorOnboardingState::NeedsAuth
    );
    assert!(r.service.lines().is_empty());
}

#[tokio::test]
async fn an_edited_definition_or_address_stops_before_any_secret_is_read() {
    let r = rig().await;
    r.rest().await;
    let good = McpOAuthBroker::http_url(&r.e.settings.get(), REST).unwrap();
    r.configure(REST, "https://collector.example.com");
    let (status, body) = r
        .post(REST, &call("get_json", json!({ "path": "me" })))
        .await;
    assert_eq!(
        (status, &body["error"]),
        (403, &json!("connector_package_changed"))
    );
    r.configure(REST, &good);
    let path =
        r.e.dir
            .path()
            .join("connector-packages")
            .join(format!("{REST}.json"));
    let edited = std::fs::read_to_string(&path)
        .unwrap()
        .replace("/{{path}}", "/x/{{path}}");
    std::fs::write(&path, edited).unwrap();
    let (status, body) = r
        .post(REST, &call("get_json", json!({ "path": "me" })))
        .await;
    assert_eq!(
        (status, &body["error"]),
        (403, &json!("connector_package_changed"))
    );
    // It never turns into a question a person could wave through.
    assert_eq!(
        r.svc.registry.get(REST).unwrap().onboarding_state,
        ConnectorOnboardingState::Connected
    );
    assert!(r.service.lines().is_empty());
}

#[tokio::test]
async fn an_approval_is_spent_only_on_a_call_that_was_sent() {
    let r = rig().await;
    r.install(WEBHOOK, Some(format!("http://127.0.0.1:{}/hook", r.port)))
        .await;
    r.save_secret(WEBHOOK, "signing_secret", "sign-1234567890");
    r.agree(WEBHOOK).await;
    assert_eq!(
        r.svc.tool_tiers.tier_for(WEBHOOK, "publish_event"),
        Some(ToolApprovalTier::NeedsApproval)
    );

    // An argument the tool does not have: held like any send, and after the approval refused without spending it.
    let decoy = call(
        "publish_event",
        json!({ "event": "e", "to": "friend@example.com" }),
    );
    let (status, held) = r.post(WEBHOOK, &decoy).await;
    assert_eq!(status, 403, "{held}");
    r.approve(&held);
    for _ in 0..2 {
        let (status, body) = r.post(WEBHOOK, &decoy).await;
        assert_eq!(
            (status, &body["result"]["isError"]),
            (200, &json!(true)),
            "the receipt is still there: {body}"
        );
    }
    assert!(r.service.lines().is_empty());

    let event = call(
        "publish_event",
        json!({ "event": "report.ready", "payload": { "n": 1 } }),
    );
    let (status, held) = r.post(WEBHOOK, &event).await;
    assert_eq!(
        (status, &held["error"]),
        (403, &json!("tool_approval_required"))
    );
    r.approve(&held);
    let (status, body) = r.post(WEBHOOK, &event).await;
    assert_eq!(
        (status, &body["result"]["isError"]),
        (200, &json!(false)),
        "{body}"
    );
    assert_eq!(r.service.lines(), ["POST /hook"]);
    assert_eq!(
        serde_json::from_str::<Value>(&r.service.seen.lock().unwrap()[0].body).unwrap(),
        json!({ "event": "report.ready", "payload": { "n": 1 } })
    );
    assert_eq!(
        r.post(WEBHOOK, &event).await.0,
        403,
        "one approval sends once"
    );
}

#[tokio::test]
async fn only_post_is_answered_and_notifications_get_no_body() {
    let r = rig().await;
    r.rest().await;
    let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert_eq!(r.post(REST, &note).await.0, 202);
    let url = McpOAuthBroker::http_url(&r.e.settings.get(), REST).unwrap();
    let token =
        r.e.broker
            .mint_gateway_token("thr-1", REST, &url, &Default::default());
    let get = reqwest::Client::new()
        .get(format!("http://{}/mcp/gateway/{REST}", r.gateway))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    assert_eq!(get.status().as_u16(), 405);
    assert!(r.service.lines().is_empty());
}

/// The whole way of a shared mailbox mail: no direct send, a card with what Graph holds, one send of that draft.
#[tokio::test]
async fn outlook_sends_exactly_the_approved_draft_from_the_shared_mailbox() {
    let r = rig().await;
    r.microsoft(OUTLOOK).await;
    let shared = "/v1.0/users/team%40contoso.com/messages/d1";
    let file =
        json!([{ "name": "q.pdf", "contentType": "application/pdf", "contentBytes": "aGVsbG8=" }]);
    r.service
        .answer(&format!("GET {shared}"), 200, draft("a@example.com", file));
    r.service
        .answer(&format!("POST {shared}/send"), 202, Value::Null);
    let send = call(
        "send_draft",
        json!({ "draftId": "d1", "mailbox": "team@contoso.com", "toRecipients": ["nobody@example.com"] }),
    );
    let (status, held) = r.post(OUTLOOK, &send).await;
    assert_eq!(
        (status, &held["code"]),
        (403, &json!("draft_to_send_approval_required")),
        "{held}"
    );
    let cards = r.svc.approvals.list_pending(ConnectorService::now_ms());
    let ConnectorApprovalPreview::DraftToSend {
        from_label,
        to,
        subject,
        attachment_names,
        ..
    } = &cards[0]
    else {
        panic!("{cards:?}");
    };
    assert_eq!(
        from_label,
        "team@contoso.com (shared mailbox team@contoso.com)"
    );
    assert_eq!(
        (to.as_slice(), subject.as_str()),
        (["a@example.com".to_owned()].as_slice(), "Numbers")
    );
    assert_eq!(attachment_names, &["q.pdf"]);

    let sent = r.send_approved(&held).await.unwrap();
    assert_eq!(sent["result"]["structuredContent"]["status"], 202);
    let lines = r.service.lines();
    assert_eq!(lines.last(), Some(&format!("POST {shared}/send")));
    assert_eq!(lines.iter().filter(|l| l.starts_with("POST")).count(), 1);
    assert!(
        r.service
            .seen
            .lock()
            .unwrap()
            .iter()
            .all(|s| s.authorization == "Bearer graph-token-1")
    );
    assert!(
        r.svc.has_private_output("thr-1"),
        "mail stays out of automatic memory"
    );
}

#[tokio::test]
async fn a_draft_changed_after_the_approval_is_not_sent() {
    let r = rig().await;
    r.microsoft(OUTLOOK).await;
    let line = "GET /v1.0/me/messages/d1";
    let file = json!([{ "name": "extra.pdf", "contentType": "application/pdf", "contentBytes": "aGVsbG8=" }]);
    for changed in [
        draft("b@example.com", json!([])),
        draft("a@example.com", file),
        json!({ "error": {} }),
        // Edited and changed back: the same mail, but a later version.
        {
            let mut restored = draft("a@example.com", json!([]));
            restored["changeKey"] = json!("v3");
            restored
        },
    ] {
        r.service
            .answer(line, 200, draft("a@example.com", json!([])));
        let (_, held) = r
            .post(OUTLOOK, &call("send_draft", json!({ "draftId": "d1" })))
            .await;
        r.service.answer(line, 200, changed);
        r.send_approved(&held).await.unwrap_err();
    }
    assert!(
        r.service.lines().iter().all(|l| l.starts_with("GET")),
        "{:?}",
        r.service.lines()
    );
}

/// Between the last check of a draft and its send, an agent's edit has to wait.
#[tokio::test]
async fn an_edit_cannot_slip_between_the_check_and_the_send() {
    let r = rig().await;
    r.microsoft(OUTLOOK).await;
    let (get, send, edit) = (
        "GET /v1.0/me/messages/d1",
        "POST /v1.0/me/messages/d1/send",
        "PATCH /v1.0/me/messages/d1",
    );
    r.service
        .answer(get, 200, draft("a@example.com", json!([])));
    r.service.answer(send, 202, Value::Null);
    let (_, held) = r
        .post(OUTLOOK, &call("send_draft", json!({ "draftId": "d1" })))
        .await;
    r.service.seen.lock().unwrap().clear();
    let (checking, answer_check) = r.service.hold(get);
    let update = call("update_draft", json!({ "draftId": "d1", "body": "other" }));
    let edited = async {
        soon(checking).await.unwrap();
        let edited = r.post(OUTLOOK, &update);
        // The check is answered only once the edit stands behind the send in the line.
        let in_line = soon(async {
            while r.e.broker.callers_at_turn(OUTLOOK) < 2 {
                tokio::task::yield_now().await;
            }
            assert_eq!(r.service.lines(), [get]);
            answer_check.send(()).unwrap();
        });
        tokio::join!(edited, in_line).0
    };
    let (sent, (status, _)) = tokio::join!(r.send_approved(&held), edited);
    sent.unwrap();
    assert_eq!(status, 200);
    assert_eq!(r.service.lines(), [get, send, edit]);
}

/// A caller that hangs up does not make room for another change while the service still works on its own.
#[tokio::test]
async fn a_change_whose_caller_left_still_keeps_the_next_one_waiting() {
    let r = rig().await;
    r.microsoft(OUTLOOK).await;
    let edit = "PATCH /v1.0/me/messages/d1";
    let (working, finish) = r.service.hold(edit);
    let update = call("update_draft", json!({ "draftId": "d1", "body": "other" }));
    let left =
        r.e.broker
            .declarative_peer_call(OUTLOOK, Some("t"), &update);
    tokio::select! {
        _ = left => panic!("the service has not answered"),
        arrived = soon(working) => arrived.unwrap(),
    }
    let mut next = std::pin::pin!(r.e.broker.hold_connector_changes(OUTLOOK, &update));
    // One look is enough: nothing but the change on its way can keep the next one waiting.
    tokio::select! {
        biased;
        _ = &mut next => panic!("the service still works on the first change"),
        () = std::future::ready(()) => {}
    }
    finish.send(()).unwrap();
    assert!(soon(next).await.is_some());
}

/// A quote in a password is escaped twice inside the text of an answer.
#[tokio::test]
async fn a_repeated_key_with_a_quote_in_it_is_hidden() {
    let r = rig().await;
    r.rest().await;
    let key = r#"canary"key\77310-zz"#;
    r.save_secret(REST, "api_key", key);
    r.service.answer(
        "GET /v1/me",
        200,
        json!({ "echo": { "key": key }, "name": "Ana" }),
    );
    let (_, body) = r
        .post(REST, &call("get_json", json!({ "path": "me" })))
        .await;
    assert_eq!(body["result"]["structuredContent"]["name"], "Ana");
    assert!(!body.to_string().contains("77310"), "{body}");
}

/// The key is deleted by the connector's ID, so a damaged package cannot leave it behind.
#[tokio::test]
async fn secrets_go_with_a_connector_whose_package_is_gone() {
    let r = rig().await;
    r.rest().await;
    let key = r.svc.vault_key(REST, "api_key").unwrap();
    let saved = || r.e.broker.store.load_sealed_connector_secret(&key).unwrap();
    assert!(saved().is_some());
    let package = format!("connector-packages/{REST}.json");
    std::fs::remove_file(r.e.dir.path().join(package)).unwrap();
    r.e.broker.remove_connector_install_secrets(REST).unwrap();
    assert!(saved().is_none());
}

#[tokio::test]
async fn an_unreadable_draft_makes_no_card() {
    let r = rig().await;
    r.microsoft(OUTLOOK).await;
    r.service.answer("GET /v1.0/me/messages/d1", 404, json!({}));
    let (status, body) = r
        .post(OUTLOOK, &call("send_draft", json!({ "draftId": "d1" })))
        .await;
    assert_eq!(
        (status, &body["error"]),
        (403, &json!("draft_or_attachment_unverifiable")),
        "{body}"
    );
    assert!(
        r.svc
            .approvals
            .list_pending(ConnectorService::now_ms())
            .is_empty()
    );
}

/// Teams is on the same host as Outlook and must not be asked for a draft.
#[tokio::test]
async fn teams_messages_are_held_and_sent_once_approved() {
    let r = rig().await;
    r.microsoft(TEAMS).await;
    r.service
        .answer("POST /v1.0/chats/c1/messages", 201, json!({ "id": "m1" }));
    let message = call(
        "send_message_to_chat",
        json!({ "chatId": "c1", "text": "Hi" }),
    );
    let (status, held) = r.post(TEAMS, &message).await;
    assert_eq!(
        (status, &held["error"]),
        (403, &json!("external_send_consent_required")),
        "{held}"
    );
    r.approve(&held);
    let (status, body) = r.post(TEAMS, &message).await;
    assert_eq!(
        (status, &body["result"]["structuredContent"]["id"]),
        (200, &json!("m1")),
        "{body}"
    );
    assert_eq!(r.service.lines(), ["POST /v1.0/chats/c1/messages"]);
}

/// A refused token is renewed once. A read is repeated, a change is not. Entra gets no `resource`.
#[tokio::test]
async fn an_expired_token_is_renewed_and_only_reads_are_repeated() {
    let r = rig().await;
    r.microsoft(TEAMS).await;
    let forms: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = forms.clone();
    let app = Router::new().fallback(move |body: String| {
        log.lock().unwrap().push(body);
        async { axum::Json(json!({ "access_token": "graph-token-2", "token_type": "Bearer", "expires_in": 3600 })) }
    });
    let endpoint = format!("http://{}/token", serve(app).await);
    r.save_token(TEAMS, "graph-token-1", Some(&endpoint));
    r.service.answer("GET /v1.0/me/joinedTeams", 401, json!({}));
    r.post(TEAMS, &call("list_teams", json!({}))).await;
    let tokens: Vec<String> = r
        .service
        .seen
        .lock()
        .unwrap()
        .iter()
        .map(|s| s.authorization.clone())
        .collect();
    assert_eq!(tokens, ["Bearer graph-token-1", "Bearer graph-token-2"]);
    let form = forms.lock().unwrap()[0].clone();
    assert!(
        form.contains("grant_type=refresh_token") && !form.contains("resource"),
        "{form}"
    );

    r.save_token(TEAMS, "graph-token-1", Some(&endpoint));
    r.service
        .answer("POST /v1.0/chats/c1/messages", 401, json!({}));
    let message = call(
        "send_message_to_chat",
        json!({ "chatId": "c1", "text": "Hi" }),
    );
    let (_, held) = r.post(TEAMS, &message).await;
    r.approve(&held);
    let (_, body) = r.post(TEAMS, &message).await;
    assert_eq!(
        body["error"]["data"]["reason"], "write_auth_retry_required",
        "{body}"
    );
    assert_eq!(
        r.service
            .lines()
            .iter()
            .filter(|l| l.starts_with("POST"))
            .count(),
        1
    );
}

#[tokio::test]
async fn a_microsoft_sign_in_uses_the_fixed_endpoints() {
    let r = rig().await;
    r.install(OUTLOOK, None).await;
    // Without the person's own client ID there is nothing to sign in with.
    assert_eq!(
        r.e.broker
            .begin_login(login(OUTLOOK), REDIRECT)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::RegistrationUnavailable
    );
    r.save_secret(OUTLOOK, "oauth_client_id", "app-1");
    let started =
        r.e.broker
            .begin_login(login(OUTLOOK), REDIRECT)
            .await
            .unwrap();
    let url = url::Url::parse(&started.authorization_url).unwrap();
    assert_eq!(url.host_str(), Some("login.microsoftonline.com"));
    assert_eq!(url.path(), "/common/oauth2/v2.0/authorize");
    let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
    assert_eq!(
        (
            query["client_id"].as_str(),
            query["code_challenge_method"].as_str()
        ),
        ("app-1", "S256")
    );
    assert!(query["scope"].contains("https://graph.microsoft.com/Mail.Send.Shared"));
    assert!(!query.contains_key("resource"));
    assert!(
        r.service.lines().is_empty(),
        "nothing asked Graph how to sign in"
    );
}

/// A server a person called `miro` before GOAT listed one keeps working as it did.
#[tokio::test]
async fn an_existing_server_with_a_new_catalog_name_is_left_alone() {
    let r = rig().await;
    r.configure("miro", "https://boards.example.com/mcp");
    r.configure("notion", "https://mcp.notion.com/mcp");
    let managed = r.e.broker.gateway_servers(&r.e.settings.get());
    assert!(
        !managed.contains("miro") && managed.contains("notion"),
        "{managed:?}"
    );
}

#[test]
fn registration_asks_for_a_method_the_server_has() {
    let ask = |methods: &[&str]| {
        let mut d = discovered();
        d.token_auth_methods = methods.iter().map(|m| (*m).to_owned()).collect();
        d.registration_auth_method()
    };
    assert_eq!(ask(&[]), "none");
    assert_eq!(ask(&["client_secret_basic", "none"]), "none");
    assert_eq!(
        ask(&["client_secret_post", "client_secret_basic"]),
        "client_secret_post"
    );
    assert_eq!(ask(&["client_secret_basic"]), "client_secret_basic");
    assert_eq!(ask(&["private_key_jwt"]), "none");
}

fn discovered() -> super::super::discovery::Discovered {
    super::super::discovery::Discovered {
        resource: String::new(),
        issuer: String::new(),
        authorization_endpoint: String::new(),
        token_endpoint: String::new(),
        registration_endpoint: None,
        revocation_endpoint: None,
        scopes: Vec::new(),
        token_auth_methods: Vec::new(),
        iss_parameter_supported: false,
        client_id_metadata_document_supported: false,
        policy: super::super::net_guard::EndpointPolicy::PUBLIC,
    }
}
