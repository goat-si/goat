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
    let capabilities = factory.capabilities();
    assert_eq!(capabilities, goat2_engine_sdk::capabilities::opencode());
    // Neither generation streams a running tool's output.
    assert!(capabilities.tools.emits_tool_started);
    assert!(!capabilities.streaming.streams_tool_output);
    assert!(factory.send_gate_support());
    assert!(factory.screen_approval_identity());
    assert!(!factory.setup().can_authenticate && !factory.setup().can_install);
    let probe = |version: &str| {
        let mut probe = external_probe_failure("x", Some(version.into()));
        probe.version = Some(version.into());
        probe
    };
    assert!(factory.supports_plan_mode("opencode", &probe("2.0.28")));
    assert!(factory.supports_plan_mode("opencode", &probe("v2.1.0")));
    assert!(factory.supports_plan_mode("opencode", &probe("1.15.13")));
    assert!(factory.supports_plan_mode("opencode", &probe("v1.19.6")));
    assert!(!factory.supports_plan_mode("opencode", &probe("0.9.0")));
    assert!(!factory.supports_plan_mode("opencode", &probe("unknown")));
    let mut unread = probe("1.19.6");
    unread.version = None;
    assert!(!factory.supports_plan_mode("opencode", &unread));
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
        let asks = install(root, "asks", "#!/bin/sh\necho asked >> calls\nexit 1\n");
        let _asks = goat2_engine_api::macos_asks::test_support::ask_about(&asks);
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
            launch(root, &["missing", "broken", "alias", "asks", "working"]),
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
        // A person asks for a session, so macOS may ask about its program.
        let asks = install(root, "asks", "#!/bin/sh\necho asked >> calls\nexit 1\n");
        let _asks = goat2_engine_api::macos_asks::test_support::ask_about(&asks);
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
        let launch = launch(root, &["first", "asks", "second"]);
        session.instance = Some(target(None, None, Some(launch)));
        let error = OpencodeFactory::new()
            .start(session)
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(
            std::fs::read_to_string(root.join("calls")).unwrap(),
            "first\nasked\nchecked\nsecond\n"
        );
        assert!(error.contains("Cannot find package"));
        assert!(!error.contains("private-input"));
    }
}

/// What a fake server was asked, as `METHOD path` with the JSON body.
#[derive(Clone, Default)]
struct Calls(Arc<Mutex<Vec<(String, Value)>>>);

impl Calls {
    fn add(&self, route: impl Into<String>, body: Value) {
        self.0.lock().unwrap().push((route.into(), body));
    }

    fn bodies(&self, route: &str) -> Vec<Value> {
        let calls = self.0.lock().unwrap();
        let of_route = calls.iter().filter(|(called, _)| called == route);
        of_route.map(|(_, body)| body.clone()).collect()
    }
}

async fn serve(app: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    url
}

fn opencode_ref(id: &str) -> EngineRef {
    EngineRef {
        driver: EngineDriver::Opencode,
        id: id.into(),
    }
}

/// Forks of OpenCode sessions, against fakes that answer as OpenCode 1.19.6, 2.0.28 and 2.6.7 did when asked.
mod fork {
    use super::*;
    use axum::extract::{Path as Segment, Query, State};
    use axum::http::StatusCode;
    use axum::response::{IntoResponse, Response};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use goat2_contracts::EngineTurnRef;
    use goat2_engine_api::NativeForkSpec;
    use serde_json::json;

    const PASSWORD: &str = "fork-secret-pw";
    const FORK: &str = "POST fork";
    const MOVE: &str = "POST move";
    const REMOVE: &str = "DELETE session";
    const UPDATE: &str = "PATCH session";

    pub(super) fn fork_spec(
        cwd: &Path,
        instance: ProviderTarget,
        turn: Option<&str>,
    ) -> NativeForkSpec {
        NativeForkSpec {
            request_id: "req_1".into(),
            source: opencode_ref("ses_source"),
            source_turn: turn.map(|id| EngineTurnRef {
                driver: EngineDriver::Opencode,
                id: id.into(),
            }),
            target_thread_id: ThreadId::from("thr_fork"),
            target_engine: spec(&cwd.to_string_lossy()).engine,
            target_instance: instance,
        }
    }

