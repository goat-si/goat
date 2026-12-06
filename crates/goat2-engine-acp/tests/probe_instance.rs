//! `EngineFactory::probe_instance` and per-instance homes through the real factory with the fake agent:
//! an instance's launch settings apply to its probe as `SessionSpec.launch` applies to its sessions,
//! and an instance's private home holds the per-account state the driver keeps (the Antigravity
//! profile), for probes and sessions alike.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{
    EngineConfig, ModelSelection, ProviderInstanceId, RuntimeMode, ServerProviderAuthStatus,
    ServerProviderState,
};
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityInstallation, AntigravityLaunch,
};
use goat2_engine_acp::agents::antigravity_auth::AntigravityProfile;
use goat2_engine_acp::agents::grok::Grok;
use goat2_engine_acp::probe::ProbeConfig;
use goat2_engine_acp::registry::RegistryAgentFlavor;
use goat2_engine_acp::{AcpEngineFactory, LaunchCommand};
use goat2_engine_api::{EngineFactory, LaunchSpec, McpEndpoint, ProviderTarget, SessionSpec};
use serde_json::Value;

const MOCK: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");

fn launch(binary: Option<&str>, env: &[(&str, &str)]) -> LaunchSpec {
    LaunchSpec {
        binary: binary.map(PathBuf::from),
        args: Vec::new(),
        env: env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<BTreeMap<_, _>>(),
    }
}

fn target(launch: Option<LaunchSpec>, home: Option<&Path>) -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::new("second"),
        launch,
        home: home.map(Path::to_path_buf),
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

fn antigravity(executable: &str, profile: &Path) -> Antigravity {
    Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(PathBuf::from(executable)),
            profile: AntigravityProfile::new(profile, "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Default::default()
    }
}

#[cfg(unix)]
#[path = "support/script.rs"]
mod script;
#[cfg(unix)]
use script::write_script;

/// The instance's binary replaces the factory's, and its variables go over the factory's probe
/// launch: the factory's own probe (no instance) still finds nothing.
#[tokio::test]
async fn the_instance_launch_applies_to_a_cli_probe() {
    let dir = tempfile::tempdir().unwrap();
    let factory = AcpEngineFactory::new(Arc::new(Grok {
        binary_path: Some("/goat2-no/grok".into()),
        ..Default::default()
    }))
    .with_probe_config(ProbeConfig {
        cwd: Some(dir.path().to_path_buf()),
        launch: Some(launch(
            None,
            &[
                ("GOAT_ACP_MOCK_CLI", "1"),
                ("GOAT_ACP_MOCK_CLI_VERSION", "grok 1.0.1"),
                (
                    "GOAT_ACP_MOCK_CLI_MODELS",
                    "You are logged in.\n  * grok-build (default)",
                ),
            ],
        )),
        ..Default::default()
    });
    let own = factory.probe().await.unwrap();
    assert!(!own.installed, "{own:?}");

    let instance = factory
        .probe_instance(&target(
            Some(launch(
                Some(MOCK),
                &[("GOAT_ACP_MOCK_CLI_VERSION", "grok 1.0.52")],
            )),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(instance.status, ServerProviderState::Ready, "{instance:?}");
    assert_eq!(instance.version.as_deref(), Some("1.0.52"));
}

/// A registry agent's probe session starts the instance's program with its variables.
#[tokio::test]
async fn the_instance_launch_applies_to_a_probe_session() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let factory = AcpEngineFactory::new(Arc::new(RegistryAgentFlavor::new(
        "mock",
        LaunchCommand::new("/goat2-no/agent", Vec::<String>::new()),
        false,
    )))
    .with_probe_config(ProbeConfig {
        cwd: Some(dir.path().to_path_buf()),
        ..Default::default()
    });
    let result = factory
        .probe_instance(&target(
            Some(launch(
                Some(MOCK),
                &[("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap())],
            )),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(result.status, ServerProviderState::Ready, "{result:?}");
    assert_eq!(result.binary_path.as_deref(), Some(MOCK));
    assert!(
        std::fs::read_to_string(&log)
            .unwrap()
            .contains("\"initialize\"")
    );
}

/// An Antigravity instance's profile is prepared in its home (private folders, the sign-in
/// method in settings.json), never in the default profile, and the result names no home.
#[tokio::test]
async fn an_antigravity_probe_uses_the_instance_home() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("default-profile");
    let home = dir.path().join("second-home");
    std::fs::create_dir_all(&home).unwrap();
    let factory = AcpEngineFactory::new(Arc::new(antigravity(MOCK, &base)));
    let result = factory
        .probe_instance(&target(None, Some(&home)))
        .await
        .unwrap();
    assert!(result.installed, "{result:?}");
    assert_eq!(result.binary_path.as_deref(), Some(MOCK));
    let settings = std::fs::read_to_string(home.join("antigravity-acp/settings.json")).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&settings).unwrap()["auth"]["type"],
        "oauth-personal"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&home), 0o700);
        assert_eq!(mode(&home.join("antigravity-acp")), 0o700);
    }
    assert!(!base.exists(), "the default profile is left alone");
    let shown = format!("{result:?}");
    assert!(!shown.contains(home.to_str().unwrap()), "{shown}");
}

