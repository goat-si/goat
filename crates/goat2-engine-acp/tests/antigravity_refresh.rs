//! Antigravity catalog refresh, per-model thinking discovery, and timeout/kill tests.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{
    ProviderInstanceId, ProviderOptionDescriptor, ProviderOptionRole, ProviderProbeResult,
    ServerProviderAuthStatus as AuthSt, ServerProviderModel, ServerProviderState as State,
};
use goat2_engine_acp::AcpEngineFactory;
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityInstallation, AntigravityLaunch,
};
use goat2_engine_acp::agents::antigravity_auth::AntigravityProfile;
use goat2_engine_acp::flavor::ObservedAccount;
use goat2_engine_acp::probe::ProbeConfig;
use goat2_engine_acp::probe::antigravity::{
    CHECKING_MESSAGE as CHECKING, HEALTH_CHECK_TIMEOUT_MS, REFRESH_FAILED as FAILED,
    REFRESH_TIMED_OUT, SIGN_IN_MESSAGE as SIGN_IN, catalog_check_keeping,
    catalog_check_with_step_timeout, catalog_check_within,
};
use goat2_engine_api::{EngineFactory, LaunchSpec, ProbeOptions, ProviderTarget};
use serde_json::{Value, json};
use tokio::sync::Notify;

#[path = "support/script.rs"]
mod script;
use script::write_script;

const MOCK: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");
/// Hang guard only; never a test wait.
const GUARD: Duration = Duration::from_secs(20);
const CATALOG_ENV: &str = "GOAT_ACP_ANTIGRAVITY_CATALOG_JSON";

fn mkfifo(path: &Path) {
    assert!(Command::new("mkfifo").arg(path).status().unwrap().success());
}

async fn guarded<T>(fut: impl Future<Output = T>, what: &str) -> T {
    tokio::time::timeout(GUARD, fut)
        .await
        .unwrap_or_else(|_| panic!("hang guard: {what}"))
}

fn make_antigravity(
    dir: &Path,
    binary: PathBuf,
    extra: &[(&str, &str)],
) -> (Antigravity, ProbeConfig, PathBuf, PathBuf) {
    let (profile_dir, requests) = (dir.join("profile"), dir.join("requests.jsonl"));
    let mut env: BTreeMap<String, String> = extra
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    env.insert("GOAT_ACP_ANTIGRAVITY".into(), "1".into());
    env.insert(
        "GOAT_ACP_REQUEST_LOG_PATH".into(),
        requests.to_string_lossy().into(),
    );
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(binary),
            profile: AntigravityProfile::new(&profile_dir, "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Default::default()
    };
    let config = ProbeConfig {
        cwd: Some(dir.to_path_buf()),
        launch: Some(LaunchSpec {
            binary: None,
            args: vec![],
            env,
        }),
        ..Default::default()
    };
    (flavor, config, profile_dir, requests)
}

struct Rig {
    _dir: tempfile::TempDir,
    factory: AcpEngineFactory,
    heard_ids: Arc<Mutex<Vec<String>>>,
    changed: Arc<Notify>,
    starts: PathBuf,
    gate: Option<PathBuf>,
    requests: PathBuf,
}

