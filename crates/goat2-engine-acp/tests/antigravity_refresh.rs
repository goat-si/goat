//! A provider refresh with `refreshModels` (`EngineFactory::probe_instance_with` with
//! `ProbeOptions::refresh_models`) reloads Antigravity's model catalog, as v1 runs
//! `refreshModels` on each such refresh (ws.ts:2191-2216, AntigravityDriver.ts:827-875 at
//! goat-si/goat 916b5ccc1b2): a new check after a finished one, after a failed one without the
//! retry wait, after a "Sign in", and exactly one more behind a running one. Probes with the
//! default options keep the old rule (one check per profile, a failed one again only after
//! `CATALOG_RETRY`). The fake agent is gated on a FIFO, so nothing here sleeps or polls.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{ProviderInstanceId, ServerProviderAuthStatus, ServerProviderState};
use goat2_engine_acp::AcpEngineFactory;
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityInstallation, AntigravityLaunch,
};
use goat2_engine_acp::agents::antigravity_auth::AntigravityProfile;
use goat2_engine_acp::probe::ProbeConfig;
use goat2_engine_acp::probe::antigravity::{CHECKING_MESSAGE, REFRESH_FAILED, SIGN_IN_MESSAGE};
use goat2_engine_api::{EngineFactory, LaunchSpec, ProbeOptions, ProviderTarget};

const MOCK: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");
/// A guard against a hang (a check that never starts or ends), never a wait the test needs.
const GUARD: std::time::Duration = std::time::Duration::from_secs(20);

/// The instances whose row changed outside a probe (a background catalog check ended).
#[derive(Default)]
struct Heard {
    ids: std::sync::Mutex<Vec<String>>,
    changed: tokio::sync::Notify,
}

impl Heard {
    fn ids(&self) -> Vec<String> {
        self.ids.lock().unwrap().clone()
    }

    /// The next change (a notice sent before the wait counts).
    async fn changed(&self) {
        tokio::time::timeout(GUARD, self.changed.notified())
            .await
            .expect("a background catalog check ends");
    }
}

struct Rig {
    factory: AcpEngineFactory,
    heard: Arc<Heard>,
    /// One line per runtime start.
    starts: PathBuf,
    /// Each runtime start waits for one line here before it runs the fake agent (None: no gate).
    gate: Option<PathBuf>,
    requests: PathBuf,
}

impl Rig {
    fn new(dir: &Path, gated: bool, env: &[(&str, &str)]) -> Self {
        let starts = dir.join("starts");
        let gate = gated.then(|| {
            let fifo = dir.join("gate");
            let made = std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap();
            assert!(made.success());
            fifo
        });
        let wait = gate
            .as_ref()
            .map(|fifo| format!("read line < '{}'\n", fifo.display()))
            .unwrap_or_default();
        let runtime = dir.join("counted-runtime");
        write_script(
            &runtime,
            &format!(
                "#!/bin/sh\necho start >> '{}'\n{wait}exec '{MOCK}' \"$@\"\n",
                starts.display()
            ),
        );
        let requests = dir.join("requests.jsonl");
        let mut vars: BTreeMap<String, String> = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        vars.insert("GOAT_ACP_ANTIGRAVITY".into(), "1".into());
        vars.insert(
            "GOAT_ACP_REQUEST_LOG_PATH".into(),
            requests.to_string_lossy().into_owned(),
        );
        let flavor = Antigravity {
            launch: Some(AntigravityLaunch {
                installation: AntigravityInstallation::external(runtime),
                profile: AntigravityProfile::new(&dir.join("profile"), "true".into()),
                runtime_temp_directory: None,
                base_env: Some(Default::default()),
            }),
            ..Default::default()
        };
        let heard = Arc::new(Heard::default());
        let sink = heard.clone();
        flavor.accounts.on_change(Arc::new(move |id: &str| {
            sink.ids.lock().unwrap().push(id.to_owned());
            sink.changed.notify_one();
        }));
        let factory = AcpEngineFactory::new(Arc::new(flavor)).with_probe_config(ProbeConfig {
            cwd: Some(dir.to_path_buf()),
            launch: Some(LaunchSpec {
                binary: None,
                args: Vec::new(),
                env: vars,
            }),
            ..Default::default()
        });
        Self {
            factory,
            heard,
            starts,
            gate,
            requests,
        }
    }