    /// How a fake answers a fork and what follows it.
    #[derive(Clone)]
    pub(super) struct Answers {
        pub directory: String,
        pub fork: (StatusCode, Value),
        pub moved: StatusCode,
        pub updated: StatusCode,
        /// More of what the server says about the source.
        pub source: Value,
        /// A fork is never answered.
        pub is_stuck: bool,
        pub calls: Calls,
    }

    impl Answers {
        pub(super) fn new(directory: &Path, fork: Value) -> Self {
            Self {
                directory: directory.to_string_lossy().into_owned(),
                fork: (StatusCode::OK, fork),
                moved: StatusCode::NO_CONTENT,
                updated: StatusCode::OK,
                source: json!({}),
                is_stuck: false,
                calls: Calls::default(),
            }
        }
    }

    /// What a server says about the source, for either generation.
    fn session(answers: &Answers, mut own: Value) -> Value {
        let more = answers.source.as_object().unwrap().clone();
        own.as_object_mut().unwrap().extend(more);
        own
    }

    async fn removed(State(answers): State<Answers>, Segment(id): Segment<String>) -> StatusCode {
        answers.calls.add(REMOVE, json!(id));
        StatusCode::NO_CONTENT
    }

    async fn forked(State(answers): State<Answers>, body: Json<Value>) -> Response {
        answers.calls.add(FORK, body.0);
        if answers.is_stuck {
            std::future::pending::<()>().await;
        }
        (answers.fork.0, Json(answers.fork.1)).into_response()
    }

    /// Two exchanges, the first with two assistant steps.
    pub(super) fn v1(answers: &Answers) -> Router {
        let message = |id: &str, role: &str| json!({"info": {"id": id, "role": role}, "parts": []});
        let history = json!([
            message("msg_1", "user"),
            message("msg_2", "assistant"),
            message("msg_3", "assistant"),
            message("msg_4", "user"),
            message("msg_5", "assistant"),
        ]);
        let health = json!({"healthy": true, "version": "1.19.6"});
        Router::new()
            .route("/global/health", get(|| async { Json(health) }))
            .route(
                "/session/{id}",
                get(
                    |State(answers): State<Answers>, Segment(id): Segment<String>| async move {
                        if id != "ses_source" {
                            return StatusCode::NOT_FOUND.into_response();
                        }
                        let own = json!({"id": id, "directory": answers.directory});
                        Json(session(&answers, own)).into_response()
                    },
                )
                .delete(removed)
                .patch(
                    |State(answers): State<Answers>,
                     Segment(id): Segment<String>,
                     Json(body): Json<Value>| async move {
                        answers.calls.add(UPDATE, json!([id, body]));
                        (answers.updated, Json(json!({"id": id})))
                    },
                ),
            )
            .route("/session/{id}/message", get(|| async { Json(history) }))
            .route("/session/{id}/fork", post(forked))
            .with_state(answers.clone())
    }

    /// The same history in pages of two, newest first.
    fn v2(answers: &Answers) -> Router {
        async fn messages(Query(query): Query<BTreeMap<String, String>>) -> Json<Value> {
            let all = [
                ("msg_5", "assistant"),
                ("msg_4", "user"),
                ("msg_3", "assistant"),
                ("msg_2", "assistant"),
                ("msg_1", "user"),
            ];
            let from: usize = query.get("cursor").map_or(0, |at| at.parse().unwrap());
            let page = all.iter().skip(from).take(2);
            let page: Vec<_> = page
                .map(|(id, kind)| json!({"id": id, "type": kind}))
                .collect();
            let next = (from + 2 < all.len()).then(|| (from + 2).to_string());
            Json(json!({"data": page, "cursor": {"next": next}}))
        }
        let info = json!({"version": "2.6.7", "pid": 1});
        Router::new()
            .route("/api/info", get(|| async { Json(info) }))
            .route(
                "/api/event",
                get(|| async {
                    let open = futures_util::stream::pending::<Result<String, std::io::Error>>();
                    let kind = [("content-type", "text/event-stream")];
                    (kind, axum::body::Body::from_stream(open))
                }),
            )
            .route(
                "/api/session/{id}",
                get(
                    |State(answers): State<Answers>, Segment(id): Segment<String>| async move {
                        let location = json!({"directory": answers.directory});
                        let own = json!({"id": id, "location": location});
                        Json(json!({"data": session(&answers, own)}))
                    },
                )
                .delete(removed),
            )
            .route("/api/session/{id}/message", get(messages))
            .route("/api/session/{id}/fork", post(forked))
            .route(
                "/api/session/{id}/move",
                post(
                    |State(answers): State<Answers>,
                     Segment(id): Segment<String>,
                     Json(body): Json<Value>| async move {
                        answers.calls.add(MOVE, json!([id, body]));
                        answers.moved
                    },
                ),
            )
            .with_state(answers.clone())
    }