impl Rig {
    fn new(gated: bool, env: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let starts = dir.path().join("starts");
        let gate = gated.then(|| {
            let fifo = dir.path().join("gate");
            mkfifo(&fifo);
            fifo
        });
        let wait = gate
            .as_ref()
            .map(|f| format!("read line < '{}'\n", f.display()))
            .unwrap_or_default();
        let runtime = dir.path().join("counted-runtime");
        write_script(
            &runtime,
            &format!(
                "#!/bin/sh\necho start >> '{}'\n{wait}exec '{MOCK}' \"$@\"\n",
                starts.display()
            ),
        );
        let (flavor, config, _, requests) = make_antigravity(dir.path(), runtime, env);
        let (heard_ids, changed) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Notify::new()));
        let (ids_sink, notify_sink) = (heard_ids.clone(), changed.clone());
        flavor.accounts.on_change(Arc::new(move |id: &str| {
            ids_sink.lock().unwrap().push(id.to_owned());
            notify_sink.notify_one();
        }));
        let factory = AcpEngineFactory::new(Arc::new(flavor)).with_probe_config(config);
        Self {
            _dir: dir,
            factory,
            heard_ids,
            changed,
            starts,
            gate,
            requests,
        }
    }

    async fn probe(&self, options: ProbeOptions) -> ProviderProbeResult {
        let target = ProviderTarget {
            instance_id: ProviderInstanceId::new("antigravity"),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        self.factory
            .probe_instance_with(&target, &options)
            .await
            .unwrap()
    }

    async fn probe_default(&self) -> ProviderProbeResult {
        self.probe(ProbeOptions::default()).await
    }

    async fn wait_change(&self) {
        guarded(self.changed.notified(), "background catalog check ends").await;
    }

    async fn probe_and_wait(&self) -> ProviderProbeResult {
        self.probe_default().await;
        self.wait_change().await;
        self.probe_default().await
    }

    fn ids(&self) -> Vec<String> {
        self.heard_ids.lock().unwrap().clone()
    }

    fn starts(&self) -> usize {
        std::fs::read_to_string(&self.starts)
            .unwrap_or_default()
            .lines()
            .count()
    }

    fn initializes(&self) -> usize {
        std::fs::read_to_string(&self.requests)
            .unwrap_or_default()
            .matches("\"initialize\"")
            .count()
    }

    /// Opening the FIFO for writing blocks until a waiting runtime opens it for reading.
    async fn release(&self) {
        let fifo = self.gate.clone().expect("a gated rig");
        let (done, released) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            std::fs::write(fifo, "go\n").unwrap();
            let _ = done.send(());
        });
        guarded(released, "catalog check starts runtime")
            .await
            .unwrap();
    }
}

fn refresh() -> ProbeOptions {
    ProbeOptions::default().with_refresh_models(true)
}

fn assert_msg(res: &ProviderProbeResult, want: &str) {
    assert_eq!(res.message.as_deref(), Some(want), "{res:?}");
}

fn m(slug: &str, levels: &[&str], default: &str) -> Value {
    let pairs: Vec<[&str; 2]> = levels.iter().map(|&id| [id, id]).collect();
    json!({"value": slug, "name": slug, "thought_levels": pairs, "default_thought": default})
}

fn neon_lh() -> Value {
    m("gemini-4-neon", &["low", "high"], "high")
}

fn hydrogen_lm() -> Value {
    m("gemini-4-hydrogen", &["low", "medium"], "medium")
}

fn logged_switches(requests: &Path) -> Vec<String> {
    std::fs::read_to_string(requests)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| {
            v.get("method").and_then(Value::as_str) == Some("session/set_config_option")
                && v.pointer("/params/configId").and_then(Value::as_str) == Some("model")
        })
        .filter_map(|v| {
            v.pointer("/params/value")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

fn reasoning_option(model: &ServerProviderModel) -> Option<(String, Option<String>, Vec<String>)> {
    model
        .capabilities
        .as_ref()?
        .option_descriptors
        .as_ref()?
        .iter()
        .find_map(|d| match d {
            ProviderOptionDescriptor::Select {
                id,
                options,
                current_value,
                role: Some(ProviderOptionRole::Reasoning),
                ..
            } => Some((
                id.clone(),
                current_value.clone(),
                options.iter().map(|o| o.id.clone()).collect(),
            )),
            _ => None,
        })
}

fn find_model<'a>(models: &'a [ServerProviderModel], slug: &str) -> &'a ServerProviderModel {
    models
        .iter()
        .find(|m| m.slug == slug)
        .unwrap_or_else(|| panic!("missing {slug}: {models:?}"))
}