    async fn probe(&self, options: ProbeOptions) -> goat2_contracts::ProviderProbeResult {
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

    /// Let one waiting runtime start go on. Opening the FIFO for writing returns only once a
    /// start has opened it for reading, so this also proves that start happened.
    async fn release(&self) {
        let fifo = self.gate.clone().expect("a gated rig");
        let (done, released) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            std::fs::write(fifo, "go\n").unwrap();
            let _ = done.send(());
        });
        tokio::time::timeout(GUARD, released)
            .await
            .expect("a catalog check starts the runtime")
            .unwrap();
    }
}

fn refresh() -> ProbeOptions {
    ProbeOptions::default().with_refresh_models(true)
}

#[path = "support/script.rs"]
mod script;
use script::write_script;

/// A refresh after the check finished (signed in, models listed) runs a second check, and still
/// answers at once with the current row; probes with the default options start none.
#[tokio::test]
async fn a_refresh_after_a_finished_check_runs_a_second_check() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::new(dir.path(), false, &[]);
    rig.probe(ProbeOptions::default()).await;
    rig.heard.changed().await;
    let ready = rig.probe(ProbeOptions::default()).await;
    assert_eq!(ready.status, ServerProviderState::Ready, "{ready:?}");
    for _ in 0..3 {
        rig.probe(ProbeOptions::default()).await;
    }
    assert_eq!(rig.initializes(), 1);

    let refreshed = rig.probe(refresh()).await;
    assert_eq!(
        refreshed.status,
        ServerProviderState::Ready,
        "{refreshed:?}"
    );
    assert_eq!(refreshed.models, ready.models);
    rig.heard.changed().await;
    assert_eq!(rig.initializes(), 2);
    assert_eq!(rig.heard.ids(), ["antigravity", "antigravity"]);
    let after = rig.probe(ProbeOptions::default()).await;
    assert_eq!(after.status, ServerProviderState::Ready, "{after:?}");
    assert_eq!(rig.starts(), 2);
}

/// A refresh right after a failed check runs a new one without the five-minute retry wait the
/// default probes keep.
#[tokio::test]
async fn a_refresh_skips_the_failed_check_wait() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::new(dir.path(), false, &[("GOAT_ACP_EXIT_AT_START", "3")]);
    rig.probe(ProbeOptions::default()).await;
    rig.heard.changed().await;
    for _ in 0..3 {
        let failed = rig.probe(ProbeOptions::default()).await;
        assert_eq!(
            failed.message.as_deref(),
            Some(REFRESH_FAILED),
            "{failed:?}"
        );
    }
    assert_eq!(rig.starts(), 1);

    let checking = rig.probe(refresh()).await;
    assert_eq!(
        checking.message.as_deref(),
        Some(CHECKING_MESSAGE),
        "{checking:?}"
    );
    rig.heard.changed().await;
    assert_eq!(rig.starts(), 2);
    let failed = rig.probe(ProbeOptions::default()).await;
    assert_eq!(
        failed.message.as_deref(),
        Some(REFRESH_FAILED),
        "{failed:?}"
    );
    assert_eq!(rig.starts(), 2);
}

/// Refreshes while a check runs queue exactly one more run, started when the running one ends;
/// a default probe meanwhile queues nothing, and nothing runs after the queued one.
#[tokio::test]
async fn refreshes_during_a_running_check_queue_exactly_one_more() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::new(dir.path(), true, &[("GOAT_ACP_EXIT_AT_START", "3")]);
    let first = rig.probe(ProbeOptions::default()).await;
    assert_eq!(
        first.message.as_deref(),
        Some(CHECKING_MESSAGE),
        "{first:?}"
    );
    for options in [refresh(), refresh(), ProbeOptions::default()] {
        let row = rig.probe(options).await;
        assert_eq!(row.message.as_deref(), Some(CHECKING_MESSAGE), "{row:?}");
    }

    rig.release().await;
    rig.heard.changed().await;
    // The queued run holds the check: the row still says "Checking".
    let between = rig.probe(ProbeOptions::default()).await;
    assert_eq!(
        between.message.as_deref(),
        Some(CHECKING_MESSAGE),
        "{between:?}"
    );

    rig.release().await;
    rig.heard.changed().await;
    let done = rig.probe(ProbeOptions::default()).await;
    assert_eq!(done.message.as_deref(), Some(REFRESH_FAILED), "{done:?}");
    assert_eq!(rig.starts(), 2);
    assert_eq!(rig.heard.ids(), ["antigravity", "antigravity"]);
}

