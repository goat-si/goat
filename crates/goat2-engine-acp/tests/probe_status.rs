//! Integration tests for `EngineFactory::probe` across registry agents, Grok, fx, and Antigravity.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use goat2_contracts::{
    ProviderOptionDescriptor, ProviderOptionRole, ProviderProbeResult,
    ServerProviderAuthStatus as Auth, ServerProviderCli as Cli, ServerProviderState as State,
};
use goat2_engine_acp::agents::antigravity::Antigravity;
use goat2_engine_acp::agents::antigravity_auth::{AntigravityAuthConfig, AntigravityAuthMethod};
use goat2_engine_acp::agents::{fx::Fx, grok::Grok};
use goat2_engine_acp::probe::ProbeConfig;
use goat2_engine_acp::probe::antigravity::{AUTH_UNCHECKED_MESSAGE, AntigravityProbeSettings};
use goat2_engine_acp::probe::minimax::{
    MiniMaxCodeQuotaReader, QuotaHttp, QuotaReading, QuotaRequest, QuotaResponse,
};
use goat2_engine_acp::probe::registry::check_registry_provider_status;
use goat2_engine_acp::probe::support::{CommandResult, parse_cli_version_result};
use goat2_engine_acp::registry::RegistryAgentFlavor;
use goat2_engine_acp::registry::index::{RegistrySettings, Source};
use goat2_engine_acp::{AcpEngineFactory, LaunchCommand};
use goat2_engine_api::{EngineFactory, LaunchSpec};
use serde_json::{Value, json};

const MOCK: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");

fn registry_factory(
    prog: &str,
    args: &[&str],
    env: &[(&str, &str)],
    local: bool,
) -> AcpEngineFactory {
    let mut cmd = LaunchCommand::new(prog, args.iter().copied());
    cmd.env = env
        .iter()
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect();
    AcpEngineFactory::new(Arc::new(RegistryAgentFlavor::new("mock", cmd, local)))
}

fn config(dir: &Path) -> ProbeConfig {
    ProbeConfig {
        cwd: Some(dir.to_path_buf()),
        ..Default::default()
    }
}

fn cli_config(dir: &Path, binary: &str, env: &[(&str, &str)]) -> ProbeConfig {
    ProbeConfig {
        launch: Some(LaunchSpec {
            binary: Some(PathBuf::from(binary)),
            args: Vec::new(),
            env: env
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect::<BTreeMap<_, _>>(),
        }),
        ..config(dir)
    }
}

async fn probe(factory: AcpEngineFactory, cfg: ProbeConfig) -> ProviderProbeResult {
    factory
        .with_probe_config(cfg)
        .probe()
        .await
        .expect("ACP probes report failures in the result")
}

async fn probe_mock(
    env: &[(&str, &str)],
    local: bool,
    customize: impl FnOnce(&mut ProbeConfig),
) -> (ProviderProbeResult, Vec<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut full = env.to_vec();
    full.push(("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()));
    let mut cfg = config(dir.path());
    customize(&mut cfg);
    let res = probe(registry_factory(MOCK, &[], &full, local), cfg).await;
    let msgs = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect();
    (res, msgs)
}

async fn probe_env(env: &[(&str, &str)]) -> (ProviderProbeResult, Vec<Value>) {
    probe_mock(env, false, |_| {}).await
}

fn slugs(res: &ProviderProbeResult) -> Vec<&str> {
    res.models.iter().map(|m| m.slug.as_str()).collect()
}

fn model_options<'a>(res: &'a ProviderProbeResult, slug: &str) -> &'a [ProviderOptionDescriptor] {
    res.models
        .iter()
        .find(|m| m.slug == slug)
        .and_then(|m| m.capabilities.as_ref())
        .and_then(|c| c.option_descriptors.as_deref())
        .unwrap_or(&[])
}

fn descriptor_ids(res: &ProviderProbeResult, slug: &str) -> Vec<String> {
    model_options(res, slug)
        .iter()
        .map(|d| match d {
            ProviderOptionDescriptor::Select { id, .. }
            | ProviderOptionDescriptor::Boolean { id, .. } => id.clone(),
        })
        .collect()
}

