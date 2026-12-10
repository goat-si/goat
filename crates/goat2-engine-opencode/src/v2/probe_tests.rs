//! Port of `apps/engine-helper/test/opencode2-probe.test.ts` and the probe parts of
//! `opencode-usage.test.ts` against a scripted 2.x mock behind a fake owned server, with the
//! probe's clock injected (sleeps advance it at once, as the helper's tests did).

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    Router,
    extract::State,
    http::{StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use goat2_engine_sdk::catalog::ProbeCatalogUpdate;
use serde_json::{Value, json};

use super::{Clock, Deps, GoUsage, GoUsageRequest, probe};
use crate::{
    seam::{ExternalServer, ProbeParams, ProbeReport, UsageReport},
    select::{Generation, Probed},
    v2::test_support::{FakeServer, Mock, PASSWORD, Started, launcher},
};

/// The helper tests' injected clock: `sleep` advances `now` at once.
#[derive(Default)]
struct ManualClock {
    now: Mutex<Duration>,
    sleeps: Mutex<Vec<Duration>>,
}

impl ManualClock {
    fn at(start: Duration) -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(start),
            sleeps: Mutex::new(Vec::new()),
        })
    }
    fn advance(&self, by: Duration) {
        *self.now.lock().unwrap() += by;
    }
}

#[async_trait]
impl Clock for ManualClock {
    fn now(&self) -> Duration {
        *self.now.lock().unwrap()
    }
    async fn sleep(&self, duration: Duration) {
        self.sleeps.lock().unwrap().push(duration);
        self.advance(duration);
        tokio::task::yield_now().await;
    }
}

type Answer = Box<dyn FnMut(usize) -> Response + Send>;

fn ok(body: Value) -> Response {
    axum::Json(body).into_response()
}

fn model(id: &str, changes: Value) -> Value {
    let mut model = json!({
        "id": id, "providerID": "provider", "name": id, "variants": [{"id": "low"}, {"id": "high"}],
        "family": "family", "time": {"released": 1}, "cost": [{"input": 1, "output": 2}], "status": "active",
    });
    for (key, value) in changes.as_object().unwrap() {
        model[key] = value.clone();
    }
    model
}

fn activating() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(
            json!({"_tag": "ServiceUnavailableError", "service": "plugin", "message": "not ready"}),
        ),
    )
        .into_response()
}

/// What each scripted route answers; None = 404.
struct Script {
    models: Answer,
    providers: Answer,
    skills: Option<Answer>,
    commands: Option<Answer>,
    usage: Option<Answer>,
    /// The provider route never answers (and notes when its request is dropped).
    provider_hangs: bool,
    reads: std::collections::HashMap<&'static str, usize>,
    queries: Vec<String>,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            models: Box::new(|_| ok(json!({"data": [model("model-1", json!({}))]}))),
            providers: Box::new(|_| {
                ok(
                    json!({"data": [{"id": "provider", "name": "Provider Name", "activation": "disabled", "settings": {"apiKey": "secret"}}]}),
                )
            }),
            skills: None,
            commands: None,
            usage: None,
            provider_hangs: false,
            reads: Default::default(),
            queries: Vec::new(),
        }
    }
}

#[derive(Clone)]
struct Shared {
    script: Arc<Mutex<Script>>,
    provider_dropped: Arc<AtomicBool>,
}

