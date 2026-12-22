//! End-to-end tests for:
//! 1. Grok in-app xAI API key sign-in (`makeGrokAuth`), verification, 0600 storage, session
//!    injection, per-instance isolation, and logout.
//! 2. Antigravity `auth_logout` (supported and unsupported) and all 4 auth modes
//!    (`oauth-personal`, `oauth-business`, `gemini-api-key`, `agent-platform`).
//! 3. ACP Registry Unix PTY `terminal` auth (discovery, PTY I/O + resize, login URL extraction,
//!    post-login session verification, failure output retention, and process-group kill on cancel).
//!
//! All network calls use a local loopback TCP server; no real network access occurs.

#[cfg(unix)]
#[path = "support/script.rs"]
mod test_script;

use std::collections::BTreeMap;
#[cfg(unix)]
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    CredentialOwner, EngineConfig, ModelSelection, ProviderAuthInteraction, ProviderAuthMethodType,
    ProviderAuthPhase, ProviderAuthResponse, ProviderAuthState, ProviderInstanceId, RuntimeMode,
};
#[cfg(unix)]
use goat2_contracts::{ProviderAuthTerminalSize, ServerProviderAuthStatus, ServerProviderState};
use goat2_engine_acp::AcpEngineFactory;
#[cfg(unix)]
use goat2_engine_acp::LaunchCommand;
#[cfg(unix)]
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityInstallation, AntigravityLaunch,
};
#[cfg(unix)]
use goat2_engine_acp::agents::antigravity_auth::{
    AntigravityAuthConfig, AntigravityAuthMethod, AntigravityProfile,
};
use goat2_engine_acp::agents::grok::Grok;
use goat2_engine_acp::agents::grok_auth::{GROK_API_KEY_ENV, GrokAuth};
use goat2_engine_acp::agents::grok_sign_in::{API_KEY_FIELD, API_KEY_METHOD_ID};
#[cfg(unix)]
use goat2_engine_acp::flavor::ObservedAccount;
#[cfg(unix)]
use goat2_engine_acp::registry::RegistryAgentFlavor;
#[cfg(unix)]
use goat2_engine_acp::sign_in::{self, SignInFlows};
#[cfg(unix)]
use goat2_engine_api::EngineError;
use goat2_engine_api::{EngineFactory, LaunchSpec, McpEndpoint, ProviderTarget, SessionSpec};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

const TEST_BRIDGE: &str = "/goat2-test/bin/goat2-acp-mcp-bridge";

/// Spin up an in-process HTTP/1.1 mock server for `GET /v1/models` checking `Bearer <valid_key>`.
async fn start_mock_xai_server(valid_key: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let expected_auth = format!("authorization: bearer {valid_key}");
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let expected = expected_auth.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let authorized = req
                    .lines()
                    .any(|line| line.trim().eq_ignore_ascii_case(&expected));
                let response = if authorized {
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"data\":[]}"
                } else {
                    // Echo a distinctive marker that must never leak into GOAT error messages.
                    "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nContent-Length: 32\r\nConnection: close\r\n\r\ninvalid key echoed xai-bad-secret"
                };
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    format!("http://{addr}/v1/models")
}

async fn wait_for_phase(
    rx: &mut mpsc::UnboundedReceiver<ProviderAuthState>,
    want: ProviderAuthPhase,
) -> ProviderAuthState {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(state) = rx.recv().await {
            if state.phase == want {
                return state;
            }
        }
        panic!("auth stream closed before reaching {want:?}");
    })
    .await
    .expect("timed out waiting for auth phase")
}

async fn wait_for_terminal_phase(
    rx: &mut mpsc::UnboundedReceiver<ProviderAuthState>,
) -> ProviderAuthState {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(state) = rx.recv().await {
            if matches!(
                state.phase,
                ProviderAuthPhase::Succeeded
                    | ProviderAuthPhase::Failed
                    | ProviderAuthPhase::Cancelled
            ) {
                return state;
            }
        }
        panic!("auth stream closed without a terminal phase");
    })
    .await
    .expect("timed out waiting for terminal auth phase")
}

#[cfg(unix)]
fn write_executable(path: &Path, script: &str) {
    test_script::write_script(path, script);
}