fn model_writes(msgs: &[Value]) -> Vec<String> {
    msgs.iter()
        .filter(|m| m.get("method") == Some(&json!("session/set_config_option")))
        .map(|m| m["params"]["value"].as_str().unwrap_or_default().into())
        .collect()
}

fn assert_msg(res: &ProviderProbeResult, status: State, msg: &str, ctx: &str) {
    assert_eq!(res.status, status, "{ctx}: {res:?}");
    assert_eq!(res.message.as_deref(), Some(msg), "{ctx}");
}

fn assert_auth(res: &ProviderProbeResult, status: Auth, kind: Option<&str>, label: Option<&str>) {
    assert_eq!(res.auth.status, status);
    assert_eq!(res.auth.auth_type.as_deref(), kind);
    assert_eq!(res.auth.label.as_deref(), label);
}

fn assert_prefix(res: &ProviderProbeResult, status: State, prefix: &str) {
    assert_eq!(res.status, status, "{res:?}");
    let msg = res.message.as_deref().unwrap_or_default();
    assert!(msg.starts_with(prefix), "expected `{prefix}`, got `{msg}`");
}

fn grok() -> AcpEngineFactory {
    AcpEngineFactory::new(Arc::new(Grok::default()))
}

fn fx() -> AcpEngineFactory {
    AcpEngineFactory::new(Arc::new(Fx::default()))
}

async fn probe_grok(env: &[(&str, &str)]) -> (ProviderProbeResult, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("cli.log");
    let mut full = vec![
        ("GOAT_ACP_MOCK_CLI", "1"),
        ("GOAT_ACP_MOCK_CLI_LOG_PATH", log.to_str().unwrap()),
    ];
    full.extend_from_slice(env);
    let res = probe(grok(), cli_config(dir.path(), MOCK, &full)).await;
    let calls = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    (res, calls)
}

fn model_call_count(calls: &[String]) -> usize {
    calls.iter().filter(|c| c.starts_with("models")).count()
}

async fn fx_with(dir: &Path, status: &str, models: &str) -> ProviderProbeResult {
    let env = [
        ("GOAT_ACP_MOCK_CLI", "1"),
        ("GOAT_ACP_MOCK_CLI_VERSION", "fx 0.0.13"),
        ("GOAT_ACP_MOCK_CLI_STATUS", status),
        ("GOAT_ACP_MOCK_CLI_MODELS", models),
    ];
    probe(fx(), cli_config(dir, MOCK, &env)).await
}

// ---- registry agents ----------------------------------------------------------------------

#[tokio::test]
async fn registry_agent_ready_with_live_models() {
    let env = [
        ("GOAT_ACP_EMIT_COMMANDS", "1"),
        ("GOAT_ACP_THOUGHT_LEVEL", "1"),
        ("GOAT_ACP_LOGOUT", "1"),
        ("GOAT_ACP_SESSION_DELETE", "1"),
        ("GOAT_ACP_AGENT_VERSION", "2.0.0"),
    ];
    let (res, msgs) = probe_mock(&env, false, |c| c.registry_version = Some("1.0.0".into())).await;
    let note = "This agent has no full-access mode. Full access keeps its \"Ask\" mode, and GOAT approves the permission requests the agent sends.";
    assert_msg(&res, State::Ready, note, "ready");
    assert!(res.installed);
    assert_eq!(res.version.as_deref(), Some("1.0.0"));
    assert_eq!(res.binary_path.as_deref(), Some(MOCK));
    assert_eq!(res.auth.status, Auth::Unknown);
    assert_eq!(res.auth.can_logout, Some(true));
    assert_eq!(slugs(&res), ["mock-default", "mock-fast"]);
    assert_eq!(res.models[0].is_default, Some(true));
    assert_eq!(res.models[0].name, "Mock Default");
    assert_eq!(
        descriptor_ids(&res, "mock-default"),
        ["effort", "_goat2/session-mode"]
    );
    assert_eq!(descriptor_ids(&res, "mock-fast"), ["_goat2/session-mode"]);
    assert!(res.checked_at.ends_with('Z') && res.checked_at.len() == 24);
    let methods: Vec<&str> = msgs
        .iter()
        .filter_map(|m| m.get("method").and_then(Value::as_str))
        .collect();
    assert!(!methods.contains(&"authenticate") && methods.contains(&"session/delete"));
}