/// A refresh after a check found the account signed out asks the runtime again (someone may
/// have signed in with the CLI since); a default probe keeps the "Sign in" row.
#[tokio::test]
async fn a_refresh_after_a_sign_in_request_checks_again() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::new(
        dir.path(),
        false,
        &[("GOAT_ACP_ANTIGRAVITY_SESSION_AUTH", "always")],
    );
    rig.probe(ProbeOptions::default()).await;
    rig.heard.changed().await;
    let signed_out = rig.probe(ProbeOptions::default()).await;
    assert_eq!(
        signed_out.message.as_deref(),
        Some(SIGN_IN_MESSAGE),
        "{signed_out:?}"
    );
    assert_eq!(rig.initializes(), 1);

    let checking = rig.probe(refresh()).await;
    assert_eq!(
        checking.message.as_deref(),
        Some(CHECKING_MESSAGE),
        "{checking:?}"
    );
    rig.heard.changed().await;
    assert_eq!(rig.initializes(), 2);
    let again = rig.probe(ProbeOptions::default()).await;
    assert_eq!(
        again.auth.status,
        ServerProviderAuthStatus::Unauthenticated,
        "{again:?}"
    );
    assert_eq!(again.message.as_deref(), Some(SIGN_IN_MESSAGE));
}

/// Pool review of 5bb8359c74 (P2): v1 bounds the whole catalog check by 90 s, its process scope's
/// close included (`Effect.scoped` then `Effect.timeoutOrElse`, AntigravityDriver.ts:842-853). A
/// session delete that never answers therefore ends the check at the bound, and the agent's
/// process group is killed then. The session is kept alive past the bound, so dropping it cannot
/// be what ends the agent: only the explicit kill does (pool review of c1867db9a1, P2).
#[tokio::test(start_paused = true)]
async fn a_hung_session_delete_ends_at_the_bound_and_kills_the_agent() {
    hung_delete_is_killed_at_the_bound(false).await;
}

/// Pool review of c1867db9a1 (P2): the agent closes its stdout when it gets `session/delete`
/// but keeps stderr open, so the connection's exit path holds the session's process while it
/// waits for stderr to close; the kill at the bound still ends the agent.
#[tokio::test(start_paused = true)]
async fn the_kill_at_the_bound_needs_no_process_lock() {
    hung_delete_is_killed_at_the_bound(true).await;
}

/// On tokio's paused clock: a blocking wait for the agent's `session/delete` keeps the clock
/// still while the real agent starts (tokio does not auto-advance while a `spawn_blocking` task
/// runs), so the bound falls inside the delete, before the delete's own 5 s timeout and the exit
/// path's 2 s stderr wait. Every blocking wait is bounded only as a hang guard.
async fn hung_delete_is_killed_at_the_bound(close_stdout: bool) {
    use goat2_engine_acp::probe::antigravity::{REFRESH_TIMED_OUT, catalog_check_keeping};
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("delete");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(made.success());
    // The agent writes "delete" on session/delete and holds the FIFO open: EOF means it is dead.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let reader = fifo.clone();
    std::thread::spawn(move || {
        use std::io::{BufRead, Read};
        let mut reader = std::io::BufReader::new(std::fs::File::open(reader).unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let _ = tx.send(line);
        let _ = reader.read_to_end(&mut Vec::new());
        let _ = tx.send("gone".into());
    });
    let rx = Arc::new(std::sync::Mutex::new(rx));
    let next = |rx: Arc<std::sync::Mutex<std::sync::mpsc::Receiver<String>>>| {
        tokio::task::spawn_blocking(move || rx.lock().unwrap().recv_timeout(GUARD))
    };
    let deleted = next(rx.clone());
    let mut env = BTreeMap::from([
        ("GOAT_ACP_ANTIGRAVITY".to_owned(), "1".to_owned()),
        ("GOAT_ACP_SESSION_DELETE".to_owned(), "1".to_owned()),
        (
            "GOAT_ACP_SESSION_DELETE_HANG".to_owned(),
            fifo.to_string_lossy().into_owned(),
        ),
    ]);
    if close_stdout {
        env.insert(
            "GOAT_ACP_SESSION_DELETE_CLOSE_STDOUT".to_owned(),
            "1".to_owned(),
        );
    }
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(PathBuf::from(MOCK)),
            profile: AntigravityProfile::new(&dir.path().join("profile"), "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Default::default()
    };
    let factory = AcpEngineFactory::new(Arc::new(flavor));
    let config = ProbeConfig {
        cwd: Some(dir.path().to_path_buf()),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env,
        }),
        ..Default::default()
    };
    let bound = std::time::Duration::from_secs(1);
    let began = tokio::time::Instant::now();
    let mut kept = None;
    let outcome = catalog_check_keeping(&factory, &config, Path::new(MOCK), bound, &mut kept).await;
    let seen = deleted
        .await
        .unwrap()
        .expect("hang guard: the agent got session/delete");
    assert_eq!(seen, "delete\n");
    assert_eq!(outcome, Err(REFRESH_TIMED_OUT.to_owned()));
    assert_eq!(began.elapsed(), bound, "the bound covers the delete");
    assert!(kept.is_some(), "the session started and is still held");
    // The clock stands still during this wait, so no stop timer can end the agent, and the session
    // is still held: only the kill at the bound does.
    let gone = next(rx).await.unwrap();
    assert_eq!(
        gone.as_deref(),
        Ok("gone"),
        "the agent's process group is killed"
    );
    drop(kept);
}

