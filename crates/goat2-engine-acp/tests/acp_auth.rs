//! End-to-end ACP auth tests: Grok xAI key sign-in/logout, Antigravity auth/logout, and
//! Unix PTY terminal auth (all offline via local loopback mocks).

#[cfg(unix)]
#[path = "support/script.rs"]
mod test_script;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    CredentialOwner, EngineConfig, ModelSelection, ProviderAuthInteraction as Interaction,
    ProviderAuthMethodType as MethodType, ProviderAuthPhase as Phase, ProviderAuthResponse as Resp,
    ProviderAuthState, ProviderInstanceId, RuntimeMode,
};
use goat2_engine_acp::AcpEngineFactory;
use goat2_engine_acp::agents::grok::Grok;
use goat2_engine_acp::agents::grok_auth::{GROK_API_KEY_ENV, GrokAuth};
use goat2_engine_acp::agents::grok_sign_in::{
    API_KEY_FIELD, API_KEY_METHOD_ID, LEGACY_SUB_OAUTH_METHOD_ID, UNIFIED_OAUTH_METHOD_ID,
};
use goat2_engine_api::{EngineFactory, LaunchSpec, McpEndpoint, ProviderTarget, SessionSpec};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

#[cfg(unix)]
use {
    goat2_contracts::{
        ProviderAuthTerminalSize, ServerProviderAuthStatus as AuthSt, ServerProviderState as State,
    },
    goat2_engine_acp::{
        LaunchCommand,
        agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch},
        agents::antigravity_auth::{
            AntigravityAuthConfig, AntigravityAuthMethod as AgyMethod, AntigravityProfile,
        },
        flavor::ObservedAccount,
        probe::registry::ProbeAuthMethod,
        registry::RegistryAgentFlavor,
        sign_in::{self, SignInFlows},
    },
    goat2_engine_api::EngineError,
    test_script::write_script,
};

const TEST_BRIDGE: &str = "/goat2-test/bin/goat2-acp-mcp-bridge";
const MOCK_AGENT: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");

async fn start_mock_xai_server(valid_key: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let expected_auth = format!("authorization: bearer {valid_key}");
        while let Ok((mut sock, _)) = listener.accept().await {
            let expected = expected_auth.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let ok = String::from_utf8_lossy(&buf[..n])
                    .lines()
                    .any(|l| l.trim().eq_ignore_ascii_case(&expected));
                // 401 body includes a marker to verify GOAT never leaks upstream bodies into errors.
                let resp = if ok {
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"data\":[]}"
                } else {
                    "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nContent-Length: 32\r\nConnection: close\r\n\r\ninvalid key echoed xai-bad-secret"
                };
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    format!("http://{addr}/v1/models")
}

async fn spawn_http_once(
    handler: impl FnOnce() -> String + Send + 'static,
) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let _ = sock.read(&mut [0u8; 2048]).await;
            let _ = sock.write_all(handler().as_bytes()).await;
        }
    });
    addr
}

