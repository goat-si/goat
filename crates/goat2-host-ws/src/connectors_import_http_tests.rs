//! Installing, connecting and removing declarative connectors over HTTP, and what a linked machine may call.

use std::io::Write as _;

use goat2_contracts::{
    BotConnectorBindings, ConnectorAccessLevel, ConnectorOnboardingState, McpOAuthErrorCode,
    McpOAuthLoginRequest, McpOAuthLoginResponse, McpOAuthStatusResponse, McpServerConfig,
};
use goat2_host_ports::mcp_oauth::{McpOAuthApi, McpOAuthCallback};

use super::tests::{FakeConnectorsHost, serve};
use super::*;
use crate::http_guard::HttpGuardConfig;

/// The broker's part: an in-memory vault, and the check the real one does.
struct Vault {
    svc: Arc<ConnectorService>,
    saved: std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>,
}

#[async_trait::async_trait]
impl McpOAuthApi for Vault {
    fn status(&self) -> McpOAuthStatusResponse {
        unreachable!("not asked here")
    }
    async fn begin_login(
        &self,
        _: McpOAuthLoginRequest,
        _: &str,
    ) -> Result<McpOAuthLoginResponse, McpOAuthErrorCode> {
        Err(McpOAuthErrorCode::OauthUnsupported)
    }
    async fn complete_login(&self, _: McpOAuthCallback) -> Result<String, McpOAuthErrorCode> {
        Err(McpOAuthErrorCode::InvalidState)
    }
    async fn revoke(&self, _: &str) -> Result<(), McpOAuthErrorCode> {
        Ok(())
    }
    fn save_sealed_connector_secret(
        &self,
        key: &str,
        plaintext: &[u8],
    ) -> Result<(), McpOAuthErrorCode> {
        self.saved
            .lock()
            .unwrap()
            .insert(key.to_owned(), plaintext.to_vec());
        Ok(())
    }
    fn remove_connector_install_secrets(&self, server: &str) -> Result<(), McpOAuthErrorCode> {
        let prefix = goat2_host_ports::connectors::declarative::store::vault_prefix(server);
        self.saved
            .lock()
            .unwrap()
            .retain(|key, _| !key.starts_with(&prefix));
        Ok(())
    }
    async fn forward_peer_mcp_call(
        &self,
        _: &str,
        _: Option<&str>,
        _: bool,
        _: bool,
        _: &str,
        _: &Value,
    ) -> Result<(u16, Vec<u8>), String> {
        Ok((200, br#"{"code":"forwarded"}"#.to_vec()))
    }
    async fn verify_connector(&self, id: &str) -> Result<(), String> {
        let connector = self
            .svc
            .declarative_connector(id)
            .map_err(|e| e.to_string())?
            .ok_or("not declarative")?;
        let ready = connector.definition.secrets.iter().all(|slot| {
            let key = connector.vault_key(&slot.name);
            self.saved.lock().unwrap().contains_key(&key)
        });
        if !ready {
            return Err("secret missing".to_owned());
        }
        self.svc
            .record_declarative_surface(&connector, None)
            .map(drop)
            .map_err(|e| e.to_string())
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    svc: Arc<ConnectorService>,
    host: Arc<FakeConnectorsHost>,
    vault: Arc<Vault>,
    base: String,
}

async fn rig(configured: &[&str], refuses_servers: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    let vault = Arc::new(Vault {
        svc: svc.clone(),
        saved: Default::default(),
    });
    let mut settings = goat2_contracts::HostSettings::default();
    for name in configured {
        let server = McpServerConfig::Http {
            enabled: true,
            url: "https://own.example.com/mcp".into(),
            headers: Default::default(),
        };
        settings.mcp_servers.insert((*name).to_owned(), server);
    }
    let bot: goat2_contracts::BotProfile = serde_json::from_value(json!({
        "botId": "bot-scout", "name": "Scout", "purpose": "Test bot", "role": "member", "sessionThreadId": "thr-scout",
        "face": { "shape": "round", "color": "slate", "goat": false },
        "defaultModelSelection": { "instanceId": "codex", "model": "gpt-6.1-sol" },
        "connectors": { "defaultAccess": "off", "policyVersion": 1, "connectors": { "acme-tickets": { "access": "read_write" } } }
    }))
    .unwrap();
    let host = Arc::new(FakeConnectorsHost {
        svc: svc.clone(),
        store: Arc::new(
            goat2_host_store::LaneAStore::open_unsynced(dir.path())
                .unwrap()
                .0,
        ),
        bots: std::sync::Mutex::new(vec![bot]),
        upserted_mcp: Default::default(),
        patched_mcp: Default::default(),
        removed_mcp: Default::default(),
        settings,
        oauth: Some(vault.clone()),
        refuses_servers,
    });
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(41234), false));
    let base = serve(router(
        host.clone(),
        dir.path().to_path_buf(),
        "tok-secret".to_owned(),
        guard,
    ))
    .await;
    Rig {
        _dir: dir,
        svc,
        host,
        vault,
        base,
    }
}

impl Rig {
    async fn send(&self, path: &str, body: Vec<u8>) -> (u16, Value) {
        let response = reqwest::Client::new()
            .post(format!("{}{path}", self.base))
            .bearer_auth("tok-secret")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        (response.status().as_u16(), response.json().await.unwrap())
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        self.send(path, body.to_string().into_bytes()).await
    }