fn logged_model_switches(requests: &Path) -> Vec<String> {
    std::fs::read_to_string(requests)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|msg| {
            msg.get("method").and_then(serde_json::Value::as_str)
                == Some("session/set_config_option")
                && msg
                    .pointer("/params/configId")
                    .and_then(serde_json::Value::as_str)
                    == Some("model")
        })
        .filter_map(|msg| {
            msg.pointer("/params/value")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

fn reasoning_option(
    model: &goat2_contracts::ServerProviderModel,
) -> Option<(String, Option<String>, Vec<String>)> {
    use goat2_contracts::{ProviderOptionDescriptor, ProviderOptionRole};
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

/// Regression test for per-model thinking discovery in Antigravity's `run_catalog_check`:
/// a single disposable `agy` session probes every non-default model (`gemini-4-carbon`,
/// `gemini-4-hydrogen`, `orchestrator-neon`, `gemini-4-lite`) via `session/set_config_option`,
/// records each model's distinct `thought_level` options (with `role: Reasoning`) or explicit
/// absence (`gemini-4-lite`), keeps `gemini-4-neon` as default with `antigravity-default` alias,
/// and restores `gemini-4-neon` before deleting the session.
#[tokio::test]
async fn catalog_check_probes_all_models_for_distinct_thinking_levels() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = serde_json::json!([
        {
            "value": "gemini-4-neon",
            "name": "Gemini 4 Neon",
            "thought_levels": [["low", "Low"], ["medium", "Medium"], ["high", "High"]],
            "default_thought": "high"
        },
        {
            "value": "gemini-4-carbon",
            "name": "Gemini 4 Carbon",
            "thought_levels": [["low", "Low"], ["high", "High"]],
            "default_thought": "high"
        },
        {
            "value": "gemini-4-hydrogen",
            "name": "Gemini 4 Hydrogen",
            "thought_levels": [["minimal", "Minimal"], ["low", "Low"], ["medium", "Medium"], ["high", "High"]],
            "default_thought": "medium"
        },
        {
            "value": "orchestrator-neon",
            "name": "Orchestrator (Neon)",
            "thought_levels": [["low", "Low"], ["high", "High"], ["xhigh", "Extra High"]],
            "default_thought": "high"
        },
        {
            "value": "gemini-4-lite",
            "name": "Gemini 4 Lite"
        }
    ])
    .to_string();
    let rig = Rig::new(
        dir.path(),
        false,
        &[
            ("GOAT_ACP_ANTIGRAVITY_CATALOG_JSON", &catalog),
            ("GOAT_ACP_SESSION_DELETE", "1"),
        ],
    );
    rig.probe(ProbeOptions::default()).await;
    rig.heard.changed().await;

    let ready = rig.probe(ProbeOptions::default()).await;
    assert_eq!(ready.status, ServerProviderState::Ready, "{ready:?}");
    assert_eq!(
        rig.starts(),
        1,
        "must reuse a single disposable agy process"
    );
    assert_eq!(rig.initializes(), 1);

    let by_slug = |slug: &str| {
        ready
            .models
            .iter()
            .find(|m| m.slug == slug)
            .unwrap_or_else(|| panic!("missing model {slug}: {:?}", ready.models))
    };

    let neon = by_slug("gemini-4-neon");
    assert_eq!(neon.is_default, Some(true));
    assert_eq!(
        neon.aliases.as_deref(),
        Some(&["antigravity-default".to_owned()][..])
    );
    assert_eq!(
        reasoning_option(neon),
        Some((
            "thought_level".into(),
            Some("high".into()),
            vec!["low".into(), "medium".into(), "high".into()],
        ))
    );

    let carbon = by_slug("gemini-4-carbon");
    assert_eq!(carbon.is_default, None);
    assert_eq!(
        reasoning_option(carbon),
        Some((
            "thought_level".into(),
            Some("high".into()),
            vec!["low".into(), "high".into()],
        ))
    );

    let hydrogen = by_slug("gemini-4-hydrogen");
    assert_eq!(hydrogen.is_default, None);
    assert_eq!(
        reasoning_option(hydrogen),
        Some((
            "thought_level".into(),
            Some("medium".into()),
            vec![
                "minimal".into(),
                "low".into(),
                "medium".into(),
                "high".into()
            ],
        ))
    );

    let orchestrator = by_slug("orchestrator-neon");
    assert_eq!(orchestrator.is_default, None);
    assert_eq!(
        reasoning_option(orchestrator),
        Some((
            "thought_level".into(),
            Some("high".into()),
            vec!["low".into(), "high".into(), "xhigh".into()],
        ))
    );

    let lite = by_slug("gemini-4-lite");
    assert_eq!(lite.is_default, None);
    assert_eq!(reasoning_option(lite), None);

    assert_eq!(
        logged_model_switches(&rig.requests),
        [
            "gemini-4-carbon",
            "gemini-4-hydrogen",
            "orchestrator-neon",
            "gemini-4-lite",
            "gemini-4-neon",
        ],
        "must probe every non-default model and restore the original default before cleanup"
    );
}

/// Models that already advertise per-model thinking info in `_meta` use the fast path (no extra
/// `session/set_config_option` round-trip), while models without `_meta` are still probed.
#[tokio::test]
async fn catalog_check_uses_meta_fast_path_and_probes_only_remaining_models() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = serde_json::json!([
        {
            "value": "gemini-4-neon",
            "name": "Gemini 4 Neon",
            "thought_levels": [["low", "Low"], ["high", "High"]],
            "default_thought": "high"
        },
        {
            "value": "gemini-4-carbon",
            "name": "Gemini 4 Carbon",
            "meta": {
                "reasoningEfforts": [
                    {"value": "low", "label": "Low"},
                    {"value": "medium", "label": "Medium"}
                ],
                "reasoningEffort": "medium"
            }
        },
        {
            "value": "gemini-4-lite",
            "name": "Gemini 4 Lite",
            "meta": {"supportsReasoningEffort": false}
        },
        {
            "value": "gemini-4-hydrogen",
            "name": "Gemini 4 Hydrogen",
            "thought_levels": [["low", "Low"], ["xhigh", "Extra High"]],
            "default_thought": "xhigh"
        }
    ])
    .to_string();
    let rig = Rig::new(
        dir.path(),
        false,
        &[("GOAT_ACP_ANTIGRAVITY_CATALOG_JSON", &catalog)],
    );
    rig.probe(ProbeOptions::default()).await;
    rig.heard.changed().await;

    let ready = rig.probe(ProbeOptions::default()).await;
    assert_eq!(ready.status, ServerProviderState::Ready, "{ready:?}");
    assert_eq!(
        logged_model_switches(&rig.requests),
        ["gemini-4-hydrogen", "gemini-4-neon"],
        "models covered by _meta must skip set_config_option probing"
    );

    let by_slug = |slug: &str| ready.models.iter().find(|m| m.slug == slug).unwrap();
    assert_eq!(
        reasoning_option(by_slug("gemini-4-carbon")),
        Some((
            "thought_level".into(),
            Some("medium".into()),
            vec!["low".into(), "medium".into()],
        ))
    );
    assert_eq!(reasoning_option(by_slug("gemini-4-lite")), None);
    assert_eq!(
        reasoning_option(by_slug("gemini-4-hydrogen")),
        Some((
            "thought_level".into(),
            Some("xhigh".into()),
            vec!["low".into(), "xhigh".into()],
        ))
    );
}

/// A per-model error during `session/set_config_option` must not abort probing of the remaining
/// models in the catalog.
#[tokio::test]
async fn catalog_check_survives_partial_model_switch_failure() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = serde_json::json!([
        {
            "value": "gemini-4-neon",
            "name": "Gemini 4 Neon",
            "thought_levels": [["low", "Low"], ["high", "High"]],
            "default_thought": "high"
        },
        {
            "value": "gemini-4-carbon",
            "name": "Gemini 4 Carbon",
            "fail_switch": true
        },
        {
            "value": "gemini-4-hydrogen",
            "name": "Gemini 4 Hydrogen",
            "thought_levels": [["low", "Low"], ["medium", "Medium"]],
            "default_thought": "medium"
        },
        {
            "value": "orchestrator-neon",
            "name": "Orchestrator (Neon)",
            "thought_levels": [["high", "High"], ["xhigh", "Extra High"]],
            "default_thought": "high"
        }
    ])
    .to_string();
    let rig = Rig::new(
        dir.path(),
        false,
        &[("GOAT_ACP_ANTIGRAVITY_CATALOG_JSON", &catalog)],
    );
    rig.probe(ProbeOptions::default()).await;
    rig.heard.changed().await;

    let ready = rig.probe(ProbeOptions::default()).await;
    assert_eq!(ready.status, ServerProviderState::Ready, "{ready:?}");

    let by_slug = |slug: &str| ready.models.iter().find(|m| m.slug == slug).unwrap();
    assert!(reasoning_option(by_slug("gemini-4-neon")).is_some());
    assert_eq!(reasoning_option(by_slug("gemini-4-carbon")), None);
    assert_eq!(
        reasoning_option(by_slug("gemini-4-hydrogen")),
        Some((
            "thought_level".into(),
            Some("medium".into()),
            vec!["low".into(), "medium".into()],
        ))
    );
    assert_eq!(
        reasoning_option(by_slug("orchestrator-neon")),
        Some((
            "thought_level".into(),
            Some("high".into()),
            vec!["high".into(), "xhigh".into()],
        ))
    );
}

