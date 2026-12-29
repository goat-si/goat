use super::*;
use crate::http_guard::{HttpGuard, HttpGuardConfig};
use goat2_contracts::{ConnectorOnboardingState, ConnectorPlacement, ConnectorsSnapshot};
use goat2_host_ports::connectors::provenance::{TurnProvenance, TurnProvenanceSource};
use std::collections::HashSet;

pub(super) struct FakeConnectorsHost {
    pub(super) svc: Arc<ConnectorService>,
    pub(super) store: Arc<dyn goat2_host_store::ThreadStore>,
    pub(super) bots: std::sync::Mutex<Vec<goat2_contracts::BotProfile>>,
    pub(super) upserted_mcp: std::sync::Mutex<Vec<(String, bool)>>,
    pub(super) patched_mcp: std::sync::Mutex<Vec<(String, Option<bool>)>>,
    pub(super) removed_mcp: std::sync::Mutex<Vec<String>>,
    pub(super) settings: goat2_contracts::HostSettings,
    pub(super) oauth: Option<Arc<dyn goat2_host_ports::mcp_oauth::McpOAuthApi>>,
    /// The settings cannot be saved.
    pub(super) refuses_servers: bool,
}

#[async_trait::async_trait]
impl WsHost for FakeConnectorsHost {
    fn connectors_service(&self) -> Option<Arc<ConnectorService>> {
        Some(self.svc.clone())
    }
    fn mcp_oauth_api(&self) -> Option<Arc<dyn goat2_host_ports::mcp_oauth::McpOAuthApi>> {
        self.oauth.clone()
    }
    fn ui_token(&self) -> String {
        "tok-secret".to_owned()
    }
    fn store(&self) -> Arc<dyn goat2_host_store::ThreadStore> {
        self.store.clone()
    }
    fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
        self.bots.lock().unwrap().clone()
    }
    fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<goat2_host_ports::api::CardUpdate> {
        tokio::sync::broadcast::channel(1).1
    }
    fn watch_thread(
        &self,
        _: &goat2_contracts::ThreadId,
    ) -> (
        tokio::sync::broadcast::Receiver<goat2_host_ports::api::ThreadLive>,
        Vec<goat2_host_ports::api::StreamingItem>,
    ) {
        (tokio::sync::broadcast::channel(1).1, Vec::new())
    }
    fn live_streams(&self, _: &goat2_contracts::ThreadId, _: &[u64]) -> HashSet<u64> {
        HashSet::new()
    }
    fn running_items(&self, _: &goat2_contracts::ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
        Vec::new()
    }
    fn item_is_running(
        &self,
        _: &goat2_contracts::ThreadId,
        _: &Arc<goat2_contracts::TurnItem>,
    ) -> bool {
        false
    }
    async fn command(
        &self,
        frame: goat2_contracts::ClientFrame,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        match frame {
            goat2_contracts::ClientFrame::UpsertMcpServer { .. } if self.refuses_servers => {
                Err(goat2_contracts::CommandError {
                    code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                    reason: "settings_not_saved".into(),
                    message: "Settings could not be saved.".into(),
                    retryable: true,
                    details: None,
                })
            }
            goat2_contracts::ClientFrame::UpsertMcpServer { name, server, .. } => {
                let enabled = match server {
                    goat2_contracts::McpServerInput::Http { enabled, .. }
                    | goat2_contracts::McpServerInput::Stdio { enabled, .. } => enabled,
                };
                self.upserted_mcp.lock().unwrap().push((name, enabled));
                Ok(goat2_contracts::CommandValue::default())
            }
            goat2_contracts::ClientFrame::PatchMcpServer { name, enabled, .. } => {
                self.patched_mcp.lock().unwrap().push((name, enabled));
                Ok(goat2_contracts::CommandValue::default())
            }
            goat2_contracts::ClientFrame::RemoveMcpServer { name, .. } => {
                self.removed_mcp.lock().unwrap().push(name);
                Ok(goat2_contracts::CommandValue::default())
            }
            goat2_contracts::ClientFrame::UpdateBot {
                bot_id, connectors, ..
            } => {
                let mut guard = self.bots.lock().unwrap();
                if let Some(bot) = guard.iter_mut().find(|b| b.bot_id == bot_id) {
                    if let Some(bindings) = connectors {
                        bot.connectors = Some(bindings);
                    }
                    Ok(goat2_contracts::CommandValue::default())
                } else {
                    Err(goat2_contracts::CommandError {
                        code: goat2_contracts::AgentSurfaceErrorCode::NotFound,
                        reason: "bot_not_found".into(),
                        message: "Bot not found.".into(),
                        retryable: false,
                        details: None,
                    })
                }
            }
            _ => Err(goat2_contracts::CommandError {
                code: goat2_contracts::AgentSurfaceErrorCode::InvalidRequest,
                reason: "unsupported".into(),
                message: "unsupported".into(),
                retryable: false,
                details: None,
            }),
        }
    }
    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Ok(tokio::sync::watch::channel(Vec::new()).1)
    }
    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        tokio::sync::watch::channel(Vec::new()).1
    }
    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(self.settings.clone()).1
    }
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }
    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }
}