    async fn ask(app: Router, cwd: &Path, turn: Option<&str>) -> Result<EngineRef, EngineError> {
        let url = serve(app).await;
        let instance = target(Some(&url), Some(PASSWORD), None);
        let result = OpencodeFactory::new()
            .fork(fork_spec(cwd, instance, turn))
            .await;
        let printed = format!("{result:?}");
        assert!(!printed.contains(PASSWORD), "{printed}");
        assert!(!printed.contains(&*cwd.to_string_lossy()), "{printed}");
        result
    }

    #[tokio::test]
    async fn v1_forks_the_whole_session_without_a_turn() {
        let dir = tempfile::tempdir().unwrap();
        let answers = Answers::new(dir.path(), json!({"id": "ses_fork"}));
        let forked = ask(v1(&answers), dir.path(), None).await.unwrap();
        assert_eq!(forked, opencode_ref("ses_fork"));
        assert_eq!(answers.calls.bodies(FORK), [json!({})]);
    }

    /// OpenCode 1.x leaves out the message it is given and everything after it.
    #[tokio::test]
    async fn v1_keeps_the_named_exchange_and_drops_the_later_ones() {
        let dir = tempfile::tempdir().unwrap();
        for (turn, body) in [
            ("msg_1", json!({"messageID": "msg_4"})),
            ("msg_3", json!({"messageID": "msg_4"})),
            ("msg_4", json!({})),
            ("msg_5", json!({})),
        ] {
            let answers = Answers::new(dir.path(), json!({"id": "ses_fork"}));
            ask(v1(&answers), dir.path(), Some(turn)).await.unwrap();
            assert_eq!(answers.calls.bodies(FORK), [body], "{turn}");
        }
    }

    #[tokio::test]
    async fn v2_forks_with_its_own_boundary_field_and_reads_older_pages() {
        let dir = tempfile::tempdir().unwrap();
        for (turn, body) in [
            (None, json!({})),
            (Some("msg_1"), json!({"before": "msg_4"})),
            (Some("msg_3"), json!({"before": "msg_4"})),
            (Some("msg_4"), json!({})),
        ] {
            let answers = Answers::new(dir.path(), json!({"data": {"id": "ses_fork"}}));
            let forked = ask(v2(&answers), dir.path(), turn).await.unwrap();
            assert_eq!(forked, opencode_ref("ses_fork"));
            assert_eq!(answers.calls.bodies(FORK), [body], "{turn:?}");
            assert!(answers.calls.bodies(MOVE).is_empty(), "same folder");
        }
    }