/// If the runtime requests Google sign-in mid-probe, per-model probing stops immediately without
/// touching subsequent models and the account reports SignedOut.
#[tokio::test]
async fn catalog_check_cancels_probing_on_sign_out() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = serde_json::json!([
        {
            "value": "gemini-4-neon",
            "name": "Gemini 4 Neon",
            "thought_levels": [["low", "Low"], ["high", "High"]],
            "default_thought": "high"
        },
        {
            "value": "gemini-4-carbon",
            "name": "Gemini 4 Carbon",
            "sign_out_on_switch": true
        },
        {
            "value": "gemini-4-hydrogen",
            "name": "Gemini 4 Hydrogen",
            "thought_levels": [["low", "Low"], ["high", "High"]],
            "default_thought": "high"
        }
    ])
    .to_string();
    let rig = Rig::new(
        dir.path(),
        false,
        &[("GOAT_ACP_ANTIGRAVITY_CATALOG_JSON", &catalog)],
    );
    rig.probe(ProbeOptions::default()).await;
    rig.heard.changed().await;

    let signed_out = rig.probe(ProbeOptions::default()).await;
    assert_eq!(
        signed_out.auth.status,
        ServerProviderAuthStatus::Unauthenticated,
        "{signed_out:?}"
    );
    assert_eq!(signed_out.message.as_deref(), Some(SIGN_IN_MESSAGE));
    assert!(signed_out.models.is_empty());
    assert_eq!(
        logged_model_switches(&rig.requests),
        ["gemini-4-carbon"],
        "must stop probing immediately on sign-out without switching further models or restoring"
    );
}

