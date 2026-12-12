//! Legacy Grok subscription sign-in (Slot B) uses the xAI account itself, never the installed
//! CLI's `grok login` (which signs in to a different account system for unified builds); the
//! unified slot (Slot A) keeps `grok login`. No network: a local server answers the xAI
//! endpoints and the CLI is a local script that records whether it ran.

#![cfg(unix)]

#[path = "support/script.rs"]
mod test_script;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ProviderAuthPhase, ProviderAuthState, ProviderInstanceId};
use goat2_engine_acp::AcpEngineFactory;
use goat2_engine_acp::agents::grok::Grok;
use goat2_engine_acp::agents::grok_auth::{GROK_API_KEY_ENV, GrokAuth};
use goat2_engine_acp::agents::grok_sign_in::{LEGACY_SUB_OAUTH_METHOD_ID, UNIFIED_OAUTH_METHOD_ID};
use goat2_engine_acp::agents::grok_slots::GrokAuthSlot;
use goat2_engine_acp::agents::grok_xai_oauth::{XaiOAuthEndpoint, xai_auth_key};
use goat2_engine_api::{EngineFactory, LaunchSpec, ProviderTarget};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

const TEST_BRIDGE: &str = "/goat2-test/bin/goat2-acp-mcp-bridge";
const PAGE: &str = "https://accounts.x.ai/oauth2/device?user_code=WXYZ-1234";

/// A local xAI: discovery, a device code and an immediate token grant.
async fn xai_server() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let served = base.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = socket.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&raw);
                if let Some(pos) = text.find("\r\n\r\n") {
                    let length = text[..pos]
                        .to_ascii_lowercase()
                        .lines()
                        .find_map(|l| {
                            l.strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if raw.len() >= pos + 4 + length {
                        break;
                    }
                }
            }
            let text = String::from_utf8_lossy(&raw);
            let path = text.split_whitespace().nth(1).unwrap_or("").to_owned();
            let enc = |v: serde_json::Value| {
                use base64::Engine as _;
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
            };
            let body = match path.as_str() {
                "/.well-known/openid-configuration" => serde_json::json!({
                    "device_authorization_endpoint": format!("{served}/device"),
                    "token_endpoint": format!("{served}/token"),
                }),
                "/device" => serde_json::json!({
                    "device_code": "device-secret", "user_code": "WXYZ-1234",
                    "verification_uri_complete": PAGE, "expires_in": 60, "interval": 1,
                }),
                _ => serde_json::json!({
                    "access_token": format!("{}.{}.sig", enc(serde_json::json!({})), enc(serde_json::json!({"sub": "user-7"}))),
                    "id_token": format!("{}.{}.sig", enc(serde_json::json!({})), enc(serde_json::json!({"sub": "user-7", "email": "Legacy@Example.com"}))),
                    "refresh_token": "refresh-secret", "expires_in": 3600,
                }),
            }
            .to_string();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });
    format!("{base}/.well-known/openid-configuration")
}

struct Fixture {
    _dir: tempfile::TempDir,
    ran: std::path::PathBuf,
    auth: Arc<GrokAuth>,
    factory: AcpEngineFactory,
    target: ProviderTarget,
}

/// A fake `grok` that records it ran, prints a non-xAI sign-in link and saves credentials into the
/// slot it was given (`GROK_HOME`).
async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let ran = dir.path().join("grok-login-ran");
    test_script::write_script(
        &bin.join("grok"),
        &format!(
            "#!/bin/sh\ntouch '{}'\necho 'Open https://login.example.invalid/api/auth/login?surface=grok-build to sign in'\nprintf '{{\"t\":{{\"key\":\"k\"}}}}' > \"$GROK_HOME/auth.json\"\nexit 0\n",
            ran.display()
        ),
    );
    let auth = Arc::new(
        GrokAuth::new(dir.path().join("providers/grok"))
            .with_xai_oauth_endpoint(XaiOAuthEndpoint::loopback_for_tests(xai_server().await)),
    );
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
                (
                    "PATH".to_owned(),
                    format!("{}:/usr/bin:/bin", bin.display()),
                ),
            ]),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    Fixture {
        _dir: dir,
        ran,
        auth,
        factory,
        target,
    }
}

/// Every state up to the terminal one.
async fn run(f: &Fixture, method: &str) -> Vec<ProviderAuthState> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    f.factory
        .auth_start(&f.target, Some(method.into()), tx)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut states = Vec::new();
        while let Some(state) = rx.recv().await {
            let end = matches!(
                state.phase,
                ProviderAuthPhase::Succeeded
                    | ProviderAuthPhase::Failed
                    | ProviderAuthPhase::Cancelled
            );
            states.push(state);
            if end {
                return states;
            }
        }
        panic!("auth stream closed without an end: {states:?}");
    })
    .await
    .expect("sign-in did not end")
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn the_legacy_subscription_slot_never_runs_grok_login_and_links_to_the_xai_device_page() {
    let f = fixture().await;
    let states = run(&f, LEGACY_SUB_OAUTH_METHOD_ID).await;
    assert!(
        !f.ran.exists(),
        "the legacy subscription slot ran `grok login`"
    );
    let linked = states
        .iter()
        .find(|s| s.authorization_url.is_some())
        .expect("a sign-in link");
    assert_eq!(linked.authorization_url.as_deref(), Some(PAGE));
    assert!(
        linked
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("WXYZ-1234")
    );
    let end = states.last().unwrap();
    assert_eq!(end.phase, ProviderAuthPhase::Succeeded, "{end:?}");
    assert!(
        !format!("{states:?}").contains("secret"),
        "a token or device code reached the auth state"
    );

    let path = f.auth.slot_auth_path(GrokAuthSlot::LegacySub, "grok");
    assert_eq!(mode(&path), 0o600);
    let file: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let entry = &file[xai_auth_key()];
    assert_eq!(entry["auth_mode"], "oidc");
    assert_eq!(entry["email"], "legacy@example.com");
    assert_eq!(entry["user_id"], "user-7");
    let legacy = f.auth.slot_status(GrokAuthSlot::LegacySub, "grok");
    assert!(legacy.signed_in && legacy.xai_signed_in);
    assert_eq!(legacy.account_email.as_deref(), Some("legacy@example.com"));
    let unified = f.auth.slot_status(GrokAuthSlot::Unified, "grok");
    assert!(
        !unified.signed_in && !unified.has_auth_file,
        "Slot A was touched"
    );
}

#[tokio::test]
async fn the_unified_slot_still_signs_in_with_grok_login() {
    let f = fixture().await;
    let states = run(&f, UNIFIED_OAUTH_METHOD_ID).await;
    assert!(f.ran.exists(), "the unified slot did not run `grok login`");
    assert!(states.iter().any(|s| {
        s.authorization_url
            .as_deref()
            .is_some_and(|u| u.starts_with("https://login.example.invalid/"))
    }));
    assert_eq!(states.last().unwrap().phase, ProviderAuthPhase::Succeeded);
    assert!(
        f.auth
            .slot_status(GrokAuthSlot::Unified, "grok")
            .has_auth_file
    );
    let legacy = f.auth.slot_status(GrokAuthSlot::LegacySub, "grok");
    assert!(
        !legacy.signed_in && !legacy.has_auth_file,
        "Slot B was touched"
    );
}