    /// OpenCode 1.x copies everything for a message it does not know, which would show later turns.
    #[tokio::test]
    async fn an_unknown_message_forks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        for is_v2 in [false, true] {
            let answers = Answers::new(dir.path(), json!({"id": "x", "data": {"id": "x"}}));
            let app = if is_v2 { v2(&answers) } else { v1(&answers) };
            let error = ask(app, dir.path(), Some("msg_gone")).await.unwrap_err();
            assert!(matches!(error, EngineError::Unsupported(_)), "{error:?}");
            assert!(answers.calls.bodies(FORK).is_empty());
        }
    }

    #[tokio::test]
    async fn v2_moves_the_fork_to_another_folder() {
        let (dir, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let answers = Answers::new(dir.path(), json!({"data": {"id": "ses_fork"}}));
        ask(v2(&answers), other.path(), None).await.unwrap();
        let to = json!({"directory": other.path().to_string_lossy()});
        assert_eq!(answers.calls.bodies(MOVE), [json!(["ses_fork", to])]);
        assert!(answers.calls.bodies(REMOVE).is_empty());
    }

    #[tokio::test]
    async fn v2_removes_a_fork_that_it_cannot_move() {
        let (dir, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut answers = Answers::new(dir.path(), json!({"data": {"id": "ses_fork"}}));
        answers.moved = StatusCode::BAD_REQUEST;
        let error = ask(v2(&answers), other.path(), None).await.unwrap_err();
        assert!(matches!(error, EngineError::Transport(_)), "{error:?}");
        assert_eq!(answers.calls.bodies(REMOVE), [json!("ses_fork")]);
    }

    /// OpenCode 1.x makes the fork in the folder of its source, whatever the caller asks for.
    #[tokio::test]
    async fn v1_does_not_fork_into_another_folder() {
        let (dir, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let answers = Answers::new(dir.path(), json!({"id": "ses_fork"}));
        let error = ask(v1(&answers), other.path(), None).await.unwrap_err();
        assert!(matches!(error, EngineError::Unsupported(_)), "{error:?}");
        assert!(answers.calls.bodies(FORK).is_empty());
    }

    /// OpenCode 1.x leaves the rules out of a fork. Without them a terminal on it would ask for nothing.
    #[tokio::test]
    async fn a_v1_fork_gets_the_access_rules_of_its_source() {
        let dir = tempfile::tempdir().unwrap();
        let mut answers = Answers::new(dir.path(), json!({"id": "ses_fork"}));
        let rules = json!([{"permission": "bash", "pattern": "*", "action": "ask"}]);
        let metadata = json!({"goatSubagentDeny": false});
        answers.source = json!({"permission": rules, "metadata": metadata});
        ask(v1(&answers), dir.path(), None).await.unwrap();
        let given = json!(["ses_fork", {"permission": rules, "metadata": metadata}]);
        assert_eq!(answers.calls.bodies(UPDATE), [given]);
        assert!(answers.calls.bodies(REMOVE).is_empty());

        answers.calls = Calls::default();
        answers.updated = StatusCode::INTERNAL_SERVER_ERROR;
        let error = ask(v1(&answers), dir.path(), None).await.unwrap_err();
        assert!(matches!(error, EngineError::Transport(_)), "{error:?}");
        assert_eq!(answers.calls.bodies(REMOVE), [json!("ses_fork")]);
    }

    /// Both generations copy messages that the person took back.
    #[tokio::test]
    async fn undone_messages_stay_out_of_a_fork() {
        let dir = tempfile::tempdir().unwrap();
        for (is_v2, field) in [(false, "messageID"), (true, "before")] {
            let app = |answers: &Answers| if is_v2 { v2(answers) } else { v1(answers) };
            let id = json!({"id": "ses_fork", "data": {"id": "ses_fork"}});
            let mut answers = Answers::new(dir.path(), id);
            answers.source = json!({"revert": {"messageID": "msg_4"}});
            ask(app(&answers), dir.path(), None).await.unwrap();
            assert_eq!(answers.calls.bodies(FORK), [json!({field: "msg_4"})]);
            answers.calls = Calls::default();
            answers.source = json!({"revert": {"messageID": "msg_4", "partID": "prt_1"}});
            let error = ask(app(&answers), dir.path(), None).await.unwrap_err();
            assert!(matches!(error, EngineError::Unsupported(_)), "{error:?}");
            assert!(answers.calls.bodies(FORK).is_empty());
        }
    }

    /// Until OpenCode is asked for the fork, a server that is too slow leaves the host its own way.
    #[tokio::test]
    async fn a_server_that_is_not_ready_in_time_forks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        for is_v2 in [false, true] {
            let answers = Answers::new(dir.path(), json!({}));
            let hangs = || get(|| async { std::future::pending::<StatusCode>().await });
            let app = match is_v2 {
                true => v2(&answers).route("/api/session/hangs/message", hangs()),
                false => v1(&answers).route("/session/hangs", hangs()),
            };
            let url = serve(app).await;
            let instance = target(Some(&url), Some(PASSWORD), None);
            let turn = is_v2.then_some("msg_1");
            let mut spec = fork_spec(dir.path(), instance, turn);
            spec.source.id = "hangs".into();
            let mut params = ForkParams::new(&spec).unwrap();
            params.ready_by = tokio::time::Instant::now() + Duration::from_millis(300);
            let asked = async {
                match is_v2 {
                    true => crate::v2::fork(params).await,
                    false => crate::v1::fork(params).await,
                }
            };
            // Well before the limit of a single request.
            let result = tokio::time::timeout(Duration::from_secs(5), asked).await;
            let result = result.expect("the time for everything before the fork counts");
            assert!(
                matches!(result, Err(EngineError::Unsupported(_))),
                "{result:?}"
            );
            assert!(answers.calls.bodies(FORK).is_empty());
        }
    }

    /// Only an answer that says no lets the host fork in another way. After any other one a session may exist.
    #[tokio::test]
    async fn a_refusal_is_told_from_an_unknown_outcome() {
        let dir = tempfile::tempdir().unwrap();
        let secret = json!({"message": format!("{PASSWORD} {}", dir.path().display())});
        for (status, body, is_refusal) in [
            (StatusCode::BAD_REQUEST, &secret, true),
            (StatusCode::NOT_FOUND, &secret, true),
            (StatusCode::INTERNAL_SERVER_ERROR, &secret, false),
            (
                StatusCode::OK,
                &json!({"id": " ", "data": {"id": " "}}),
                false,
            ),
            (StatusCode::OK, &json!({}), false),
            (
                StatusCode::OK,
                &json!({"id": "ses_source", "data": {"id": "ses_source"}}),
                false,
            ),
        ] {
            for is_v2 in [false, true] {
                let mut answers = Answers::new(dir.path(), json!({}));
                answers.fork = (status, body.clone());
                let app = if is_v2 { v2(&answers) } else { v1(&answers) };
                let error = ask(app, dir.path(), None).await.unwrap_err();
                let expected = match is_refusal {
                    true => matches!(error, EngineError::Unsupported(_)),
                    false => matches!(error, EngineError::Transport(_)),
                };
                assert!(expected, "v2 {is_v2} {status} {body}: {error:?}");
                assert_eq!(answers.calls.bodies(FORK).len(), 1);
            }
        }
    }

    /// No server is there to ask, so an answer of another kind would mean that one was looked for.
    #[tokio::test]
    async fn what_names_no_opencode_session_or_message_is_refused_first() {
        let dir = tempfile::tempdir().unwrap();
        let instance = || target(Some("http://127.0.0.1:1"), None, None);
        let refused = async |spec: NativeForkSpec| {
            let error = OpencodeFactory::new().fork(spec).await.unwrap_err();
            assert!(matches!(error, EngineError::Unsupported(_)), "{error:?}");
            error.to_string()
        };
        let mut foreign = fork_spec(dir.path(), instance(), None);
        foreign.source.driver = EngineDriver::Codex;
        assert!(refused(foreign).await.contains("not an OpenCode session"));
        let mut empty = fork_spec(dir.path(), instance(), None);
        empty.source.id = "  ".into();
        assert!(refused(empty).await.contains("not an OpenCode session"));
        // What GOAT's own OpenCode sessions call their turns.
        for turn in ["ses_source:attempt:0b6e", "", "msg_"] {
            let spec = fork_spec(dir.path(), instance(), Some(turn));
            assert!(refused(spec).await.contains("source turn"), "{turn}");
        }
        let mut other = fork_spec(dir.path(), instance(), Some("msg_1"));
        other.source_turn.as_mut().unwrap().driver = EngineDriver::Codex;
        assert!(refused(other).await.contains("source turn"));
        let unreachable = fork_spec(dir.path(), instance(), None);
        assert!(!refused(unreachable).await.contains("127.0.0.1"));
    }
    /// A server that GOAT started for the fork, whose script announces itself once the test serves its port.
    #[cfg(unix)]
    mod owned {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::time::Duration;

        const SCRIPT: &str = r#"#!/bin/sh
if [ "$1" = --version ]; then echo "$FAKE_VERSION"; exit 0; fi
for a in "$@"; do case "$a" in --port=*) port="${a#--port=}";; esac; done
echo $$ > pid
printf '%s' "$port" > port.tmp && mv port.tmp port
i=0
while [ ! -f go ]; do sleep 0.05; i=$((i+1)); [ $i -gt 400 ] && exit 4; done
echo "opencode server listening on http://127.0.0.1:$port"
while :; do sleep 0.05; done
"#;

        fn is_alive(pid: &str) -> bool {
            let mut kill = std::process::Command::new("/bin/sh");
            let status = kill
                .args(["-c", "kill -0 \"$1\" 2>/dev/null", "sh", pid])
                .status();
            status.unwrap().success()
        }

        /// Fork on a server of `version` and say whether its process was left.
        /// None when the call was dropped while OpenCode worked on the fork, which is done without a `status`.
        async fn ask(
            version: &str,
            status: Option<StatusCode>,
        ) -> Option<Result<EngineRef, EngineError>> {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let binary = root.join("opencode");
            std::fs::write(&binary, SCRIPT).unwrap();
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
            let launch = LaunchSpec {
                binary: Some(binary),
                env: [("FAKE_VERSION".to_owned(), version.to_owned())].into(),
                ..LaunchSpec::default()
            };
            let id = json!({"id": "ses_fork", "data": {"id": "ses_fork"}});
            let mut answers = Answers::new(root, id);
            answers.fork.0 = status.unwrap_or_default();
            answers.is_stuck = status.is_none();
            let app = match version.starts_with('2') {
                true => v2(&answers),
                false => v1(&answers),
            };
            let serve = async {
                let port = root.join("port");
                for _ in 0..400 {
                    if port.exists() {
                        break;
                    }
                    // discipline-allow: test-fixed-sleep bounded poll (10 s) for the fake child's port file
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                let port = std::fs::read_to_string(port).expect("the fake child started");
                let at = format!("127.0.0.1:{port}");
                let listener = tokio::net::TcpListener::bind(at).await.unwrap();
                tokio::spawn(async move {
                    let _ = axum::serve(listener, app).await;
                });
                std::fs::write(root.join("go"), "").unwrap();
                let pid = std::fs::read_to_string(root.join("pid")).unwrap();
                assert!(is_alive(pid.trim()));
                pid
            };
            let factory = OpencodeFactory::new();
            let instance = target(None, None, Some(launch));
            let fork = factory.fork(fork_spec(root, instance, None));
            let (result, pid) = if status.is_some() {
                let (result, pid) = tokio::join!(fork, serve);
                assert!(!is_alive(pid.trim()), "{version}: the server still runs");
                (Some(result), pid)
            } else {
                let asked = async {
                    let pid = serve.await;
                    while answers.calls.bodies(FORK).is_empty() {
                        tokio::task::yield_now().await;
                    }
                    pid
                };
                tokio::select! {
                    result = fork => panic!("{result:?}"),
                    pid = asked => (None, pid),
                }
            };
            for _ in 0..400 {
                if !is_alive(pid.trim()) {
                    break;
                }
                // discipline-allow: test-fixed-sleep bounded poll (10 s) for the end of a dropped server
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert!(!is_alive(pid.trim()), "{version}: the server still runs");
            assert_eq!(answers.calls.bodies(FORK).len(), 1);
            result
        }

        #[tokio::test]
        async fn the_server_ends_with_the_fork_however_it_ended() {
            for version in ["1.19.6", "2.6.7"] {
                let forked = ask(version, Some(StatusCode::OK)).await.unwrap().unwrap();
                assert_eq!(forked, opencode_ref("ses_fork"));
                for status in [StatusCode::NOT_FOUND, StatusCode::BAD_GATEWAY] {
                    assert!(ask(version, Some(status)).await.unwrap().is_err());
                }
                assert!(ask(version, None).await.is_none(), "dropped");
            }
        }
    }
}

mod workspace {
    use super::*;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::get;
    use axum::{Json, Router};
    use serde_json::json;

    fn server(skills: StatusCode) -> Router {
        let health = json!({"healthy": true, "version": "1.19.6"});
        let model = json!({"id": "x", "name": "X"});
        let providers =
            json!({"all": [{"id": "openai", "models": {"x": model}}], "connected": ["openai"]});
        Router::new()
            .route("/global/health", get(|| async { Json(health) }))
            .route("/provider", get(|| async { Json(providers) }))
            .route(
                "/skill",
                get(move |headers: HeaderMap| async move {
                    let folder = headers["x-opencode-directory"].to_str().unwrap().to_owned();
                    (skills, Json(json!([{"name": "local", "location": folder}])))
                }),
            )
            .route(
                "/command",
                get(|| async { Json(json!([{"name": "ship"}])) }),
            )
    }

    #[tokio::test]
    async fn the_lists_are_those_of_the_folder() {
        let url = serve(server(StatusCode::OK)).await;
        let result = OpencodeFactory::new()
            .probe_workspace(&target(Some(&url), None, None), "/work/one")
            .await
            .unwrap();
        let skills = result.skills.unwrap();
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].name, "local");
        assert_eq!(skills[0].path, "%2Fwork%2Fone");
        let commands = result.slash_commands.unwrap();
        let names: Vec<_> = commands.iter().map(|command| &*command.name).collect();
        assert_eq!(names, ["compact", "ship"]);
        assert!(!result.slash_commands_pending);
        assert!(!result.checked_at.is_empty());
    }

    /// An empty list would take the place of what the host knows.
    #[tokio::test]
    async fn a_failed_read_is_an_error_without_the_folder() {
        let broken = serve(server(StatusCode::INTERNAL_SERVER_ERROR)).await;
        for url in [&*broken, "http://127.0.0.1:1"] {
            let error = OpencodeFactory::new()
                .probe_workspace(&target(Some(url), Some("ws-pw"), None), "/work/one")
                .await
                .unwrap_err();
            assert!(matches!(error, EngineError::Transport(_)), "{error:?}");
            let text = error.to_string();
            assert!(
                !text.contains("/work/one") && !text.contains("ws-pw"),
                "{text}"
            );
        }
    }
}