/// A session of that instance runs the agent with the profile in its home.
#[tokio::test]
async fn an_antigravity_session_uses_the_instance_home() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("default-profile");
    let home = dir.path().join("second-home");
    let cwd = dir.path().join("work");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    let env_log = dir.path().join("env.json");
    let argv_log = dir.path().join("argv.json");
    let factory = AcpEngineFactory::new(Arc::new(antigravity("agy", &base)));
    let spec = SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: "t".into(),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: "second".into(),
            model_selection: ModelSelection {
                instance_id: "second".into(),
                model: "default".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
        instance: Some(target(
            Some(launch(
                Some(MOCK),
                &[
                    ("GOAT_ACP_ANTIGRAVITY", "1"),
                    ("GOAT_ACP_ENV_LOG_PATH", env_log.to_str().unwrap()),
                    ("GOAT_ACP_ENV_LOG_NAMES", "GEMINI_HOME"),
                    ("GOAT_ACP_ARGV_LOG_PATH", argv_log.to_str().unwrap()),
                ],
            )),
            Some(&home),
        )),
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
    };
    let handle = factory.start(spec).await.expect("the session starts");
    handle.session.shutdown().await;
    let env: Value = serde_json::from_str(&std::fs::read_to_string(&env_log).unwrap()).unwrap();
    assert_eq!(env["GEMINI_HOME"], home.to_str().unwrap());
    let argv: Value = serde_json::from_str(&std::fs::read_to_string(&argv_log).unwrap()).unwrap();
    let argv: Vec<&str> = argv["argv"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(&argv[..3], ["acp", "--gemini-dir", home.to_str().unwrap()]);
    assert!(home.join("antigravity-acp/settings.json").is_file());
    assert!(!base.exists(), "the default profile is left alone");
}

/// GOAT 1 showed Antigravity as "Not installed" while its threads ran agy. In GOAT 2 the probe and a
/// session find agy the same way: with the runtime not resolved at host start (the factory then
/// launches a bare `agy`), both look it up on the instance's PATH, so the probe reports it
/// installed exactly when a session can start it.
#[cfg(unix)]
#[tokio::test]
async fn the_probe_and_a_session_find_agy_the_same_way() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("work");
    let with_agy = dir.path().join("bin");
    let without_agy = dir.path().join("empty-bin");
    let empty_home = dir.path().join("home");
    for folder in [&cwd, &with_agy, &without_agy, &empty_home] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::os::unix::fs::symlink(MOCK, with_agy.join("agy")).unwrap();
    let factory = AcpEngineFactory::new(Arc::new(antigravity("agy", &dir.path().join("profile"))));
    let home_str = empty_home.to_str().unwrap();

    for (path, found) in [(&with_agy, true), (&without_agy, false)] {
        let path = path.to_str().unwrap();
        let env = [("PATH", path), ("HOME", home_str)];
        let probe = factory
            .probe_instance(&target(Some(launch(None, &env)), None))
            .await
            .unwrap();
        let mut spec = antigravity_session(&cwd, None, &env);
        spec.instance
            .as_mut()
            .and_then(|instance| instance.launch.as_mut())
            .unwrap()
            .binary = None;
        let session = factory.start(spec).await;
        assert_eq!(probe.installed, found, "probe with PATH={path}: {probe:?}");
        assert_eq!(session.is_ok(), found, "session with PATH={path}");
        if let Ok(handle) = session {
            assert_eq!(
                probe.binary_path.as_deref(),
                with_agy.join("agy").to_str(),
                "the probe names the agy the session ran"
            );
            handle.session.shutdown().await;
        }
    }
}