pub(super) async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

fn assert_no_store(resp: &reqwest::Response) {
    assert_eq!(
        resp.headers()
            .get(reqwest::header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(
        resp.headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
}

/// The fake host keeps the trait's default answer (503), so 503 means the command was reached.
#[tokio::test]
async fn ai_transfer_commands_need_the_ui_token_and_are_not_peer_routes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (lane_store, _) = goat2_host_store::LaneAStore::open_unsynced(dir.path()).expect("store");
    let host: Arc<dyn WsHost> = Arc::new(FakeConnectorsHost {
        svc: ConnectorService::open(dir.path()).expect("open connector service"),
        store: Arc::new(lane_store),
        bots: std::sync::Mutex::new(Vec::new()),
        upserted_mcp: std::sync::Mutex::new(Vec::new()),
        patched_mcp: std::sync::Mutex::new(Vec::new()),
        removed_mcp: std::sync::Mutex::new(Vec::new()),
        settings: Default::default(),
        oauth: None,
        refuses_servers: false,
    });
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(41234), false));
    let data_dir = dir.path().to_path_buf();
    let ui = serve(router(
        host.clone(),
        data_dir.clone(),
        "tok-secret".to_owned(),
        guard,
    ))
    .await;
    let phone = serve(phone_router(host.clone(), data_dir.clone())).await;
    let peer = serve(peer_snapshot_router(host, data_dir)).await;
    let client = reqwest::Client::new();
    for (path, body) in [
        (
            goat2_contracts::GOOGLE_AI_TRANSFER_CONSENT_PATH,
            json!({"connectorId":"gmail","fingerprint":"f","consented":true}),
        ),
        (
            goat2_contracts::GOOGLE_AI_TRANSFER_PAID_KEY_PATH,
            json!({"providerInstanceId":"antigravity","fingerprint":"f","attested":true}),
        ),
        (
            goat2_contracts::GOOGLE_WORKSPACE_MARK_REVIEW_PATH,
            json!({"threadId":"thr_1","clear":["gmail"]}),
        ),
    ] {
        let post = |base: &str, query: &str, token: Option<&str>| {
            let mut request = client.post(format!("{base}{path}{query}")).json(&body);
            if let Some(token) = token {
                request = request.bearer_auth(token);
            }
            async move { request.send().await.unwrap() }
        };
        assert_eq!(post(&ui, "", None).await.status(), 401, "{path}");
        assert_eq!(post(&ui, "", Some("wrong")).await.status(), 401, "{path}");
        let reached = post(&ui, "", Some("tok-secret")).await;
        assert_eq!(reached.status(), 503, "{path}");
        assert_no_store(&reached);
        let remote = post(
            &ui,
            "?machine=11111111-1111-4111-8111-111111111111",
            Some("tok-secret"),
        );
        assert_eq!(remote.await.status(), 403, "{path}");
        // The owner-phone check wraps this router where it is mounted (ws/phone.rs).
        assert_eq!(post(&phone, "", None).await.status(), 503, "{path}");
        assert_eq!(post(&peer, "", None).await.status(), 404, "{path}");
    }
}