mod terminal {
    use super::*;
    use axum::routing::get;
    use axum::{Json, Router};
    use serde_json::json;
    use std::ffi::OsString;

    fn resume(
        factory: &OpencodeFactory,
        target: &ProviderTarget,
    ) -> Result<goat2_engine_api::TerminalLaunch, EngineError> {
        factory.terminal_resume(target, &opencode_ref("ses_1"), &spec("/tmp").engine)
    }

    fn launch(args: &[&str], env: &[(&str, &str)]) -> LaunchSpec {
        let env = env
            .iter()
            .map(|(key, value)| ((*key).into(), (*value).into()));
        LaunchSpec {
            binary: Some("/opt/opencode".into()),
            args: args.iter().map(|arg| (*arg).into()).collect(),
            env: env.collect(),
        }
    }

    #[test]
    fn a_local_session_opens_by_its_id() {
        let factory = OpencodeFactory::new();
        let plain = resume(&factory, &target(None, None, None)).unwrap();
        assert_eq!(plain.program, PathBuf::from("opencode"));
        assert_eq!(plain.args, ["--session", "ses_1"].map(OsString::from));
        assert_eq!(plain.display_args, ["--session", "ses_1"]);
        let own = launch(
            &["--log-level", "WARN"],
            &[("XDG_DATA_HOME", "/work/data"), ("GOAT2_HOST_TOKEN", "x")],
        );
        let own = resume(&factory, &target(Some("  "), Some("ignored"), Some(own))).unwrap();
        assert_eq!(own.program, PathBuf::from("/opt/opencode"));
        let args = ["--log-level", "WARN", "--session", "ses_1"];
        assert_eq!(own.args, args.map(OsString::from));
        let value = |name: &str| own.env.get(&OsString::from(name));
        assert_eq!(value("XDG_DATA_HOME"), Some(&OsString::from("/work/data")));
        assert_eq!(value("GOAT2_HOST_TOKEN"), None);
        assert!(!own.env.values().any(|value| value == "ignored"));
        let mut other = opencode_ref("ses_1");
        other.driver = EngineDriver::Codex;
        let engine = spec("/tmp").engine;
        for session in [other, opencode_ref(" ")] {
            let refused = factory.terminal_resume(&target(None, None, None), &session, &engine);
            assert!(matches!(refused, Err(EngineError::Unsupported(_))));
        }
    }