#[tokio::test]
async fn local_agent_version_and_late_models() {
    let env = [
        ("GOAT_ACP_EMIT_COMMANDS", "1"),
        ("GOAT_ACP_AGENT_VERSION", " 2.0.0 "),
    ];
    let (local, _) = probe_mock(&env, true, |c| {
        c.registry = Some(RegistrySettings {
            source: Source::Local,
            ..Default::default()
        });
    })
    .await;
    assert_eq!(local.version.as_deref(), Some("2.0.0"));
    assert_eq!(local.auth.can_logout, Some(false));

    let (late, _) = probe_env(&[
        ("GOAT_ACP_EMIT_COMMANDS", "1"),
        ("GOAT_ACP_LATE_MODELS", "1"),
    ])
    .await;
    assert_eq!(slugs(&late), ["mock-default", "mock-fast"], "{late:?}");
}

#[tokio::test]
async fn registry_agent_session_models_with_reasoning_meta() {
    let models = json!({"currentModelId": "m1", "availableModels": [
        {"modelId": "m1", "name": "One", "_meta": {"reasoningEfforts": [{"value": "low"}, {"value": "high"}], "reasoningEffort": "high"}},
        {"modelId": "m2", "name": "Two", "_meta": {"supportsReasoningEffort": false}}
    ]})
    .to_string();
    let (res, _) = probe_env(&[
        ("GOAT_ACP_EMIT_COMMANDS", "1"),
        ("GOAT_ACP_NO_MODEL_OPTION", "1"),
        ("GOAT_ACP_THOUGHT_LEVEL", "1"),
        ("GOAT_ACP_SESSION_MODELS", &models),
    ])
    .await;
    assert_eq!(slugs(&res), ["m1", "m2"], "{res:?}");
    assert_eq!(res.models[0].is_default, Some(true));
    let levels = model_options(&res, "m1")
        .iter()
        .find_map(|d| match d {
            ProviderOptionDescriptor::Select {
                id,
                options,
                current_value,
                ..
            } if id == "effort" => Some((
                options.iter().map(|o| o.id.clone()).collect::<Vec<_>>(),
                current_value.clone(),
            )),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        levels,
        (vec!["low".into(), "high".into()], Some("high".into()))
    );
    assert_eq!(descriptor_ids(&res, "m2"), ["_goat2/session-mode"]);
}

#[tokio::test]
async fn registry_agent_auth_required_methods() {
    let methods = json!([
        {"id": "mock-key", "name": "API key", "type": "env_var", "vars": [{"name": "MOCK_API_KEY"}], "link": "https://example.com/keys"}
    ])
    .to_string();
    let (env_res, msgs) = probe_env(&[
        ("GOAT_ACP_AUTH_REQUIRED", "1"),
        ("GOAT_ACP_AUTH_METHODS", &methods),
    ])
    .await;
    let env_msg = "Set MOCK_API_KEY under this instance's environment variables in provider settings. GOAT will detect it on the next provider refresh.";
    assert_msg(&env_res, State::Warning, env_msg, "env_var auth");
    assert!(env_res.installed);
    assert_auth(
        &env_res,
        Auth::Unauthenticated,
        Some("env_var"),
        Some("API key"),
    );
    assert_eq!(env_res.models[0].slug, "default");
    assert!(
        !msgs
            .iter()
            .any(|m| m.get("method") == Some(&json!("authenticate")))
    );

    let (agent_res, _) = probe_env(&[("GOAT_ACP_AUTH_METHOD_ID", "mock-login")]).await;
    assert_eq!(agent_res.auth.status, Auth::Unauthenticated);
    assert_eq!(agent_res.auth.auth_type.as_deref(), Some("agent"));
    let agent_msg = "Sign in in provider settings using \"Mock agent authentication\".";
    assert_eq!(agent_res.message.as_deref(), Some(agent_msg));
}

#[tokio::test]
async fn registry_agent_missing_binary_and_crash_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing-agent");
    let m = missing.to_str().unwrap();
    let res = probe(registry_factory(m, &[], &[], false), config(dir.path())).await;
    let msg = "ACP executable 'missing-agent' is not available on this environment's PATH.";
    assert_msg(&res, State::Error, msg, "missing");
    assert!(!res.installed && res.binary_path.is_none());

    let local_cfg = ProbeConfig {
        registry: Some(RegistrySettings {
            source: Source::Local,
            ..Default::default()
        }),
        ..config(dir.path())
    };
    let local = probe(registry_factory(m, &[], &[], true), local_cfg).await;
    let local_msg = "Local ACP executable is not available on this environment's PATH.";
    assert_eq!(local.message.as_deref(), Some(local_msg));

    let (crash, _) = probe_env(&[
        ("GOAT_ACP_EXIT_AT_START", "3"),
        ("GOAT_ACP_STDERR_LINE", "panic: boom"),
    ])
    .await;
    assert_msg(
        &crash,
        State::Warning,
        "The ACP agent could not create a test session.",
        "crash",
    );
    assert!(crash.installed && crash.auth.status == Auth::Unknown);
}

