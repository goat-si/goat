//! [OpencodeFactory] dispatch and helper-parity answers (no real OpenCode: fake CLIs and a
//! mock external server).

use std::collections::BTreeMap;

use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode, ThreadId};
use goat2_engine_api::{
    ExternalMcpTransport, McpEndpoint, ResolvedExternalMcpServer, SendPermit, SendRefused,
};

use super::*;

fn spec(cwd: &str) -> SessionSpec {
    SessionSpec::new(
        ThreadId::from("thr_oc"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("opencode"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::from("opencode"),
                model: "openai/gpt-5".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::Unknown("weird".into()),
            cwd: cwd.into(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:4242/mcp".into(),
            bearer_token: "goat-token-0123456789".into(),
        },
    )
}

fn target(
    server_url: Option<&str>,
    password: Option<&str>,
    launch: Option<LaunchSpec>,
) -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::from("opencode-work"),
        launch,
        home: None,
        shared_home: None,
        server_url: server_url.map(str::to_owned),
        server_password: password.map(str::to_owned),
    }
}

fn mcp(name: &str) -> ResolvedExternalMcpServer {
    ResolvedExternalMcpServer {
        name: name.into(),
        provider_name: name.into(),
        transport: ExternalMcpTransport::Http {
            url: "https://mcp.example.test".into(),
            headers: BTreeMap::new(),
        },
    }
}

#[test]
fn start_params_follow_the_helper_initialize_rules() {
    let factory = OpencodeFactory::new();
    let mut spec = spec("/tmp/ws");
    spec.resume = Some(EngineRef {
        driver: EngineDriver::Opencode,
        id: "ses_1".into(),
    });
    spec.instance = Some(target(
        Some("  http://127.0.0.1:4096  "),
        Some("ext-pw"),
        Some(LaunchSpec {
            binary: Some("/opt/opencode".into()),
            args: vec!["--x".into()],
            env: BTreeMap::from([("GOAT_BROWSER_TOOLS".to_owned(), "instance".to_owned())]),
        }),
    ));
    spec.external_mcp_servers = vec![mcp("goat"), mcp("docs")];
    spec.skills.set_safe_env("GOAT_BROWSER_TOOLS", "skills");
    spec.skills.set_safe_env("GOAT_CUA_ENABLED", "1");
    let params = factory.start_params(&spec);
    assert_eq!(params.resume.as_deref(), Some("ses_1"));
    assert_eq!(params.settings.runtime_mode, RuntimeMode::ApprovalRequired);
    assert_eq!(
        params.settings.interaction_mode,
        ProviderInteractionMode::Default
    );
    assert_eq!(params.instance_id, "opencode-work");
    let external = params.external.clone().unwrap();
    assert_eq!(
        (external.url.as_str(), external.password.as_str()),
        ("http://127.0.0.1:4096", "ext-pw")
    );
    let names: Vec<&str> = params
        .external_mcp_servers
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(names, ["docs"], "the reserved goat name is never forwarded");
    let launch = params.launch.clone().unwrap().spec;
    assert_eq!(
        launch.env["GOAT_BROWSER_TOOLS"], "instance",
        "the instance env wins"
    );
    assert_eq!(launch.env["GOAT_CUA_ENABLED"], "1");
    let printed = format!("{params:?}");
    assert!(
        !printed.contains("ext-pw") && !printed.contains("goat-token"),
        "{printed}"
    );

    spec.resume = Some(EngineRef {
        driver: EngineDriver::Cursor,
        id: "agent".into(),
    });
    spec.instance = Some(target(Some("   "), Some("ignored"), None));
    let params = factory.start_params(&spec);
    assert_eq!(params.resume, None, "only an OpenCode engine ref resumes");
    assert!(
        params.external.is_none(),
        "a password alone never makes an external server"
    );
}

#[test]
fn static_answers_match_the_helper_factory() {
    let factory = OpencodeFactory::new();
    assert_eq!(
        factory.capabilities(),
        goat2_engine_sdk::capabilities::opencode()
    );
    assert!(factory.send_gate_support());
    assert!(factory.screen_approval_identity());
    assert!(!factory.setup().can_authenticate && !factory.setup().can_install);
    let probe = |version: &str| {
        let mut probe = external_probe_failure("x", Some(version.into()));
        probe.version = Some(version.into());
        probe
    };
    assert!(factory.supports_plan_mode(&probe("2.0.28")));
    assert!(factory.supports_plan_mode(&probe("v2.1.0")));
    assert!(!factory.supports_plan_mode(&probe("1.15.13")));
    assert!(matches!(
        factory.terminal_resume(
            &target(None, None, None),
            &EngineRef {
                driver: EngineDriver::Opencode,
                id: "s".into()
            },
            &spec("/tmp").engine
        ),
        Err(EngineError::Unsupported(_))
    ));
}