type ReasoningCheck<'a> = (&'a str, Option<(&'a str, &'a [&'a str])>);

fn assert_reasonings(models: &[ServerProviderModel], checks: &[ReasoningCheck<'_>]) {
    for &(slug, expected) in checks {
        let want = expected.map(|(def, lvs)| {
            (
                "thought_level".into(),
                Some(def.into()),
                lvs.iter().map(|&s| s.into()).collect(),
            )
        });
        assert_eq!(reasoning_option(find_model(models, slug)), want, "{slug}");
    }
}

async fn probe_catalog(catalog: Value, extra: &[(&str, &str)]) -> (Rig, ProviderProbeResult) {
    let json = catalog.to_string();
    let mut env = vec![(CATALOG_ENV, json.as_str())];
    env.extend_from_slice(extra);
    let rig = Rig::new(false, &env);
    let result = rig.probe_and_wait().await;
    (rig, result)
}

/// On tokio's paused clock, a `spawn_blocking` FIFO wait keeps virtual time still while the real
/// mock agent starts, so the 1 s bound fires mid-hang; EOF on the FIFO proves the process group
/// was killed while the session is still held in `kept`.
async fn assert_hung_check_killed_at_bound(
    fifo_name: &str,
    expected_line: &str,
    make_env: impl FnOnce(&Path) -> Vec<(&'static str, String)>,
) {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join(fifo_name);
    mkfifo(&fifo);
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let reader = fifo.clone();
    std::thread::spawn(move || {
        use std::io::{BufRead, Read};
        let mut r = std::io::BufReader::new(std::fs::File::open(reader).unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        let _ = tx.send(line);
        let _ = r.read_to_end(&mut Vec::new());
        let _ = tx.send("gone".into());
    });
    let arrived = tokio::task::spawn_blocking(move || (rx.recv_timeout(GUARD), rx));
    let owned = make_env(&fifo);
    let refs: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let (flavor, config, ..) = make_antigravity(dir.path(), PathBuf::from(MOCK), &refs);
    let factory = AcpEngineFactory::new(Arc::new(flavor));

    let bound = Duration::from_secs(1);
    let began = tokio::time::Instant::now();
    let mut kept = None;
    let outcome = catalog_check_keeping(&factory, &config, Path::new(MOCK), bound, &mut kept).await;
    let (seen, rx) = arrived.await.unwrap();
    assert_eq!(seen.expect("agent reached gated step"), expected_line);
    assert_eq!(outcome, Err(REFRESH_TIMED_OUT.to_owned()));
    assert_eq!(began.elapsed(), bound);
    assert!(kept.is_some(), "session is still held past the bound");
    let gone = tokio::task::spawn_blocking(move || rx.recv_timeout(GUARD))
        .await
        .unwrap();
    assert_eq!(
        gone.as_deref(),
        Ok("gone"),
        "agent process group must be killed"
    );
    drop(kept);
}

async fn assert_hung_delete_killed(close_stdout: bool) {
    assert_hung_check_killed_at_bound("delete", "delete\n", |fifo| {
        let mut env = vec![
            ("GOAT_ACP_SESSION_DELETE", "1".into()),
            (
                "GOAT_ACP_SESSION_DELETE_HANG",
                fifo.to_string_lossy().into(),
            ),
        ];
        if close_stdout {
            env.push(("GOAT_ACP_SESSION_DELETE_CLOSE_STDOUT", "1".into()));
        }
        env
    })
    .await;
}

#[tokio::test]
async fn a_refresh_after_a_finished_check_runs_a_second_check() {
    let rig = Rig::new(false, &[]);
    let ready = rig.probe_and_wait().await;
    assert_eq!(ready.status, State::Ready, "{ready:?}");
    for _ in 0..3 {
        rig.probe_default().await;
    }
    assert_eq!(rig.initializes(), 1);

    let refreshed = rig.probe(refresh()).await;
    assert_eq!(refreshed.status, State::Ready, "{refreshed:?}");
    assert_eq!(refreshed.models, ready.models);
    rig.wait_change().await;
    assert_eq!(rig.initializes(), 2);
    assert_eq!(rig.ids(), ["antigravity", "antigravity"]);
    assert_eq!(rig.probe_default().await.status, State::Ready);
    assert_eq!(rig.starts(), 2);
}

#[tokio::test]
async fn a_refresh_skips_the_failed_check_wait() {
    let rig = Rig::new(false, &[("GOAT_ACP_EXIT_AT_START", "3")]);
    rig.probe_default().await;
    rig.wait_change().await;
    for _ in 0..3 {
        assert_msg(&rig.probe_default().await, FAILED);
    }
    assert_eq!(rig.starts(), 1);

    assert_msg(&rig.probe(refresh()).await, CHECKING);
    rig.wait_change().await;
    assert_eq!(rig.starts(), 2);
    assert_msg(&rig.probe_default().await, FAILED);
    assert_eq!(rig.starts(), 2);
}

#[tokio::test]
async fn refreshes_during_a_running_check_queue_exactly_one_more() {
    let rig = Rig::new(true, &[("GOAT_ACP_EXIT_AT_START", "3")]);
    for opts in [
        ProbeOptions::default(),
        refresh(),
        refresh(),
        ProbeOptions::default(),
    ] {
        assert_msg(&rig.probe(opts).await, CHECKING);
    }
    rig.release().await;
    rig.wait_change().await;
    assert_msg(&rig.probe_default().await, CHECKING);

    rig.release().await;
    rig.wait_change().await;
    assert_msg(&rig.probe_default().await, FAILED);
    assert_eq!(rig.starts(), 2);
    assert_eq!(rig.ids(), ["antigravity", "antigravity"]);
}

#[tokio::test]
async fn a_refresh_after_a_sign_in_request_checks_again() {
    let rig = Rig::new(false, &[("GOAT_ACP_ANTIGRAVITY_SESSION_AUTH", "always")]);
    assert_msg(&rig.probe_and_wait().await, SIGN_IN);
    assert_eq!(rig.initializes(), 1);

    assert_msg(&rig.probe(refresh()).await, CHECKING);
    rig.wait_change().await;
    assert_eq!(rig.initializes(), 2);
    let again = rig.probe_default().await;
    assert_eq!(again.auth.status, AuthSt::Unauthenticated, "{again:?}");
    assert_msg(&again, SIGN_IN);
}

#[tokio::test(start_paused = true)]
async fn a_hung_session_delete_ends_at_the_bound_and_kills_the_agent() {
    assert_hung_delete_killed(false).await;
}

#[tokio::test(start_paused = true)]
async fn the_kill_at_the_bound_needs_no_process_lock() {
    assert_hung_delete_killed(true).await;
}

#[tokio::test]
async fn catalog_check_probes_all_models_for_distinct_thinking_levels() {
    let (rig, ready) = probe_catalog(
        json!([
            m("gemini-4-neon", &["low", "medium", "high"], "high"),
            m("gemini-4-carbon", &["low", "high"], "high"),
            m("gemini-4-hydrogen", &["minimal", "low", "medium", "high"], "medium"),
            m("orchestrator-neon", &["low", "high", "xhigh"], "high"),
            {"value": "gemini-4-lite", "name": "Gemini 4 Lite"}
        ]),
        &[("GOAT_ACP_SESSION_DELETE", "1")],
    )
    .await;
    assert_eq!(ready.status, State::Ready, "{ready:?}");
    assert_eq!(
        rig.starts(),
        1,
        "must reuse a single disposable agy process"
    );
    assert_eq!(rig.initializes(), 1);

    let neon = find_model(&ready.models, "gemini-4-neon");
    assert_eq!(neon.is_default, Some(true));
    assert_eq!(
        neon.aliases.as_deref(),
        Some(&["antigravity-default".to_owned()][..])
    );
    let non_default: &[ReasoningCheck<'_>] = &[
        ("gemini-4-carbon", Some(("high", &["low", "high"]))),
        (
            "gemini-4-hydrogen",
            Some(("medium", &["minimal", "low", "medium", "high"])),
        ),
        (
            "orchestrator-neon",
            Some(("high", &["low", "high", "xhigh"])),
        ),
        ("gemini-4-lite", None),
    ];
    for &(slug, _) in non_default {
        assert_eq!(find_model(&ready.models, slug).is_default, None, "{slug}");
    }
    assert_reasonings(
        &ready.models,
        &[("gemini-4-neon", Some(("high", &["low", "medium", "high"])))],
    );
    assert_reasonings(&ready.models, non_default);
    assert_eq!(
        logged_switches(&rig.requests),
        [
            "gemini-4-carbon",
            "gemini-4-hydrogen",
            "orchestrator-neon",
            "gemini-4-lite",
            "gemini-4-neon"
        ]
    );
}

#[tokio::test]
async fn catalog_check_uses_meta_fast_path_and_probes_only_remaining_models() {
    let (rig, ready) = probe_catalog(
        json!([
            neon_lh(),
            {
                "value": "gemini-4-carbon", "name": "Gemini 4 Carbon",
                "meta": {
                    "reasoningEfforts": [{"value": "low", "label": "Low"}, {"value": "medium", "label": "Medium"}],
                    "reasoningEffort": "medium"
                }
            },
            {"value": "gemini-4-lite", "name": "Gemini 4 Lite", "meta": {"supportsReasoningEffort": false}},
            m("gemini-4-hydrogen", &["low", "xhigh"], "xhigh")
        ]),
        &[],
    )
    .await;
    assert_eq!(ready.status, State::Ready, "{ready:?}");
    assert_eq!(
        logged_switches(&rig.requests),
        ["gemini-4-hydrogen", "gemini-4-neon"]
    );
    assert_reasonings(
        &ready.models,
        &[
            ("gemini-4-carbon", Some(("medium", &["low", "medium"]))),
            ("gemini-4-lite", None),
            ("gemini-4-hydrogen", Some(("xhigh", &["low", "xhigh"]))),
        ],
    );
}

#[tokio::test]
async fn catalog_check_survives_partial_model_switch_failure() {
    let (_rig, ready) = probe_catalog(
        json!([
            neon_lh(),
            {"value": "gemini-4-carbon", "name": "Gemini 4 Carbon", "fail_switch": true},
            hydrogen_lm(),
            m("orchestrator-neon", &["high", "xhigh"], "high")
        ]),
        &[],
    )
    .await;
    assert_eq!(ready.status, State::Ready, "{ready:?}");
    assert!(reasoning_option(find_model(&ready.models, "gemini-4-neon")).is_some());
    assert_reasonings(
        &ready.models,
        &[
            ("gemini-4-carbon", None),
            ("gemini-4-hydrogen", Some(("medium", &["low", "medium"]))),
            ("orchestrator-neon", Some(("high", &["high", "xhigh"]))),
        ],
    );
}

#[tokio::test]
async fn catalog_check_cancels_probing_on_sign_out() {
    let (rig, out) = probe_catalog(
        json!([
            neon_lh(),
            {"value": "gemini-4-carbon", "name": "Gemini 4 Carbon", "sign_out_on_switch": true},
            m("gemini-4-hydrogen", &["low", "high"], "high")
        ]),
        &[],
    )
    .await;
    assert_eq!(out.auth.status, AuthSt::Unauthenticated, "{out:?}");
    assert_msg(&out, SIGN_IN);
    assert!(out.models.is_empty());
    assert_eq!(logged_switches(&rig.requests), ["gemini-4-carbon"]);
}

#[tokio::test(start_paused = true)]
async fn catalog_check_bounds_hung_model_switch_within_timeout() {
    assert_hung_check_killed_at_bound("switch-hang", "switch\n", |fifo| {
        let catalog = json!([
            neon_lh(),
            {"value": "gemini-4-carbon", "name": "Gemini 4 Carbon", "hang_switch_fifo": fifo.to_string_lossy()}
        ])
        .to_string();
        vec![(CATALOG_ENV, catalog)]
    })
    .await;
}

#[tokio::test]
async fn catalog_check_skips_single_timed_out_model_and_probes_rest() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = json!([
        neon_lh(),
        {"value": "gemini-4-carbon", "name": "Gemini 4 Carbon", "drop_switch_response": true},
        hydrogen_lm()
    ])
    .to_string();
    let (flavor, config, profile_dir, requests) =
        make_antigravity(dir.path(), PathBuf::from(MOCK), &[(CATALOG_ENV, &catalog)]);
    let accounts = flavor.accounts.clone();
    let factory = AcpEngineFactory::new(Arc::new(flavor));
    let outcome = catalog_check_with_step_timeout(
        &factory,
        &config,
        Path::new(MOCK),
        Duration::from_millis(HEALTH_CHECK_TIMEOUT_MS),
        Duration::from_secs(2),
        &mut None,
    )
    .await;
    assert_eq!(outcome, Ok(()));
    let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(&profile_dir) else {
        panic!("expected SignedIn");
    };
    assert!(reasoning_option(find_model(&models, "gemini-4-neon")).is_some());
    assert_reasonings(
        &models,
        &[
            ("gemini-4-carbon", None),
            ("gemini-4-hydrogen", Some(("medium", &["low", "medium"]))),
        ],
    );
    assert_eq!(
        logged_switches(&requests),
        ["gemini-4-carbon", "gemini-4-hydrogen", "gemini-4-neon"]
    );
}

#[tokio::test]
async fn catalog_check_ignores_spurious_sign_out_from_other_profile() {
    let dir = tempfile::tempdir().unwrap();
    let (ready_fifo, go_fifo) = (
        dir.path().join("switch-ready"),
        dir.path().join("switch-go"),
    );
    mkfifo(&ready_fifo);
    mkfifo(&go_fifo);
    let catalog = json!([
        neon_lh(),
        {
            "value": "gemini-4-carbon", "name": "Gemini 4 Carbon",
            "thought_levels": [["low", "Low"], ["xhigh", "Extra High"]], "default_thought": "xhigh",
            "gate_switch_ready_fifo": ready_fifo.to_string_lossy(),
            "gate_switch_go_fifo": go_fifo.to_string_lossy()
        },
        hydrogen_lm()
    ])
    .to_string();
    let (flavor, config, profile_dir, requests) =
        make_antigravity(dir.path(), PathBuf::from(MOCK), &[(CATALOG_ENV, &catalog)]);
    let accounts = flavor.accounts.clone();
    let factory = AcpEngineFactory::new(Arc::new(flavor));

    let ready_rx =
        tokio::task::spawn_blocking(move || std::fs::read_to_string(ready_fifo).unwrap());
    let check = tokio::spawn(async move {
        catalog_check_within(&factory, &config, Path::new(MOCK), GUARD).await
    });

    assert_eq!(
        guarded(ready_rx, "switch arrived").await.unwrap().trim(),
        "ready"
    );
    accounts.sign_in_required(Path::new("/other-unrelated-profile"));
    tokio::task::yield_now().await;

    let go = tokio::task::spawn_blocking(move || std::fs::write(go_fifo, "go\n").unwrap());
    guarded(go, "go written").await.unwrap();
    assert_eq!(
        guarded(check, "catalog check finishes").await.unwrap(),
        Ok(())
    );

    let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(&profile_dir) else {
        panic!("expected SignedIn");
    };
    assert_reasonings(
        &models,
        &[
            ("gemini-4-carbon", Some(("xhigh", &["low", "xhigh"]))),
            ("gemini-4-hydrogen", Some(("medium", &["low", "medium"]))),
        ],
    );
    assert_eq!(
        logged_switches(&requests),
        ["gemini-4-carbon", "gemini-4-hydrogen", "gemini-4-neon"]
    );
}