#[cfg(unix)]
#[tokio::test]
async fn registry_probe_resolves_the_agent_as_it_will_run() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(MOCK, dir.path().join("agent")).unwrap();
    let res = probe(
        registry_factory("./agent", &[], &[], true),
        config(dir.path()),
    )
    .await;
    assert_eq!(res.status, State::Ready, "{res:?}");
    assert_eq!(
        res.binary_path.as_deref().map(Path::new),
        Some(dir.path().join("agent").as_path())
    );

    let (plain, runnable) = (dir.path().join("plain"), dir.path().join("runnable"));
    std::fs::create_dir_all(&plain).unwrap();
    std::fs::create_dir_all(&runnable).unwrap();
    std::fs::write(plain.join("mock-agent"), "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(
        plain.join("mock-agent"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    std::os::unix::fs::symlink(MOCK, runnable.join("mock-agent")).unwrap();
    let path = format!("{}:{}", plain.display(), runnable.display());
    let res = probe(
        registry_factory("mock-agent", &[], &[("PATH", &path)], true),
        config(dir.path()),
    )
    .await;
    assert_eq!(res.status, State::Ready, "{res:?}");
    assert_eq!(
        res.binary_path.as_deref().map(Path::new),
        Some(runnable.join("mock-agent").as_path())
    );
}

#[tokio::test]
async fn disabled_and_unconfigured_registry_instances() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("argv.json");
    let f = registry_factory(
        MOCK,
        &[],
        &[("GOAT_ACP_ARGV_LOG_PATH", log.to_str().unwrap())],
        false,
    );
    let disabled = probe(
        f,
        ProbeConfig {
            enabled: false,
            ..config(dir.path())
        },
    )
    .await;
    assert_msg(
        &disabled,
        State::Disabled,
        "ACP Registry is disabled in GOAT settings.",
        "disabled",
    );
    assert!(!log.exists());

    let empty = RegistryAgentFlavor::new(
        String::new(),
        LaunchCommand::new(MOCK, Vec::<String>::new()),
        false,
    );
    let unconfigured = probe(AcpEngineFactory::new(Arc::new(empty)), config(dir.path())).await;
    let msg = "Select an ACP Registry agent or configure a local ACP executable before starting a thread.";
    assert_msg(&unconfigured, State::Warning, msg, "unconfigured");
    assert!(!unconfigured.installed);
}

struct NoNetwork(AtomicUsize);

#[async_trait::async_trait]
impl QuotaHttp for NoNetwork {
    async fn send(&self, _request: QuotaRequest) -> Option<QuotaResponse> {
        self.0.fetch_add(1, Ordering::SeqCst);
        None
    }
}