/// The runtime runs alone when it is the agy CLI and with its harness otherwise (v1
/// isAntigravityCli, fromExternal).
#[test]
fn an_external_installation_finds_its_harness() {
    let cli = AntigravityInstallation::external("/opt/bin/agy".into());
    assert_eq!(cli.harness_path, None);
    assert_eq!(
        AntigravityInstallation::external("/opt/bin/Antigravity.exe".into()).harness_path,
        None
    );
    let runtime = AntigravityInstallation::external("/opt/agy/agy_acp_server".into());
    assert_eq!(
        runtime.harness_path,
        Some(PathBuf::from("/opt/agy").join(goat2_engine_acp::agents::antigravity::HARNESS_FILE))
    );
    assert!(!runtime.managed && runtime.version.is_none());
}

fn antigravity_session(cwd: &Path, home: Option<&Path>, env: &[(&str, &str)]) -> SessionSpec {
    let mut vars = vec![("GOAT_ACP_ANTIGRAVITY", "1")];
    vars.extend_from_slice(env);
    SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: "t".into(),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: "antigravity".into(),
            model_selection: ModelSelection {
                instance_id: "antigravity".into(),
                model: "default".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
        instance: Some(target(Some(launch(Some(MOCK), &vars)), home)),
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
    }
}

/// v1 onSessionStarted (AntigravityProvider.ts:499-560) and checkAntigravityProvider (:428-466):
/// the probe never starts the runtime, so before any session the account is unchecked; once a
/// session opened, the row is ready, signed in, with the session's models (the one it opened
/// with is the default, aliased `antigravity-default`, with its thinking levels).
#[tokio::test]
async fn an_antigravity_session_tells_the_probe_the_account_and_models() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let flavor = antigravity(MOCK, &dir.path().join("profile"));
    let heard = Heard::listen(&flavor);
    let factory = AcpEngineFactory::new(Arc::new(flavor));
    let before = factory.probe().await.unwrap();
    assert_eq!(before.status, ServerProviderState::Warning, "{before:?}");
    assert_eq!(before.auth.status, ServerProviderAuthStatus::Unknown);
    assert!(before.models.is_empty());
    // The probe started its background catalog check; let it end so the thread session below is
    // the last word.
    heard.changed().await;

    let handle = factory
        .start(antigravity_session(
            &cwd,
            None,
            &[
                ("GOAT_ACP_ANTIGRAVITY_THOUGHT_LEVEL", "1"),
                ("GOAT_ACP_AGENT_VERSION", "1.5.15"),
            ],
        ))
        .await
        .expect("the session starts");
    handle.session.shutdown().await;

    let after = factory.probe().await.unwrap();
    assert_eq!(after.status, ServerProviderState::Ready, "{after:?}");
    assert_eq!(after.auth.status, ServerProviderAuthStatus::Authenticated);
    assert_eq!(after.auth.label.as_deref(), Some("Google account"));
    assert_eq!(after.message, None);
    assert_eq!(after.version.as_deref(), Some("1.5.15"));
    let slugs: Vec<&str> = after.models.iter().map(|m| m.slug.as_str()).collect();
    assert_eq!(slugs, ["gemini-test-low", "gemini-test-high"]);
    let default: Vec<&str> = after
        .models
        .iter()
        .filter(|m| m.is_default == Some(true))
        .map(|m| m.slug.as_str())
        .collect();
    assert_eq!(default.len(), 1, "{:?}", after.models);
    let default = after
        .models
        .iter()
        .find(|m| m.is_default == Some(true))
        .unwrap();
    assert_eq!(
        default.aliases.as_deref(),
        Some(&["antigravity-default".to_owned()][..])
    );
    let levels = serde_json::to_value(&default.capabilities).unwrap();
    assert_eq!(
        levels["optionDescriptors"][0]["id"], "thought_level",
        "{levels}"
    );
}