/// The list is one person's state at this moment: no answer of it is stored, refusals included.
#[tokio::test]
async fn the_list_of_marked_chats_is_never_stored() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (lane_store, _) = goat2_host_store::LaneAStore::open_unsynced(dir.path()).expect("store");
    let host: Arc<dyn WsHost> = Arc::new(FakeConnectorsHost {
        svc: ConnectorService::open(dir.path()).expect("open connector service"),
        store: Arc::new(lane_store),
        bots: std::sync::Mutex::new(Vec::new()),
        upserted_mcp: std::sync::Mutex::new(Vec::new()),
        patched_mcp: std::sync::Mutex::new(Vec::new()),
        removed_mcp: std::sync::Mutex::new(Vec::new()),
        settings: Default::default(),
        oauth: None,
        refuses_servers: false,
    });
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(41234), false));
    let data_dir = dir.path().to_path_buf();
    let token = "tok-secret".to_owned();
    let ui = serve(router(host.clone(), data_dir.clone(), token, guard)).await;
    let phone = serve(phone_router(host.clone(), data_dir.clone())).await;
    let peer = serve(peer_snapshot_router(host, data_dir)).await;
    let path = goat2_contracts::GOOGLE_WORKSPACE_MARKS_PATH;
    let far = "?machine=11111111-1111-4111-8111-111111111111";
    for (base, query, token, status) in [
        (&ui, "", "tok-secret", 200),
        (&ui, "", "wrong", 401),
        (&ui, far, "tok-secret", 403),
        (&ui, "?machine=not%20an%20id", "tok-secret", 400),
        (&phone, "", "", 200),
    ] {
        let request = reqwest::Client::new().get(format!("{base}{path}{query}"));
        let answer = request.bearer_auth(token).send().await.unwrap();
        assert_eq!(answer.status(), status, "{query}");
        assert_no_store(&answer);
    }
    let from_peer = reqwest::get(format!("{peer}{path}")).await.unwrap();
    assert_eq!(from_peer.status(), 404);
}

/// The peer request does not say which model gets the answer.
#[tokio::test]
async fn another_machine_cannot_call_a_google_workspace_connector() {
    use crate::peer_mcp_proxy::{AuthenticatedPeerNode, peer_router};
    let dir = tempfile::tempdir().expect("tempdir");
    let (lane_store, _) = goat2_host_store::LaneAStore::open_unsynced(dir.path()).expect("store");
    let svc = ConnectorService::open(dir.path()).expect("open connector service");
    for preset in ["gmail", "google-drive", "notion"] {
        let mut rec = svc
            .install_from_catalog_human(preset, ConnectorPlacement::RemoteUrl)
            .unwrap();
        // A connector whose own name says nothing.
        rec.id = format!("work-{}", preset.len());
        svc.registry.upsert(rec).unwrap();
    }
    let host: Arc<dyn WsHost> = Arc::new(FakeConnectorsHost {
        svc,
        store: Arc::new(lane_store),
        bots: std::sync::Mutex::new(Vec::new()),
        upserted_mcp: std::sync::Mutex::new(Vec::new()),
        patched_mcp: std::sync::Mutex::new(Vec::new()),
        removed_mcp: std::sync::Mutex::new(Vec::new()),
        settings: Default::default(),
        oauth: None,
        refuses_servers: false,
    });
    let peer = axum::Extension(AuthenticatedPeerNode("node-1".into()));
    let base = serve(peer_router(host).layer(peer)).await;
    for (id, code) in [
        ("gmail", "google_ai_transfer_blocked"),
        ("google-drive", "google_ai_transfer_blocked"),
        ("work-5", "google_ai_transfer_blocked"),
        ("work-12", "google_ai_transfer_blocked"),
        // Any other connector goes on to the checks after this one.
        ("notion", "connector_scope_off"),
        ("work-6", "connector_scope_off"),
    ] {
        let resp = reqwest::Client::new()
            .post(format!("{base}/peer/mcp/proxy/{id}"))
            .json(&json!({"payload":{"jsonrpc":"2.0","id":1,"method":"tools/list"}}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 403, "{id}");
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["code"], code, "{id}");
    }
}

