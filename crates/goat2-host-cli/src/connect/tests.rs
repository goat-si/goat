use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    AccountAuthStatus, AccountProvider, AccountState, ConnectActionResult, ConnectInvite,
    ConnectInviteStatus, ConnectJoinResult, ConnectLoginStart, ConnectRelayMode,
    ConnectRevokeResult, ConnectStatus, EntitlementSnapshot, EntitlementTier,
};
use serde_json::{Value, json};

use super::account::account_state_path;
use super::login::resolve_login_url;
use super::mesh::phone_revoke_frame;
use super::status::parse_relay_mode;
use super::*;

/// A fake host for `dir`: host.json written, and one thread answering one /health request with
/// `health`. It is blocked in accept() before this returns (AGENTS.md: a fake proves it is up
/// before the deadline under test runs; the host's /health deadline is 2 s).
struct FakeHost {
    handle: std::thread::JoinHandle<()>,
    port: u16,
}

impl FakeHost {
    /// Releases an accept() that no request reached (a report that refused before asking),
    /// then waits for the thread.
    fn finish(self) {
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        self.handle.join().unwrap();
    }
}

fn fake_host(
    dir: &std::path::Path,
    instance: &str,
    record_dir: &str,
    health: impl FnOnce(u16) -> String + Send + 'static,
) -> FakeHost {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let record = crate::server::HostJson {
        pid: 123,
        port,
        instance: instance.into(),
        version: "test-version".into(),
        token: Some("secret-test-token".into()),
        data_dir: record_dir.into(),
        ..Default::default()
    };
    std::fs::write(dir.join("host.json"), serde_json::to_vec(&record).unwrap()).unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        ready_tx.send(()).unwrap();
        let Ok((mut conn, _)) = listener.accept() else {
            return;
        };
        let mut request = [0; 1024];
        // The release connection from finish() sends nothing: no answer for it.
        if !matches!(conn.read(&mut request), Ok(n) if n > 0) {
            return;
        }
        let body = health(port);
        let _ = write!(
            conn,
            "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
    });
    ready_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("fake host thread started");
    FakeHost { handle, port }
}

fn dir_str(dir: &std::path::Path) -> String {
    std::fs::canonicalize(dir).unwrap().display().to_string()
}

#[test]
fn connect_missing_host_has_start_hint() {
    let dir = tempfile::tempdir().unwrap();
    let (output, running) = super::report(dir.path(), false);
    assert!(!running);
    assert!(output.contains("goat2-host serve"));
    assert!(output.contains("goat2-host service install"));
}

#[test]
fn connect_live_host_has_url_but_no_token() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir_str(dir.path());
    let d2 = d.clone();
    let server = fake_host(dir.path(), "test-instance", &d, move |_| {
        serde_json::json!({"pid":123,"instance":"test-instance","dataDir":d2}).to_string()
    });
    let (output, running) = super::report(dir.path(), true);
    server.finish();
    assert!(running, "{output}");
    assert!(output.contains("ws://127.0.0.1:"));
    assert!(!output.contains("secret-test-token"));
    let (text, _) = super::report(dir.path(), false);
    assert!(!text.contains("secret-test-token"));
}

#[test]
fn connect_refuses_health_without_or_with_another_data_dir() {
    for health_dir in [None, Some("/somewhere/else")] {
        let dir = tempfile::tempdir().unwrap();
        let d = dir_str(dir.path());
        let server = fake_host(dir.path(), "test-instance", &d, move |_| match health_dir {
            None => r#"{"pid":123,"instance":"test-instance"}"#.to_string(),
            Some(other) => {
                serde_json::json!({"pid":123,"instance":"test-instance","dataDir":other})
                    .to_string()
            }
        });
        let (output, running) = super::report(dir.path(), true);
        server.finish();
        assert!(!running, "{output}");
        assert!(!output.contains("ws://"), "{output}");
    }
}

#[test]
fn connect_refuses_a_record_for_another_data_dir() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let o = dir_str(other.path());
    let o2 = o.clone();
    let server = fake_host(dir.path(), "test-instance", &o, move |_| {
        serde_json::json!({"pid":123,"instance":"test-instance","dataDir":o2}).to_string()
    });
    let (output, running) = super::report(dir.path(), true);
    server.finish();
    assert!(!running, "{output}");
    assert!(output.contains("another data dir"), "{output}");
}

#[test]
fn connect_refuses_an_empty_legacy_instance() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir_str(dir.path());
    let d2 = d.clone();
    let server = fake_host(dir.path(), "", &d, move |_| {
        serde_json::json!({"pid":123,"instance":"","dataDir":d2}).to_string()
    });
    let (output, running) = super::report(dir.path(), true);
    server.finish();
    assert!(!running, "{output}");
    assert!(output.contains("older goat2-host"), "{output}");
}

type PenHandler = Box<dyn Fn(&Value) -> Result<Value, PenControlError> + Send + Sync>;

/// Mock Pen control transport for deterministic connect unit tests.
struct MockPen {
    seen: Arc<Mutex<Vec<Value>>>,
    handler: PenHandler,
}

impl MockPen {
    fn new(
        handler: impl Fn(&Value) -> Result<Value, PenControlError> + Send + Sync + 'static,
    ) -> (Self, Arc<Mutex<Vec<Value>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                seen: seen.clone(),
                handler: Box::new(handler),
            },
            seen,
        )
    }
}

#[async_trait]
impl PenControlTransport for MockPen {
    async fn call(&self, request: Value) -> Result<Value, PenControlError> {
        self.seen.lock().unwrap().push(request.clone());
        (self.handler)(&request)
    }
}