async fn wait_for_auth(
    rx: &mut mpsc::UnboundedReceiver<ProviderAuthState>,
    pred: impl Fn(&ProviderAuthState) -> bool,
    what: &str,
) -> ProviderAuthState {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(state) = rx.recv().await {
            if pred(&state) {
                return state;
            }
        }
        panic!("auth stream closed before {what}");
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

async fn wait_for_phase(
    rx: &mut mpsc::UnboundedReceiver<ProviderAuthState>,
    want: Phase,
) -> ProviderAuthState {
    wait_for_auth(rx, |s| s.phase == want, &format!("{want:?}")).await
}

async fn wait_for_terminal(
    rx: &mut mpsc::UnboundedReceiver<ProviderAuthState>,
) -> ProviderAuthState {
    wait_for_auth(
        rx,
        |s| matches!(s.phase, Phase::Succeeded | Phase::Failed | Phase::Cancelled),
        "terminal phase",
    )
    .await
}

#[cfg(unix)]
fn file_mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn provider_target(instance_id: &str, launch: Option<LaunchSpec>) -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::new(instance_id),
        launch,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

fn grok_target(instance_id: &str, key: &str) -> ProviderTarget {
    // Explicit blank XAI_API_KEY masks any host env var.
    let env = BTreeMap::from([(GROK_API_KEY_ENV.to_owned(), key.to_owned())]);
    provider_target(
        instance_id,
        Some(LaunchSpec {
            binary: None,
            args: vec![],
            env,
        }),
    )
}

fn grok_factory(dir: &Path, endpoint: String) -> (AcpEngineFactory, Arc<GrokAuth>, PathBuf) {
    let creds_dir = dir.join("providers/grok");
    let auth = Arc::new(GrokAuth::new(creds_dir.clone()).with_verify_endpoint(endpoint));
    let flavor = Grok {
        stored_api_key: Some(auth.stored_key_reader("grok")),
        auth: Some(Arc::clone(&auth)),
        ..Grok::default()
    };
    let factory = AcpEngineFactory::new(Arc::new(flavor)).with_mcp_bridge(
        goat2_engine_acp::McpBridgeCommand::new(TEST_BRIDGE, Vec::<String>::new()),
    );
    (factory, auth, creds_dir)
}

async fn submit_grok_key(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    method: Option<String>,
    key: &str,
) -> (ProviderAuthState, ProviderAuthState, ProviderAuthState) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let started = factory.auth_start(target, method, tx).await.unwrap();
    let flow_id = started.flow_id.clone().unwrap();
    let waiting = wait_for_phase(&mut rx, Phase::Waiting).await;
    let values = BTreeMap::from([(API_KEY_FIELD.to_owned(), key.to_owned())]);
    factory
        .auth_respond(
            target,
            &flow_id,
            API_KEY_METHOD_ID,
            Resp::Credentials { values },
        )
        .await
        .unwrap();
    (started, waiting, wait_for_terminal(&mut rx).await)
}

#[tokio::test]
async fn grok_sign_in_verifies_key_stores_0600_injects_into_session_and_logout_removes_it() {
    let (valid_key, bad_key) = ("xai-valid-test-key-999", "xai-bad-secret");
    let dir = tempfile::tempdir().unwrap();
    let (factory, auth, _creds_dir) =
        grok_factory(dir.path(), start_mock_xai_server(valid_key).await);

    assert!(factory.setup().can_authenticate);
    let target = grok_target("grok", "");
    let methods = factory.auth_methods(&target).await.unwrap();
    assert_eq!(
        methods.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        [
            API_KEY_METHOD_ID,
            UNIFIED_OAUTH_METHOD_ID,
            LEGACY_SUB_OAUTH_METHOD_ID
        ]
    );
    assert_eq!(methods[0].r#type, MethodType::Credentials);

    // 1. Invalid key is rejected without saving or leaking.
    let (started, waiting, failed) =
        submit_grok_key(&factory, &target, Some(API_KEY_METHOD_ID.into()), bad_key).await;
    assert_eq!(started.credential_owner, Some(CredentialOwner::Goat2));
    let Some(Some(Interaction::Credentials { id, fields })) = waiting.interaction else {
        panic!("expected credentials interaction");
    };
    assert_eq!(id, API_KEY_METHOD_ID);
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].name, API_KEY_FIELD);
    assert!(fields[0].secret);
    assert_eq!(failed.phase, Phase::Failed);
    let msg = failed.message.as_deref().unwrap_or_default();
    assert_eq!(msg, "Could not verify the Grok API key. Try again.");
    assert!(!msg.contains(bad_key), "key leaked into error: {msg}");
    assert!(!auth.has_key("grok"));

    // 2. Valid key succeeds, trims whitespace, writes 0600 file in 0700 dir, never leaks in Debug.
    let (_, _, done) = submit_grok_key(&factory, &target, None, &format!("  {valid_key}  ")).await;
    assert_eq!(done.phase, Phase::Succeeded);
    assert_eq!(auth.read_key("grok").as_deref(), Some(valid_key));
    assert!(!auth.has_key("grok-work"), "keys are isolated per instance");
    let key_path = auth.credential_path("grok");
    #[cfg(unix)]
    {
        assert_eq!(file_mode(&_creds_dir), 0o700);
        assert_eq!(file_mode(&key_path), 0o600);
    }
    assert!(!format!("{auth:?}").contains(valid_key));

    // 3. Stored key is injected into a Grok session and selects xai.api_key.
    let (env_log, req_log) = (
        dir.path().join("env.json"),
        dir.path().join("requests.jsonl"),
    );
    let env = BTreeMap::from(
        [
            (GROK_API_KEY_ENV, ""),
            ("GOAT_ACP_ENV_LOG_PATH", env_log.to_str().unwrap()),
            ("GOAT_ACP_ENV_LOG_NAMES", GROK_API_KEY_ENV),
            ("GOAT_ACP_REQUEST_LOG_PATH", req_log.to_str().unwrap()),
            ("GOAT_ACP_AUTH_REQUIRED", "1"),
            ("GOAT_ACP_AUTH_METHODS", r#"[{"id":"xai.api_key","name":"xAI API key"},{"id":"cached_token","name":"Grok account"}]"#),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned())),
    );
    let spec = SessionSpec {
        instance: Some(provider_target(
            "grok",
            Some(LaunchSpec {
                binary: Some(MOCK_AGENT.into()),
                args: vec![],
                env,
            }),
        )),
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
                cwd: dir.path().to_string_lossy().into(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "fake".into(),
            },
        )
    };
    factory
        .start(spec)
        .await
        .expect("grok session starts")
        .session
        .shutdown()
        .await;
    let seen: Value = serde_json::from_str(&std::fs::read_to_string(&env_log).unwrap()).unwrap();
    assert_eq!(seen[GROK_API_KEY_ENV], valid_key);
    let auth_method = std::fs::read_to_string(&req_log)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|m| m["method"] == "authenticate")
        .and_then(|m| m["params"]["methodId"].as_str().map(str::to_owned));
    assert_eq!(auth_method.as_deref(), Some("xai.api_key"));

    // 4. Env-provided XAI_API_KEY blocks saving a new key and logout.
    let env_target = grok_target("grok-env", "xai-from-env");
    let err = factory
        .auth_start(&env_target, None, mpsc::unbounded_channel().0)
        .await
        .unwrap_err();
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
    assert_eq!(logged_out.phase, Phase::Idle);
    assert_eq!(logged_out.message.as_deref(), Some("Signed out."));
    assert!(!auth.has_key("grok"));
    assert!(!key_path.exists());
}

