//! A provider refresh with `refreshModels` (`EngineFactory::probe_instance_with` with
//! `ProbeOptions::refresh_models`) reloads Antigravity's model catalog, as v1 runs
//! `refreshModels` on each such refresh (ws.ts:2191-2216, AntigravityDriver.ts:827-875 at
//! goat-si/goat 916b5ccc1b2): a new check after a finished one, after a failed one without the
//! retry wait, after a "Sign in", and exactly one more behind a running one. Probes with the
//! default options keep the old rule (one check per profile, a failed one again only after
//! `CATALOG_RETRY`). The fake agent is gated on a FIFO, so nothing here sleeps or polls.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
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

/// Writes the executable script `path` so this process never holds it open for writing. On Linux,
/// `execve` refuses a file someone holds open for writing (ETXTBSY, "Text file busy"), and a child
/// another test thread forks while this process writes the file keeps a copy of that handle until
/// the child execs: the script then fails to start at random under a parallel `cargo test`. `cp`
/// writes the file in its own process, which has exited when this returns.
fn write_script(path: &Path, body: &str) {
    let source = path.with_extension("src");
    std::fs::write(&source, body).unwrap();
    let copied = std::process::Command::new("cp")
        .arg(&source)
        .arg(path)
        .status()
        .unwrap();
    assert!(copied.success());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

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