#[tokio::test]
async fn external_outage_does_not_request_cli_repair() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    // Disconnect before replying to generation selection.
    tokio::spawn(async move { drop(listener.accept().await.unwrap()) });
    let probe = OpencodeFactory::new()
        .probe_instance(&target(Some(&url), None, None))
        .await
        .unwrap();
    assert!(probe.installed);
    assert_eq!(probe.cli, None);
    assert_eq!(
        probe.auth.status,
        goat2_contracts::ServerProviderAuthStatus::Unknown
    );
    assert_eq!(probe.status, ServerProviderState::Warning);
    assert_eq!(
        probe.auth.login_state,
        Some(goat2_contracts::ProviderLoginState::Error)
    );
    assert!(
        probe
            .message
            .unwrap()
            .contains("Check that the server is running")
    );
}

#[test]
fn external_probe_failures_use_fixed_texts() {
    let auth = external_probe_failure(
        "401 Unauthorized: the OpenCode server rejected the password.",
        None,
    );
    assert_eq!(
        auth.message.as_deref(),
        Some("OpenCode server rejected authentication. Check the server URL and password.")
    );
    assert_eq!(auth.status, ServerProviderState::Error);
    let kept = external_probe_failure("The server did not identify itself as OpenCode.", None);
    assert_eq!(
        kept.message.as_deref(),
        Some("The server did not identify itself as OpenCode.")
    );
    let hidden = external_probe_failure("connect ECONNREFUSED secret-host:1", None);
    assert_eq!(
        hidden.message.as_deref(),
        Some(
            "Couldn't reach the configured OpenCode server. Check that the server is running and the URL is correct."
        )
    );
}

struct Refusing;

#[async_trait]
impl SendGate for Refusing {
    async fn acquire(&self) -> Result<SendPermit, SendRefused> {
        Err(SendRefused)
    }
}

#[tokio::test]
async fn a_refusing_gate_starts_nothing() {
    let factory = OpencodeFactory::new();
    let mut spec = spec("/nonexistent-folder");
    spec.instance = Some(target(
        None,
        None,
        Some(LaunchSpec {
            binary: Some("/nonexistent/opencode".into()),
            ..LaunchSpec::default()
        }),
    ));
    let error = factory
        .start_gated(spec, Some(Arc::new(Refusing)))
        .await
        .unwrap_err();
    assert_eq!(
        error,
        EngineError::NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN.into())
    );
}

#[tokio::test]
async fn an_unidentified_runtime_fails_to_start_with_the_fixed_text() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = spec(&dir.path().to_string_lossy());
    spec.instance = Some(target(
        None,
        None,
        Some(LaunchSpec {
            binary: Some(dir.path().join("missing-opencode")),
            ..LaunchSpec::default()
        }),
    ));
    let error = OpencodeFactory::new().start(spec).await.unwrap_err();
    assert_eq!(error, EngineError::StartFailed(SELECT_FAILED.into()));
}