#[tokio::test]
async fn grok_verify_api_key_refuses_redirects_without_following() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let target_hit = Arc::new(AtomicBool::new(false));
    let hit = Arc::clone(&target_hit);
    let target_addr = spawn_http_once(move || {
        hit.store(true, Ordering::SeqCst);
        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".into()
    })
    .await;
    let redirect_addr = spawn_http_once(move || {
        format!("HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/v1/models\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    })
    .await;

    let dir = tempfile::tempdir().unwrap();
    let (factory, auth, _) = grok_factory(dir.path(), format!("http://{redirect_addr}/v1/models"));
    let (_, _, failed) =
        submit_grok_key(&factory, &grok_target("grok", ""), None, "xai-secret-token").await;
    assert_eq!(failed.phase, Phase::Failed);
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

#[cfg(unix)]
fn setup_agy_cli(dir: &Path, advertise_logout: bool) -> (PathBuf, PathBuf) {
    let (agy, req_log) = (dir.join("agy"), dir.join("requests.jsonl"));
    let logout = if advertise_logout {
        "export GOAT_ACP_LOGOUT=1\n"
    } else {
        ""
    };
    write_script(
        &agy,
        &format!(
            "#!/bin/sh\nexport GOAT_ACP_ANTIGRAVITY=1\nexport GOAT_ACP_AGENT_VERSION=1.5.2\nexport GOAT_ACP_REQUEST_LOG_PATH='{}'\n{logout}exec '{MOCK_AGENT}' \"$@\"\n",
            req_log.display(),
        ),
    );
    (agy, req_log)
}

#[cfg(unix)]
fn agy_flavor(agy: &Path, dir: &Path, tag: &str, auth: AntigravityAuthConfig) -> Antigravity {
    let profile = AntigravityProfile::new(&dir.join(format!("p-{tag}")), String::new());
    profile.prepare(&auth).unwrap();
    Antigravity {
        auth,
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(agy.to_path_buf()),
            profile,
            runtime_temp_directory: Some(dir.join(format!("tmp-{tag}"))),
            base_env: None,
        }),
        ..Antigravity::default()
    }
}

#[cfg(unix)]
fn agy_factory(agy: &Path, dir: &Path, tag: &str, auth: AntigravityAuthConfig) -> AcpEngineFactory {
    AcpEngineFactory::new(Arc::new(agy_flavor(agy, dir, tag, auth)))
}

#[cfg(unix)]
fn agy_target(agy: &Path) -> ProviderTarget {
    provider_target(
        "antigravity",
        Some(LaunchSpec {
            binary: Some(agy.to_path_buf()),
            args: vec![],
            env: BTreeMap::new(),
        }),
    )
}

#[cfg(unix)]
async fn assert_direct_agy_sign_in(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    method_id: &str,
) {
    assert_eq!(factory.auth_methods(target).await.unwrap()[0].id, method_id);
    let (tx, mut rx) = mpsc::unbounded_channel();
    factory.auth_start(target, None, tx).await.unwrap();
    assert_eq!(wait_for_terminal(&mut rx).await.phase, Phase::Succeeded);
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_logout_calls_acp_logout_and_marks_profile_signed_out() {
    let dir = tempfile::tempdir().unwrap();
    let (agy, req_log) = setup_agy_cli(dir.path(), true);

    let profile_dir = dir.path().join("p-main");
    let flavor = agy_flavor(&agy, dir.path(), "main", AntigravityAuthConfig::default());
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

    let state = AcpEngineFactory::new(Arc::new(flavor))
        .auth_logout(&agy_target(&agy))
        .await
        .unwrap();
    assert_eq!(state.phase, Phase::Idle);
    assert_eq!(state.message.as_deref(), Some("Signed out of Google."));
    assert_eq!(state.credential_owner, Some(CredentialOwner::Provider));
    assert_eq!(
        accounts.observed(&profile_dir),
        Some(ObservedAccount::SignedOut)
    );
    let logged = std::fs::read_to_string(&req_log).unwrap();
    assert!(logged.contains("\"method\":\"logout\""), "{logged}");
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_logout_refuses_when_agent_lacks_logout_capability() {
    let dir = tempfile::tempdir().unwrap();
    let (agy, _) = setup_agy_cli(dir.path(), false);
    let factory = agy_factory(&agy, dir.path(), "main", AntigravityAuthConfig::default());
    assert_eq!(
        factory.auth_logout(&agy_target(&agy)).await.unwrap_err(),
        EngineError::Unavailable(
            "This Antigravity version does not support sign-out. Update the provider.".into()
        )
    );
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_four_auth_modes_configure_profile_probe_and_direct_credential_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let (agy, _) = setup_agy_cli(dir.path(), true);
    let target = agy_target(&agy);

    // 1. oauth-business without GCP project/location reports config issue.
    let f_missing = agy_factory(
        &agy,
        dir.path(),
        "missing",
        AntigravityAuthConfig {
            auth_method: AgyMethod::OauthBusiness,
            ..Default::default()
        },
    );
    let probed = f_missing.probe_instance(&target).await.unwrap();
    assert_eq!(probed.status, State::Error);
    assert!(
        probed
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("GCP project and location")
    );
    assert!(
        f_missing
            .auth_start(&target, None, mpsc::unbounded_channel().0)
            .await
            .is_err()
    );

    // 2. gemini-api-key signs in directly via catalog check.
    let f_key = agy_factory(
        &agy,
        dir.path(),
        "key",
        AntigravityAuthConfig {
            auth_method: AgyMethod::GeminiApiKey,
            api_key: "AIza-test-gemini-key".into(),
            ..Default::default()
        },
    );
    assert_direct_agy_sign_in(&f_key, &target, "gemini-api-key").await;
    let ready = f_key.probe_instance(&target).await.unwrap();
    assert_eq!(ready.status, State::Ready);
    assert_eq!(ready.auth.status, AuthSt::Authenticated);
    assert_eq!(ready.auth.auth_type.as_deref(), Some("gemini-api-key"));
    assert_eq!(ready.auth.label.as_deref(), Some("Gemini API key"));

    // 3. agent-platform with API key writes settings.json and signs in directly.
    let f_plat = agy_factory(
        &agy,
        dir.path(),
        "plat",
        AntigravityAuthConfig {
            auth_method: AgyMethod::AgentPlatform,
            api_key: "AIza-platform-key".into(),
            gcp_project: "proj-1".into(),
            gcp_location: "us-central1".into(),
            ..Default::default()
        },
    );
    let settings =
        std::fs::read_to_string(dir.path().join("p-plat/antigravity-acp/settings.json")).unwrap();
    assert!(settings.contains("agent-platform"));
    assert!(settings.contains("proj-1"));
    assert_direct_agy_sign_in(&f_plat, &target, "agent-platform").await;
}

#[cfg(unix)]
async fn launch_terminal_flow(
    dir: &Path,
    name: &str,
    script: &str,
) -> (
    Arc<SignInFlows>,
    ProviderAuthState,
    mpsc::UnboundedReceiver<ProviderAuthState>,
    Vec<ProbeAuthMethod>,
) {
    let agent = dir.join(format!("{name}-agent"));
    write_script(&agent, script);
    let factory = AcpEngineFactory::new(Arc::new(RegistryAgentFlavor::new(
        name,
        LaunchCommand::new(&agent, ["acp"]),
        true,
    )));
    let target = provider_target(&format!("{name}-inst"), None);
    let methods = sign_in::discover_methods(&factory, &target, dir)
        .await
        .unwrap();
    let flows = Arc::new(SignInFlows::default());
    let (tx, rx) = mpsc::unbounded_channel();
    let (method, cwd, f_c, t_c) = (
        methods[0].clone(),
        dir.to_path_buf(),
        factory.clone(),
        target.clone(),
    );
    let started = flows.start(
        &target.instance_id,
        sign_in::provider_auth_methods(&methods),
        tx,
        move |flow| async move {
            sign_in::sign_in(&f_c, &t_c, &cwd, &method, &flow)
                .await
                .map(|_| ())
        },
    );
    (flows, started, rx, methods)
}

#[cfg(unix)]
async fn assert_terminal_cancel_kills_process_group(
    dir: &Path,
    name: &str,
    grandchild_cmd: &str,
    label: &str,
) {
    let (ready_fifo, held_fifo) = (
        dir.join(format!("{name}-ready.fifo")),
        dir.join(format!("{name}-held.fifo")),
    );
    for fifo in [&ready_fifo, &held_fifo] {
        let c = std::ffi::CString::new(fifo.display().to_string()).unwrap();
        // SAFETY: valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    }
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = acp ] && [ \"$2\" = login ]; then\n  sh -c '{grandchild_cmd}' sh '{}' '{}' &\n  printf 'Waiting for cancel...\\r\\n'\n  exec sleep 1000\nfi\nexport GOAT_ACP_AUTH_METHODS='[{{\"id\":\"term-{name}\",\"name\":\"Terminal\",\"type\":\"terminal\",\"args\":[\"login\"]}}]'\nexec '{MOCK_AGENT}' \"$@\"\n",
        held_fifo.display(),
        ready_fifo.display(),
    );
    let (flows, started, mut rx, _) = launch_terminal_flow(dir, name, &script).await;
    let held_reader = tokio::task::spawn_blocking(move || std::fs::File::open(held_fifo).unwrap());
    let child_pid: i32 =
        tokio::task::spawn_blocking(move || std::fs::read_to_string(ready_fifo).unwrap())
            .await
            .unwrap()
            .trim()
            .parse()
            .unwrap();
    let mut reader = held_reader.await.unwrap();
    wait_for_phase(&mut rx, Phase::Waiting).await;

    flows
        .cancel(&format!("{name}-inst"), started.flow_id.as_deref().unwrap())
        .unwrap();

    let eof = tokio::task::spawn_blocking(move || {
        std::io::Read::read_to_end(&mut reader, &mut Vec::new()).unwrap();
    });
    if tokio::time::timeout(Duration::from_secs(10), eof)
        .await
        .is_err()
    {
        // SAFETY: cleanup fallback if test fails.
        unsafe { libc::kill(child_pid, libc::SIGKILL) };
        panic!("{label} {child_pid} survived terminal auth cancel");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn acp_registry_terminal_auth_runs_pty_surfaces_url_accepts_input_and_verifies_session() {
    let dir = tempfile::tempdir().unwrap();
    let (marker, init_log) = (
        dir.path().join("logged-in.txt"),
        dir.path().join("init.jsonl"),
    );
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = acp ] && [ \"$2\" = login ]; then\n  [ \"$LOGIN_FLOW\" = pty ] || {{ echo missing LOGIN_FLOW; exit 2; }}\n  [ -t 0 ] || {{ echo not a tty; exit 3; }}\n  printf '\\033[32mOpen https://login.example.test/device?code=WXYZ to sign in\\033[0m\\r\\n'\n  printf 'Confirm token: '\n  IFS= read -r answer\n  printf '%s' \"$answer\" > '{}'\n  printf 'Logged in!\\r\\n'\n  exit 0\nfi\nexport GOAT_ACP_REQUEST_LOG_PATH='{}'\nexport GOAT_ACP_AUTH_REQUIRED=1\nexport GOAT_ACP_AUTH_STATE_PATH='{}'\nexport GOAT_ACP_AUTH_METHODS='[{{\"id\":\"term-login\",\"name\":\"Terminal sign-in\",\"type\":\"terminal\",\"args\":[\"login\",\"--interactive\"],\"env\":{{\"LOGIN_FLOW\":\"pty\"}}}}]'\nexec '{MOCK_AGENT}' \"$@\"\n",
        marker.display(),
        init_log.display(),
        marker.display(),
    );

    let (flows, started, mut rx, discovered) =
        launch_terminal_flow(dir.path(), "fake-term", &script).await;
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0].kind, "terminal");
    assert_eq!(discovered[0].terminal_args, ["login", "--interactive"]);
    let listed = sign_in::provider_auth_methods(&discovered);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].r#type, MethodType::Terminal);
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

    let flow_id = started.flow_id.unwrap();
    let (mut saw_url, mut saw_prompt) = (None, false);
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(st) = rx.recv().await {
            if st.phase == Phase::Waiting {
                saw_url = saw_url.take().or(st.authorization_url);
                if matches!(&st.interaction, Some(Some(Interaction::Terminal { output, .. })) if output.contains("Confirm token:")) {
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

    flows
        .respond(
            "fake-term-inst",
            &flow_id,
            "terminal",
            Resp::Terminal {
                data: "approved-secret\n".into(),
                size: Some(ProviderAuthTerminalSize {
                    cols: 100,
                    rows: 30,
                }),
            },
        )
        .unwrap();

    let done = wait_for_terminal(&mut rx).await;
    assert_eq!(done.phase, Phase::Succeeded, "{done:?}");
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "approved-secret");
}

#[cfg(unix)]
#[tokio::test]
async fn acp_registry_terminal_auth_retains_failure_output_and_kills_process_group_on_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = acp ] && [ \"$2\" = login ]; then\n  printf 'SSO endpoint rejected token\\r\\n'\n  exit 1\nfi\nexport GOAT_ACP_AUTH_METHODS='[{{\"id\":\"term-fail\",\"name\":\"Terminal\",\"type\":\"terminal\",\"args\":[\"login\"]}}]'\nexec '{MOCK_AGENT}' \"$@\"\n"
    );
    let (_flows, _, mut rx, _) = launch_terminal_flow(dir.path(), "failing-term", &script).await;
    let failed = wait_for_terminal(&mut rx).await;
    assert_eq!(failed.phase, Phase::Failed);
    assert_eq!(
        failed.message.as_deref(),
        Some("The provider login command did not finish successfully.")
    );
    let Some(Some(Interaction::Terminal { output, .. })) = failed.interaction else {
        panic!("expected retained terminal interaction on failure");
    };
    assert!(
        output.contains("SSO endpoint rejected token"),
        "failure output not retained: {output:?}"
    );

    assert_terminal_cancel_kills_process_group(
        dir.path(),
        "cancel-term",
        r#"exec 3>"$1"; echo $$ > "$2"; exec sleep 1000"#,
        "terminal auth child",
    )
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn acp_registry_terminal_auth_cancel_kills_sigterm_trapping_grandchild() {
    let dir = tempfile::tempdir().unwrap();
    // Leader exits on SIGTERM while grandchild traps SIGTERM and holds held.fifo open.
    assert_terminal_cancel_kills_process_group(
        dir.path(),
        "trap-term",
        r#"trap "" TERM; exec 3>"$1"; echo $$ > "$2"; while :; do sleep 1; done"#,
        "SIGTERM-trapping grandchild",
    )
    .await;
}