/// A model switch that hangs during catalog probing is bounded by the catalog timeout and its
/// process group is killed at the bound (deterministic FIFO + paused clock).
#[tokio::test(start_paused = true)]
async fn catalog_check_bounds_hung_model_switch_within_timeout() {
    use goat2_engine_acp::probe::antigravity::{REFRESH_TIMED_OUT, catalog_check_keeping};
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("switch-hang");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(made.success());
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let reader = fifo.clone();
    std::thread::spawn(move || {
        use std::io::{BufRead, Read};
        let mut reader = std::io::BufReader::new(std::fs::File::open(reader).unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let _ = tx.send(line);
        let _ = reader.read_to_end(&mut Vec::new());
        let _ = tx.send("gone".into());
    });
    let rx = Arc::new(std::sync::Mutex::new(rx));
    let next = |rx: Arc<std::sync::Mutex<std::sync::mpsc::Receiver<String>>>| {
        tokio::task::spawn_blocking(move || rx.lock().unwrap().recv_timeout(GUARD))
    };
    let switched = next(rx.clone());
    let catalog = serde_json::json!([
        {
            "value": "gemini-4-neon",
            "name": "Gemini 4 Neon",
            "thought_levels": [["low", "Low"], ["high", "High"]],
            "default_thought": "high"
        },
        {
            "value": "gemini-4-carbon",
            "name": "Gemini 4 Carbon",
            "hang_switch_fifo": fifo.to_string_lossy()
        }
    ])
    .to_string();
    let env = BTreeMap::from([
        ("GOAT_ACP_ANTIGRAVITY".to_owned(), "1".to_owned()),
        ("GOAT_ACP_ANTIGRAVITY_CATALOG_JSON".to_owned(), catalog),
    ]);
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(PathBuf::from(MOCK)),
            profile: AntigravityProfile::new(&dir.path().join("profile"), "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Default::default()
    };
    let factory = AcpEngineFactory::new(Arc::new(flavor));
    let config = ProbeConfig {
        cwd: Some(dir.path().to_path_buf()),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env,
        }),
        ..Default::default()
    };
    let bound = std::time::Duration::from_secs(1);
    let began = tokio::time::Instant::now();
    let mut kept = None;
    let outcome = catalog_check_keeping(&factory, &config, Path::new(MOCK), bound, &mut kept).await;
    let seen = switched
        .await
        .unwrap()
        .expect("hang guard: the agent received the model switch");
    assert_eq!(seen, "switch\n");
    assert_eq!(outcome, Err(REFRESH_TIMED_OUT.to_owned()));
    assert_eq!(began.elapsed(), bound);
    assert!(kept.is_some());
    let gone = next(rx).await.unwrap();
    assert_eq!(
        gone.as_deref(),
        Ok("gone"),
        "the agent's process group must be killed at the timeout bound"
    );
    drop(kept);
}