/// v1 onAuthRequired (AntigravityProvider.ts:687-698, 760): a session that asks for sign-in turns
/// the row to "Sign in with Google", without models; a second instance's profile keeps its own
/// state (the default instance's row is untouched).
#[tokio::test]
async fn an_antigravity_sign_in_request_tells_the_probe_only_for_that_profile() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("work");
    let home = dir.path().join("second-home");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let factory = AcpEngineFactory::new(Arc::new(antigravity(MOCK, &dir.path().join("profile"))));
    let refused = factory
        .start(antigravity_session(
            &cwd,
            Some(&home),
            &[("GOAT_ACP_ANTIGRAVITY_SESSION_AUTH", "always")],
        ))
        .await;
    assert!(refused.is_err());

    let second = factory
        .probe_instance(&target(None, Some(&home)))
        .await
        .unwrap();
    assert_eq!(second.status, ServerProviderState::Warning, "{second:?}");
    assert_eq!(
        second.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );
    assert_eq!(
        second.message.as_deref(),
        Some(goat2_engine_acp::probe::antigravity::SIGN_IN_MESSAGE)
    );
    assert!(second.models.is_empty());

    let first = factory.probe().await.unwrap();
    assert_eq!(
        first.auth.status,
        ServerProviderAuthStatus::Unknown,
        "{first:?}"
    );
}

/// What the host hears from the Antigravity accounts: the instances whose row changed outside a
/// probe (a background catalog check ended, its outcome already recorded).
#[derive(Default)]
struct Heard {
    ids: std::sync::Mutex<Vec<String>>,
    changed: tokio::sync::Notify,
}

impl Heard {
    fn listen(flavor: &Antigravity) -> Arc<Self> {
        let heard = Arc::new(Self::default());
        let sink = heard.clone();
        flavor.accounts.on_change(Arc::new(move |id: &str| {
            sink.ids.lock().unwrap().push(id.to_owned());
            sink.changed.notify_one();
        }));
        heard
    }

    fn ids(&self) -> Vec<String> {
        self.ids.lock().unwrap().clone()
    }

    /// Wait for the next change (a notice sent before the wait counts).
    async fn changed(&self) {
        tokio::time::timeout(std::time::Duration::from_secs(20), self.changed.notified())
            .await
            .expect("the background catalog check ends");
    }
}

fn catalog_factory(dir: &Path, env: &[(&str, &str)]) -> (AcpEngineFactory, PathBuf, Arc<Heard>) {
    catalog_factory_with(MOCK, dir, env)
}