    /// Its agent runs commands, which could read them.
    #[test]
    fn a_terminal_does_not_inherit_the_sign_in_of_other_providers() {
        let mut launch = Launch::new("opencode").without_host_identity();
        (launch.env_set).push(("CURSOR_API_KEY".into(), "own".into()));
        let inherited = [
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CURSOR_API_KEY",
            "META_API_KEY",
            "GOAT2_HOST_TOKEN",
            "OPENAI_API_KEY",
            "PATH",
        ];
        let inherited = inherited.map(|name| (name.into(), "inherited".into()));
        let env = terminal_env(&launch, inherited.into_iter());
        let expected = [
            ("CURSOR_API_KEY", "own"),
            ("OPENAI_API_KEY", "inherited"),
            ("PATH", "inherited"),
        ];
        let expected = expected.map(|(name, value)| (name.into(), value.into()));
        assert_eq!(env, BTreeMap::from(expected));
    }

    fn server(version: &str) -> Router {
        let info = json!({"version": version, "pid": 1, "healthy": true});
        let path = match version.starts_with('2') {
            true => "/api/info",
            false => "/global/health",
        };
        Router::new().route(path, get(|| async { Json(info) }))
    }

    /// The two generations take the address in different ways, and neither may get the password as an argument.
    #[tokio::test]
    async fn an_external_session_attaches_as_its_generation_does() {
        let v1: &[&str] = &["OPENCODE_SERVER_PASSWORD"];
        let v2: &[&str] = &["OPENCODE_PASSWORD", "OPENCODE_SERVER_PASSWORD"];
        for (version, flag, set) in [("1.19.6", "attach", v1), ("2.6.7", "--server", v2)] {
            let url = serve(server(version)).await;
            let factory = OpencodeFactory::new();
            let stale = launch(
                &[],
                &[
                    ("OPENCODE_SERVER_PASSWORD", "stale"),
                    ("OPENCODE_PASSWORD", "stale"),
                    ("OPENCODE_SERVER_USERNAME", "stale"),
                    // A proxy would read the password on the way to a server of this computer.
                    ("HTTP_PROXY", "stale"),
                    ("https_proxy", "stale"),
                    ("ALL_PROXY", "stale"),
                ],
            );
            let external = target(Some(&url), Some("term-secret"), Some(stale.clone()));
            let early = resume(&factory, &external).err().unwrap();
            assert!(matches!(early, EngineError::NotAllowed(_)), "{early:?}");
            factory.probe_instance(&external).await.unwrap();
            let opened = resume(&factory, &external).unwrap();
            assert_eq!(
                opened.args,
                [flag, &url, "--session", "ses_1"].map(OsString::from)
            );
            assert_eq!(opened.display_args, ["--session", "ses_1"]);
            for name in ["OPENCODE_SERVER_PASSWORD", "OPENCODE_PASSWORD"] {
                let value = opened.env.get(&OsString::from(name));
                let expected = set.contains(&name).then(|| OsString::from("term-secret"));
                assert_eq!(value, expected.as_ref(), "{version} {name}");
            }
            assert!(!opened.env.values().any(|value| value == "stale"));
            // Without a password of its own the server gets none that was meant for another one.
            let open = target(Some(&url), None, Some(stale));
            let opened = resume(&factory, &open).unwrap();
            let names = opened
                .env
                .keys()
                .map(|name| name.to_string_lossy().into_owned());
            assert!(
                !names
                    .into_iter()
                    .any(|name| name.ends_with("PASSWORD") && name.starts_with("OPENCODE"))
            );
            // Another address is another server.
            let moved = target(Some("http://127.0.0.1:1"), None, None);
            assert!(matches!(
                resume(&factory, &moved),
                Err(EngineError::NotAllowed(_))
            ));
        }
    }

