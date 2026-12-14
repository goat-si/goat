//! #5560 wiring: a started host signs out the stored MCP OAuth record of a server its settings no longer list (here
//! removed while the host was down), through the reconcile [Host::start] runs at start and after each settings change.

use std::time::Duration;

use goat2_contracts::McpOAuthClientKind;
use goat2_host_secrets::mcp_oauth_store::{McpOAuthRecord, McpOAuthTokenStore, TokenEndpointAuth};

use super::*;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

fn record(server: &str) -> McpOAuthRecord {
    McpOAuthRecord {
        server: server.into(),
        account_id: None,
        account_label: None,
        server_url: "https://mcp.example.invalid/mcp".into(),
        resource: "https://mcp.example.invalid/mcp".into(),
        issuer: "https://auth.example.invalid".into(),
        authorization_endpoint: "https://auth.example.invalid/authorize".into(),
        token_endpoint: "https://auth.example.invalid/token".into(),
        // No RFC 7009 endpoint: nothing to call, only the local record to delete.
        revocation_endpoint: None,
        client_id: "client-1".into(),
        client_secret: None,
        token_endpoint_auth: TokenEndpointAuth::None,
        client_kind: McpOAuthClientKind::Dynamic,
        redirect_uri: "http://127.0.0.1:4000/api/mcp/oauth/callback".into(),
        scopes: vec![],
        access_token: "access".into(),
        refresh_token: Some("refresh".into()),
        expires_at_ms: None,
        updated_at_ms: 1,
        needs_sign_in: false,
        spent_refresh: false,
        last_error: None,
        allow_private_endpoints: false,
        allow_loopback_endpoints: false,
    }
}

#[tokio::test]
async fn a_started_host_signs_out_the_record_of_a_removed_mcp_server() {
    let dir = tempfile::tempdir().unwrap();
    McpOAuthTokenStore::open(dir.path())
        .unwrap()
        .save(&record("gone"))
        .unwrap();
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let host = Host::open(
        opts,
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let mut changes = host.mcp_oauth().expect("the broker opened").watch_changes();
    changes.borrow_and_update();
    host.start(&[]).await.unwrap();

    let tokens = McpOAuthTokenStore::open(dir.path()).unwrap();
    while tokens.load("gone").unwrap().is_some() {
        tokio::time::timeout(Duration::from_secs(10), changes.changed())
            .await
            .expect(
                "the started host kept the OAuth record of a server its settings no longer list",
            )
            .unwrap();
    }
}