#[tokio::test]
async fn status_combines_verified_host_pen_mesh_phones_and_account_without_token() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir_str(dir.path());
    let d2 = d.clone();
    std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
    std::fs::write(
        dir.path().join("mesh/phones.json"),
        serde_json::to_vec(&json!({
            "phones": [
                {"id": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "name": "iPhone"}
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let server = fake_host(dir.path(), "inst-status", &d, move |_| {
        json!({"pid": 123, "instance": "inst-status", "dataDir": d2}).to_string()
    });

    let (pen, seen) = MockPen::new(|req| match req["op"].as_str() {
        Some("ls") => Ok(json!({
            "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
            "relay": "https://relay.example.com",
            "uplink": "up",
            "members": [
                {"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "self": true},
                {"nodeId": "bbbbbbbbbbbbbbbbbbbbbbbbbb", "self": false},
                {"nodeId": "cccccccccccccccccccccccccc", "self": false}
            ],
            "account": {
                "sub": "google-sub-42",
                "loginUrl": "https://accounts.example.com"
            }
        })),
        Some("account.status") => Ok(json!({
            "bound": true,
            "accountId": "acct-42",
            "sub": "google-sub-42",
            "email": "owner@example.com",
            "provider": "google",
            "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
            "loginUrl": "https://accounts.example.com",
            "deleting": false,
            "account_identities": [
                {
                    "provider": "google",
                    "providerSub": "google-sub-42",
                    "email": "owner@example.com",
                    "verified": true
                }
            ]
        })),
        other => panic!("unexpected op {other:?}"),
    });

    let outcome = execute_with_transport(dir.path(), &ConnectCommand::Status, &pen).await;
    server.finish();

    let CliOutcome::Applied(val) = outcome else {
        panic!("expected Applied, got {outcome:?}");
    };
    assert!(!val.to_string().contains("secret-test-token"));
    let status: ConnectStatus = serde_json::from_value(val).unwrap();
    assert!(status.host_running);
    assert_eq!(status.pid, Some(123));
    assert_eq!(
        status.pen_node_id.as_deref(),
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
    assert_eq!(
        status.mesh_id.as_deref(),
        Some("mmmmmmmmmmmmmmmmmmmmmmmmmm")
    );
    assert_eq!(status.linked_machines, 2);
    assert_eq!(status.paired_devices, 1);
    assert_eq!(status.relay_mode, ConnectRelayMode::DirectAndRelay);
    assert_eq!(status.account.status, AccountAuthStatus::SignedIn);
    assert!(!status.account.anonymous_mode);
    assert_eq!(status.account.account_id.as_deref(), Some("acct-42"));
    let profile = status.account.profile.as_ref().unwrap();
    assert_eq!(profile.email.as_deref(), Some("owner@example.com"));
    assert_eq!(profile.identities.len(), 1);
    assert_eq!(profile.identities[0].provider, AccountProvider::Google);
    assert!(profile.identities[0].verified);
    let ops: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|r| r["op"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(ops, vec!["ls", "account.status"]);
}

#[tokio::test]
async fn status_merges_account_status_without_inventing_google_or_verified() {
    let dir = tempfile::tempdir().unwrap();

    // 1. Legacy ls account without provider/identities + unsupported account.status must not fabricate Google/verified.
    let (legacy_pen, _) = MockPen::new(|req| match req["op"].as_str() {
        Some("ls") => Ok(json!({
            "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
            "relay": "https://relay.example.com",
            "uplink": "up",
            "members": [{"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "self": true}],
            "account": {
                "sub": "legacy-sub-1",
                "loginUrl": "https://login.example.com"
            }
        })),
        Some("account.status") => Err(PenControlError::UnsupportedOp("unknown op".into())),
        other => panic!("unexpected op {other:?}"),
    });
    let CliOutcome::Applied(val) =
        execute_with_transport(dir.path(), &ConnectCommand::Status, &legacy_pen).await
    else {
        panic!("expected Applied");
    };
    let status: ConnectStatus = serde_json::from_value(val).unwrap();
    assert_eq!(status.account.account_id.as_deref(), Some("legacy-sub-1"));
    assert!(
        status.account.profile.unwrap().identities.is_empty(),
        "must not invent Google/verified identity when Pen omitted provider and identities"
    );

    // 2. Live account.status overrides canonical accountId, preserves verified=false, deleting, and relayMode.
    let (live_pen, _) = MockPen::new(|req| match req["op"].as_str() {
        Some("ls") => Ok(json!({
            "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
            "relay": "https://relay.example.com",
            "uplink": "up",
            "members": [{"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "self": true}],
            "account": {
                "sub": "raw-oauth-sub"
            }
        })),
        Some("account.status") => Ok(json!({
            "bound": true,
            "accountId": "acct-canonical-7",
            "sub": "raw-oauth-sub",
            "provider": "github",
            "email": "dev@example.com",
            "loginUrl": "https://login.example.com",
            "deleting": true,
            "relayMode": "directOnly",
            "account_identities": [
                {
                    "provider": "github",
                    "providerSub": "gh-777",
                    "email": "dev@example.com",
                    "verified": false,
                    "linkedAt": 1764000000000_i64
                }
            ]
        })),
        other => panic!("unexpected op {other:?}"),
    });
    let CliOutcome::Applied(val) =
        execute_with_transport(dir.path(), &ConnectCommand::Status, &live_pen).await
    else {
        panic!("expected Applied");
    };
    let status: ConnectStatus = serde_json::from_value(val).unwrap();
    assert_eq!(
        status.account.account_id.as_deref(),
        Some("acct-canonical-7")
    );
    assert_eq!(status.account.status, AccountAuthStatus::Deleting);
    assert_eq!(status.relay_mode, ConnectRelayMode::DirectOnly);
    let profile = status.account.profile.unwrap();
    assert_eq!(profile.email.as_deref(), Some("dev@example.com"));
    assert_eq!(profile.identities.len(), 1);
    assert_eq!(profile.identities[0].provider, AccountProvider::Github);
    assert_eq!(profile.identities[0].provider_sub, "gh-777");
    assert!(!profile.identities[0].verified);
}

#[tokio::test]
async fn status_reports_offline_and_anonymous_when_host_and_pen_are_down() {
    let dir = tempfile::tempdir().unwrap();
    let (pen, _) = MockPen::new(|_| Err(PenControlError::NotRunning("no pen".into())));
    let outcome = execute_with_transport(dir.path(), &ConnectCommand::Status, &pen).await;
    let CliOutcome::Applied(val) = outcome else {
        panic!("expected Applied, got {outcome:?}");
    };
    let status: ConnectStatus = serde_json::from_value(val).unwrap();
    assert!(!status.host_running);
    assert_eq!(status.relay_mode, ConnectRelayMode::Offline);
    assert_eq!(status.account.status, AccountAuthStatus::Anonymous);
    assert!(status.account.anonymous_mode);
}

#[tokio::test]
async fn invite_enforces_ttl_bounds_and_returns_valid_connect_invite() {
    let dir = tempfile::tempdir().unwrap();
    let (pen, seen) = MockPen::new(|req| {
        assert_eq!(req["op"], "invite");
        assert_eq!(req["ttlMs"], 900_000);
        Ok(json!({
            "id": "inv_123456",
            "token": "pen1:JOIN_SECRET_XYZ",
            "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
            "expiresAt": "2026-12-01T15:00:00Z"
        }))
    });

    let bad_low = execute_with_transport(
        dir.path(),
        &ConnectCommand::Invite {
            ttl_secs: 10,
            phone: false,
            wait: false,
        },
        &pen,
    )
    .await;
    assert!(matches!(bad_low, CliOutcome::Error { ref code, .. } if code == "invalid_arguments"));

    let bad_high = execute_with_transport(
        dir.path(),
        &ConnectCommand::Invite {
            ttl_secs: 99_999,
            phone: false,
            wait: false,
        },
        &pen,
    )
    .await;
    assert!(matches!(bad_high, CliOutcome::Error { ref code, .. } if code == "invalid_arguments"));
    assert!(seen.lock().unwrap().is_empty());

    let ok = execute_with_transport(
        dir.path(),
        &ConnectCommand::Invite {
            ttl_secs: 900,
            phone: false,
            wait: false,
        },
        &pen,
    )
    .await;
    let CliOutcome::Applied(val) = ok else {
        panic!("expected Applied, got {ok:?}");
    };
    let invite: ConnectInvite = serde_json::from_value(val).unwrap();
    assert_eq!(invite.invite_id, "inv_123456");
    assert_eq!(invite.code, "pen1:JOIN_SECRET_XYZ");
    assert_eq!(invite.status, ConnectInviteStatus::Active);
    assert!(invite.single_use);
}

#[tokio::test]
async fn join_extracts_uri_token_and_never_echoes_secret_on_error() {
    let dir = tempfile::tempdir().unwrap();
    let (pen, seen) = MockPen::new(|req| {
        assert_eq!(req["op"], "join");
        assert_eq!(req["token"], "tok_canary_123");
        // Pen 2 names are 1-32 of a-z 0-9 - _ . (pen/internal/ident ValidName): "Build Mac" joins as build-mac.
        assert_eq!(req["name"], "build-mac");
        Ok(json!({
            "self": "bbbbbbbbbbbbbbbbbbbbbbbbbb",
            "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
            "members": [
                {"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa"},
                {"nodeId": "bbbbbbbbbbbbbbbbbbbbbbbbbb"}
            ]
        }))
    });

    let ok = execute_with_transport(
        dir.path(),
        &ConnectCommand::Join {
            token: "goat2://connect/join?token=tok_canary_123".into(),
            name: Some("Build Mac".into()),
        },
        &pen,
    )
    .await;
    let CliOutcome::Applied(val) = ok else {
        panic!("expected Applied, got {ok:?}");
    };
    let joined: ConnectJoinResult = serde_json::from_value(val).unwrap();
    assert!(joined.joined);
    assert_eq!(joined.member_count, 2);
    assert_eq!(seen.lock().unwrap().len(), 1);

    // Error from Pen echoing the raw token must be scrubbed.
    let (err_pen, _) = MockPen::new(|req| {
        Err(PenControlError::Refused(format!(
            "invalid token {}",
            req["token"].as_str().unwrap_or_default()
        )))
    });
    let err = execute_with_transport(
        dir.path(),
        &ConnectCommand::Join {
            token: "SUPER_SECRET_JOIN_TOKEN_777".into(),
            name: None,
        },
        &err_pen,
    )
    .await;
    match err {
        CliOutcome::Error { code, message } => {
            assert_eq!(code, "pen_refused");
            assert!(
                !message.contains("SUPER_SECRET_JOIN_TOKEN_777"),
                "secret leaked: {message}"
            );
        }
        other => panic!("expected Error, got {other:?}"),
    }
}

#[tokio::test]
async fn login_supports_google_github_apple_and_validates_url() {
    let dir = tempfile::tempdir().unwrap();
    for provider in [AccountProvider::Google, AccountProvider::Github] {
        let device_code_secret = format!("devcode_secret_{}_9911", provider.as_str());
        let expected_dc = device_code_secret.clone();
        let (pen, seen) = MockPen::new(move |req| match req["op"].as_str() {
            Some("account.login") => {
                assert_eq!(req["provider"], provider.as_str());
                assert_eq!(req["wait"], false);
                Ok(json!({
                    "verificationUri": "https://accounts.example.com/device",
                    "userCode": "GOAT-9876",
                    "deviceCode": expected_dc,
                    "interval": 5,
                    "expiresIn": 600,
                    "expiresAt": "2026-12-01T16:00:00Z",
                    "account": {
                        "status": "signedOut"
                    }
                }))
            }
            Some("account.login.complete") => {
                assert_eq!(req["provider"], provider.as_str());
                assert_eq!(req["loginUrl"], "https://accounts.example.com");
                assert_eq!(req["deviceCode"], expected_dc);
                assert_eq!(req["userCode"], "GOAT-9876");
                assert_eq!(
                    req["verificationUri"],
                    "https://accounts.example.com/device"
                );
                assert_eq!(req["interval"], 5);
                assert_eq!(req["expiresIn"], 600);
                Ok(json!({
                    "account": {
                        "status": "signedIn",
                        "accountId": "acct-99",
                        "sub": format!("{}-sub", provider.as_str()),
                        "email": "dev@example.com",
                        "provider": provider.as_str(),
                        "loginUrl": "https://accounts.example.com"
                    }
                }))
            }
            other => panic!("unexpected op {other:?}"),
        });

        let outcome = execute_with_transport(
            dir.path(),
            &ConnectCommand::Login {
                provider,
                login_url: Some("https://accounts.example.com".into()),
                wait: true,
            },
            &pen,
        )
        .await;
        let CliOutcome::Applied(val) = outcome else {
            panic!("expected Applied for {provider}, got {outcome:?}");
        };
        assert!(
            !val.to_string().contains(&device_code_secret),
            "deviceCode must never appear in login response"
        );
        let start: ConnectLoginStart = serde_json::from_value(val).unwrap();
        assert_eq!(start.provider, provider);
        assert_eq!(
            start.verification_uri.as_deref(),
            Some("https://accounts.example.com/device")
        );
        assert_eq!(start.user_code.as_deref(), Some("GOAT-9876"));
        assert_eq!(start.expires_at.as_deref(), Some("2026-12-01T16:00:00Z"));
        assert_eq!(start.account.status, AccountAuthStatus::SignedIn);
        assert_eq!(start.account.account_id.as_deref(), Some("acct-99"));
        let ops: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|r| r["op"].as_str().map(str::to_owned))
            .collect();
        assert_eq!(ops, vec!["account.login", "account.login.complete"]);
    }

    // Apple Sign-In returns nativeRequired=true on step 1 and does not call account.login.complete.
    let (apple_pen, apple_seen) = MockPen::new(|req| {
        assert_eq!(req["op"], "account.login");
        assert_eq!(req["provider"], "apple");
        assert_eq!(req["wait"], false);
        Ok(json!({
            "nativeRequired": true,
            "account": { "status": "signedOut" }
        }))
    });
    let apple_outcome = execute_with_transport(
        dir.path(),
        &ConnectCommand::Login {
            provider: AccountProvider::Apple,
            login_url: Some("https://accounts.example.com".into()),
            wait: true,
        },
        &apple_pen,
    )
    .await;
    let CliOutcome::Applied(apple_val) = apple_outcome else {
        panic!("expected Applied for apple, got {apple_outcome:?}");
    };
    let apple_start: ConnectLoginStart = serde_json::from_value(apple_val).unwrap();
    assert_eq!(apple_start.provider, AccountProvider::Apple);
    assert_eq!(apple_seen.lock().unwrap().len(), 1);

    // Loopback HTTP is allowed; remote HTTP is rejected.
    assert!(validate_login_url("http://127.0.0.1:8787").is_ok());
    assert!(validate_login_url("http://localhost:3000").is_ok());
    assert!(validate_login_url("http://remote.example.com").is_err());
    assert!(validate_login_url("javascript:alert(1)").is_err());
    assert!(validate_login_url("https://user:pass@accounts.example.com").is_err());
}

#[tokio::test]
async fn login_without_url_fails_and_unsupported_op_does_not_synthesize_url() {
    let dir = tempfile::tempdir().unwrap();

    // Pure resolver: missing override & missing/blank env must fail with login_service_unavailable.
    for (ov, env_v) in [(None, None), (None, Some("   ")), (Some(""), None)] {
        match resolve_login_url(ov, env_v) {
            Err(CliOutcome::Error { code, message }) => {
                assert_eq!(code, "login_service_unavailable");
                assert!(
                    !message.contains("accounts.goat.sh"),
                    "must never reference unowned default domain: {message}"
                );
                // #5537: the refusal is about this command's configuration, not about the service: the Pen 2
                // login service runs, so the text names the flag and both variables that set the URL.
                assert!(
                    !message.contains("No Pen 2 login service"),
                    "a missing URL must not claim the login service does not exist: {message}"
                );
                for needle in ["--login-url", "GOAT2_PEN_LOGIN", "GOAT2_LOGIN_URL"] {
                    assert!(
                        message.contains(needle),
                        "message must name {needle}: {message}"
                    );
                }
            }
            other => panic!("expected login_service_unavailable, got {other:?}"),
        }
    }
    assert_eq!(
        resolve_login_url(None, Some(" https://env.example.com/ ")).unwrap(),
        "https://env.example.com"
    );
    assert_eq!(
        resolve_login_url(
            Some("https://flag.example.com/"),
            Some("https://env.example.com")
        )
        .unwrap(),
        "https://flag.example.com"
    );

    // When GOAT2_LOGIN_URL is unset and --login-url is omitted, execute_login fails before calling Pen.
    if std::env::var("GOAT2_LOGIN_URL")
        .ok()
        .is_none_or(|v| v.trim().is_empty())
    {
        let (pen, seen) = MockPen::new(|_| panic!("Pen must not be called without login URL"));
        let outcome = execute_with_transport(
            dir.path(),
            &ConnectCommand::Login {
                provider: AccountProvider::Google,
                login_url: None,
                wait: true,
            },
            &pen,
        )
        .await;
        match outcome {
            CliOutcome::Error { code, message } => {
                assert_eq!(code, "login_service_unavailable");
                assert!(!message.contains("accounts.goat.sh"));
            }
            other => panic!("expected login_service_unavailable, got {other:?}"),
        }
        assert!(seen.lock().unwrap().is_empty());
    }

    // When Pen returns UnsupportedOp for account.login, fail truthfully (never fabricate /auth/<provider>).
    let (unsupported_pen, _) =
        MockPen::new(|_| Err(PenControlError::UnsupportedOp("unknown op".into())));
    let unsupported = execute_with_transport(
        dir.path(),
        &ConnectCommand::Login {
            provider: AccountProvider::Github,
            login_url: Some("https://login.example.com".into()),
            wait: false,
        },
        &unsupported_pen,
    )
    .await;
    match unsupported {
        CliOutcome::Error { code, message } => {
            assert_eq!(code, "unsupported_daemon_op");
            assert!(message.contains("account.login"));
        }
        other => panic!("expected unsupported_daemon_op, got {other:?}"),
    }
}

#[tokio::test]
async fn logout_clears_local_state_and_delete_account_handles_cascade_and_approval() {
    let dir = tempfile::tempdir().unwrap();
    let signed_in = AccountState {
        status: AccountAuthStatus::SignedIn,
        account_id: Some("acct-1".into()),
        profile: None,
        mesh_id: Some("mesh-1".into()),
        login_url: Some("https://accounts.example.com".into()),
        bound_at: Some("2026-12-01T10:00:00Z".into()),
        entitlement: Some(EntitlementSnapshot {
            account_id: Some("acct-1".into()),
            tier: EntitlementTier::Free,
            relay_allowed: true,
            monthly_cap_bytes: 1024,
            monthly_used_bytes: 0,
            month_utc: "2026-12".into(),
            control_rate_bps: 1024,
            control_burst_bytes: 4096,
            issued_at: None,
            expires_at: None,
            verified: true,
        }),
        anonymous_mode: false,
    };
    save_local_account_state(dir.path(), &signed_in).unwrap();
    assert_eq!(
        load_local_account_state(dir.path()).status,
        AccountAuthStatus::SignedIn
    );

    // 1. Standard logout when Pen reports meshBound=true must report truthfully.
    let (bound_pen, seen_logout) = MockPen::new(|req| {
        assert_eq!(req["op"], "account.logout");
        Ok(json!({
            "ok": true,
            "meshBound": true,
            "relayMode": "directAndRelay"
        }))
    });
    let bound_out = execute_with_transport(
        dir.path(),
        &ConnectCommand::Logout {
            delete_account: false,
            confirm_delete: false,
        },
        &bound_pen,
    )
    .await;
    let CliOutcome::Applied(bound_val) = bound_out else {
        panic!("expected Applied, got {bound_out:?}");
    };
    let bound_action: ConnectActionResult = serde_json::from_value(bound_val).unwrap();
    assert_eq!(
        bound_action.message,
        "Signed out locally; mesh remains bound until you run 'goat2 connect unbind'."
    );
    assert!(!bound_action.message.contains("switched to anonymous"));
    assert_eq!(seen_logout.lock().unwrap().len(), 1);
    assert_eq!(
        load_local_account_state(dir.path()).status,
        AccountAuthStatus::Anonymous
    );

    // 2. Standard logout when Pen reports meshBound=false & disabledAnonymous reports anonymous direct-only mode.
    save_local_account_state(dir.path(), &signed_in).unwrap();
    let (unbound_pen, _) = MockPen::new(|req| {
        assert_eq!(req["op"], "account.logout");
        Ok(json!({
            "ok": true,
            "meshBound": false,
            "relayMode": "disabledAnonymous"
        }))
    });
    let CliOutcome::Applied(unbound_val) = execute_with_transport(
        dir.path(),
        &ConnectCommand::Logout {
            delete_account: false,
            confirm_delete: false,
        },
        &unbound_pen,
    )
    .await
    else {
        panic!("expected Applied");
    };
    let unbound_action: ConnectActionResult = serde_json::from_value(unbound_val).unwrap();
    assert!(
        unbound_action
            .message
            .contains("switched to anonymous direct-only mode")
    );

    // 3. Standard logout when Pen doesn't support account.logout must not falsely claim anonymous mode.
    save_local_account_state(dir.path(), &signed_in).unwrap();
    let (old_pen, _) = MockPen::new(|_| Err(PenControlError::UnsupportedOp("unknown op".into())));
    let CliOutcome::Applied(old_val) = execute_with_transport(
        dir.path(),
        &ConnectCommand::Logout {
            delete_account: false,
            confirm_delete: false,
        },
        &old_pen,
    )
    .await
    else {
        panic!("expected Applied");
    };
    let old_action: ConnectActionResult = serde_json::from_value(old_val).unwrap();
    assert!(!old_action.message.contains("switched to anonymous"));
    assert!(old_action.message.contains("goat2 connect unbind"));

    // 4. Delete account WITHOUT --confirm-delete returns NeedsApproval (exit 2) WITHOUT calling Pen.
    save_local_account_state(dir.path(), &signed_in).unwrap();
    let (never_called_pen, never_seen) =
        MockPen::new(|_| panic!("Pen must not be called without --confirm-delete"));
    let unconfirmed = execute_with_transport(
        dir.path(),
        &ConnectCommand::Logout {
            delete_account: true,
            confirm_delete: false,
        },
        &never_called_pen,
    )
    .await;
    assert_eq!(unconfirmed.exit_code(), crate::cli::EXIT_NEEDS_APPROVAL);
    match unconfirmed {
        CliOutcome::NeedsApproval {
            message, details, ..
        } => {
            assert!(message.contains("--confirm-delete"), "{message}");
            let details = details.unwrap();
            assert_eq!(details["action"], "account.delete");
            assert_eq!(details["irreversible"], true);
            assert_eq!(details["confirmFlag"], "--confirm-delete");
        }
        other => panic!("expected NeedsApproval, got {other:?}"),
    }
    assert!(never_seen.lock().unwrap().is_empty());
    assert_eq!(
        load_local_account_state(dir.path()).status,
        AccountAuthStatus::SignedIn
    );

    // 5. Delete account WITH --confirm-delete when Pen requires additional approval returns exit code 2.
    let (approval_pen, _) = MockPen::new(|req| {
        assert_eq!(req["op"], "account.delete");
        assert_eq!(req["deleteAccount"]["confirm"], true);
        assert_eq!(req["deleteAccount"]["confirmPhrase"], "DELETE ACCOUNT");
        Ok(json!({
            "needsApproval": true,
            "handoffId": "hoff-del-1",
            "message": "Confirm deletion in desktop app"
        }))
    });
    let approval = execute_with_transport(
        dir.path(),
        &ConnectCommand::Logout {
            delete_account: true,
            confirm_delete: true,
        },
        &approval_pen,
    )
    .await;
    assert_eq!(approval.exit_code(), crate::cli::EXIT_NEEDS_APPROVAL);
    assert_eq!(
        load_local_account_state(dir.path()).status,
        AccountAuthStatus::SignedIn
    );

    // 6. Partial failure (completed: false) preserves local account state and reports failed step.
    let (partial_pen, _) = MockPen::new(|req| {
        assert_eq!(req["op"], "account.delete");
        assert_eq!(req["deleteAccount"]["confirm"], true);
        assert_eq!(req["deleteAccount"]["confirmPhrase"], "DELETE ACCOUNT");
        Ok(json!({
            "accountId": "acct-1",
            "completed": false,
            "steps": [
                {"step": "freeze_admissions", "status": "ok"},
                {"step": "delete_remote_account", "status": "failed", "detail": "upstream 503"}
            ]
        }))
    });
    let partial = execute_with_transport(
        dir.path(),
        &ConnectCommand::Logout {
            delete_account: true,
            confirm_delete: true,
        },
        &partial_pen,
    )
    .await;
    match partial {
        CliOutcome::Error { code, message } => {
            assert_eq!(code, "account_delete_incomplete");
            assert!(
                message.contains("delete_remote_account=failed"),
                "{message}"
            );
            assert!(message.contains("upstream 503"), "{message}");
        }
        other => panic!("expected account_delete_incomplete, got {other:?}"),
    }
    assert!(
        account_state_path(dir.path()).exists(),
        "local state must be preserved on partial delete failure"
    );
    assert_eq!(
        load_local_account_state(dir.path()).status,
        AccountAuthStatus::SignedIn
    );

    // 7. Delete account WITH --confirm-delete completing cleanly (completed: true) clears local state.
    let (delete_pen, _) = MockPen::new(|req| {
        assert_eq!(req["op"], "account.delete");
        assert_eq!(req["deleteAccount"]["confirm"], true);
        assert_eq!(req["deleteAccount"]["confirmPhrase"], "DELETE ACCOUNT");
        Ok(json!({
            "accountId": "acct-1",
            "completed": true,
            "steps": [
                {"step": "freeze_admissions", "status": "ok"},
                {"step": "disconnect_account_uplinks", "status": "ok"}
            ]
        }))
    });
    let deleted = execute_with_transport(
        dir.path(),
        &ConnectCommand::Logout {
            delete_account: true,
            confirm_delete: true,
        },
        &delete_pen,
    )
    .await;
    let CliOutcome::Applied(val) = deleted else {
        panic!("expected Applied, got {deleted:?}");
    };
    let action: ConnectActionResult = serde_json::from_value(val).unwrap();
    assert_eq!(action.action, "delete-account");
    assert_eq!(action.account.unwrap().status, AccountAuthStatus::Anonymous);
    assert!(!account_state_path(dir.path()).exists());
}

#[test]
fn timeout_for_op_returns_expected_durations() {
    assert_eq!(timeout_for_op("status"), Duration::from_secs(5));
    assert_eq!(timeout_for_op("ls"), Duration::from_secs(5));
    assert_eq!(timeout_for_op("account.status"), Duration::from_secs(5));
    assert_eq!(timeout_for_op("invite"), Duration::from_secs(10));
    for op in [
        "join",
        "leave",
        "revoke",
        "account-unbind",
        "account.login",
        "account.logout",
        "account.delete",
    ] {
        assert_eq!(timeout_for_op(op), Duration::from_secs(60), "op={op}");
    }
    assert_eq!(
        timeout_for_op("account.login.complete"),
        Duration::from_secs(600)
    );
    assert_eq!(
        timeout_for_request(&json!({"op": "account.login.complete"})),
        Duration::from_secs(600)
    );
    assert_eq!(
        timeout_for_request(&json!({"op": "account.login", "wait": true})),
        Duration::from_secs(600)
    );
    assert_eq!(
        timeout_for_request(&json!({"op": "account.login", "wait": false})),
        Duration::from_secs(60)
    );
    assert_eq!(
        timeout_for_request(&json!({"op": "account.login"})),
        Duration::from_secs(60)
    );
}

#[cfg(unix)]
#[test]
fn save_local_account_state_creates_owner_only_0600_file() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let state = AccountState {
        status: AccountAuthStatus::SignedIn,
        account_id: Some("acct-perm-1".into()),
        ..AccountState::anonymous()
    };
    save_local_account_state(dir.path(), &state).unwrap();
    let path = account_state_path(dir.path());
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "expected 0600 permissions, got {:o}", mode);
}

#[test]
fn phone_revoke_uses_remove_phones_frame() {
    let frame = phone_revoke_frame("request-1", "aaaaaaaaaaaaaaaaaaaaaaaaaa");
    let value = serde_json::to_value(frame).unwrap();
    assert_eq!(value["type"], "remove_phones");
    assert_eq!(value["reqId"], "request-1");
    assert_eq!(value["phoneIds"], json!(["aaaaaaaaaaaaaaaaaaaaaaaaaa"]));
}

#[tokio::test]
async fn unbind_leave_and_revoke_enforce_guards_and_send_expected_ops() {
    let dir = tempfile::tempdir().unwrap();
    let (pen, seen) = MockPen::new(|req| match req["op"].as_str() {
        Some("account-unbind") => Ok(json!({"status": {"meshId": "mesh-abc"}})),
        Some("ls") => Ok(json!({
            "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "meshId": "mesh-abc",
            "account": {"sub": "s1"},
            "members": [
                {"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "signPub": "self-pub", "self": true},
                {"nodeId": "bbbbbbbbbbbbbbbbbbbbbbbbbb", "signPub": "peer-pub", "self": false}
            ]
        })),
        Some("leave") => Ok(json!({"results": []})),
        Some("revoke") => {
            assert_eq!(req["subject"], "peer-pub");
            Ok(json!({"results": []}))
        }
        other => panic!("unexpected op {other:?}"),
    });

    // Unbind succeeds.
    let unbind = execute_with_transport(dir.path(), &ConnectCommand::Unbind, &pen).await;
    assert!(matches!(unbind, CliOutcome::Applied(_)));

    // Leave without --force on a multi-member bound mesh requires confirmation (exit 2).
    let guarded_leave =
        execute_with_transport(dir.path(), &ConnectCommand::Leave { force: false }, &pen).await;
    assert_eq!(guarded_leave.exit_code(), crate::cli::EXIT_NEEDS_APPROVAL);

    // Leave with --force invokes Pen `leave`.
    let forced_leave =
        execute_with_transport(dir.path(), &ConnectCommand::Leave { force: true }, &pen).await;
    assert!(matches!(forced_leave, CliOutcome::Applied(_)));

    // Revoking self is refused before calling Pen `revoke`.
    let revoke_self = execute_with_transport(
        dir.path(),
        &ConnectCommand::Revoke {
            target_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            compromised: false,
        },
        &pen,
    )
    .await;
    assert!(
        matches!(revoke_self, CliOutcome::Error { ref code, .. } if code == "cannot_revoke_self")
    );

    // Revoking a peer nodeId resolves its signPub and revokes cleanly.
    let revoke_peer = execute_with_transport(
        dir.path(),
        &ConnectCommand::Revoke {
            target_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            compromised: false,
        },
        &pen,
    )
    .await;
    let CliOutcome::Applied(val) = revoke_peer else {
        panic!("expected Applied, got {revoke_peer:?}");
    };
    let rev: ConnectRevokeResult = serde_json::from_value(val).unwrap();
    assert_eq!(rev.target_id, "bbbbbbbbbbbbbbbbbbbbbbbbbb");
    assert!(rev.revoked);
    assert!(seen.lock().unwrap().iter().any(|r| r["op"] == "revoke"));
}

#[tokio::test]
async fn login_two_step_wait_no_wait_unsupported_op_and_device_code_scrubbing() {
    let dir = tempfile::tempdir().unwrap();

    // 1. --no-wait (wait: false) only calls step 1 (account.login with wait: false).
    let (no_wait_pen, no_wait_seen) = MockPen::new(|req| {
        assert_eq!(req["op"], "account.login");
        assert_eq!(req["wait"], false);
        Ok(json!({
            "verificationUri": "https://accounts.example.com/device",
            "userCode": "WAIT-1234",
            "deviceCode": "SECRET_DEVICE_CODE_NOWAIT_111",
            "interval": 5,
            "expiresIn": 600,
            "account": { "status": "signedOut" }
        }))
    });
    let non_blocking = execute_with_transport(
        dir.path(),
        &ConnectCommand::Login {
            provider: AccountProvider::Google,
            login_url: Some("https://accounts.example.com".into()),
            wait: false,
        },
        &no_wait_pen,
    )
    .await;
    let CliOutcome::Applied(nw_val) = non_blocking else {
        panic!("expected Applied, got {non_blocking:?}");
    };
    assert!(!nw_val.to_string().contains("SECRET_DEVICE_CODE_NOWAIT_111"));
    let nw_start: ConnectLoginStart = serde_json::from_value(nw_val).unwrap();
    assert_eq!(nw_start.user_code.as_deref(), Some("WAIT-1234"));
    assert_eq!(nw_start.account.status, AccountAuthStatus::Anonymous);
    {
        let calls = no_wait_seen.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["op"], "account.login");
        assert_eq!(calls[0]["wait"], false);
    }

    // 2. UnsupportedOp on step 2 (account.login.complete) returns a clear actionable error.
    let (old_pen, old_seen) = MockPen::new(|req| match req["op"].as_str() {
        Some("account.login") => Ok(json!({
            "verificationUri": "https://accounts.example.com/device",
            "userCode": "OLD-5678",
            "deviceCode": "SECRET_DEVICE_CODE_OLD_222",
            "interval": 5,
            "expiresIn": 300,
            "account": { "status": "signedOut" }
        })),
        Some("account.login.complete") => Err(PenControlError::UnsupportedOp("unknown op".into())),
        other => panic!("unexpected op {other:?}"),
    });
    let unsupported = execute_with_transport(
        dir.path(),
        &ConnectCommand::Login {
            provider: AccountProvider::Google,
            login_url: Some("https://accounts.example.com".into()),
            wait: true,
        },
        &old_pen,
    )
    .await;
    match unsupported {
        CliOutcome::Error { code, message } => {
            assert_eq!(code, "unsupported_daemon_op");
            assert!(message.contains("account.login.complete"), "{message}");
            assert!(message.contains("--no-wait"), "{message}");
            assert!(!message.contains("SECRET_DEVICE_CODE_OLD_222"));
        }
        other => panic!("expected unsupported_daemon_op, got {other:?}"),
    }
    assert_eq!(old_seen.lock().unwrap().len(), 2);

    // 3. Step 2 failure echoing deviceCode must be scrubbed so deviceCode is never leaked.
    let (leak_pen, _) = MockPen::new(|req| match req["op"].as_str() {
        Some("account.login") => Ok(json!({
            "verificationUri": "https://accounts.example.com/device",
            "userCode": "ERR-9999",
            "deviceCode": "SECRET_DEVICE_CODE_LEAK_333",
            "account": { "status": "signedOut" }
        })),
        Some("account.login.complete") => Err(PenControlError::Refused(format!(
            "expired device code {}",
            req["deviceCode"].as_str().unwrap_or_default()
        ))),
        other => panic!("unexpected op {other:?}"),
    });
    let leaked = execute_with_transport(
        dir.path(),
        &ConnectCommand::Login {
            provider: AccountProvider::Google,
            login_url: Some("https://accounts.example.com".into()),
            wait: true,
        },
        &leak_pen,
    )
    .await;
    match leaked {
        CliOutcome::Error { code, message } => {
            assert_eq!(code, "pen_refused");
            assert!(
                !message.contains("SECRET_DEVICE_CODE_LEAK_333"),
                "deviceCode leaked in error: {message}"
            );
        }
        other => panic!("expected pen_refused, got {other:?}"),
    }
}

#[tokio::test]
async fn revoke_compromised_resolves_revoked_member_passes_flag_and_warns_within_512_chars() {
    let dir = tempfile::tempdir().unwrap();
    let (pen, seen) = MockPen::new(|req| match req["op"].as_str() {
        Some("ls") => Ok(json!({
            "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "meshId": "mesh-abc",
            "members": [
                {"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "signPub": "self-pub", "self": true}
            ],
            "revoked": [
                {"nodeId": "cccccccccccccccccccccccccc", "signPub": "departed-pub"}
            ]
        })),
        Some("revoke") => {
            assert_eq!(req["subject"], "departed-pub");
            assert_eq!(req["compromised"], true);
            Ok(json!({
                "results": [],
                "message": "Revoked departed node and cascaded admissions."
            }))
        }
        other => panic!("unexpected op {other:?}"),
    });

    let out = execute_with_transport(
        dir.path(),
        &ConnectCommand::Revoke {
            target_id: "cccccccccccccccccccccccccc".into(),
            compromised: true,
        },
        &pen,
    )
    .await;
    let CliOutcome::Applied(val) = out else {
        panic!("expected Applied, got {out:?}");
    };
    let rev: ConnectRevokeResult = serde_json::from_value(val).unwrap();
    assert_eq!(rev.target_id, "cccccccccccccccccccccccccc");
    assert!(rev.revoked);
    assert!(rev.message.chars().count() <= 512);
    assert!(rev.message.contains("ACTION REQUIRED"));
    assert!(rev.message.contains("Rotate SSH keys"));
    assert!(rev.message.contains("webhook signing secrets"));
    assert!(rev.message.contains("guest share links"));
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|r| r["op"] == "revoke" && r["compromised"] == true)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn invite_phone_round_trips_create_phone_invite_over_verified_host_ws() {
    use std::os::unix::fs::PermissionsExt as _;

    use axum::extract::ws::Message as AxumWsMsg;
    use axum::{Router, extract::WebSocketUpgrade, http::HeaderMap, routing::get};
    use goat2_contracts::{ClientFrame, CommandValue, HostFrame, PhoneInvite};

    let dir = tempfile::tempdir().unwrap();
    let data = std::fs::canonicalize(dir.path()).unwrap();
    let data_str = data.display().to_string();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let expected_token = "host-phone-invite-test-token";
    let record = crate::server::HostJson {
        pid: std::process::id(),
        port,
        instance: "inst-phone-inv".into(),
        version: "0.2.0".into(),
        token: Some(expected_token.into()),
        data_dir: data_str.clone(),
        ..Default::default()
    };
    let host_json_path = data.join("host.json");
    std::fs::write(&host_json_path, serde_json::to_vec(&record).unwrap()).unwrap();
    std::fs::set_permissions(&host_json_path, std::fs::Permissions::from_mode(0o600)).unwrap();

    let health_dir = data_str.clone();
    let app = Router::new()
        .route(
            "/health",
            get(move || {
                let health_dir = health_dir.clone();
                async move {
                    axum::Json(json!({
                        "pid": std::process::id(),
                        "instance": "inst-phone-inv",
                        "dataDir": health_dir
                    }))
                }
            }),
        )
        .route(
            "/ws",
            get(move |headers: HeaderMap, ws: WebSocketUpgrade| async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                assert_eq!(auth, format!("Bearer {expected_token}"));
                ws.on_upgrade(|mut socket| async move {
                    if let Some(Ok(AxumWsMsg::Text(text))) = socket.recv().await {
                        let frame: ClientFrame = serde_json::from_str(&text).unwrap();
                        let ClientFrame::CreatePhoneInvite { req_id, .. } = frame else {
                            panic!("expected CreatePhoneInvite, got {frame:?}");
                        };
                        let reply = HostFrame::CommandResult {
                            req_id,
                            ok: true,
                            value: Some(CommandValue {
                                phone_invite: Some(Box::new(PhoneInvite {
                                    invite_id: "_AbCdEfGhIjKlMnO".into(),
                                    qr: "goat://pair?p=v1_test_phone_qr_payload".into(),
                                    expires_at: "2026-12-02T13:10:00Z".into(),
                                })),
                                ..Default::default()
                            }),
                            error: None,
                        };
                        let _ = socket
                            .send(AxumWsMsg::Text(
                                serde_json::to_string(&reply).unwrap().into(),
                            ))
                            .await;
                    }
                })
            }),
        );

    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let outcome = execute(
        &data,
        &ConnectCommand::Invite {
            ttl_secs: DEFAULT_INVITE_TTL_SECS,
            phone: true,
            wait: false,
        },
    )
    .await;
    server.abort();

    let CliOutcome::Applied(val) = outcome else {
        panic!("expected Applied, got {outcome:?}");
    };
    assert_eq!(val["inviteId"], "_AbCdEfGhIjKlMnO");
    assert_eq!(val["kind"], "phone");
    assert_eq!(val["qr"], "goat://pair?p=v1_test_phone_qr_payload");
    assert_eq!(val["expiresAt"], "2026-12-02T13:10:00Z");
    assert_eq!(val["status"], "active");
}

#[cfg(unix)]
#[tokio::test]
async fn revoke_phone_dispatches_remove_phones_over_verified_host_ws() {
    use std::os::unix::fs::PermissionsExt as _;

    use axum::extract::ws::Message as AxumWsMsg;
    use axum::{Router, extract::WebSocketUpgrade, http::HeaderMap, routing::get};
    use goat2_contracts::{ClientFrame, HostFrame};

    let dir = tempfile::tempdir().unwrap();
    let data = std::fs::canonicalize(dir.path()).unwrap();
    let data_str = data.display().to_string();
    std::fs::create_dir_all(data.join("mesh")).unwrap();
    std::fs::write(
        data.join("mesh/phones.json"),
        serde_json::to_vec(&json!({"phones": [{"id": "aaaaaaaaaaaaaaaaaaaaaaaaaa"}]})).unwrap(),
    )
    .unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let expected_token = "host-phone-invite-test-token";
    let record = crate::server::HostJson {
        pid: std::process::id(),
        port,
        instance: "inst-phone-inv".into(),
        version: "0.2.0".into(),
        token: Some(expected_token.into()),
        data_dir: data_str.clone(),
        ..Default::default()
    };
    let host_json_path = data.join("host.json");
    std::fs::write(&host_json_path, serde_json::to_vec(&record).unwrap()).unwrap();
    std::fs::set_permissions(&host_json_path, std::fs::Permissions::from_mode(0o600)).unwrap();

    let health_dir = data_str.clone();
    let app = Router::new()
        .route(
            "/health",
            get(move || {
                let health_dir = health_dir.clone();
                async move {
                    axum::Json(json!({
                        "pid": std::process::id(),
                        "instance": "inst-phone-inv",
                        "dataDir": health_dir
                    }))
                }
            }),
        )
        .route(
            "/ws",
            get(move |headers: HeaderMap, ws: WebSocketUpgrade| async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                assert_eq!(auth, format!("Bearer {expected_token}"));
                ws.on_upgrade(|mut socket| async move {
                    if let Some(Ok(AxumWsMsg::Text(text))) = socket.recv().await {
                        let frame: ClientFrame = serde_json::from_str(&text).unwrap();
                        let ClientFrame::RemovePhones {
                            req_id, phone_ids, ..
                        } = frame
                        else {
                            panic!("expected RemovePhones, got {frame:?}");
                        };
                        assert_eq!(phone_ids, vec!["aaaaaaaaaaaaaaaaaaaaaaaaaa"]);
                        let reply = HostFrame::CommandResult {
                            req_id,
                            ok: true,
                            value: None,
                            error: None,
                        };
                        let _ = socket
                            .send(AxumWsMsg::Text(
                                serde_json::to_string(&reply).unwrap().into(),
                            ))
                            .await;
                    }
                })
            }),
        );

    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let (pen, seen) = MockPen::new(|_| Ok(json!({"members": []})));
    let outcome = execute_with_transport(
        &data,
        &ConnectCommand::Revoke {
            target_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            compromised: false,
        },
        &pen,
    )
    .await;
    server.abort();

    let CliOutcome::Applied(val) = outcome else {
        panic!("expected Applied, got {outcome:?}");
    };
    assert_eq!(val["targetKind"], "device");
    assert_eq!(val["revoked"], true);
    assert!(!seen.lock().unwrap().iter().any(|r| r["op"] == "revoke"));
}

#[cfg(unix)]
#[tokio::test]
async fn unix_pen_control_transport_round_trips_over_real_socket() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    let dir = tempfile::Builder::new()
        .prefix("p10pen")
        .tempdir_in("/tmp")
        .unwrap();
    let data = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(data.join("pen")).unwrap();
    std::fs::write(data.join("pen/channel"), "release\n").unwrap();
    let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();

    let server = tokio::spawn(async move {
        for expected_op in ["ls", "account.status"] {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["op"], expected_op);
            let reply = if expected_op == "ls" {
                json!({
                    "self": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "meshId": "mmmmmmmmmmmmmmmmmmmmmmmmmm",
                    "relay": "",
                    "uplink": "down",
                    "members": [{"nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "self": true}]
                })
            } else {
                json!({
                    "bound": false,
                    "deleting": false,
                    "uplink": "down"
                })
            };
            reader
                .get_mut()
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
        }
    });

    let outcome = execute(&data, &ConnectCommand::Status).await;
    server.await.unwrap();

    let CliOutcome::Applied(val) = outcome else {
        panic!("expected Applied, got {outcome:?}");
    };
    let status: ConnectStatus = serde_json::from_value(val).unwrap();
    assert_eq!(
        status.pen_node_id.as_deref(),
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
    assert_eq!(
        status.mesh_id.as_deref(),
        Some("mmmmmmmmmmmmmmmmmmmmmmmmmm")
    );
    assert_eq!(status.relay_mode, ConnectRelayMode::DisabledAnonymous);
}

#[cfg(unix)]
#[tokio::test]
async fn unix_pen_control_transport_preserves_partial_delete_step_report_with_error() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    let dir = tempfile::Builder::new()
        .prefix("p10del")
        .tempdir_in("/tmp")
        .unwrap();
    let data = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(data.join("pen")).unwrap();
    std::fs::write(data.join("pen/channel"), "release\n").unwrap();
    let state = AccountState {
        status: AccountAuthStatus::SignedIn,
        account_id: Some("acct_partial_1".into()),
        anonymous_mode: false,
        ..AccountState::anonymous()
    };
    save_local_account_state(&data, &state).unwrap();

    let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let req: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(req["op"], "account.delete");
        assert_eq!(req["deleteAccount"]["confirm"], true);
        assert_eq!(req["deleteAccount"]["confirmPhrase"], "DELETE ACCOUNT");
        let reply = json!({
            "accountId": "acct_partial_1",
            "completed": false,
            "deleted": false,
            "error": "delete_remote_account: upstream 503",
            "steps": [
                {"step": "freeze_admissions", "status": "ok"},
                {"step": "delete_remote_account", "status": "failed", "detail": "upstream 503"}
            ]
        });
        reader
            .get_mut()
            .write_all(format!("{reply}\n").as_bytes())
            .await
            .unwrap();
    });

    let outcome = execute(
        &data,
        &ConnectCommand::Logout {
            delete_account: true,
            confirm_delete: true,
        },
    )
    .await;
    server.await.unwrap();

    match outcome {
        CliOutcome::Error { code, message } => {
            assert_eq!(code, "account_delete_incomplete");
            assert!(message.contains("delete_remote_account"), "{message}");
            assert!(message.contains("upstream 503"), "{message}");
        }
        other => panic!("expected account_delete_incomplete, got {other:?}"),
    }
    assert!(
        account_state_path(&data).exists(),
        "local account state must stay intact on partial delete failure"
    );
}

#[tokio::test]
async fn parse_relay_mode_maps_go_pen_daemon_strings_and_logout_reports_truthfully() {
    assert_eq!(
        parse_relay_mode(&json!("relay-active")),
        Some(ConnectRelayMode::DirectAndRelay)
    );
    assert_eq!(
        parse_relay_mode(&json!("zero-relay-anonymous")),
        Some(ConnectRelayMode::DisabledAnonymous)
    );

    let dir = tempfile::tempdir().unwrap();
    let (transport, _calls) = MockPen::new(|req| {
        assert_eq!(req["op"], "account.logout");
        Ok(json!({
            "signedOut": true,
            "meshBound": false,
            "relayMode": "relay-active"
        }))
    });
    let outcome = execute_with_transport(
        dir.path(),
        &ConnectCommand::Logout {
            delete_account: false,
            confirm_delete: false,
        },
        &transport,
    )
    .await;
    let CliOutcome::Applied(val) = outcome else {
        panic!("expected Applied, got {outcome:?}");
    };
    let msg = val["message"].as_str().unwrap();
    assert!(!msg.contains("anonymous direct-only"), "{msg}");
    assert!(msg.contains("directAndRelay"), "{msg}");
}

#[tokio::test]
async fn execute_redeem_validates_and_maps_daemon_reply() {
    let dir = tempfile::tempdir().unwrap();

    // Invalid format rejected before hitting transport.
    let (unused, calls) = MockPen::new(|_| unreachable!("transport must not be called"));
    let bad = execute_with_transport(
        dir.path(),
        &ConnectCommand::Redeem {
            code: "NOT-VALID".into(),
            login_url: None,
        },
        &unused,
    )
    .await;
    assert!(
        matches!(bad, CliOutcome::Error { ref code, .. } if code == "invalid_early_access_code")
    );
    assert!(calls.lock().unwrap().is_empty());

    // Valid lowercase code is normalized and sent to account.early_access.redeem (Free tier).
    let (pen, calls) = MockPen::new(|req| {
        assert_eq!(req["op"], "account.early_access.redeem");
        assert_eq!(req["code"], "GOAT-AB12-CD34");
        assert_eq!(req["loginUrl"], "https://auth.trygoat.ai");
        Ok(json!({
            "status": "early_access",
            "relayAllowed": true,
            "tier": "free",
            "maxHosts": 3,
            "maxPhones": 2,
            "allowProxy": false,
            "capBytes": 200u64 << 30,
            "redeemedAt": 1_796_558_400_000i64
        }))
    });
    let ok = execute_with_transport(
        dir.path(),
        &ConnectCommand::Redeem {
            code: "goat-ab12-cd34".into(),
            login_url: Some("https://auth.trygoat.ai".into()),
        },
        &pen,
    )
    .await;
    let CliOutcome::Applied(val) = ok else {
        panic!("expected Applied, got {ok:?}");
    };
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert_eq!(val["status"], "earlyAccess");
    assert_eq!(val["relayAllowed"], true);
    assert_eq!(val["tier"], "free");
    assert_eq!(val["maxHosts"], 3);
    assert_eq!(val["maxPhones"], 2);
    assert_eq!(val["allowProxy"], false);
    assert_eq!(val["monthlyCapBytes"], 200u64 << 30);
    let msg = val["message"].as_str().unwrap();
    assert!(msg.contains("up to 3 hosts, 2 phones"), "{msg}");
    assert!(msg.contains("200 GiB/mo"), "{msg}");

    // Ultra tier code unlocks 100 hosts, unlimited phones, unlimited relay, and no proxy.
    // Also verifies canonical goat-cloud payload without a "status" field (redeemed: true).
    let (pen_ultra, _) = MockPen::new(|req| {
        assert_eq!(req["code"], "GOAT-ULTR-9999");
        Ok(json!({
            "redeemed": true,
            "relayAllowed": true,
            "tier": "ultra",
            "maxHosts": 100,
            "allowProxy": false,
            "redeemedAt": 1_796_558_400_000i64
        }))
    });
    let ultra = execute_with_transport(
        dir.path(),
        &ConnectCommand::Redeem {
            code: "GOAT-ULTR-9999".into(),
            login_url: None,
        },
        &pen_ultra,
    )
    .await;
    let CliOutcome::Applied(uval) = ultra else {
        panic!("expected Applied, got {ultra:?}");
    };
    assert_eq!(uval["tier"], "ultra");
    assert_eq!(uval["maxHosts"], 100);
    assert_eq!(uval["allowProxy"], false);
    assert!(uval.get("maxPhones").is_none());
    assert!(uval.get("monthlyCapBytes").is_none());
    let umsg = uval["message"].as_str().unwrap();
    assert!(umsg.contains("up to 100 hosts, unlimited phones"), "{umsg}");
    assert!(umsg.contains("unlimited relay"), "{umsg}");
    assert!(!umsg.contains("proxy unlocked"), "{umsg}");
}

/// #5517: `goat2 connect join <code> --name "Mac mini"` ended in Pen's bare `invalid name "Mac mini"`. The machine
/// joins under the Pen 2 name made from it (`mac-mini`), and a name with nothing usable says what Pen accepts.
#[tokio::test]
async fn join_names_the_pen_node_from_any_machine_name() {
    let dir = tempfile::tempdir().unwrap();
    for (given, sent) in [
        ("Mac mini", "mac-mini"),
        ("Jun's MacBook Pro (2024)", "jun-s-macbook-pro-2024"),
        ("  --studio__1  ", "studio__1"),
        ("build.lab-7", "build.lab-7"),
        (
            "A very long machine name that goes past the limit",
            "a-very-long-machine-name-that-go",
        ),
    ] {
        let expected = sent.to_owned();
        let (pen, _) = MockPen::new(move |req| {
            assert_eq!(req["name"], expected.as_str());
            Ok(json!({"self": "bbbbbbbbbbbbbbbbbbbbbbbbbb", "members": 2}))
        });
        let out = execute_with_transport(
            dir.path(),
            &ConnectCommand::Join {
                token: "tok_canary_123".into(),
                name: Some(given.into()),
            },
            &pen,
        )
        .await;
        let CliOutcome::Applied(val) = out else {
            panic!("{given}: expected Applied, got {out:?}");
        };
        let joined: ConnectJoinResult = serde_json::from_value(val).unwrap();
        assert_eq!(joined.name.as_deref(), Some(sent), "{given}");
    }

    let (pen, seen) = MockPen::new(|_| panic!("nothing reaches Pen"));
    let out = execute_with_transport(
        dir.path(),
        &ConnectCommand::Join {
            token: "tok_canary_123".into(),
            name: Some("맥미니".into()),
        },
        &pen,
    )
    .await;
    match out {
        CliOutcome::Error { code, message } => {
            assert_eq!(code, "invalid_arguments");
            assert!(message.contains("a-z 0-9 - _ ."), "{message}");
            assert!(message.contains("--name mac-mini"), "{message}");
        }
        other => panic!("expected Error, got {other:?}"),
    }
    assert!(seen.lock().unwrap().is_empty());
}