#[tokio::test]
async fn minimax_quota_is_read_only_under_v1_conditions() {
    let dir = tempfile::tempdir().unwrap();
    let http = Arc::new(NoNetwork(AtomicUsize::new(0)));
    let reader = MiniMaxCodeQuotaReader::new(http.clone());
    let status = |read: bool| {
        let env = [
            ("GOAT_ACP_EMIT_COMMANDS", "1"),
            ("MINIMAX_DATA_DIR", "/goat2-test-no-such-profile"),
        ];
        let mut cfg = cli_config(dir.path(), MOCK, &env);
        cfg.registry = Some(RegistrySettings {
            source: Source::Local,
            command_path: "/usr/local/bin/mcode".into(),
            command_args: vec!["acp".into()],
            read_mini_max_code_quota: read,
            ..Default::default()
        });
        cfg.launch.as_mut().unwrap().args = vec!["acp".into()];
        cfg
    };
    let factory = registry_factory(MOCK, &["acp"], &[], true);
    let on = check_registry_provider_status(&factory, &status(true), Some(&reader)).await;
    assert_eq!(on.usage, Some(QuotaReading::SignedOut));
    assert_eq!(on.provider.status, State::Ready, "{:?}", on.provider);
    assert_eq!(
        check_registry_provider_status(&factory, &status(false), Some(&reader))
            .await
            .usage,
        None
    );

    let mut sensitive = status(true);
    sensitive.sensitive_env = vec!["MINIMAX_DATA_DIR".into()];
    assert_eq!(
        check_registry_provider_status(&factory, &sensitive, Some(&reader))
            .await
            .usage,
        None
    );
    assert_eq!(http.0.load(Ordering::SeqCst), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn deepseek_probe_history_is_isolated() {
    let dir = tempfile::tempdir().unwrap();
    let dsh = dir.path().join("dsh");
    std::os::unix::fs::symlink(MOCK, &dsh).unwrap();
    let log = dir.path().join("argv.json");
    let env = [
        ("GOAT_ACP_EMIT_COMMANDS", "1"),
        ("GOAT_ACP_ARGV_LOG_PATH", log.to_str().unwrap()),
    ];
    let res = probe(
        registry_factory(dsh.to_str().unwrap(), &["acp"], &env, false),
        config(dir.path()),
    )
    .await;
    assert_eq!(res.status, State::Ready, "{res:?}");
    let seen: Value = serde_json::from_str(&std::fs::read_to_string(&log).unwrap()).unwrap();
    let argv: Vec<String> = serde_json::from_value(seen["argv"].clone()).unwrap();
    assert_eq!((argv[0].as_str(), argv[1].as_str()), ("acp", "--patch"));
    let patch: Value = serde_json::from_str(seen["patch"].as_str().unwrap()).unwrap();
    assert_eq!(patch[1]["id"], "session-projection-cache");
    assert!(
        !Path::new(&argv[2]).exists(),
        "temporary history must be removed"
    );
}

#[tokio::test]
async fn model_discovery_reads_options_and_restores_original_model() {
    let env = [
        ("GOAT_ACP_EMIT_COMMANDS", "1"),
        ("GOAT_ACP_THOUGHT_LEVEL", "1"),
    ];
    let (res, msgs) = probe_mock(&env, false, |c| {
        c.discover_models = vec!["mock-fast".into(), "not-offered".into()]
    })
    .await;
    assert_eq!(
        descriptor_ids(&res, "mock-fast"),
        ["_goat2/session-mode", "effort"]
    );
    assert_eq!(model_writes(&msgs), ["mock-fast", "mock-default"]);

    for (label, env, discover, expected) in [
        (
            "default original",
            &[("GOAT_ACP_MODEL_VALUES", "default,opus")][..],
            "opus",
            &["opus", "default"][..],
        ),
        (
            "unseen switch",
            &[("GOAT_ACP_SET_CONFIG_BARE", "1")][..],
            "mock-fast",
            &["mock-fast", "mock-default"][..],
        ),
    ] {
        let (_, msgs) = probe_mock(env, false, |c| c.discover_models = vec![discover.into()]).await;
        assert_eq!(model_writes(&msgs), expected, "{label}");
    }
}

#[tokio::test]
async fn auto_discovery_reaches_past_first_batch_and_keeps_reasoning_role() {
    let models = (0..30)
        .map(|i| format!("model-{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let env = [
        ("GOAT_ACP_MODEL_VALUES", models.as_str()),
        ("GOAT_ACP_THOUGHT_LEVEL", "1"),
    ];
    let (batch, batch_msgs) =
        probe_mock(&env, false, |c| c.discover_all_model_options = true).await;
    assert!(
        descriptor_ids(&batch, "model-29")
            .iter()
            .any(|id| id == "effort")
    );
    assert!(model_writes(&batch_msgs).contains(&"model-29".to_owned()));

    let env2 = [
        ("GOAT_ACP_EMIT_COMMANDS", "1"),
        ("GOAT_ACP_THOUGHT_LEVEL", "1"),
    ];
    let (res, msgs) = probe_mock(&env2, false, |c| c.discover_all_model_options = true).await;
    assert_eq!(
        descriptor_ids(&res, "mock-default"),
        ["effort", "_goat2/session-mode"]
    );
    assert_eq!(
        descriptor_ids(&res, "mock-fast"),
        ["_goat2/session-mode", "effort"]
    );
    let has_role = model_options(&res, "mock-fast").iter().any(|d| {
        matches!(d, ProviderOptionDescriptor::Select { id, role: Some(ProviderOptionRole::Reasoning), .. } if id == "effort")
    });
    assert!(has_role, "missing Reasoning role on mock-fast");
    assert_eq!(model_writes(&msgs), ["mock-fast", "mock-default"]);
}

#[tokio::test]
async fn registry_agent_without_a_full_access_mode_is_noted() {
    let edits = r#"[{"id":"default","name":"Default"},{"id":"acceptEdits","name":"Accept Edits"}]"#;
    let (noted, _) = probe_env(&[("GOAT_ACP_MODES", edits)]).await;
    let msg = "This agent has no full-access mode. Full access runs it in its \"Accept Edits\" mode, and GOAT approves the permission requests the agent sends.";
    assert_msg(&noted, State::Ready, msg, "edits mode");
    let yolo = r#"[{"id":"default","name":"Default"},{"id":"yolo","name":"YOLO"}]"#;
    let (full, _) = probe_env(&[("GOAT_ACP_MODES", yolo)]).await;
    assert_eq!(full.status, State::Ready, "{full:?}");
    assert_eq!(full.message, None);
}

// ---- Grok -----------------------------------------------------------------------------------

#[tokio::test]
async fn grok_ready_with_initialize_models() {
    let meta = json!({"modelState": {"currentModelId": "grok-build", "availableModels": [
        {"modelId": "grok-build", "name": "Grok Build", "_meta": {"reasoningEfforts": [{"value": "high"}, {"value": "low", "default": true}]}},
        {"modelId": "grok-4", "name": "Grok 4"}
    ]}})
    .to_string();
    let (res, mut calls) = probe_grok(&[
        ("GOAT_ACP_MOCK_CLI_VERSION", "grok 1.0.52"),
        (
            "GOAT_ACP_MOCK_CLI_MODELS",
            "You are logged in.\n  * grok-build (default)",
        ),
        ("GOAT_ACP_INITIALIZE_META", &meta),
    ])
    .await;
    assert_eq!(res.status, State::Ready, "{res:?}");
    assert_eq!(res.cli, Some(Cli::Present));
    assert_eq!(res.version.as_deref(), Some("1.0.52"));
    assert_auth(
        &res,
        Auth::Authenticated,
        Some("cached_token"),
        Some("Grok account"),
    );
    assert_eq!(slugs(&res), ["grok-build", "grok-4"]);
    assert_eq!(descriptor_ids(&res, "grok-build"), ["reasoningEffort"]);
    // The last two run concurrently.
    calls[2..].sort();
    assert_eq!(
        calls,
        [
            "--version",
            "models ",
            "acp agent stdio",
            "acp inspect --json"
        ]
    );
}

#[tokio::test]
async fn grok_logged_out_recheck_and_api_key_auth() {
    let (out, calls) = probe_grok(&[("GOAT_ACP_MOCK_CLI_MODELS", "Not logged in")]).await;
    let out_msg =
        "Grok CLI is installed but not logged in. Add an xAI API key, or run `grok login`.";
    assert_msg(&out, State::Error, out_msg, "logged out");
    assert_eq!(out.auth.status, Auth::Unauthenticated);
    assert_eq!(model_call_count(&calls), 2);

    let (refreshed, _) = probe_grok(&[
        ("GOAT_ACP_MOCK_CLI_MODELS", "Not logged in"),
        (
            "GOAT_ACP_MOCK_CLI_MODELS_2",
            "You are logged in\n* grok-build",
        ),
    ])
    .await;
    assert_eq!(refreshed.auth.status, Auth::Authenticated);
    assert_eq!(refreshed.status, State::Ready, "{refreshed:?}");
    assert_eq!(refreshed.models[0].slug, "grok-build");

    let env = [
        ("XAI_API_KEY", "test-key-not-real"),
        ("GOAT_ACP_MOCK_CLI_MODELS", "not logged in"),
    ];
    let (keyed, key_calls) = probe_grok(&env).await;
    let warn_msg = "Grok CLI did not list any models. Model options may be incomplete.";
    assert_msg(&keyed, State::Warning, warn_msg, "api key");
    assert_auth(
        &keyed,
        Auth::Authenticated,
        Some("api_key"),
        Some("xAI API key"),
    );
    assert_eq!(model_call_count(&key_calls), 1);
    assert_eq!(keyed.models[0].slug, "grok-build");
}

#[tokio::test]
async fn grok_missing_binary_failed_version_and_initialize_warning() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = cli_config(dir.path(), dir.path().join("grok").to_str().unwrap(), &[]);
    let missing = probe(grok(), cfg).await;
    assert!(!missing.installed && missing.cli == Some(Cli::Missing));
    assert_prefix(
        &missing,
        State::Error,
        "Grok CLI (`grok`) is not installed or not on PATH.",
    );

    let (failed, _) = probe_grok(&[("GOAT_ACP_MOCK_CLI_VERSION_EXIT", "2")]).await;
    assert!(failed.installed && failed.cli == Some(Cli::Present));
    assert_eq!(
        failed.message.as_deref(),
        Some("Grok CLI is installed but failed to run.")
    );

    let (warn, _) = probe_grok(&[
        (
            "GOAT_ACP_MOCK_CLI_MODELS",
            "You are logged in\n* grok-code-fast",
        ),
        ("GOAT_ACP_EXIT_AT_START", "1"),
    ])
    .await;
    let msg = "Grok CLI is installed but ACP initialize failed. Model options may be incomplete.";
    assert_msg(&warn, State::Warning, msg, "init fail");
    assert_eq!(warn.models[0].slug, "grok-code-fast");
    assert_eq!(warn.models[0].name, "Grok code fast");
}

// ---- fx -------------------------------------------------------------------------------------

#[cfg(unix)]
#[tokio::test]
async fn cli_failure_messages_name_home_paths_from_tilde() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let home_text = home.path().to_str().unwrap().to_owned();
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for (factory, name) in [(grok(), "grok"), (fx(), "fx")] {
        let binary = bin.join(name);
        std::fs::write(&binary, "not a program\n").unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o644)).unwrap();
        let cfg = cli_config(
            home.path(),
            binary.to_str().unwrap(),
            &[("HOME", home_text.as_str())],
        );
        let msg = probe(factory, cfg).await.message.unwrap_or_default();
        assert!(
            !msg.contains(&home_text) && msg.contains(&format!("`~/bin/{name}`")),
            "{name}: {msg}"
        );
    }
}