#[cfg(unix)]
fn file_mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn blank_grok_target(instance_id: &str) -> ProviderTarget {
    // Explicit blank XAI_API_KEY masks any developer-machine host env var.
    ProviderTarget {
        instance_id: ProviderInstanceId::new(instance_id),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: BTreeMap::from([(GROK_API_KEY_ENV.to_owned(), String::new())]),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

#[tokio::test]
async fn grok_sign_in_verifies_key_stores_0600_injects_into_session_and_logout_removes_it() {
    let valid_key = "xai-valid-test-key-999";
    let bad_key = "xai-bad-secret";
    let endpoint = start_mock_xai_server(valid_key).await;
    let dir = tempfile::tempdir().unwrap();
    let creds_dir = dir.path().join("providers/grok");
    let auth = Arc::new(GrokAuth::new(creds_dir.clone()).with_verify_endpoint(endpoint));
    let flavor = Grok {
        stored_api_key: Some(auth.stored_key_reader("grok")),
        auth: Some(Arc::clone(&auth)),
        ..Grok::default()
    };
    let factory = AcpEngineFactory::new(Arc::new(flavor)).with_mcp_bridge(
        goat2_engine_acp::McpBridgeCommand::new(TEST_BRIDGE, Vec::<String>::new()),
    );

    assert!(factory.setup().can_authenticate);
    let target = blank_grok_target("grok");
    let methods = factory.auth_methods(&target).await.unwrap();
    assert_eq!(methods.len(), 3);
    assert_eq!(methods[0].id, API_KEY_METHOD_ID);
    assert_eq!(methods[0].r#type, ProviderAuthMethodType::Credentials);
    assert_eq!(
        methods[1].id,
        goat2_engine_acp::agents::grok_sign_in::UNIFIED_OAUTH_METHOD_ID
    );
    assert_eq!(
        methods[2].id,
        goat2_engine_acp::agents::grok_sign_in::LEGACY_SUB_OAUTH_METHOD_ID
    );

    // 1. Invalid key is rejected without saving or leaking the key.
    let (tx, mut rx) = mpsc::unbounded_channel();
    let started = factory
        .auth_start(&target, Some(API_KEY_METHOD_ID.into()), tx)
        .await
        .unwrap();
    let flow_id = started.flow_id.clone().unwrap();
    assert_eq!(started.credential_owner, Some(CredentialOwner::Goat2));
    let waiting = wait_for_phase(&mut rx, ProviderAuthPhase::Waiting).await;
    match waiting.interaction {
        Some(Some(ProviderAuthInteraction::Credentials { ref id, ref fields })) => {
            assert_eq!(id, API_KEY_METHOD_ID);
            assert_eq!(fields.len(), 1);
            assert_eq!(fields[0].name, API_KEY_FIELD);
            assert!(fields[0].secret);
        }
        other => panic!("expected credentials interaction, got {other:?}"),
    }
    factory
        .auth_respond(
            &target,
            &flow_id,
            API_KEY_METHOD_ID,
            ProviderAuthResponse::Credentials {
                values: BTreeMap::from([(API_KEY_FIELD.to_owned(), bad_key.to_owned())]),
            },
        )
        .await
        .unwrap();
    let failed = wait_for_terminal_phase(&mut rx).await;
    assert_eq!(failed.phase, ProviderAuthPhase::Failed);
    let msg = failed.message.as_deref().unwrap_or_default();
    assert_eq!(msg, "Could not verify the Grok API key. Try again.");
    assert!(!msg.contains(bad_key), "key leaked into error: {msg}");
    assert!(!auth.has_key("grok"));

    // 2. Valid key succeeds, writes 0600 file in 0700 directory, never leaks in Debug.
    let (tx, mut rx) = mpsc::unbounded_channel();
    let started = factory.auth_start(&target, None, tx).await.unwrap();
    let flow_id = started.flow_id.unwrap();
    wait_for_phase(&mut rx, ProviderAuthPhase::Waiting).await;
    factory
        .auth_respond(
            &target,
            &flow_id,
            API_KEY_METHOD_ID,
            ProviderAuthResponse::Credentials {
                values: BTreeMap::from([(API_KEY_FIELD.to_owned(), format!("  {valid_key}  "))]),
            },
        )
        .await
        .unwrap();
    let done = wait_for_terminal_phase(&mut rx).await;
    assert_eq!(done.phase, ProviderAuthPhase::Succeeded);
    assert_eq!(auth.read_key("grok").as_deref(), Some(valid_key));
    assert!(!auth.has_key("grok-work"), "keys are isolated per instance");
    let key_path = auth.credential_path("grok");
    #[cfg(unix)]
    {
        assert_eq!(file_mode(&creds_dir), 0o700);
        assert_eq!(file_mode(&key_path), 0o600);
    }
    assert!(!format!("{auth:?}").contains(valid_key));

    // 3. Stored key is injected into a Grok session for "grok" and selects xai.api_key.
    let env_log = dir.path().join("env.json");
    let req_log = dir.path().join("requests.jsonl");
    let session_env: BTreeMap<String, String> = [
        (GROK_API_KEY_ENV, ""),
        ("GOAT_ACP_ENV_LOG_PATH", env_log.to_str().unwrap()),
        ("GOAT_ACP_ENV_LOG_NAMES", GROK_API_KEY_ENV),
        ("GOAT_ACP_REQUEST_LOG_PATH", req_log.to_str().unwrap()),
        ("GOAT_ACP_AUTH_REQUIRED", "1"),
        (
            "GOAT_ACP_AUTH_METHODS",
            r#"[{"id":"xai.api_key","name":"xAI API key"},{"id":"cached_token","name":"Grok account"}]"#,
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    let spec = SessionSpec {
        instance: Some(ProviderTarget {
            instance_id: ProviderInstanceId::new("grok"),
            launch: Some(LaunchSpec {
                binary: Some(env!("CARGO_BIN_EXE_goat2-acp-mock-agent").into()),
                args: Vec::new(),
                env: session_env,
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }),
        ..SessionSpec::new(
            "t".into(),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "grok".into(),
                model_selection: ModelSelection {
                    instance_id: "grok".into(),
                    model: "grok-build".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: dir.path().to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "fake".into(),
            },
        )
    };
    let handle = factory.start(spec).await.expect("grok session starts");
    handle.session.shutdown().await;
    let seen: Value = serde_json::from_str(&std::fs::read_to_string(&env_log).unwrap()).unwrap();
    assert_eq!(seen[GROK_API_KEY_ENV], valid_key);
    let auth_method = std::fs::read_to_string(&req_log)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|m| m["method"] == "authenticate")
        .and_then(|m| m["params"]["methodId"].as_str().map(str::to_owned));
    assert_eq!(auth_method.as_deref(), Some("xai.api_key"));

    // 4. Env-provided XAI_API_KEY blocks saving a new key, and logout removes stored key cleanly.
    let env_target = ProviderTarget {
        instance_id: ProviderInstanceId::new("grok-env"),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: BTreeMap::from([(GROK_API_KEY_ENV.to_owned(), "xai-from-env".to_owned())]),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let (tx, _rx) = mpsc::unbounded_channel();
    let err = factory.auth_start(&env_target, None, tx).await.unwrap_err();
    assert!(
        err.to_string()
            .contains("Remove XAI_API_KEY from this provider's environment"),
        "{err}"
    );
    let err = factory.auth_logout(&env_target).await.unwrap_err();
    assert!(
        err.to_string()
            .contains("Remove XAI_API_KEY from this provider's environment to disconnect it."),
        "{err}"
    );

    // 5. Logout removes stored key and leaves instance idle.
    let logged_out = factory.auth_logout(&target).await.unwrap();
    assert_eq!(logged_out.phase, ProviderAuthPhase::Idle);
    assert_eq!(logged_out.message.as_deref(), Some("Signed out."));
    assert!(!auth.has_key("grok"));
    assert!(!key_path.exists());
}

#[cfg(unix)]
const MOCK_AGENT: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");

#[cfg(unix)]
fn write_fake_antigravity_cli(path: &Path, advertise_logout: bool, req_log: &Path) {
    let logout_line = if advertise_logout {
        "export GOAT_ACP_LOGOUT=1\n"
    } else {
        ""
    };
    let script = format!(
        "#!/bin/sh\nexport GOAT_ACP_ANTIGRAVITY=1\nexport GOAT_ACP_AGENT_VERSION=1.5.2\nexport GOAT_ACP_REQUEST_LOG_PATH='{log}'\n{logout_line}exec '{mock}' \"$@\"\n",
        log = req_log.display(),
        mock = MOCK_AGENT,
    );
    write_executable(path, &script);
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_logout_calls_acp_logout_and_marks_profile_signed_out() {
    let dir = tempfile::tempdir().unwrap();
    let agy = dir.path().join("agy");
    let req_log = dir.path().join("requests.jsonl");
    write_fake_antigravity_cli(&agy, true, &req_log);

    let profile_dir = dir.path().join("profile");
    let profile = AntigravityProfile::new(&profile_dir, String::new());
    let auth = AntigravityAuthConfig::default();
    profile.prepare(&auth).unwrap();

    let flavor = Antigravity {
        auth,
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(agy.clone()),
            profile,
            runtime_temp_directory: Some(dir.path().join("tmp")),
            base_env: None,
        }),
        ..Antigravity::default()
    };
    let accounts = flavor.accounts.clone();
    accounts.session_started(
        &profile_dir,
        &goat2_engine_acp::wire::SessionSetup::default(),
        false,
        Some("1.5.2"),
    );
    assert!(matches!(
        accounts.observed(&profile_dir),
        Some(ObservedAccount::SignedIn { .. })
    ));

    let factory = AcpEngineFactory::new(Arc::new(flavor));
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("antigravity"),
        launch: Some(LaunchSpec {
            binary: Some(agy),
            args: Vec::new(),
            env: BTreeMap::new(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let state = factory.auth_logout(&target).await.unwrap();
    assert_eq!(state.phase, ProviderAuthPhase::Idle);
    assert_eq!(state.message.as_deref(), Some("Signed out of Google."));
    assert_eq!(state.credential_owner, Some(CredentialOwner::Provider));
    assert_eq!(
        accounts.observed(&profile_dir),
        Some(ObservedAccount::SignedOut)
    );
    let logged = std::fs::read_to_string(&req_log).unwrap();
    assert!(
        logged.contains("\"method\":\"logout\""),
        "expected ACP logout call in {logged}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_logout_refuses_when_agent_lacks_logout_capability() {
    let dir = tempfile::tempdir().unwrap();
    let agy = dir.path().join("agy");
    let req_log = dir.path().join("requests.jsonl");
    write_fake_antigravity_cli(&agy, false, &req_log);

    let profile_dir = dir.path().join("profile");
    let profile = AntigravityProfile::new(&profile_dir, String::new());
    let auth = AntigravityAuthConfig::default();
    profile.prepare(&auth).unwrap();
    let factory = AcpEngineFactory::new(Arc::new(Antigravity {
        auth,
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(agy.clone()),
            profile,
            runtime_temp_directory: Some(dir.path().join("tmp")),
            base_env: None,
        }),
        ..Antigravity::default()
    }));
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("antigravity"),
        launch: Some(LaunchSpec {
            binary: Some(agy),
            args: Vec::new(),
            env: BTreeMap::new(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let err = factory.auth_logout(&target).await.unwrap_err();
    assert_eq!(
        err,
        EngineError::Unavailable(
            "This Antigravity version does not support sign-out. Update the provider.".into()
        )
    );
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_four_auth_modes_configure_profile_probe_and_direct_credential_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let agy = dir.path().join("agy");
    let req_log = dir.path().join("requests.jsonl");
    write_fake_antigravity_cli(&agy, true, &req_log);

    // 1. oauth-business without GCP project/location reports config issue on probe and auth_start.
    let business_missing = AntigravityAuthConfig {
        auth_method: AntigravityAuthMethod::OauthBusiness,
        ..Default::default()
    };
    let p_missing = dir.path().join("p-missing");
    let profile_missing = AntigravityProfile::new(&p_missing, String::new());
    profile_missing.prepare(&business_missing).unwrap();
    let f_missing = AcpEngineFactory::new(Arc::new(Antigravity {
        auth: business_missing,
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(agy.clone()),
            profile: profile_missing,
            runtime_temp_directory: Some(dir.path().join("tmp-m")),
            base_env: None,
        }),
        ..Antigravity::default()
    }));
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("antigravity"),
        launch: Some(LaunchSpec {
            binary: Some(agy.clone()),
            args: Vec::new(),
            env: BTreeMap::new(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let probed = f_missing.probe_instance(&target).await.unwrap();
    assert_eq!(probed.status, ServerProviderState::Error);
    assert!(
        probed
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("GCP project and location")
    );
    let (tx, _rx) = mpsc::unbounded_channel();
    assert!(f_missing.auth_start(&target, None, tx).await.is_err());

    // 2. gemini-api-key signs in directly via catalog check (no browser/code login) and sets
    //    GEMINI_API_KEY + settings.json auth type.
    let api_key_auth = AntigravityAuthConfig {
        auth_method: AntigravityAuthMethod::GeminiApiKey,
        api_key: "AIza-test-gemini-key".into(),
        ..Default::default()
    };
    let p_key = dir.path().join("p-key");
    let profile_key = AntigravityProfile::new(&p_key, String::new());
    profile_key.prepare(&api_key_auth).unwrap();
    let f_key = AcpEngineFactory::new(Arc::new(Antigravity {
        auth: api_key_auth,
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(agy.clone()),
            profile: profile_key,
            runtime_temp_directory: Some(dir.path().join("tmp-k")),
            base_env: None,
        }),
        ..Antigravity::default()
    }));
    let methods = f_key.auth_methods(&target).await.unwrap();
    assert_eq!(methods[0].id, "gemini-api-key");
    let (tx, mut rx) = mpsc::unbounded_channel();
    f_key.auth_start(&target, None, tx).await.unwrap();
    let done = wait_for_terminal_phase(&mut rx).await;
    assert_eq!(done.phase, ProviderAuthPhase::Succeeded);
    let probed_ready = f_key.probe_instance(&target).await.unwrap();
    assert_eq!(probed_ready.status, ServerProviderState::Ready);
    assert_eq!(
        probed_ready.auth.status,
        ServerProviderAuthStatus::Authenticated
    );
    assert_eq!(
        probed_ready.auth.auth_type.as_deref(),
        Some("gemini-api-key")
    );
    assert_eq!(probed_ready.auth.label.as_deref(), Some("Gemini API key"));

    // 3. agent-platform with API key signs in directly and advertises agent-platform method.
    let platform_auth = AntigravityAuthConfig {
        auth_method: AntigravityAuthMethod::AgentPlatform,
        api_key: "AIza-platform-key".into(),
        gcp_project: "proj-1".into(),
        gcp_location: "us-central1".into(),
        ..Default::default()
    };
    let p_plat = dir.path().join("p-plat");
    let profile_plat = AntigravityProfile::new(&p_plat, String::new());
    profile_plat.prepare(&platform_auth).unwrap();
    let settings_json =
        std::fs::read_to_string(p_plat.join("antigravity-acp/settings.json")).unwrap();
    assert!(settings_json.contains("agent-platform"));
    assert!(settings_json.contains("proj-1"));
    let f_plat = AcpEngineFactory::new(Arc::new(Antigravity {
        auth: platform_auth,
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(agy),
            profile: profile_plat,
            runtime_temp_directory: Some(dir.path().join("tmp-p")),
            base_env: None,
        }),
        ..Antigravity::default()
    }));
    let methods = f_plat.auth_methods(&target).await.unwrap();
    assert_eq!(methods[0].id, "agent-platform");
    let (tx, mut rx) = mpsc::unbounded_channel();
    f_plat.auth_start(&target, None, tx).await.unwrap();
    let done = wait_for_terminal_phase(&mut rx).await;
    assert_eq!(done.phase, ProviderAuthPhase::Succeeded);
}

#[cfg(unix)]
#[tokio::test]
async fn acp_registry_terminal_auth_runs_pty_surfaces_url_accepts_input_and_verifies_session() {
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("fake-terminal-agent");
    let marker = dir.path().join("logged-in.txt");
    let init_log = dir.path().join("init.jsonl");
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "acp" ] && [ "$2" = "login" ]; then
  if [ "$LOGIN_FLOW" != "pty" ]; then
    echo "missing LOGIN_FLOW"
    exit 2
  fi
  if [ ! -t 0 ]; then
    echo "not a tty"
    exit 3
  fi
  printf '\033[32mOpen https://login.example.test/device?code=WXYZ to sign in\033[0m\r\n'
  printf 'Confirm token: '
  IFS= read -r answer
  printf '%s' "$answer" > '{marker}'
  printf 'Logged in!\r\n'
  exit 0
fi
export GOAT_ACP_REQUEST_LOG_PATH='{init_log}'
export GOAT_ACP_AUTH_REQUIRED=1
export GOAT_ACP_AUTH_STATE_PATH='{marker}'
export GOAT_ACP_AUTH_METHODS='[{{"id":"term-login","name":"Terminal sign-in","type":"terminal","args":["login","--interactive"],"env":{{"LOGIN_FLOW":"pty"}}}}]'
exec '{mock}' "$@"
"#,
        marker = marker.display(),
        init_log = init_log.display(),
        mock = MOCK_AGENT,
    );
    write_executable(&agent, &script);

    let flavor = RegistryAgentFlavor::new("fake-term", LaunchCommand::new(&agent, ["acp"]), true);
    let factory = AcpEngineFactory::new(Arc::new(flavor));
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("term-inst"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };

    // 1. Discovery keeps terminal methods on Unix and advertises clientCapabilities.auth.terminal.
    let discovered = sign_in::discover_methods(&factory, &target, dir.path())
        .await
        .unwrap();
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0].kind, "terminal");
    assert_eq!(discovered[0].terminal_args, ["login", "--interactive"]);
    let listed = sign_in::provider_auth_methods(&discovered);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].r#type, ProviderAuthMethodType::Terminal);
    let init_line: Value = serde_json::from_str(
        std::fs::read_to_string(&init_log)
            .unwrap()
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        init_line["params"]["clientCapabilities"]["auth"]["terminal"],
        true
    );

    // 2. Run terminal auth flow: surfaces URL & terminal output, accepts resize + input, verifies session.
    let flows = Arc::new(SignInFlows::default());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let method = discovered[0].clone();
    let cwd = dir.path().to_path_buf();
    let f_clone = factory.clone();
    let t_clone = target.clone();
    let started = flows.start(&target.instance_id, listed, tx, move |flow| async move {
        sign_in::sign_in(&f_clone, &t_clone, &cwd, &method, &flow)
            .await
            .map(|_| ())
    });
    let flow_id = started.flow_id.unwrap();

    // Wait until the PTY has printed the login URL and prompt.
    let mut saw_url = None;
    let mut saw_prompt = false;
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(state) = rx.recv().await {
            if state.phase == ProviderAuthPhase::Waiting {
                if let Some(url) = &state.authorization_url {
                    saw_url = Some(url.clone());
                }
                if let Some(Some(ProviderAuthInteraction::Terminal { output, .. })) =
                    &state.interaction
                    && output.contains("Confirm token:")
                {
                    saw_prompt = true;
                }
                if saw_url.is_some() && saw_prompt {
                    break;
                }
            }
        }
    })
    .await
    .expect("timed out waiting for PTY login URL and prompt");
    assert_eq!(
        saw_url.as_deref(),
        Some("https://login.example.test/device?code=WXYZ")
    );

    // Send terminal resize and confirmation input.
    flows
        .respond(
            target.instance_id.as_str(),
            &flow_id,
            "terminal",
            ProviderAuthResponse::Terminal {
                data: "approved-secret\n".into(),
                size: Some(ProviderAuthTerminalSize {
                    cols: 100,
                    rows: 30,
                }),
            },
        )
        .unwrap();

    let done = wait_for_terminal_phase(&mut rx).await;
    assert_eq!(done.phase, ProviderAuthPhase::Succeeded, "{done:?}");
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "approved-secret");
}