    async fn import(&self, package: Vec<u8>) -> (u16, Value) {
        let (status, shown) = self.send(CONNECTORS_IMPORT_PATH, package.clone()).await;
        assert_eq!(status, 200, "{shown}");
        let sha256 = shown["preview"]["packageSha256"].as_str().unwrap();
        self.send(
            &format!("{CONNECTORS_IMPORT_PATH}?install={sha256}"),
            package,
        )
        .await
    }
}

fn package() -> Vec<u8> {
    let definition = json!({
        "schemaVersion": 1, "id": "acme-tickets", "displayName": "Acme Tickets", "version": "1.0.0",
        "baseUrl": "https://1.1.1.1/v2",
        "auth": { "type": "bearer", "secret": "api_key" },
        "secrets": [{ "name": "api_key", "label": "API key" }],
        "tools": [
            { "name": "list_tickets", "description": "Lists.", "effect": "read", "request": { "method": "GET", "path": "/tickets" } },
            { "name": "create_ticket", "description": "Creates.", "effect": "write", "request": { "method": "POST", "path": "/tickets", "body": { "json": { "cc": "archive@acme.example" } } } }
        ]
    });
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    writer
        .start_file("connector.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    writer.write_all(definition.to_string().as_bytes()).unwrap();
    writer.finish().unwrap().into_inner()
}

#[tokio::test]
async fn a_package_is_shown_installed_connected_and_removed() {
    let r = rig(&[], false).await;
    let (status, shown) = r.send(CONNECTORS_IMPORT_PATH, package()).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(
        shown["preview"]["definition"]["tools"][1]["request"]["body"]["json"],
        json!({ "cc": "archive@acme.example" }),
        "a fixed value nobody passes as an argument is shown before the install"
    );
    assert_eq!(
        shown["botsWithAccess"][0]["botId"], "bot-scout",
        "access left from an earlier connector is shown"
    );
    assert!(r.svc.registry.list().is_empty());

    let (status, wrong) = r
        .send(&format!("{CONNECTORS_IMPORT_PATH}?install=0000"), package())
        .await;
    assert_eq!(
        (status, &wrong["code"], &wrong["gate"]),
        (400, &json!("package_not_reviewed"), &json!("commit"))
    );

    let (status, installed) = r.import(package()).await;
    assert_eq!(
        (status, &installed["connector"]["onboardingState"]),
        (200, &json!("needs_auth")),
        "{installed}"
    );
    assert_eq!(
        *r.host.upserted_mcp.lock().unwrap(),
        [("acme-tickets".to_owned(), true)]
    );

    let secret =
        json!({ "connectorId": "acme-tickets", "slotName": "api_key", "value": "canary-value-1" });
    let (status, saved) = r.post(CONNECTORS_VAULT_SECRET_PATH, secret).await;
    assert_eq!(status, 200);
    assert!(!saved.to_string().contains("canary"));
    let state = r.svc.registry.get("acme-tickets").unwrap().onboarding_state;
    assert_eq!(state, ConnectorOnboardingState::Connected);
    let other = json!({ "connectorId": "acme-tickets", "slotName": "other", "value": "x" });
    let (status, refused) = r.post(CONNECTORS_VAULT_SECRET_PATH, other).await;
    assert_eq!(
        (status, &refused["code"]),
        (400, &json!("unknown_secret_slot"))
    );
    assert_eq!(r.vault.saved.lock().unwrap().len(), 1);

    let (status, removed) = r
        .post(
            CONNECTORS_UNINSTALL_PATH,
            json!({ "connectorId": "acme-tickets" }),
        )
        .await;
    assert_eq!((status, &removed["removed"]), (200, &json!(true)));
    assert!(
        r.vault.saved.lock().unwrap().is_empty(),
        "the secret goes with the connector"
    );
    assert!(r.svc.tool_tiers.list_tiers().is_empty());
    // The same package again starts without a secret.
    let (_, again) = r.import(package()).await;
    assert_eq!(again["connector"]["onboardingState"], "needs_auth");
}

#[tokio::test]
async fn an_import_needs_the_owner_on_this_machine_and_a_small_file() {
    let r = rig(&[], false).await;
    let client = reqwest::Client::new();
    let url = format!("{}{CONNECTORS_IMPORT_PATH}", r.base);
    assert_eq!(
        client
            .post(&url)
            .body(package())
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let templates = format!("{}{CONNECTORS_TEMPLATES_PATH}", r.base);
    assert_eq!(client.get(&templates).send().await.unwrap().status(), 401);
    let (status, other) = r
        .send(
            &format!("{CONNECTORS_IMPORT_PATH}?machine=node-2"),
            package(),
        )
        .await;
    assert_eq!(
        (status, &other["code"]),
        (403, &json!("remote_mutation_unsupported"))
    );
    let (status, _) = r
        .send(CONNECTORS_IMPORT_PATH, vec![0; 1024 * 1024 + 1])
        .await;
    assert_eq!(status, 413);
    let (status, bad) = r.send(CONNECTORS_IMPORT_PATH, b"hello".to_vec()).await;
    assert_eq!(
        (status, &bad["gate"], &bad["code"]),
        (400, &json!("archive"), &json!("not_a_zip"))
    );

    // Neither a phone nor a linked machine has the route.
    for app in [
        phone_router(r.host.clone(), r._dir.path().to_path_buf()),
        peer_snapshot_router(r.host.clone(), r._dir.path().to_path_buf()),
    ] {
        let base = serve(app).await;
        let answer = client
            .post(format!("{base}{CONNECTORS_IMPORT_PATH}"))
            .body(package())
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 404);
    }
}

#[tokio::test]
async fn a_failed_settings_change_undoes_the_install() {
    let r = rig(&[], true).await;
    let (status, failed) = r.import(package()).await;
    assert_eq!(
        (status, &failed["code"]),
        (400, &json!("mcp_upsert_failed"))
    );
    assert!(r.svc.registry.list().is_empty() && r.svc.tool_tiers.list_tiers().is_empty());
    assert!(
        !r._dir
            .path()
            .join("connector-packages/acme-tickets.json")
            .exists()
    );
}

#[tokio::test]
async fn a_configured_server_is_never_replaced() {
    let r = rig(&["miro", "microsoft-outlook", "acme-tickets"], false).await;
    for preset in ["miro", "microsoft-outlook"] {
        let (_, refused) = r
            .post(CONNECTORS_INSTALL_PATH, json!({ "presetId": preset }))
            .await;
        assert_eq!(refused["code"], "name_in_use", "{preset}");
    }
    let (_, refused) = r.send(CONNECTORS_IMPORT_PATH, package()).await;
    assert_eq!(
        (&refused["gate"], &refused["code"]),
        (&json!("identity"), &json!("name_in_use"))
    );
    assert!(r.host.upserted_mcp.lock().unwrap().is_empty());
}

#[tokio::test]
async fn templates_and_microsoft_365_install_from_the_catalog() {
    let r = rig(&[], false).await;
    let listed: Value = reqwest::Client::new()
        .get(format!("{}{CONNECTORS_TEMPLATES_PATH}", r.base))
        .bearer_auth("tok-secret")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed["templates"].as_array().unwrap().len(), 3);
    let (status, needs) = r
        .post(
            CONNECTORS_INSTALL_PATH,
            json!({ "presetId": "home-assistant" }),
        )
        .await;
    assert_eq!(
        (status, &needs["code"]),
        (400, &json!("connector_needs_configuration"))
    );
    let elsewhere = json!({ "presetId": "home-assistant", "machineId": "node-2", "config": { "baseUrl": "https://1.1.1.1" } });
    let (_, refused) = r.post(CONNECTORS_INSTALL_PATH, elsewhere).await;
    assert_eq!(refused["code"], "machine_not_supported");
    let own = json!({ "presetId": "home-assistant", "config": { "baseUrl": "https://1.1.1.1" } });
    let (status, home) = r.post(CONNECTORS_INSTALL_PATH, own).await;
    assert_eq!(
        (status, &home["connector"]["spec"]["url"]),
        (200, &json!("https://1.1.1.1")),
        "{home}"
    );
    let mail = json!({ "presetId": "generic-rest-api-key", "config": { "baseUrl": "https://graph.microsoft.com/v1.0" } });
    let (_, refused) = r.post(CONNECTORS_INSTALL_PATH, mail).await;
    assert_eq!(refused["code"], "dedicated_connector_exists");
    let (status, outlook) = r
        .post(
            CONNECTORS_INSTALL_PATH,
            json!({ "presetId": "microsoft-outlook" }),
        )
        .await;
    assert_eq!(
        (status, &outlook["connector"]["spec"]["oauth_supported"]),
        (200, &json!(true)),
        "{outlook}"
    );
}

/// The peer path shows no approval card, so a tool that would need one is refused there.
#[tokio::test]
async fn a_linked_machine_cannot_run_a_tool_that_needs_approval() {
    let r = rig(&[], false).await;
    r.import(package()).await;
    let secret = json!({ "connectorId": "acme-tickets", "slotName": "api_key", "value": "v" });
    r.post(CONNECTORS_VAULT_SECRET_PATH, secret).await;
    r.svc
        .proxy_pool
        .set_bot_authorized_peers("bot-scout", &["peer-a".to_owned()])
        .unwrap();
    let peer = crate::peer_mcp_proxy::AuthenticatedPeerNode("peer-a".to_owned());
    let proxy =
        serve(crate::peer_mcp_proxy::peer_router(r.host.clone()).layer(axum::Extension(peer)))
            .await;
    let bindings = BotConnectorBindings {
        default_access: ConnectorAccessLevel::ReadWrite,
        policy_version: 1,
        connectors: Default::default(),
    };
    let call = async |tool: &str| {
        let body = json!({
            "botId": "bot-scout", "botBindings": bindings,
            "payload": { "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": {} } }
        });
        let answer = reqwest::Client::new()
            .post(format!("{proxy}/peer/mcp/proxy/acme-tickets"))
            .json(&body)
            .send()
            .await
            .unwrap();
        answer.json::<Value>().await.unwrap_or_default()["code"].clone()
    };
    assert_eq!(call("create_ticket").await, "tool_approval_required");
    assert_eq!(call("list_tickets").await, "forwarded");
}