/// Review F7: when a single model's `session/set_config_option` silently never replies, the
/// per-step timeout skips that model, subsequent models are still probed, and the original default
/// model is restored before cleanup.
#[tokio::test]
async fn catalog_check_skips_single_timed_out_model_and_probes_rest() {
    use goat2_engine_acp::probe::antigravity::{
        HEALTH_CHECK_TIMEOUT_MS, catalog_check_with_step_timeout,
    };
    let dir = tempfile::tempdir().unwrap();
    let requests = dir.path().join("requests.jsonl");
    let catalog = serde_json::json!([
        {
            "value": "gemini-4-neon",
            "name": "Gemini 4 Neon",
            "thought_levels": [["low", "Low"], ["high", "High"]],
            "default_thought": "high"
        },
        {
            "value": "gemini-4-carbon",
            "name": "Gemini 4 Carbon",
            "drop_switch_response": true
        },
        {
            "value": "gemini-4-hydrogen",
            "name": "Gemini 4 Hydrogen",
            "thought_levels": [["low", "Low"], ["medium", "Medium"]],
            "default_thought": "medium"
        }
    ])
    .to_string();
    let env = BTreeMap::from([
        ("GOAT_ACP_ANTIGRAVITY".to_owned(), "1".to_owned()),
        ("GOAT_ACP_ANTIGRAVITY_CATALOG_JSON".to_owned(), catalog),
        (
            "GOAT_ACP_REQUEST_LOG_PATH".to_owned(),
            requests.to_string_lossy().into_owned(),
        ),
    ]);
    let profile_dir = dir.path().join("profile");
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(PathBuf::from(MOCK)),
            profile: AntigravityProfile::new(&profile_dir, "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Default::default()
    };
    let accounts = flavor.accounts.clone();
    let factory = AcpEngineFactory::new(Arc::new(flavor));
    let config = ProbeConfig {
        cwd: Some(dir.path().to_path_buf()),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env,
        }),
        ..Default::default()
    };
    let outcome = catalog_check_with_step_timeout(
        &factory,
        &config,
        Path::new(MOCK),
        std::time::Duration::from_millis(HEALTH_CHECK_TIMEOUT_MS),
        std::time::Duration::from_secs(2),
        &mut None,
    )
    .await;
    assert_eq!(outcome, Ok(()));
    let Some(goat2_engine_acp::flavor::ObservedAccount::SignedIn { models, .. }) =
        accounts.observed(&profile_dir)
    else {
        panic!("expected SignedIn");
    };
    let by_slug = |slug: &str| models.iter().find(|m| m.slug == slug).unwrap();
    assert!(reasoning_option(by_slug("gemini-4-neon")).is_some());
    assert_eq!(reasoning_option(by_slug("gemini-4-carbon")), None);
    assert_eq!(
        reasoning_option(by_slug("gemini-4-hydrogen")),
        Some((
            "thought_level".into(),
            Some("medium".into()),
            vec!["low".into(), "medium".into()],
        ))
    );
    assert_eq!(
        logged_model_switches(&requests),
        ["gemini-4-carbon", "gemini-4-hydrogen", "gemini-4-neon"]
    );
}