#[tokio::test]
async fn fx_status_rules() {
    let dir = tempfile::tempdir().unwrap();
    let ready = fx_with(
        dir.path(),
        r#"{"auth":"oauth","model":"fx-1"}"#,
        r#"{"ids":["fx-1","fx-2"]}"#,
    )
    .await;
    let note = "fx reports no full-access mode. Full access runs it in its \"ask\" mode, and GOAT approves the permission requests fx sends.";
    assert_msg(&ready, State::Ready, note, "fx ready");
    assert_eq!(ready.version.as_deref(), Some("0.0.13"));
    assert_eq!(ready.auth.label.as_deref(), Some("oauth"));
    assert_eq!(slugs(&ready), ["default", "fx-1", "fx-2"]);
    assert_eq!(ready.models[0].name, "Default (fx-1)");
    assert_eq!(descriptor_ids(&ready, "fx-2"), ["effort"]);

    let full_st = r#"{"auth":"oauth","model":"fx-1","modes":[{"id":"ask"},{"id":"full-access"}]}"#;
    let full = fx_with(dir.path(), full_st, r#"{"ids":["fx-1"]}"#).await;
    assert_eq!(full.status, State::Ready, "{full:?}");
    assert_eq!(full.message, None);

    let cases = [
        (
            "signed out",
            r#"{"auth":"missing"}"#,
            r#"{"ids":[]}"#,
            State::Error,
            Some(Auth::Unauthenticated),
            "Run `fx login` to sign in.",
        ),
        (
            "unknown",
            "",
            r#"{"ids":[]}"#,
            State::Warning,
            None,
            "fx is installed but login state could not be determined.",
        ),
        (
            "unlisted",
            r#"{"auth":"oauth"}"#,
            "oops",
            State::Warning,
            None,
            "fx is installed but model listing failed. Model options may be incomplete.",
        ),
    ];
    for (label, status_json, models_json, state, auth, msg) in cases {
        let res = fx_with(dir.path(), status_json, models_json).await;
        assert_msg(&res, state, msg, label);
        if let Some(expected_auth) = auth {
            assert_eq!(res.auth.status, expected_auth, "{label}");
        }
    }

    let cfg = cli_config(dir.path(), dir.path().join("fx").to_str().unwrap(), &[]);
    let missing = probe(fx(), cfg).await;
    assert!(!missing.installed && missing.cli.is_none());
    assert!(
        missing
            .message
            .as_deref()
            .unwrap()
            .starts_with("fx is not installed or not on PATH.")
    );
}

// ---- Antigravity & trait/version helpers ----------------------------------------------------

#[tokio::test]
async fn antigravity_resolves_without_starting() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("argv.json");
    let agy = || AcpEngineFactory::new(Arc::new(Antigravity::default()));
    let cfg = cli_config(
        dir.path(),
        MOCK,
        &[("GOAT_ACP_ARGV_LOG_PATH", log.to_str().unwrap())],
    );
    let found = probe(agy(), cfg).await;
    assert_msg(&found, State::Warning, AUTH_UNCHECKED_MESSAGE, "agy found");
    assert!(found.installed && !log.exists());
    assert_eq!(found.auth.status, Auth::Unknown);
    assert_eq!(found.auth.auth_type.as_deref(), Some("oauth-personal"));
    assert_eq!(found.binary_path.as_deref(), Some(MOCK));

    let miss_cfg = cli_config(dir.path(), dir.path().join("agy").to_str().unwrap(), &[]);
    let missing = probe(agy(), miss_cfg).await;
    assert!(!missing.installed);
    assert_prefix(
        &missing,
        State::Error,
        "The custom Antigravity executable is missing",
    );

    let key_factory = |api_key: &str| {
        AcpEngineFactory::new(Arc::new(Antigravity {
            auth: AntigravityAuthConfig {
                auth_method: AntigravityAuthMethod::GeminiApiKey,
                api_key: api_key.into(),
                ..Default::default()
            },
            ..Default::default()
        }))
    };
    let unset = probe(key_factory(""), cli_config(dir.path(), MOCK, &[])).await;
    let unset_msg = "Enter a Gemini API key in the Antigravity provider settings.";
    assert_msg(&unset, State::Error, unset_msg, "agy unset key");

    let set_cfg = ProbeConfig {
        antigravity: AntigravityProbeSettings {
            api_key_set: true,
            ..Default::default()
        },
        ..cli_config(dir.path(), MOCK, &[])
    };
    let set = probe(key_factory("test-key"), set_cfg).await;
    let set_msg = "Antigravity is installed. Connect with Gemini API key to load models.";
    assert_eq!(set.message.as_deref(), Some(set_msg));
    assert_eq!(set.auth.auth_type.as_deref(), Some("gemini-api-key"));
}

#[tokio::test]
async fn probe_is_the_engine_factory_method() {
    let factory: Box<dyn EngineFactory> = Box::new(grok().with_probe_config(ProbeConfig {
        enabled: false,
        ..Default::default()
    }));
    let res = factory.probe().await.unwrap();
    assert_msg(
        &res,
        State::Disabled,
        "Grok is disabled in GOAT settings.",
        "trait probe",
    );
}

#[test]
fn cli_version_result_prefers_stdout_falls_back_to_stderr_and_drops_blank() {
    for (stdout, stderr, expected) in [
        ("", "grok 1.2.3\n", Some("1.2.3")),
        ("grok 2.0.0\n", "warning 1.0.0\n", Some("2.0.0")),
        ("   \n", "  ", None),
    ] {
        let got = parse_cli_version_result(&CommandResult {
            stdout: stdout.into(),
            stderr: stderr.into(),
            code: 0,
        });
        assert_eq!(
            got.as_deref(),
            expected,
            "stdout={stdout:?} stderr={stderr:?}"
        );
    }
}