#[tokio::test]
async fn connectors_http_sets_no_store_on_get_post_2xx_and_4xx_and_never_echoes_secrets() {
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = ConnectorService::open(dir.path()).expect("open connector service");
    let (lane_store, _) = goat2_host_store::LaneAStore::open_unsynced(dir.path()).expect("store");
    let store: Arc<dyn goat2_host_store::ThreadStore> = Arc::new(lane_store);
    let sample_bot: goat2_contracts::BotProfile = serde_json::from_value(json!({
        "botId": "bot-scout",
        "name": "Scout",
        "purpose": "Test bot",
        "face": { "shape": "round", "color": "slate", "goat": false },
        "role": "member",
        "sessionThreadId": "thr-scout",
        "defaultModelSelection": { "instanceId": "codex", "model": "gpt-6.1-sol" }
    }))
    .expect("sample bot");
    let fake_host = Arc::new(FakeConnectorsHost {
        svc: svc.clone(),
        store,
        bots: std::sync::Mutex::new(vec![sample_bot]),
        upserted_mcp: std::sync::Mutex::new(Vec::new()),
        patched_mcp: std::sync::Mutex::new(Vec::new()),
        removed_mcp: std::sync::Mutex::new(Vec::new()),
        settings: Default::default(),
        oauth: None,
        refuses_servers: false,
    });
    let host: Arc<dyn WsHost> = fake_host.clone();
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(41234), false));
    let base = serve(router(
        host.clone(),
        dir.path().to_path_buf(),
        "tok-secret".to_owned(),
        guard,
    ))
    .await;
    let client = reqwest::Client::new();

    // 401 unauthorized still carries Cache-Control: no-store
    let unauth = client
        .get(format!("{base}{CONNECTORS_SNAPSHOT_PATH}"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert_no_store(&unauth);

    // 200 GET snapshot carries no-store and Wave 1 catalog
    let snap_resp = client
        .get(format!("{base}{CONNECTORS_SNAPSHOT_PATH}"))
        .bearer_auth("tok-secret")
        .send()
        .await
        .unwrap();
    assert_eq!(snap_resp.status(), reqwest::StatusCode::OK);
    assert_no_store(&snap_resp);
    let snap: ConnectorsSnapshot = snap_resp.json().await.unwrap();
    assert!(snap.bot_connector_scopes_supported);
    assert!(snap.catalog.iter().any(|c| c.id == "gmail"));
    assert!(snap.catalog.iter().any(|c| c.id == "apple-apps"));
    assert!(snap.catalog.iter().all(|c| {
        !c.default_url
            .as_deref()
            .unwrap_or("")
            .contains("githubcopilot.com")
    }));
    // GitHub belongs to Settings > Source Control, so App Connections never lists it.
    assert!(snap.catalog.iter().all(|c| c.id != "github"));
    let platforms: Vec<&str> = snap.channels.iter().map(|c| c.platform.as_str()).collect();
    assert_eq!(platforms, ["slack", "discord", "telegram"]);

    // Write-only vault secret never echoes secret value back AND sets no-store
    let canary = "sk-live-canary-9876543210abcdef";
    let vault_resp = client
        .post(format!("{base}{CONNECTORS_VAULT_SECRET_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({
            "connectorId": "gmail",
            "slotName": "oauth_client_secret",
            "value": canary,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(vault_resp.status(), reqwest::StatusCode::OK);
    assert_no_store(&vault_resp);
    let vault_body = vault_resp.text().await.unwrap();
    assert!(!vault_body.contains(canary));
    assert!(vault_body.contains("\"stored\":true"));
    assert!(!goat2_secret_redaction::redact_text(canary).contains(canary));

    // Agent-drafted PendingApproval connector CANNOT be enabled via /update (403 + no-store)
    let direct = TurnProvenance {
        sources: vec![TurnProvenanceSource::DirectUser],
    };
    let (draft, preview) = svc
        .agent_request_install(
            &direct,
            "custom-api",
            "Custom API",
            ConnectorPlacement::RemoteUrl,
            Some("https://api.example.com/mcp".to_owned()),
            None,
            vec![],
            vec![],
            None,
            ConnectorService::now_ms(),
        )
        .expect("agent draft");
    assert!(!draft.enabled);

    let bypass_resp = client
        .post(format!("{base}{CONNECTORS_UPDATE_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({ "connectorId": "custom-api", "enabled": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(bypass_resp.status(), reqwest::StatusCode::FORBIDDEN);
    assert_no_store(&bypass_resp);

    // Human-only approval endpoint activates it cleanly
    let (approval_id, approval_hash) = match preview {
        goat2_contracts::ConnectorApprovalPreview::InstallPreview {
            approval_id,
            approval_hash,
            ..
        } => (approval_id, approval_hash),
        _ => panic!("expected install preview"),
    };
    let approve_resp = client
        .post(format!("{base}{CONNECTORS_APPROVAL_DECIDE_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({
            "approvalId": approval_id,
            "approvalHash": approval_hash,
            "approve": true,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(approve_resp.status(), reqwest::StatusCode::OK);
    assert_no_store(&approve_resp);
    assert!(svc.registry.get("custom-api").unwrap().enabled);

    // Peer MCP proxy enforces authenticated peer->bot binding AND executing-peer D5
    // permanent email deletion & Draft->Send guards!
    svc.install_from_catalog_human("gmail", ConnectorPlacement::RemoteUrl)
        .expect("install gmail");
    // Google Workspace connectors never leave this machine, so another mail connector shows the
    // checks behind that one.
    let mut other_mail = svc
        .install_from_catalog_human("notion", ConnectorPlacement::RemoteUrl)
        .expect("install a second connector");
    other_mail.id = "fastmail".to_owned();
    other_mail.catalog_preset_id = None;
    svc.registry.upsert(other_mail).unwrap();
    svc.registry.remove("notion").unwrap();
    let obs_mail = svc
        .record_observed_tools(
            "fastmail",
            &[
                goat2_host_ports::connectors::registry::ToolSurfaceDescriptor {
                    name: "delete_message".into(),
                    read_only_hint: Some(false),
                    destructive_hint: Some(true),
                    schema_digest: "sha256:del".into(),
                },
                goat2_host_ports::connectors::registry::ToolSurfaceDescriptor {
                    name: "send_message".into(),
                    read_only_hint: Some(false),
                    destructive_hint: Some(false),
                    schema_digest: "sha256:send".into(),
                },
            ],
            &["mail.example.com".into()],
        )
        .unwrap();
    svc.registry
        .record_human_reconsent("fastmail", &obs_mail.surface_hash)
        .unwrap();
    svc.mark_cached_tools_consented("fastmail", &obs_mail.surface_hash);

    // Request without AuthenticatedPeerNode extension MUST fail closed (`peer_identity_required`).
    let unauth_proxy_base = serve(crate::peer_mcp_proxy::peer_router(host.clone())).await;
    let no_peer_resp = client
            .post(format!("{unauth_proxy_base}/peer/mcp/proxy/fastmail"))
            .json(&json!({
                "botId": "bot-scout",
                "payload": { "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "delete_message", "arguments": {} } }
            }))
            .send()
            .await
            .unwrap();
    assert_eq!(no_peer_resp.status(), reqwest::StatusCode::FORBIDDEN);
    let no_peer_json: serde_json::Value = no_peer_resp.json().await.unwrap();
    assert_eq!(no_peer_json["code"], "peer_identity_required");

    // Authenticated peer router carrying `AuthenticatedPeerNode("peer-node-alpha")`.
    let proxy_base = serve(
        crate::peer_mcp_proxy::peer_router(host).layer(axum::Extension(
            crate::peer_mcp_proxy::AuthenticatedPeerNode("peer-node-alpha".to_owned()),
        )),
    )
    .await;

    // Before authorizing `peer-node-alpha` for `bot-scout`, proxy MUST refuse `peer_bot_not_authorized`!
    let unbound_resp = client
            .post(format!("{proxy_base}/peer/mcp/proxy/fastmail"))
            .json(&json!({
                "botId": "bot-scout",
                "payload": { "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "send_message", "arguments": { "to": ["ext@example.com"], "subject": "Hi", "body": "Body" } } }
            }))
            .send()
            .await
            .unwrap();
    assert_eq!(unbound_resp.status(), reqwest::StatusCode::FORBIDDEN);
    let unbound_json: serde_json::Value = unbound_resp.json().await.unwrap();
    assert_eq!(unbound_json["code"], "peer_bot_not_authorized");

    // Mixed bot-scope + peer-binding request MUST be rejected with 400 (no partial commit!).
    let mixed_resp = client
        .post(format!("{base}{CONNECTORS_BOT_SCOPE_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({
            "botId": "bot-scout",
            "connectorId": "fastmail",
            "access": "read_write",
            "authorizedPeerNodeIds": ["peer-node-alpha"],
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(mixed_resp.status(), reqwest::StatusCode::BAD_REQUEST);
    let mixed_json: serde_json::Value = mixed_resp.json().await.unwrap();
    assert_eq!(mixed_json["code"], "mixed_bot_scope_and_peer_update");

    // Authorize `peer-node-alpha` for `bot-scout` and set ReadWrite on `fastmail` in separate atomic requests.
    let auth_peer_resp = client
        .post(format!("{base}{CONNECTORS_BOT_SCOPE_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({
            "botId": "bot-scout",
            "authorizedPeerNodeIds": ["peer-node-alpha"],
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(auth_peer_resp.status(), reqwest::StatusCode::OK);
    let scope_mail_resp = client
        .post(format!("{base}{CONNECTORS_BOT_SCOPE_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({
            "botId": "bot-scout",
            "connectorId": "fastmail",
            "access": "read_write",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(scope_mail_resp.status(), reqwest::StatusCode::OK);

    // Now authorized `peer-node-alpha` calling as `bot-scout` hits real executing-peer D5 guards!
    let del_resp = client
            .post(format!("{proxy_base}/peer/mcp/proxy/fastmail"))
            .json(&json!({
                "botId": "bot-scout",
                "botBindings": { "defaultAccess": "read_write", "policyVersion": 1, "connectors": {} },
                "payload": { "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "delete_message", "arguments": {} } }
            }))
            .send()
            .await
            .unwrap();
    assert_eq!(del_resp.status(), reqwest::StatusCode::FORBIDDEN);
    assert_no_store(&del_resp);
    let del_json: serde_json::Value = del_resp.json().await.unwrap();
    assert_eq!(del_json["code"], "permanent_email_deletion_forbidden");

    let send_resp = client
            .post(format!("{proxy_base}/peer/mcp/proxy/fastmail"))
            .json(&json!({
                "botId": "bot-scout",
                "botBindings": { "defaultAccess": "read_write", "policyVersion": 1, "connectors": {} },
                "payload": { "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "send_message", "arguments": { "to": ["ext@example.com"], "subject": "Hi", "body": "Body" } } }
            }))
            .send()
            .await
            .unwrap();
    assert_eq!(send_resp.status(), reqwest::StatusCode::FORBIDDEN);
    assert_no_store(&send_resp);
    let send_json: serde_json::Value = send_resp.json().await.unwrap();
    assert_eq!(send_json["code"], "external_send_consent_required");

    // The authorized peer still gets nothing from Gmail.
    let gmail_resp = client
            .post(format!("{proxy_base}/peer/mcp/proxy/gmail"))
            .json(&json!({
                "botId": "bot-scout",
                "botBindings": { "defaultAccess": "read_write", "policyVersion": 1, "connectors": {} },
                "payload": { "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "list_messages", "arguments": {} } }
            }))
            .send()
            .await
            .unwrap();
    assert_eq!(gmail_resp.status(), reqwest::StatusCode::FORBIDDEN);
    assert_no_store(&gmail_resp);
    let gmail_json: serde_json::Value = gmail_resp.json().await.unwrap();
    assert_eq!(gmail_json["code"], "google_ai_transfer_blocked");

    // P1-2: Remote-scoped mutations MUST be refused with 403 remote_mutation_unsupported + no-store
    let remote_vault = client
        .post(format!(
            "{base}{CONNECTORS_VAULT_SECRET_PATH}?machine=node-remote"
        ))
        .bearer_auth("tok-secret")
        .json(&json!({
            "connectorId": "gmail",
            "slotName": "oauth_client_secret",
            "value": "should-not-write",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(remote_vault.status(), reqwest::StatusCode::FORBIDDEN);
    assert_no_store(&remote_vault);
    let rv_json: serde_json::Value = remote_vault.json().await.unwrap();
    assert_eq!(rv_json["code"], "remote_mutation_unsupported");

    // An older client can still ask to install GitHub. It is told that GitHub is built in.
    let gh_install = client
        .post(format!("{base}{CONNECTORS_INSTALL_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({ "presetId": "github" }))
        .send()
        .await
        .unwrap();
    assert_eq!(gh_install.status(), reqwest::StatusCode::BAD_REQUEST);
    assert_no_store(&gh_install);
    let gh_err: serde_json::Value = gh_install.json().await.unwrap();
    assert_eq!(gh_err["code"], "builtin_integration_not_installable");

    // P1-5: Human catalog install ALSO registers the HTTP MCP server in settings.mcp_servers
    let install_resp = client
        .post(format!("{base}{CONNECTORS_INSTALL_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({ "presetId": "notion" }))
        .send()
        .await
        .unwrap();
    assert_eq!(install_resp.status(), reqwest::StatusCode::OK);
    assert_no_store(&install_resp);
    assert!(
        fake_host
            .upserted_mcp
            .lock()
            .unwrap()
            .iter()
            .any(|(n, en)| n == "notion" && *en),
        "catalog install must upsert settings.mcp_servers enabled=true for OAuth & gateway"
    );

    // P1-6: Disable patches enabled=false via PatchMcpServer (preserving headers/env);
    // uninstall sends RemoveMcpServer!
    let disable_resp = client
        .post(format!("{base}{CONNECTORS_UPDATE_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({ "connectorId": "notion", "enabled": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(disable_resp.status(), reqwest::StatusCode::OK);
    assert!(
        fake_host
            .patched_mcp
            .lock()
            .unwrap()
            .iter()
            .any(|(n, en)| n == "notion" && *en == Some(false)),
        "disabling connector must use PatchMcpServer (never wiping headers/env)"
    );

    let uninstall_resp = client
        .post(format!("{base}{CONNECTORS_UNINSTALL_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({ "connectorId": "notion" }))
        .send()
        .await
        .unwrap();
    assert_eq!(uninstall_resp.status(), reqwest::StatusCode::OK);
    assert!(
        fake_host
            .removed_mcp
            .lock()
            .unwrap()
            .iter()
            .any(|n| n == "notion"),
        "uninstalling connector must remove it from settings.mcp_servers"
    );

    // P1-4: GET /api/connectors/bots and POST /api/connectors/bot-scope persist bot scopes
    let bots_resp = client
        .get(format!("{base}{CONNECTORS_BOTS_PATH}"))
        .bearer_auth("tok-secret")
        .send()
        .await
        .unwrap();
    assert_eq!(bots_resp.status(), reqwest::StatusCode::OK);
    assert_no_store(&bots_resp);
    let bots_json: serde_json::Value = bots_resp.json().await.unwrap();
    assert_eq!(bots_json["bots"][0]["botId"], "bot-scout");

    let scope_resp = client
        .post(format!("{base}{CONNECTORS_BOT_SCOPE_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({
            "botId": "bot-scout",
            "connectorId": "github",
            "access": "read_only",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(scope_resp.status(), reqwest::StatusCode::OK);
    assert_no_store(&scope_resp);
    let updated_bot = fake_host.bots.lock().unwrap()[0].clone();
    assert_eq!(
        updated_bot
            .connectors
            .as_ref()
            .and_then(|c| c.connectors.get("github"))
            .map(|g| g.access),
        Some(goat2_contracts::ConnectorAccessLevel::ReadOnly)
    );

    // Phase C security regressions:
    // 1. Malformed `?machine=../../bad` is rejected with 400 (never treated as local).
    let bad_machine_resp = client
        .post(format!("{base}{CONNECTORS_UPDATE_PATH}?machine=../../bad"))
        .bearer_auth("tok-secret")
        .json(&json!({ "connectorId": "custom-api", "enabled": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_machine_resp.status(), reqwest::StatusCode::BAD_REQUEST);
    assert_no_store(&bad_machine_resp);

    // 2. Pen 2 `/peer/mcp/proxy/{id}` with omitted `botBindings` / missing `botId` fails closed (403 connector_scope_off)!
    let peer_app = crate::peer_mcp_proxy::peer_router(fake_host.clone()).layer(axum::Extension(
        crate::peer_mcp_proxy::AuthenticatedPeerNode("peer-node-alpha".to_owned()),
    ));
    let peer_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer_addr = peer_listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(peer_listener, peer_app).await;
    });
    let peer_resp = client
        .post(format!("http://{peer_addr}/peer/mcp/proxy/custom-api"))
        .json(&json!({
            "payload": {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "list_items", "arguments": {} }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(peer_resp.status(), reqwest::StatusCode::FORBIDDEN);
    let peer_json: serde_json::Value = peer_resp.json().await.unwrap();
    assert_eq!(peer_json["code"], "connector_scope_off");

    // 3. Production human re-consent via `POST /api/connectors/update { reconsent: true }`
    //    requires matching `expectedSurfaceHash` (rejects missing/stale), transitions
    //    `NeedsReconsent -> Connected`, and marks tool metadata consented.
    let observed = svc
        .record_observed_tools(
            "custom-api",
            &[
                goat2_host_ports::connectors::registry::ToolSurfaceDescriptor {
                    name: "list_items".into(),
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    schema_digest: "sha256:items".into(),
                },
                goat2_host_ports::connectors::registry::ToolSurfaceDescriptor {
                    name: "create_item".into(),
                    read_only_hint: Some(false),
                    destructive_hint: Some(false),
                    schema_digest: "sha256:create".into(),
                },
            ],
            &["api.example.com".into()],
        )
        .unwrap();
    assert_eq!(
        observed.onboarding_state,
        ConnectorOnboardingState::NeedsReconsent
    );
    let missing_hash_resp = client
        .post(format!("{base}{CONNECTORS_UPDATE_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({ "connectorId": "custom-api", "reconsent": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_hash_resp.status(), reqwest::StatusCode::BAD_REQUEST);
    let wrong_hash_resp = client
        .post(format!("{base}{CONNECTORS_UPDATE_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({
            "connectorId": "custom-api",
            "reconsent": true,
            "expectedSurfaceHash": "stale-hash"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_hash_resp.status(), reqwest::StatusCode::CONFLICT);
    let reconsent_resp = client
        .post(format!("{base}{CONNECTORS_UPDATE_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({
            "connectorId": "custom-api",
            "reconsent": true,
            "expectedSurfaceHash": observed.surface_hash
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reconsent_resp.status(), reqwest::StatusCode::OK);
    assert_no_store(&reconsent_resp);
    assert_eq!(
        svc.registry.get("custom-api").unwrap().onboarding_state,
        ConnectorOnboardingState::Connected
    );

    // 4. Executing peer ignores caller-supplied widening (`defaultAccess: read_write`) when
    //    the executing host's authoritative bot policy for `bot-scout` is `ReadOnly`!
    let scope_custom = client
        .post(format!("{base}{CONNECTORS_BOT_SCOPE_PATH}"))
        .bearer_auth("tok-secret")
        .json(&json!({
            "botId": "bot-scout",
            "connectorId": "custom-api",
            "access": "read_only",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(scope_custom.status(), reqwest::StatusCode::OK);
    let peer_widen_resp = client
        .post(format!("http://{peer_addr}/peer/mcp/proxy/custom-api"))
        .json(&json!({
            "botId": "bot-scout",
            "botBindings": {
                "defaultAccess": "read_write",
                "policyVersion": 999,
                "connectors": {}
            },
            "payload": {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "create_item", "arguments": {} }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(peer_widen_resp.status(), reqwest::StatusCode::FORBIDDEN);
    let peer_widen_json: serde_json::Value = peer_widen_resp.json().await.unwrap();
    assert_eq!(peer_widen_json["code"], "connector_scope_read_only");
}