fn catalog_factory_with(
    executable: &str,
    dir: &Path,
    env: &[(&str, &str)],
) -> (AcpEngineFactory, PathBuf, Arc<Heard>) {
    let log = dir.join("requests.jsonl");
    let mut vars = vec![("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap())];
    vars.extend_from_slice(env);
    let flavor = antigravity(executable, &dir.join("profile"));
    let heard = Heard::listen(&flavor);
    let factory = AcpEngineFactory::new(Arc::new(flavor)).with_probe_config(ProbeConfig {
        cwd: Some(dir.to_path_buf()),
        launch: Some(launch(None, &vars)),
        ..Default::default()
    });
    (factory, log, heard)
}

/// v1 refreshModels (AntigravityDriver.ts:827-875) as the probe's background check: the first
/// probe shows "Checking Antigravity availability." at once, a disposable session lists the
/// account's models, the host hears the instance changed, and later probes show the row ready
/// without starting the agent again.
#[tokio::test]
async fn an_antigravity_probe_lists_the_models_before_any_thread() {
    let dir = tempfile::tempdir().unwrap();
    let (factory, log, heard) = catalog_factory(
        dir.path(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_ANTIGRAVITY_THOUGHT_LEVEL", "1"),
            ("GOAT_ACP_AGENT_VERSION", "1.5.15"),
        ],
    );
    let first = factory.probe().await.unwrap();
    assert_eq!(first.status, ServerProviderState::Warning, "{first:?}");
    assert_eq!(
        first.message.as_deref(),
        Some(goat2_engine_acp::probe::antigravity::CHECKING_MESSAGE)
    );
    heard.changed().await;
    let ready = factory.probe().await.unwrap();
    assert_eq!(ready.status, ServerProviderState::Ready, "{ready:?}");
    assert_eq!(ready.auth.status, ServerProviderAuthStatus::Authenticated);
    assert_eq!(ready.version.as_deref(), Some("1.5.15"));
    let slugs: Vec<&str> = ready.models.iter().map(|m| m.slug.as_str()).collect();
    assert_eq!(slugs, ["gemini-test-low", "gemini-test-high"]);
    assert_eq!(heard.ids(), ["antigravity"]);
    for _ in 0..3 {
        factory.probe().await.unwrap();
    }
    let requests = std::fs::read_to_string(&log).unwrap();
    assert_eq!(requests.matches("\"initialize\"").count(), 1, "{requests}");
    assert!(requests.contains("\"session/new\""));
    assert!(!requests.contains("\"session/prompt\""));
}

/// v1 onAuthRequired during the check: the row says "Sign in with Google", never "unknown".
#[tokio::test]
async fn an_antigravity_check_that_needs_sign_in_shows_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let (factory, _, heard) = catalog_factory(
        dir.path(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_ANTIGRAVITY_SESSION_AUTH", "always"),
        ],
    );
    factory.probe().await.unwrap();
    heard.changed().await;
    let row = factory.probe().await.unwrap();
    assert_eq!(
        row.auth.status,
        ServerProviderAuthStatus::Unauthenticated,
        "{row:?}"
    );
    assert_eq!(
        row.message.as_deref(),
        Some(goat2_engine_acp::probe::antigravity::SIGN_IN_MESSAGE)
    );
    assert!(row.models.is_empty());
    assert_eq!(heard.ids(), ["antigravity"]);
}

/// A check that fails says so on the row (v1 REFRESH_FAILED) and is not started again by every
/// probe.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_antigravity_check_shows_why() {
    let dir = tempfile::tempdir().unwrap();
    // The runtime notes each start, then runs the fake agent (which exits at once).
    let starts = dir.path().join("starts");
    let runtime = dir.path().join("counted-runtime");
    write_script(
        &runtime,
        &format!(
            "#!/bin/sh\necho start >> '{}'\nexec '{MOCK}' \"$@\"\n",
            starts.display()
        ),
    );
    let (factory, _, heard) = catalog_factory_with(
        runtime.to_str().unwrap(),
        dir.path(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_EXIT_AT_START", "3"),
        ],
    );
    factory.probe().await.unwrap();
    heard.changed().await;
    let failed = factory.probe().await.unwrap();
    assert_eq!(
        failed.message.as_deref(),
        Some(goat2_engine_acp::probe::antigravity::REFRESH_FAILED),
        "{failed:?}"
    );
    assert_eq!(failed.status, ServerProviderState::Warning);
    assert!(failed.installed);
    // A probe that started the check again would show "Checking" at once (it claims the check
    // before it spawns it).
    for _ in 0..3 {
        let again = factory.probe().await.unwrap();
        assert_eq!(again.message, failed.message);
    }
    assert_eq!(std::fs::read_to_string(&starts).unwrap(), "start\n");
    assert_eq!(heard.ids(), ["antigravity"]);
}