#[cfg(unix)]
mod cli {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn fake(dir: &Path, version_line: &str) -> PathBuf {
        let path = dir.join("opencode");
        std::fs::write(&path, format!("#!/bin/sh\necho '{version_line}'\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[tokio::test]
    async fn the_installed_cli_picks_the_generation() {
        let dir = tempfile::tempdir().unwrap();
        for (line, expected) in [
            ("opencode 1.15.13", Generation::V1),
            ("v2.0.28", Generation::V2),
        ] {
            let launch = LaunchSpec {
                binary: Some(fake(dir.path(), line)),
                ..LaunchSpec::default()
            };
            let probed =
                OpencodeFactory::generation(&mut Some(launch.into()), Some(dir.path()), None)
                    .await
                    .unwrap();
            assert_eq!(probed.generation, expected, "{line}");
        }
        let launch = LaunchSpec {
            binary: Some(fake(dir.path(), "no version here")),
            ..LaunchSpec::default()
        };
        assert!(
            OpencodeFactory::generation(&mut Some(launch.into()), Some(dir.path()), None)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_missing_cli_probes_as_missing_and_clears_usage() {
        let dir = tempfile::tempdir().unwrap();
        let target = target(
            None,
            None,
            Some(LaunchSpec {
                binary: Some(dir.path().join("no-opencode")),
                ..LaunchSpec::default()
            }),
        );
        let outcome = OpencodeFactory::new()
            .probe_instance_full(&target, &ProbeOptions::default())
            .await
            .unwrap();
        assert!(!outcome.probe.installed);
        assert_eq!(outcome.probe.status, ServerProviderState::Error);
        assert_eq!(outcome.usage, ProbeUsageUpdate::Clear);
    }
}

#[tokio::test]
async fn an_external_server_that_rejects_the_password_probes_unauthenticated_without_leaking_it() {
    use axum::http::StatusCode;
    let app = axum::Router::new().fallback(|| async { StatusCode::UNAUTHORIZED });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let factory = OpencodeFactory::new();
    let outcome = factory
        .probe_instance_full(
            &target(Some(&url), Some("ext-secret-pw"), None),
            &ProbeOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(outcome.probe.status, ServerProviderState::Error);
    assert_eq!(
        outcome.probe.message.as_deref(),
        Some("OpenCode server rejected authentication. Check the server URL and password.")
    );
    assert!(!format!("{outcome:?}").contains("ext-secret-pw"));
    assert_eq!(
        factory.capabilities(),
        goat2_engine_sdk::capabilities::opencode(),
        "a failed probe keeps the static flags"
    );
}

#[cfg(unix)]
mod cli_path {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn install(root: &Path, name: &str, body: &str) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("opencode");
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn launch(root: &Path, names: &[&str]) -> LaunchSpec {
        let path = std::env::join_paths(names.iter().map(|name| root.join(name))).unwrap();
        LaunchSpec {
            args: vec!["--custom".into()],
            env: [
                ("PATH".into(), path.into_string().unwrap()),
                (
                    "XDG_CACHE_HOME".into(),
                    root.join("cache").display().to_string(),
                ),
                ("OPENCODE_MODELS_PATH".into(), String::new()),
                ("OPENCODE_MODELS_URL".into(), String::new()),
                ("OPENCODE_DISABLE_MODELS_FETCH".into(), String::new()),
            ]
            .into(),
            ..Default::default()
        }
    }

    async fn check(root: &Path, launch: LaunchSpec) -> ProviderProbeResult {
        OpencodeFactory::new()
            .probe_instance_with_catalog(&target(None, None, Some(launch)), Some(root))
            .await
            .unwrap()
            .0
            .probe
    }

    const BROKEN: &str = r#"#!/bin/sh
echo broken >> calls
echo "Error: Cannot find module 'private-input' secret-suffix" >&2
echo "Node.js v22.2.0" >&2
exit 1
"#;

    #[tokio::test]
    async fn version_pins_the_catalog_and_server_to_the_same_installation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        install(root, "missing", "#!/missing/opencode-interpreter\n");
        let broken = install(root, "broken", BROKEN);
        std::fs::create_dir(root.join("alias")).unwrap();
        std::os::unix::fs::symlink(broken, root.join("alias/opencode")).unwrap();
        install(
            root,
            "working",
            r#"#!/bin/sh
if [ "$1" = --version ] && [ "$#" -eq 1 ]; then echo version >> calls; echo 1.2.3; exit; fi
[ "$1" = --custom ] || exit 2
case "$2" in
models) [ "$3" = --refresh ] && echo refresh >> calls ;;
serve) echo serve >> calls; exit 3 ;;
esac
"#,
        );
        let probe = check(
            root,
            launch(root, &["missing", "broken", "alias", "working"]),
        )
        .await;
        assert_eq!(probe.version.as_deref(), Some("1.2.3"));
        assert_eq!(
            std::fs::read_to_string(root.join("calls")).unwrap(),
            "broken\nversion\nrefresh\nserve\n"
        );
    }

    #[tokio::test]
    async fn explicit_version_failure_keeps_only_a_safe_node_cause() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut spec = launch(root, &["other"]);
        spec.binary = Some(install(root, "pinned", BROKEN));
        install(
            root,
            "other",
            "#!/bin/sh\necho wrong >> calls\necho 2.0.3\n",
        );
        let probe = check(root, spec).await;
        assert!(probe.installed);
        let message = probe.message.unwrap();
        assert!(message.contains("Cannot find module"));
        assert!(!message.contains("private-input") && !message.contains("secret-suffix"));
        assert_eq!(
            std::fs::read_to_string(root.join("calls")).unwrap(),
            "broken\n"
        );
    }

    #[tokio::test]
    async fn version_auth_failure_stops_before_the_next_candidate() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        install(
            root,
            "one",
            "#!/bin/sh\necho first >> calls; echo 'Unauthorized' >&2; exit 1\n",
        );
        install(root, "two", "#!/bin/sh\necho unexpected >> calls; exit 1\n");
        let probe = check(root, launch(root, &["one", "two"])).await;
        assert_eq!(probe.status, ServerProviderState::Error);
        assert_eq!(
            std::fs::read_to_string(root.join("calls")).unwrap(),
            "first\n"
        );
    }

    #[tokio::test]
    async fn serve_death_selects_a_later_cli_and_preserves_safe_diagnostics() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        install(
            root,
            "first",
            r#"#!/bin/sh
case "$*" in
--version) echo 2.0.3 ;;
"--custom serve "*) echo first >> calls; exit 1 ;;
esac
"#,
        );
        install(
            root,
            "second",
            r#"#!/bin/sh
case "$*" in
--version) echo checked >> calls; echo 2.0.4 ;;
"--custom serve "*) echo second >> calls; echo "Error: Cannot find package 'private-input'" >&2; exit 1 ;;
esac
"#,
        );
        let mut session = spec(&root.to_string_lossy());
        session.instance = Some(target(None, None, Some(launch(root, &["first", "second"]))));
        let error = OpencodeFactory::new()
            .start(session)
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(
            std::fs::read_to_string(root.join("calls")).unwrap(),
            "first\nchecked\nsecond\n"
        );
        assert!(error.contains("Cannot find package"));
        assert!(!error.contains("private-input"));
    }
}