#[cfg(unix)]
#[tokio::test]
async fn acp_registry_terminal_auth_retains_failure_output_and_kills_process_group_on_cancel() {
    let dir = tempfile::tempdir().unwrap();

    // Part A: failing login command retains its terminal output on the Failed state.
    let failing_agent = dir.path().join("failing-term-agent");
    write_executable(
        &failing_agent,
        &format!(
            r#"#!/bin/sh
if [ "$1" = "acp" ] && [ "$2" = "login" ]; then
  printf 'SSO endpoint rejected token\r\n'
  exit 1
fi
export GOAT_ACP_AUTH_METHODS='[{{"id":"term-fail","name":"Terminal","type":"terminal","args":["login"]}}]'
exec '{mock}' "$@"
"#,
            mock = MOCK_AGENT,
        ),
    );
    let factory = AcpEngineFactory::new(Arc::new(RegistryAgentFlavor::new(
        "failing-term",
        LaunchCommand::new(&failing_agent, ["acp"]),
        true,
    )));
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("term-fail-inst"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let methods = sign_in::discover_methods(&factory, &target, dir.path())
        .await
        .unwrap();
    let flows = Arc::new(SignInFlows::default());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let method = methods[0].clone();
    let cwd = dir.path().to_path_buf();
    let f_clone = factory.clone();
    let t_clone = target.clone();
    flows.start(
        &target.instance_id,
        sign_in::provider_auth_methods(&methods),
        tx,
        move |flow| async move {
            sign_in::sign_in(&f_clone, &t_clone, &cwd, &method, &flow)
                .await
                .map(|_| ())
        },
    );
    let failed = wait_for_terminal_phase(&mut rx).await;
    assert_eq!(failed.phase, ProviderAuthPhase::Failed);
    assert_eq!(
        failed.message.as_deref(),
        Some("The provider login command did not finish successfully.")
    );
    match failed.interaction {
        Some(Some(ProviderAuthInteraction::Terminal { output, .. })) => {
            assert!(
                output.contains("SSO endpoint rejected token"),
                "failure output was not retained: {output:?}"
            );
        }
        other => panic!("expected retained terminal interaction on failure, got {other:?}"),
    }

    // Part B: cancelling an active terminal sign-in kills the PTY process group (and its child).
    let ready_fifo = dir.path().join("ready.fifo");
    let held_fifo = dir.path().join("held.fifo");
    for fifo in [&ready_fifo, &held_fifo] {
        let c = std::ffi::CString::new(fifo.display().to_string()).unwrap();
        // SAFETY: valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    }
    let cancel_agent = dir.path().join("cancel-term-agent");
    write_executable(
        &cancel_agent,
        &format!(
            r#"#!/bin/sh
if [ "$1" = "acp" ] && [ "$2" = "login" ]; then
  sh -c 'exec 3>"$1"; echo $$ > "$2"; exec sleep 1000' sh '{held}' '{ready}' &
  printf 'Waiting for cancel...\r\n'
  exec sleep 1000
fi
export GOAT_ACP_AUTH_METHODS='[{{"id":"term-cancel","name":"Terminal","type":"terminal","args":["login"]}}]'
exec '{mock}' "$@"
"#,
            held = held_fifo.display(),
            ready = ready_fifo.display(),
            mock = MOCK_AGENT,
        ),
    );
    let cancel_factory = AcpEngineFactory::new(Arc::new(RegistryAgentFlavor::new(
        "cancel-term",
        LaunchCommand::new(&cancel_agent, ["acp"]),
        true,
    )));
    let cancel_target = ProviderTarget {
        instance_id: ProviderInstanceId::new("term-cancel-inst"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let methods = sign_in::discover_methods(&cancel_factory, &cancel_target, dir.path())
        .await
        .unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let method = methods[0].clone();
    let cwd = dir.path().to_path_buf();
    let f_clone = cancel_factory.clone();
    let t_clone = cancel_target.clone();
    let started = flows.start(
        &cancel_target.instance_id,
        sign_in::provider_auth_methods(&methods),
        tx,
        move |flow| async move {
            sign_in::sign_in(&f_clone, &t_clone, &cwd, &method, &flow)
                .await
                .map(|_| ())
        },
    );
    let held_reader = {
        let held = held_fifo.clone();
        tokio::task::spawn_blocking(move || std::fs::File::open(held).unwrap())
    };
    let pid_text =
        tokio::task::spawn_blocking(move || std::fs::read_to_string(ready_fifo).unwrap())
            .await
            .unwrap();
    let child_pid: i32 = pid_text.trim().parse().unwrap();
    let mut reader = held_reader.await.unwrap();
    wait_for_phase(&mut rx, ProviderAuthPhase::Waiting).await;

    flows
        .cancel(
            cancel_target.instance_id.as_str(),
            started.flow_id.as_deref().unwrap(),
        )
        .unwrap();

    let eof = tokio::task::spawn_blocking(move || {
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut buf).unwrap();
    });
    if tokio::time::timeout(Duration::from_secs(10), eof)
        .await
        .is_err()
    {
        // SAFETY: cleanup fallback if test fails.
        unsafe { libc::kill(child_pid, libc::SIGKILL) };
        panic!("terminal auth child {child_pid} survived cancel");
    }
}

/// Review P1: when the PTY leader exits on SIGTERM while a grandchild traps SIGTERM and holds
/// stdout open, cancelling the flow still sends SIGKILL to the process group before reaping the
/// leader so the grandchild and PTY reader do not leak.
#[cfg(unix)]
#[tokio::test]
async fn acp_registry_terminal_auth_cancel_kills_sigterm_trapping_grandchild() {
    let dir = tempfile::tempdir().unwrap();
    let ready_fifo = dir.path().join("ready.fifo");
    let held_fifo = dir.path().join("held.fifo");
    for fifo in [&ready_fifo, &held_fifo] {
        let c = std::ffi::CString::new(fifo.display().to_string()).unwrap();
        // SAFETY: valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    }
    let agent = dir.path().join("sigterm-trap-term-agent");
    write_executable(
        &agent,
        &format!(
            r#"#!/bin/sh
if [ "$1" = "acp" ] && [ "$2" = "login" ]; then
  # Grandchild traps SIGTERM, keeps PTY stdout and held.fifo open, and reports its PID.
  sh -c 'trap "" TERM; exec 3>"$1"; echo $$ > "$2"; while :; do sleep 1; done' sh '{held}' '{ready}' &
  printf 'Waiting for cancel with SIGTERM-trapping grandchild...\r\n'
  # Leader exits cleanly on SIGTERM (does NOT trap SIGTERM).
  exec sleep 1000
fi
export GOAT_ACP_AUTH_METHODS='[{{"id":"term-trap","name":"Terminal","type":"terminal","args":["login"]}}]'
exec '{mock}' "$@"
"#,
            held = held_fifo.display(),
            ready = ready_fifo.display(),
            mock = MOCK_AGENT,
        ),
    );
    let factory = AcpEngineFactory::new(Arc::new(RegistryAgentFlavor::new(
        "trap-term",
        LaunchCommand::new(&agent, ["acp"]),
        true,
    )));
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("term-trap-inst"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let methods = sign_in::discover_methods(&factory, &target, dir.path())
        .await
        .unwrap();
    let flows = Arc::new(SignInFlows::default());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let method = methods[0].clone();
    let cwd = dir.path().to_path_buf();
    let f_clone = factory.clone();
    let t_clone = target.clone();
    let started = flows.start(
        &target.instance_id,
        sign_in::provider_auth_methods(&methods),
        tx,
        move |flow| async move {
            sign_in::sign_in(&f_clone, &t_clone, &cwd, &method, &flow)
                .await
                .map(|_| ())
        },
    );
    let held_reader = {
        let held = held_fifo.clone();
        tokio::task::spawn_blocking(move || std::fs::File::open(held).unwrap())
    };
    // Prove the grandchild started and installed its SIGTERM trap before arming cancel/deadline.
    let pid_text =
        tokio::task::spawn_blocking(move || std::fs::read_to_string(ready_fifo).unwrap())
            .await
            .unwrap();
    let grandchild_pid: i32 = pid_text.trim().parse().unwrap();
    let mut reader = held_reader.await.unwrap();
    wait_for_phase(&mut rx, ProviderAuthPhase::Waiting).await;

    flows
        .cancel(
            target.instance_id.as_str(),
            started.flow_id.as_deref().unwrap(),
        )
        .unwrap();

    let eof = tokio::task::spawn_blocking(move || {
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut buf).unwrap();
    });
    if tokio::time::timeout(Duration::from_secs(10), eof)
        .await
        .is_err()
    {
        // SAFETY: cleanup fallback if test fails.
        unsafe { libc::kill(grandchild_pid, libc::SIGKILL) };
        panic!("SIGTERM-trapping grandchild {grandchild_pid} survived terminal auth cancel");
    }
}

/// Review P2: Grok API key verification must fail closed on 3xx redirects without following them
/// or forwarding the Bearer token to another host.
#[tokio::test]
async fn grok_verify_api_key_refuses_redirects_without_following() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let target_hit = Arc::new(AtomicBool::new(false));
    let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_addr = target_listener.local_addr().unwrap();
    let hit_clone = Arc::clone(&target_hit);
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = target_listener.accept().await {
            hit_clone.store(true, Ordering::SeqCst);
            let _ = sock
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await;
        }
    });

    let redirect_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect_addr = redirect_listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = redirect_listener.accept().await {
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/v1/models\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let auth = Arc::new(
        GrokAuth::new(dir.path().join("providers/grok"))
            .with_verify_endpoint(format!("http://{redirect_addr}/v1/models")),
    );
    let factory = AcpEngineFactory::new(Arc::new(Grok {
        stored_api_key: Some(auth.stored_key_reader("grok")),
        auth: Some(Arc::clone(&auth)),
        ..Grok::default()
    }));
    let target = blank_grok_target("grok");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let started = factory.auth_start(&target, None, tx).await.unwrap();
    wait_for_phase(&mut rx, ProviderAuthPhase::Waiting).await;
    factory
        .auth_respond(
            &target,
            started.flow_id.as_deref().unwrap(),
            API_KEY_METHOD_ID,
            ProviderAuthResponse::Credentials {
                values: BTreeMap::from([(API_KEY_FIELD.to_owned(), "xai-secret-token".to_owned())]),
            },
        )
        .await
        .unwrap();
    let failed = wait_for_terminal_phase(&mut rx).await;
    assert_eq!(failed.phase, ProviderAuthPhase::Failed);
    assert_eq!(
        failed.message.as_deref(),
        Some("Could not verify the Grok API key. Try again.")
    );
    assert!(
        !target_hit.load(Ordering::SeqCst),
        "redirect target must never be contacted"
    );
    assert!(!auth.has_key("grok"));
}