/// v1 makeAntigravityAuth with the agy CLI's code login (AntigravityAuth.ts:336-434, 553-583;
/// AntigravityDriver.ts:508-603): a profile that is not signed in shows "Sign in with Google";
/// settings sign-in runs `agy acp --login`, shows Google's link with a code field, asks again
/// for a code that is not one, sends the code, then a session confirms the account and the row is
/// ready with its models.
#[tokio::test]
async fn antigravity_signs_in_from_settings_with_the_cli_code() {
    use goat2_contracts::{ProviderAuthInteraction, ProviderAuthPhase, ProviderAuthResponse};
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("signed-in");
    // The agy CLI (by its name, `agy.exe` on Windows) signs in with `--login`.
    #[cfg(unix)]
    let agy = {
        let agy = dir.path().join("agy");
        std::os::unix::fs::symlink(MOCK, &agy).unwrap();
        agy
    };
    #[cfg(windows)]
    let agy = {
        let agy = dir.path().join("agy.exe");
        std::fs::copy(MOCK, &agy).unwrap();
        agy
    };
    let (factory, _, heard) = catalog_factory_with(
        agy.to_str().unwrap(),
        dir.path(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_ANTIGRAVITY_LOGIN_STATE", state.to_str().unwrap()),
        ],
    );
    factory.probe().await.unwrap();
    heard.changed().await;
    let signed_out = factory.probe().await.unwrap();
    assert_eq!(
        signed_out.auth.status,
        ServerProviderAuthStatus::Unauthenticated,
        "{signed_out:?}"
    );
    assert_eq!(
        signed_out.message.as_deref(),
        Some(goat2_engine_acp::probe::antigravity::SIGN_IN_MESSAGE)
    );
    assert!(factory.setup().can_authenticate);
    let instance = ProviderTarget {
        instance_id: ProviderInstanceId::new("antigravity"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let started = factory.auth_start(&instance, None, tx).await.unwrap();
    assert_eq!(started.phase, ProviderAuthPhase::Starting);
    let flow_id = started.flow_id.clone().unwrap();
    let mut next = async |phase: ProviderAuthPhase| loop {
        let state = tokio::time::timeout(std::time::Duration::from_secs(20), rx.recv())
            .await
            .expect("an update")
            .expect("the flow is open");
        if state.phase == phase {
            return state;
        }
    };
    let waiting = next(ProviderAuthPhase::Waiting).await;
    assert!(
        waiting
            .authorization_url
            .as_deref()
            .is_some_and(|u| u.starts_with("https://accounts.google.com/o/oauth2/auth?")),
        "{waiting:?}"
    );
    let Some(Some(ProviderAuthInteraction::Credentials { id, fields })) = &waiting.interaction
    else {
        panic!("{waiting:?}");
    };
    assert_eq!(id, &flow_id);
    assert_eq!(fields[0].name, "code");
    let answer = |code: &str| ProviderAuthResponse::Credentials {
        values: std::collections::BTreeMap::from([("code".to_owned(), code.to_owned())]),
    };
    factory
        .auth_respond(&instance, &flow_id, &flow_id, answer("not a code"))
        .await
        .unwrap();
    let again = next(ProviderAuthPhase::Waiting).await;
    assert_eq!(
        again.message.as_deref(),
        Some("Paste the code from the Antigravity page, or that page's full URL.")
    );
    factory
        .auth_respond(&instance, &flow_id, &flow_id, answer("4/mock-code"))
        .await
        .unwrap();
    let done = next(ProviderAuthPhase::Succeeded).await;
    assert_eq!(done.phase, ProviderAuthPhase::Succeeded, "{done:?}");
    assert!(state.exists());
    let ready = factory.probe().await.unwrap();
    assert_eq!(ready.status, ServerProviderState::Ready, "{ready:?}");
    assert_eq!(ready.auth.status, ServerProviderAuthStatus::Authenticated);
    assert_eq!(ready.models.len(), 2);
    assert!(heard.ids().iter().any(|id| id == "antigravity"));
}

/// Review 2 of refresh_models (P2): cancelling a settings sign-in while its catalog check runs
/// gives that check up, so a refresh afterwards starts a new one (before, the check stayed
/// running under the aborted sign-in's claim and every refresh only queued behind it). The
/// runtime reports each catalog start on a FIFO, then waits on a FIFO of that start's own (so
/// the release reaches only the new check): nothing sleeps. It also counts its starts, so the
/// test proves no other agy process ran; every wait is bounded only as a hang guard.
#[cfg(unix)]
#[tokio::test]
async fn a_cancelled_sign_in_check_leaves_refresh_working() {
    use goat2_contracts::{ProviderAuthPhase, ProviderAuthResponse};
    let dir = tempfile::tempdir().unwrap();
    let started = dir.path().join("started");
    let gate = |n: usize| dir.path().join(format!("gate{n}"));
    for fifo in [started.clone(), gate(1), gate(2)] {
        assert!(
            std::process::Command::new("mkfifo")
                .arg(fifo)
                .status()
                .unwrap()
                .success()
        );
    }
    // The agy CLI: its --login runs at once; catalog check n reports its start, then waits.
    // The script starts no child process before its FIFO opens (no `$(...)`, only builtins): a
    // child's exit sends the shell SIGCHLD, and macOS /bin/sh (bash 3.2) gives up a FIFO open the
    // signal interrupts ("Interrupted system call") and runs the next line, so under load a check
    // could skip its start report or its gate and this test waited out a hang guard.
    let agy = dir.path().join("agy");
    let count = dir.path().join("count");
    let first = dir.path().join("first");
    write_script(
        &agy,
        &format!(
            "#!/bin/sh\ncase \" $* \" in *\" --login \"*) exec '{MOCK}' \"$@\";; esac\necho x >> '{c}'\nif [ -e '{f}' ]; then n=2; else : > '{f}'; n=1; fi\necho start > '{}'\nread line < '{}'$n\nexec '{MOCK}' \"$@\"\n",
            started.display(),
            dir.path().join("gate").display(),
            c = count.display(),
            f = first.display()
        ),
    );
    let state = dir.path().join("signed-in");
    let (factory, _, heard) = catalog_factory_with(
        agy.to_str().unwrap(),
        dir.path(),
        &[
            ("GOAT_ACP_ANTIGRAVITY", "1"),
            ("GOAT_ACP_ANTIGRAVITY_LOGIN_STATE", state.to_str().unwrap()),
        ],
    );
    let guard = std::time::Duration::from_secs(20);
    // Returns once a catalog check has started the runtime (it blocks until this reads).
    let check_started = |what: &'static str| {
        let fifo = started.clone();
        let (done, read) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = done.send(std::fs::read_to_string(fifo).unwrap());
        });
        async move {
            tokio::time::timeout(guard, read)
                .await
                .expect(what)
                .unwrap();
        }
    };
    let instance = ProviderTarget {
        instance_id: ProviderInstanceId::new("antigravity"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let started_flow = factory.auth_start(&instance, None, tx).await.unwrap();
    let flow_id = started_flow.flow_id.clone().unwrap();
    // Google's link proves the login started; a flow that ends first says how it ended.
    let mut last = None;
    loop {
        let Ok(next) = tokio::time::timeout(guard, rx.recv()).await else {
            panic!("hang guard: the sign-in did not show Google's link; last update: {last:?}");
        };
        let Some(update) = next else {
            panic!("the sign-in ended before it showed Google's link: {last:?}");
        };
        if update.phase == ProviderAuthPhase::Waiting {
            break;
        }
        last = Some(update);
    }
    let code = ProviderAuthResponse::Credentials {
        values: BTreeMap::from([("code".to_owned(), "4/mock-code".to_owned())]),
    };
    factory
        .auth_respond(&instance, &flow_id, &flow_id, code)
        .await
        .unwrap();
    check_started("the sign-in's catalog check starts").await;

    factory.auth_cancel(&instance, &flow_id).await.unwrap();
    let changed = tokio::time::timeout(guard, heard.changed());
    changed.await.expect("hang guard"); // the given-up check's row changed
    let refresh = goat2_engine_api::ProbeOptions::default().with_refresh_models(true);
    let checking = factory
        .probe_instance_with(&instance, &refresh)
        .await
        .unwrap();
    assert_eq!(
        checking.message.as_deref(),
        Some(goat2_engine_acp::probe::antigravity::CHECKING_MESSAGE),
        "{checking:?}"
    );
    check_started("the refresh starts a new catalog check").await;
    // Opening the FIFO waits for the second check to read it; a thread keeps that wait bounded.
    let (released, release) = tokio::sync::oneshot::channel();
    let second = gate(2);
    std::thread::spawn(move || {
        std::fs::write(second, "go\n").unwrap();
        let _ = released.send(());
    });
    tokio::time::timeout(guard, release)
        .await
        .expect("the second check waits on its gate")
        .unwrap();
    let changed = tokio::time::timeout(guard, heard.changed());
    changed.await.expect("hang guard");
    let starts = std::fs::read_to_string(&count).unwrap();
    assert_eq!(
        starts, "x\nx\n",
        "the sign-in's check and the refresh's, no other agy"
    );
    let ready = factory.probe().await.unwrap();
    assert_eq!(ready.status, ServerProviderState::Ready, "{ready:?}");
    assert_eq!(ready.auth.status, ServerProviderAuthStatus::Authenticated);
}
