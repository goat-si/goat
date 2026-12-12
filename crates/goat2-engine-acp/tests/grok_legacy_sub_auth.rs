//! Legacy Grok subscription sign-in (Slot B) uses the xAI account itself, never the installed
//! CLI's `grok login` (which signs in to a different account system for unified builds).
//! No network: the CLI is a local script that records whether it ran.

#![cfg(unix)]

#[path = "support/script.rs"]
mod test_script;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ProviderAuthPhase, ProviderAuthState, ProviderInstanceId};
use goat2_engine_acp::AcpEngineFactory;
use goat2_engine_acp::agents::grok::Grok;
use goat2_engine_acp::agents::grok_auth::{GROK_API_KEY_ENV, GrokAuth};
use goat2_engine_acp::agents::grok_sign_in::LEGACY_SUB_OAUTH_METHOD_ID;
use goat2_engine_api::{EngineFactory, LaunchSpec, ProviderTarget};
use tokio::sync::mpsc;

const TEST_BRIDGE: &str = "/goat2-test/bin/goat2-acp-mcp-bridge";

/// The first state that carries a sign-in link, or a terminal one.
async fn first_link_or_end(rx: &mut mpsc::UnboundedReceiver<ProviderAuthState>) -> ProviderAuthState {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(state) = rx.recv().await {
            if state.authorization_url.is_some()
                || matches!(
                    state.phase,
                    ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed | ProviderAuthPhase::Cancelled
                )
            {
                return state;
            }
        }
        panic!("auth stream closed before a link or an end");
    })
    .await
    .expect("timed out waiting for the sign-in link")
}

#[tokio::test]
async fn the_legacy_subscription_slot_never_runs_grok_login_and_links_to_the_xai_device_page() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let ran = dir.path().join("grok-login-ran");
    test_script::write_script(
        &bin.join("grok"),
        &format!(
            "#!/bin/sh\ntouch '{}'\necho 'Open https://login.example.invalid/api/auth/login?surface=grok-build to sign in'\nsleep 30\n",
            ran.display()
        ),
    );
    let auth = Arc::new(GrokAuth::new(dir.path().join("providers/grok")));
    let flavor = Grok {
        auth: Some(Arc::clone(&auth)),
        ..Grok::default()
    };
    let factory = AcpEngineFactory::new(Arc::new(flavor)).with_mcp_bridge(
        goat2_engine_acp::McpBridgeCommand::new(TEST_BRIDGE, Vec::<String>::new()),
    );
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("grok"),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: BTreeMap::from([
                (GROK_API_KEY_ENV.to_owned(), String::new()),
                ("PATH".to_owned(), format!("{}:/usr/bin:/bin", bin.display())),
            ]),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let (tx, mut rx) = mpsc::unbounded_channel();
    factory
        .auth_start(&target, Some(LEGACY_SUB_OAUTH_METHOD_ID.into()), tx)
        .await
        .unwrap();
    let state = first_link_or_end(&mut rx).await;
    assert!(!ran.exists(), "the legacy subscription slot ran `grok login`");
    let url = state.authorization_url.expect("a sign-in link");
    let host = url::Url::parse(&url).unwrap().host_str().unwrap().to_owned();
    assert_eq!(host, "accounts.x.ai", "{url}");
}