/// Review F2 + F7: a `sign_in_required` on an unrelated Antigravity profile wakes the shared
/// `signed_out` Notify, but must NOT cancel or drop an in-flight model switch on this profile.
#[tokio::test]
async fn catalog_check_ignores_spurious_sign_out_from_other_profile() {
    use goat2_engine_acp::probe::antigravity::catalog_check_within;
    let dir = tempfile::tempdir().unwrap();
    let ready_fifo = dir.path().join("switch-ready");
    let go_fifo = dir.path().join("switch-go");
    for fifo in [&ready_fifo, &go_fifo] {
        let made = std::process::Command::new("mkfifo")
            .arg(fifo)
            .status()
            .unwrap();
        assert!(made.success());
    }
    let requests = dir.path().join("requests.jsonl");
    let catalog = serde_json::json!([
        {
            "value": "gemini-4-neon",
            "name": "Gemini 4 Neon",
            "thought_levels": [["low", "Low"], ["high", "High"]],
            "default_thought": "high"
        },
        {
            "value": "gemini-4-carbon",
            "name": "Gemini 4 Carbon",
            "thought_levels": [["low", "Low"], ["xhigh", "Extra High"]],
            "default_thought": "xhigh",
            "gate_switch_ready_fifo": ready_fifo.to_string_lossy(),
            "gate_switch_go_fifo": go_fifo.to_string_lossy()
        },
        {
            "value": "gemini-4-hydrogen",
            "name": "Gemini 4 Hydrogen",
            "thought_levels": [["low", "Low"], ["medium", "Medium"]],
            "default_thought": "medium"
        }
    ])
    .to_string();
    let env = BTreeMap::from([
        ("GOAT_ACP_ANTIGRAVITY".to_owned(), "1".to_owned()),
        ("GOAT_ACP_ANTIGRAVITY_CATALOG_JSON".to_owned(), catalog),
        (
            "GOAT_ACP_REQUEST_LOG_PATH".to_owned(),
            requests.to_string_lossy().into_owned(),
        ),
    ]);
    let profile_dir = dir.path().join("profile");
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(PathBuf::from(MOCK)),
            profile: AntigravityProfile::new(&profile_dir, "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Default::default()
    };
    let accounts = flavor.accounts.clone();
    let factory = AcpEngineFactory::new(Arc::new(flavor));
    let config = ProbeConfig {
        cwd: Some(dir.path().to_path_buf()),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env,
        }),
        ..Default::default()
    };

    let ready_reader = {
        let ready_fifo = ready_fifo.clone();
        tokio::task::spawn_blocking(move || std::fs::read_to_string(ready_fifo).unwrap())
    };
    let check_task = tokio::spawn(async move {
        catalog_check_within(&factory, &config, Path::new(MOCK), GUARD).await
    });

    // Wait until the agent has received gemini-4-carbon's switch and is holding it in flight.
    let ready = tokio::time::timeout(GUARD, ready_reader)
        .await
        .expect("hang guard: switch arrived")
        .unwrap();
    assert_eq!(ready.trim(), "ready");

    // Fire a sign-out on a DIFFERENT profile (wakes the shared Notify).
    accounts.sign_in_required(Path::new("/other-unrelated-profile"));
    tokio::task::yield_now().await;

    // Now let gemini-4-carbon's response finish.
    let go_writer = {
        let go_fifo = go_fifo.clone();
        tokio::task::spawn_blocking(move || std::fs::write(go_fifo, "go\n").unwrap())
    };
    tokio::time::timeout(GUARD, go_writer)
        .await
        .expect("hang guard: go written")
        .unwrap();

    let outcome = tokio::time::timeout(GUARD, check_task)
        .await
        .expect("hang guard: catalog check finishes")
        .unwrap();
    assert_eq!(outcome, Ok(()));

    let Some(goat2_engine_acp::flavor::ObservedAccount::SignedIn { models, .. }) =
        accounts.observed(&profile_dir)
    else {
        panic!("expected SignedIn");
    };
    let by_slug = |slug: &str| models.iter().find(|m| m.slug == slug).unwrap();
    assert_eq!(
        reasoning_option(by_slug("gemini-4-carbon")),
        Some((
            "thought_level".into(),
            Some("xhigh".into()),
            vec!["low".into(), "xhigh".into()],
        )),
        "spurious wake from another profile must not drop in-flight switch"
    );
    assert_eq!(
        reasoning_option(by_slug("gemini-4-hydrogen")),
        Some((
            "thought_level".into(),
            Some("medium".into()),
            vec!["low".into(), "medium".into()],
        ))
    );
    assert_eq!(
        logged_model_switches(&requests),
        ["gemini-4-carbon", "gemini-4-hydrogen", "gemini-4-neon"]
    );
}