    #[test]
    fn an_address_that_would_show_or_leak_a_credential_is_refused() {
        let factory = OpencodeFactory::new();
        for url in [
            "http://me:url-secret@127.0.0.1:4096",
            "http://127.0.0.1:4096/?token=url-secret",
            "http://127.0.0.1:4096/#url-secret",
            "http://example.test:4096",
            "file:///url-secret",
        ] {
            let external = target(Some(url), Some("term-secret"), None);
            let error = resume(&factory, &external).err().unwrap();
            assert!(
                matches!(error, EngineError::NotAllowed(_)),
                "{url}: {error:?}"
            );
            let text = error.to_string();
            assert!(
                !text.contains("url-secret") && !text.contains("term-secret"),
                "{text}"
            );
        }
    }
}

#[test]
fn only_an_external_server_is_a_route_and_its_credentials_stay_out() {
    let factory = OpencodeFactory::new();
    let route = |url: Option<&str>| factory.model_route(&target(url, Some("pw"), None));
    assert_eq!(route(None), None);
    assert_eq!(route(Some("  ")), None);
    let given = Some(" https://me:secret@code.example.test/base?key=secret ");
    assert_eq!(route(given).as_deref(), Some("https://code.example.test"));
    assert_eq!(
        route(Some("http://127.0.0.1:4096")).as_deref(),
        Some("http://127.0.0.1:4096")
    );
}

/// The driver starts its server without the fence, so it must not say that it can start one behind it.
#[test]
fn no_account_claims_the_vault_fence() {
    use goat2_engine_api::vault_fence::VaultFenceSupport;
    let factory = OpencodeFactory::new();
    for url in [None, Some(" "), Some("http://127.0.0.1:4096")] {
        let support = factory.vault_fence_support(&target(url, None, None));
        assert_eq!(support, VaultFenceSupport::Unsupported);
    }
    let external = target(Some("http://127.0.0.1:4096"), None, None);
    assert!(factory.account_files(&external).is_err());
}