struct DropFlag(Arc<AtomicBool>);
impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn answer(shared: &Shared, route: &'static str, uri: &Uri) -> Response {
    let mut script = shared.script.lock().unwrap();
    let count = {
        let reads = script.reads.entry(route).or_default();
        *reads += 1;
        *reads
    };
    script
        .queries
        .push(format!("{route}?{}", uri.query().unwrap_or_default()));
    let answer = match route {
        "model" => Some(&mut script.models),
        "provider" => Some(&mut script.providers),
        "skill" => script.skills.as_mut(),
        "command" => script.commands.as_mut(),
        _ => script.usage.as_mut(),
    };
    match answer {
        Some(answer) => answer(count),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn models(State(shared): State<Shared>, uri: Uri) -> Response {
    answer(&shared, "model", &uri)
}
async fn providers(State(shared): State<Shared>, uri: Uri) -> Response {
    if shared.script.lock().unwrap().provider_hangs {
        let _flag = DropFlag(shared.provider_dropped.clone());
        std::future::pending::<()>().await;
    }
    answer(&shared, "provider", &uri)
}
async fn skills(State(shared): State<Shared>, uri: Uri) -> Response {
    answer(&shared, "skill", &uri)
}
async fn commands(State(shared): State<Shared>, uri: Uri) -> Response {
    answer(&shared, "command", &uri)
}
async fn usage(State(shared): State<Shared>, uri: Uri) -> Response {
    answer(&shared, "usage", &uri)
}

struct Fixture {
    mock: Mock,
    shared: Shared,
    server: Arc<FakeServer>,
    started: Arc<Mutex<Vec<Started>>>,
    clock: Arc<ManualClock>,
    go_calls: Arc<AtomicUsize>,
}

const CWD: &str = "/workspace";

impl Fixture {
    async fn new(script: Script) -> Self {
        let shared = Shared {
            script: Arc::new(Mutex::new(script)),
            provider_dropped: Arc::new(AtomicBool::new(false)),
        };
        let extra = Router::new()
            .route("/api/model", get(models))
            .route("/api/provider", get(providers))
            .route("/api/skill", get(skills))
            .route("/api/command", get(commands))
            .route("/api/experimental/usage/limits", get(usage))
            .with_state(shared.clone());
        let mock = Mock::start(extra).await;
        {
            let mut state = mock.state.lock().unwrap();
            state.password = None;
            state.version = "2.2.5".into();
        }
        let server = FakeServer::new(&mock.url, "");
        Self {
            mock,
            shared,
            server,
            started: Arc::new(Mutex::new(Vec::new())),
            clock: ManualClock::at(Duration::ZERO),
            go_calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn params(&self) -> ProbeParams {
        ProbeParams {
            instance_id: "opencode".into(),
            cwd: Some(PathBuf::from(CWD)),
            launch: Some(goat2_engine_api::LaunchSpec {
                binary: Some("custom-opencode".into()),
                args: vec!["--custom".into()],
                env: [("EXAMPLE".to_owned(), "value".to_owned())].into(),
            }),
            external: None,
        }
    }

    /// A legacy Go reader that counts calls and answers one 12 % window.
    fn go_usage(&self) -> GoUsage {
        let calls = self.go_calls.clone();
        Arc::new(move |request: GoUsageRequest| {
            calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                UsageReport::Snapshot(
                    serde_json::from_value(json!({
                        "providerInstanceId": request.instance_id,
                        "checkedAt": request.checked_at,
                        "windows": [{"id": "go_rolling", "kind": "session", "label": "Go · Session", "usedPercent": 12}],
                    }))
                    .unwrap(),
                )
            })
        })
    }

    fn deps(&self) -> Deps {
        Deps {
            selected: Some(Probed {
                generation: Generation::V2,
                version: "2.0.28".into(),
            }),
            started_at: None,
            clock: self.clock.clone(),
            launcher: Some(launcher(self.server.clone(), self.started.clone())),
            go_usage: Some(self.go_usage()),
        }
    }

    async fn probe(&self) -> ProbeReport {
        probe(self.params(), self.deps()).await.unwrap()
    }

    fn reads(&self, route: &'static str) -> usize {
        self.shared
            .script
            .lock()
            .unwrap()
            .reads
            .get(route)
            .copied()
            .unwrap_or_default()
    }
}

fn status(report: &ProbeReport) -> String {
    serde_json::to_value(report.probe.status)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

fn probe_json(report: &ProbeReport) -> Value {
    serde_json::to_value(&report.probe).unwrap()
}

fn native_goals(report: &ProbeReport) -> Option<bool> {
    report
        .capabilities
        .as_ref()
        .and_then(|capabilities| capabilities.turns.supports_native_goals)
}

#[tokio::test]
async fn a_normal_launch_reads_the_inventory_and_lists_models_without_connected_providers() {
    let fixture = Fixture::new(Script {
        models: Box::new(|_| {
            ok(json!({"data": [model("model-1", json!({})), model("model-2", json!({"name": "Alpha", "time": {"released": 2}}))]}))
        }),
        ..Script::default()
    })
    .await;
    let report = fixture.probe().await;
    let probe = probe_json(&report);
    assert_eq!(status(&report), "ready");
    assert_eq!(probe["auth"], json!({"status": "authenticated"}));
    assert_eq!(probe["version"], "2.2.5");
    assert_eq!(probe["message"], "OpenCode 2.2.5 lists 2 models.");
    assert_eq!(native_goals(&report), Some(true));
    let rows: Vec<Value> = probe["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| json!([m["slug"], m["subProvider"], m["isLegacy"]]))
        .collect();
    assert_eq!(
        rows,
        [
            json!(["provider/model-2", "Provider Name", null]),
            json!(["provider/model-1", "Provider Name", true])
        ]
    );
    assert_eq!(
        probe["models"][0]["capabilities"]["optionDescriptors"][0]["currentValue"],
        "goat:default"
    );
    let started = fixture.started.lock().unwrap().clone();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].cwd, PathBuf::from(CWD));
    assert_eq!(started[0].launch, fixture.params().launch);
    assert_eq!((fixture.reads("model"), fixture.reads("provider")), (2, 2));
    let located = "location%5Bdirectory%5D=%2Fworkspace";
    let queries = fixture.shared.script.lock().unwrap().queries.clone();
    for route in ["model", "provider"] {
        assert!(
            queries.contains(&format!("{route}?{located}")),
            "{queries:?}"
        );
    }
    assert_eq!(fixture.server.closes(), 1);
    assert!(!probe.to_string().contains("secret"));
}

#[tokio::test]
async fn an_empty_inventory_is_a_warning_with_unknown_auth_and_version_capabilities() {
    let fixture = Fixture::new(Script {
        models: Box::new(|_| ok(json!({"data": []}))),
        providers: Box::new(|_| ok(json!({"data": []}))),
        ..Script::default()
    })
    .await;
    let report = fixture.probe().await;
    assert_eq!(status(&report), "warning");
    assert_eq!(probe_json(&report)["auth"], json!({"status": "unknown"}));
    assert_eq!(probe_json(&report)["models"], json!([]));
    assert_eq!(native_goals(&report), Some(true));
    assert_eq!(fixture.server.closes(), 1);
}

#[tokio::test]
async fn provider_names_are_optional_and_fall_back_to_the_provider_id() {
    let answers: Vec<Answer> = vec![
        Box::new(|_| (StatusCode::INTERNAL_SERVER_ERROR, "secret provider error").into_response()),
        Box::new(|_| ok(json!({"data": "bad"}))),
        Box::new(|_| ok(json!({"data": []}))),
    ];
    for providers in answers {
        let fixture = Fixture::new(Script {
            providers,
            ..Script::default()
        })
        .await;
        let report = fixture.probe().await;
        assert_eq!(status(&report), "ready");
        assert_eq!(probe_json(&report)["models"][0]["subProvider"], "provider");
        assert_eq!(fixture.server.closes(), 1);
    }
}

#[tokio::test]
async fn a_malformed_or_failed_model_catalog_is_an_error_without_capabilities_or_secrets() {
    let answers: Vec<Answer> = vec![
        Box::new(|_| ok(json!({"data": "bad"}))),
        Box::new(|_| ok(json!({"data": [model("bad", json!({"variants": null}))]}))),
        Box::new(|_| (StatusCode::INTERNAL_SERVER_ERROR, "secret model error").into_response()),
        Box::new(|_| {
            (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({"message": "secret declared error"})),
            )
                .into_response()
        }),
    ];
    for models in answers {
        let fixture = Fixture::new(Script {
            models,
            ..Script::default()
        })
        .await;
        let report = fixture.probe().await;
        assert_eq!(status(&report), "error");
        assert!(report.capabilities.is_none());
        assert_eq!(probe_json(&report)["models"], json!([]));
        assert_eq!(
            probe_json(&report)["message"],
            "OpenCode could not be probed"
        );
        assert!(!probe_json(&report).to_string().contains("secret"));
        assert_eq!(fixture.server.closes(), 1);
    }
}

#[tokio::test]
async fn native_goals_follow_the_running_version() {
    for (version, enabled) in [
        ("2.2.4", false),
        ("2.2.5-rc.1", false),
        ("2.2.5", true),
        ("2.2.5+build.1", true),
        ("2.3.0", true),
    ] {
        let fixture = Fixture::new(Script::default()).await;
        fixture.mock.state.lock().unwrap().version = version.into();
        let report = fixture.probe().await;
        assert_eq!(native_goals(&report), Some(enabled), "{version}");
        assert_eq!(probe_json(&report)["version"], version);
        assert_eq!(fixture.server.closes(), 1);
    }
}

#[tokio::test]
async fn an_invalid_or_v1_running_version_fails_and_still_closes_and_v1_selection_never_starts() {
    for version in ["1.9.0", "not a version", "opencode 2.2.5"] {
        let fixture = Fixture::new(Script::default()).await;
        fixture.mock.state.lock().unwrap().version = version.into();
        let report = fixture.probe().await;
        assert_eq!(status(&report), "error", "{version}");
        assert!(report.capabilities.is_none());
        assert_eq!(fixture.server.closes(), 1, "{version}");
    }
    let fixture = Fixture::new(Script::default()).await;
    let mut deps = fixture.deps();
    deps.selected = Some(Probed {
        generation: Generation::V1,
        version: "1.2.3".into(),
    });
    let report = probe(fixture.params(), deps).await.unwrap();
    assert_eq!(status(&report), "error");
    assert_eq!(probe_json(&report)["version"], "1.2.3");
    assert!(fixture.started.lock().unwrap().is_empty());
    assert_eq!(fixture.server.closes(), 0);
}

#[tokio::test]
async fn a_missing_binary_is_not_installed_and_a_startup_failure_keeps_the_selected_version() {
    let fixture = Fixture::new(Script::default()).await;
    let mut params = fixture.params();
    params.launch = Some(goat2_engine_api::LaunchSpec {
        binary: Some("/definitely-not-an-opencode-binary".into()),
        args: vec![],
        env: Default::default(),
    });
    let mut deps = fixture.deps();
    deps.selected = None;
    let missing = probe(params, deps).await.unwrap();
    let json = probe_json(&missing);
    assert_eq!(json["installed"], false);
    assert_eq!(json["cli"], "missing");
    assert_eq!(status(&missing), "error");
    assert!(json["version"].is_null());
    assert_eq!(missing.usage, UsageReport::Clear);

    let mut deps = fixture.deps();
    deps.launcher = Some(Arc::new(|_| {
        Box::pin(async { Err("secret startup failure".to_owned()) })
    }));
    let failed = probe(fixture.params(), deps).await.unwrap();
    let json = probe_json(&failed);
    assert_eq!(json["installed"], true);
    assert_eq!(json["cli"], "present");
    assert_eq!(json["version"], "2.0.28");
    assert_eq!(status(&failed), "error");
    assert!(!json.to_string().contains("secret"));
}

#[cfg(unix)]
#[tokio::test]
async fn binary_selection_forwards_arguments_cwd_and_launch_environment_before_startup() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new(Script::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("opencode");
    std::fs::write(
        &binary,
        "#!/bin/sh\nif [ \"$PROBE_TEST\" = present ] && [ \"$PWD\" = \"$PROBE_CWD\" ] && [ \"$1\" = --custom ] && [ \"$2\" = --version ]; then printf '2.0.28'; fi\n",
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cwd = dir.path().canonicalize().unwrap();
    let launch = goat2_engine_api::LaunchSpec {
        binary: Some(binary),
        args: vec!["--custom".into()],
        env: [
            ("PROBE_TEST".to_owned(), "present".to_owned()),
            ("PROBE_CWD".to_owned(), cwd.to_string_lossy().into_owned()),
        ]
        .into(),
    };
    let mut params = fixture.params();
    params.cwd = Some(cwd.clone());
    params.launch = Some(launch.clone());
    let mut deps = fixture.deps();
    deps.selected = None;
    let report = probe(params, deps).await.unwrap();
    assert_eq!(status(&report), "ready");
    let started = fixture.started.lock().unwrap()[0].clone();
    assert_eq!((started.cwd, started.launch), (cwd, Some(launch)));
    assert_eq!(fixture.server.closes(), 1);
}

#[tokio::test]
async fn a_failed_model_read_cancels_the_concurrent_provider_read_and_closes_the_runtime() {
    let fixture = Fixture::new(Script {
        models: Box::new(|_| (StatusCode::INTERNAL_SERVER_ERROR, "bad catalog").into_response()),
        provider_hangs: true,
        ..Script::default()
    })
    .await;
    let report = fixture.probe().await;
    assert_eq!(status(&report), "error");
    assert_eq!(fixture.server.closes(), 1);
    let mut dropped = false;
    for _ in 0..200 {
        if fixture.shared.provider_dropped.load(Ordering::SeqCst) {
            dropped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(dropped, "the provider read was cancelled");
}

#[tokio::test]
async fn cold_and_partial_catalogs_settle_only_after_two_matching_non_empty_reads() {
    let fixture = Fixture::new(Script {
        models: Box::new(|count| {
            let values = [
                json!([]),
                json!([model("a", json!({}))]),
                json!([model("a", json!({})), model("b", json!({}))]),
                json!([model("a", json!({})), model("b", json!({}))]),
            ];
            ok(json!({"data": values[(count - 1).min(3)]}))
        }),
        ..Script::default()
    })
    .await;
    let report = fixture.probe().await;
    assert_eq!(status(&report), "ready");
    let slugs: Vec<Value> = probe_json(&report)["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["slug"].clone())
        .collect();
    assert_eq!(slugs, [json!("provider/a"), json!("provider/b")]);
    assert_eq!(fixture.reads("model"), 4);
    assert_eq!(fixture.server.closes(), 1);
}

#[tokio::test]
async fn unsettled_and_permanently_empty_catalogs_are_a_warning_without_models() {
    for empty in [false, true] {
        let fixture = Fixture::new(Script {
            models: Box::new(move |count| {
                if empty {
                    ok(json!({"data": []}))
                } else {
                    ok(json!({"data": [model(&format!("model-{count}"), json!({}))]}))
                }
            }),
            providers: Box::new(|_| ok(json!({"data": []}))),
            ..Script::default()
        })
        .await;
        let report = fixture.probe().await;
        assert_eq!(status(&report), "warning");
        assert_eq!(probe_json(&report)["models"], json!([]));
        assert_eq!(
            probe_json(&report)["message"],
            "OpenCode is still starting its plugins; models will appear on the next check."
        );
        if !empty {
            assert!(fixture.reads("model") > 1);
        }
    }
}

#[tokio::test]
async fn plugin_activation_errors_retry_on_the_injected_clock_before_settling() {
    let fixture = Fixture::new(Script {
        models: Box::new(|count| {
            if count <= 2 {
                activating()
            } else {
                ok(json!({"data": [model("ready", json!({}))]}))
            }
        }),
        providers: Box::new(|_| ok(json!({"data": []}))),
        ..Script::default()
    })
    .await;
    let report = fixture.probe().await;
    assert_eq!(status(&report), "ready");
    assert_eq!(fixture.reads("model"), 4);
    assert_eq!(
        *fixture.clock.sleeps.lock().unwrap(),
        [
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_millis(250)
        ]
    );
}

#[tokio::test]
async fn endless_plugin_activation_returns_a_warning_within_the_25_second_budget() {
    let fixture = Fixture::new(Script {
        models: Box::new(|_| activating()),
        providers: Box::new(|_| ok(json!({"data": []}))),
        ..Script::default()
    })
    .await;
    let report = fixture.probe().await;
    let json = probe_json(&report);
    assert_eq!(status(&report), "warning");
    assert_eq!(json["installed"], true);
    assert_eq!(json["version"], "2.2.5");
    assert_eq!(json["models"], json!([]));
    assert_eq!(native_goals(&report), Some(true));
    assert!(
        json["message"]
            .as_str()
            .unwrap()
            .contains("still starting its plugins")
    );
    assert_eq!(fixture.clock.now(), Duration::from_secs(25));
    assert_eq!(fixture.reads("model"), 25);
    assert_eq!(fixture.server.closes(), 1);
}

#[tokio::test]
async fn the_probe_budget_includes_version_and_server_startup_time() {
    let fixture = Fixture::new(Script {
        models: Box::new(|count| {
            ok(json!({"data": [model(&format!("partial-{count}"), json!({}))]}))
        }),
        providers: Box::new(|_| ok(json!({"data": []}))),
        ..Script::default()
    })
    .await;
    let mut deps = fixture.deps();
    // Selection took 9 s before the probe saw it; startup takes 15 s more.
    fixture.clock.advance(Duration::from_secs(9));
    deps.started_at = Some(Duration::ZERO);
    let clock = fixture.clock.clone();
    let inner = launcher(fixture.server.clone(), fixture.started.clone());
    deps.launcher = Some(Arc::new(move |request| {
        clock.advance(Duration::from_secs(15));
        inner(request)
    }));
    let report = probe(fixture.params(), deps).await.unwrap();
    assert_eq!(status(&report), "warning");
    assert_eq!(probe_json(&report)["models"], json!([]));
    assert_eq!(fixture.clock.now(), Duration::from_secs(25));
}

#[tokio::test]
async fn generation_selection_time_is_charged_to_the_shared_budget() {
    let fixture = Fixture::new(Script {
        models: Box::new(|_| activating()),
        providers: Box::new(|_| ok(json!({"data": []}))),
        ..Script::default()
    })
    .await;
    fixture.clock.advance(Duration::from_secs(6));
    let mut deps = fixture.deps();
    deps.started_at = Some(Duration::ZERO);
    let report = probe(fixture.params(), deps).await.unwrap();
    assert_eq!(status(&report), "warning");
    assert_eq!(fixture.clock.now(), Duration::from_secs(25));
    assert_eq!(fixture.reads("model"), 19);
}

/// The production entry (`crate::v2::probe`, called by the factory's index.ts dispatch) uses the
/// dispatch's selection and counts the budget from before it: with the 25 s spent it answers the
/// pending warning for the selected version and never runs the (missing) binary again.
#[tokio::test(start_paused = true)]
async fn the_dispatch_entry_uses_its_selection_and_start_time() {
    let started = tokio::time::Instant::now();
    tokio::time::advance(Duration::from_secs(26)).await;
    let params = ProbeParams {
        instance_id: "opencode".into(),
        cwd: None,
        launch: Some(goat2_engine_api::LaunchSpec {
            binary: Some(PathBuf::from("/nonexistent/goat2-opencode-probe-test")),
            ..Default::default()
        }),
        external: None,
    };
    let selected = Probed {
        generation: Generation::V2,
        version: "2.0.28".into(),
    };
    let report = crate::v2::probe(params, selected, started).await.unwrap();
    let json = probe_json(&report);
    assert_eq!(status(&report), "warning");
    assert_eq!(json["version"], "2.0.28");
    assert_eq!(json["installed"], true);
    assert_eq!(json["message"], super::PENDING);
    assert!(report.capabilities.is_some());
}

#[tokio::test]
async fn a_startup_that_outlives_its_budget_is_a_warning_and_its_server_is_closed() {
    let fixture = Fixture::new(Script::default()).await;
    fixture.clock.advance(Duration::from_millis(24_700));
    let mut deps = fixture.deps();
    deps.selected = Some(Probed {
        generation: Generation::V2,
        version: "2.2.5".into(),
    });
    deps.started_at = Some(Duration::ZERO);
    let inner = launcher(fixture.server.clone(), fixture.started.clone());
    deps.launcher = Some(Arc::new(move |request| {
        let inner = inner.clone();
        Box::pin(async move {
            // Arrives after the 300 ms left in the budget.
            tokio::time::sleep(Duration::from_millis(800)).await;
            inner(request).await
        })
    }));
    let report = probe(fixture.params(), deps).await.unwrap();
    assert_eq!(status(&report), "warning");
    assert_eq!(probe_json(&report)["installed"], true);
    assert_eq!(native_goals(&report), Some(true));
    assert_eq!(fixture.server.closes(), 1, "the late server is closed");
}

fn usage_answer(answer: impl Fn() -> Response + Send + 'static) -> Option<Answer> {
    Some(Box::new(move |_| answer()))
}

#[tokio::test]
async fn null_usage_data_clears_and_never_reads_legacy_go_credentials() {
    let fixture = Fixture::new(Script {
        usage: usage_answer(|| ok(json!({"location": {"directory": CWD}, "data": null}))),
        ..Script::default()
    })
    .await;
    let report = fixture.probe().await;
    assert_eq!(status(&report), "ready");
    assert_eq!(report.usage, UsageReport::Clear);
    assert_eq!(fixture.go_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn legacy_go_usage_is_read_only_on_404_405_or_html() {
    let answers: Vec<Option<Answer>> = vec![
        None,
        usage_answer(|| (StatusCode::METHOD_NOT_ALLOWED, "method not allowed").into_response()),
        usage_answer(|| {
            (
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                "<html>spa</html>",
            )
                .into_response()
        }),
    ];
    for usage in answers {
        let fixture = Fixture::new(Script {
            usage,
            ..Script::default()
        })
        .await;
        let report = fixture.probe().await;
        assert_eq!(fixture.go_calls.load(Ordering::SeqCst), 1);
        let UsageReport::Snapshot(snapshot) = report.usage else {
            panic!("a snapshot");
        };
        assert_eq!(snapshot.windows[0].used_percent, 12.0);
    }
    let fixture = Fixture::new(Script {
        usage: usage_answer(|| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                axum::Json(json!({"message": "boom"})),
            )
                .into_response()
        }),
        ..Script::default()
    })
    .await;
    let report = fixture.probe().await;
    assert_eq!(fixture.go_calls.load(Ordering::SeqCst), 0);
    let UsageReport::Snapshot(snapshot) = report.usage else {
        panic!("a snapshot");
    };
    assert_eq!(
        snapshot.status,
        Some(goat2_contracts::ProviderUsageStatus::Unavailable)
    );
}

fn external(fixture: &Fixture, password: &str) -> ProbeParams {
    ProbeParams {
        external: Some(ExternalServer {
            url: fixture.mock.url.clone(),
            password: password.into(),
        }),
        ..fixture.params()
    }
}

#[tokio::test]
async fn an_external_server_is_probed_without_legacy_credentials() {
    let fixture = Fixture::new(Script::default()).await;
    fixture.mock.state.lock().unwrap().password = Some(PASSWORD.into());
    let deps = Deps {
        clock: fixture.clock.clone(),
        ..Deps::default()
    };
    let report = probe(external(&fixture, PASSWORD), deps).await.unwrap();
    assert_eq!(status(&report), "ready");
    assert_eq!(probe_json(&report)["version"], "2.2.5");
    assert_eq!(
        report.usage,
        UsageReport::Unchanged,
        "no fallback for an external server"
    );
    assert!(fixture.started.lock().unwrap().is_empty());
}

#[tokio::test]
async fn external_failures_use_the_fixed_texts() {
    let fixture = Fixture::new(Script::default()).await;
    fixture.mock.state.lock().unwrap().password = Some(PASSWORD.into());
    let report = probe(external(&fixture, "wrong-secret"), Deps::default())
        .await
        .unwrap();
    let json = probe_json(&report);
    assert_eq!(status(&report), "error");
    assert_eq!(json["auth"]["status"], "unauthenticated");
    assert_eq!(
        json["message"],
        "OpenCode server rejected authentication. Check the server URL and password."
    );
    assert!(json.get("cli").is_none());
    assert!(!json.to_string().contains("wrong-secret"));

    let mut params = external(&fixture, "");
    params.external.as_mut().unwrap().url = "http://127.0.0.1:9".into();
    let report = probe(params, Deps::default()).await.unwrap();
    let json = probe_json(&report);
    assert_eq!(json["auth"]["status"], "unknown");
    assert_eq!(
        json["message"],
        "Couldn't reach the configured OpenCode server. Check that the server is running and the URL is correct."
    );
    assert!(report.capabilities.is_none());
}

fn listed(report: &ProbeReport) -> (Vec<Value>, Vec<Value>) {
    match &report.catalog {
        ProbeCatalogUpdate::Listed(catalog) => (
            catalog
                .skills
                .iter()
                .map(|skill| serde_json::to_value(skill).unwrap())
                .collect(),
            catalog
                .slash_commands
                .iter()
                .map(|command| serde_json::to_value(command).unwrap())
                .collect(),
        ),
        other => panic!("listed: {other:?}"),
    }
}

#[tokio::test]
async fn a_folder_catalog_is_read_again_unless_its_scan_already_ended() {
    let skill_list = || {
        ok(json!({
            "location": {"directory": "/resolved"},
            "data": [
                {"id": "zeta", "name": "zeta", "path": "/s/zeta", "description": " Z ", "content": "secret"},
                {"id": "alpha", "name": "Alpha Skill", "path": "/s/alpha"},
                {"id": 5, "path": "/bad"},
            ],
        }))
    };
    for scan_seen in [false, true] {
        let fixture = Fixture::new(Script {
            skills: Some(Box::new(move |_| skill_list())),
            commands: Some(Box::new(|_| {
                ok(json!({"data": [
                    {"name": " review ", "description": " Review "},
                    {"name": "compact"},
                    {"name": "review"},
                    {"name": " "},
                ]}))
            })),
            ..Script::default()
        })
        .await;
        if scan_seen {
            fixture.mock.state.lock().unwrap().early_chunks = vec![
                "data: {\"type\":\"command.updated\",\"location\":{\"directory\":\"/resolved\"},\"data\":{}}\n\n".into(),
                "data: {\"type\":\"skill.updated\",\"location\":{\"directory\":\"/resolved\"},\"data\":{}}\n\n".into(),
            ];
        }
        let report = fixture.probe().await;
        let (skills, commands) = listed(&report);
        assert_eq!(
            skills,
            [
                json!({"name": "alpha", "path": "/s/alpha", "enabled": true, "displayName": "Alpha Skill"}),
                json!({"name": "zeta", "path": "/s/zeta", "enabled": true, "description": "Z", "shortDescription": "Z"}),
            ]
        );
        assert_eq!(
            commands,
            [
                json!({"name": "compact", "description": "Summarize the conversation and reduce context usage"}),
                json!({"name": "review", "description": "Review"}),
            ]
        );
        assert_eq!(
            fixture.reads("skill"),
            if scan_seen { 1 } else { 2 },
            "scan seen: {scan_seen}"
        );
        assert!(!serde_json::to_string(&skills).unwrap().contains("secret"));
    }
}

#[tokio::test]
async fn a_failed_folder_catalog_fails_that_folder_only() {
    let fixture = Fixture::new(Script {
        skills: Some(Box::new(|_| ok(json!({"data": []})))),
        ..Script::default()
    })
    .await;
    let report = fixture.probe().await;
    assert_eq!(status(&report), "ready");
    assert_eq!(
        report.catalog,
        ProbeCatalogUpdate::Failed(
            "Failed to list OpenCode commands and skills for '/workspace'".into()
        )
    );
}

#[tokio::test]
async fn the_machine_catalog_waits_for_built_in_skills_and_always_offers_compact() {
    let fixture = Fixture::new(Script {
        skills: Some(Box::new(|count| {
            if count < 3 {
                ok(json!({"data": []}))
            } else {
                ok(json!({"data": [{"id": "built-in", "path": "/b"}]}))
            }
        })),
        ..Script::default()
    })
    .await;
    let mut params = fixture.params();
    params.cwd = None;
    let report = probe(params, fixture.deps()).await.unwrap();
    let (skills, commands) = listed(&report);
    assert_eq!(skills.len(), 1);
    assert_eq!(commands.len(), 1);
    assert_eq!(fixture.reads("skill"), 3);
    assert!(
        fixture
            .shared
            .script
            .lock()
            .unwrap()
            .queries
            .contains(&"skill?".to_owned()),
        "the machine list has no location"
    );

    let failing = Fixture::new(Script::default()).await;
    let mut params = failing.params();
    params.cwd = None;
    let report = probe(params, failing.deps()).await.unwrap();
    let (skills, commands) = listed(&report);
    assert!(skills.is_empty());
    assert_eq!(commands.len(), 1);
}
