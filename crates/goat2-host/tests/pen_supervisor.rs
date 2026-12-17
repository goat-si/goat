//! The supervisor under `GOAT_PEN_IMPL` (Phase 0 blueprint `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`,
//! "Supervisor and service loop when rust is selected" and "On the default path"), through goat2-host's public API.
//! One test per precedence row (row 1, no Rust executable, is goat2-host-mesh's `impl_start` and is tested there), and
//! the default path's version-independent `impl.yield` rollback. The fakes count every probe they answer, and each
//! "nothing was spawned" assertion waits for several probe rounds instead of a fixed sleep.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_host::pen_supervisor::{
    BoxFuture, ExternalPenStatus, HealthProbe, NodeAnswer, PenExitInfo, PenHealthSnapshot,
    PenHealthState, PenProcess, PenSupervisor, ProcessSpawner, SupervisorConfig,
};
use goat2_host_mesh::pen_node::Report;
use goat2_host_testkit as _;
use goat2_mesh::pen::{IMPL_MISMATCH_GO, PenChannel, PenImpl, rust_daemon_reported};
use tokio::sync::watch;

/// A node as the probe sees it: what `identify` answers now, what `impl.yield` does, and every call.
struct FakeNode {
    answer: Mutex<NodeAnswer>,
    /// Answers given once each, before [FakeNode::answer].
    once: Mutex<std::collections::VecDeque<NodeAnswer>>,
    /// The answer after a successful impl.yield (None: impl.yield is refused).
    after_yield: Option<NodeAnswer>,
    yields: AtomicUsize,
    stops: AtomicUsize,
    probes: watch::Sender<usize>,
}

impl FakeNode {
    fn new(answer: NodeAnswer, after_yield: Option<NodeAnswer>) -> Arc<FakeNode> {
        Arc::new(FakeNode {
            answer: Mutex::new(answer),
            once: Mutex::default(),
            after_yield,
            yields: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
            probes: watch::channel(0).0,
        })
    }

    fn set(&self, answer: NodeAnswer) {
        *self.answer.lock().unwrap() = answer;
    }

    /// Waits until the supervisor asked `n` more times than now (bounded at 10 s, never a fixed sleep).
    async fn probed(&self, n: usize) {
        let mut rx = self.probes.subscribe();
        let target = *rx.borrow() + n;
        tokio::time::timeout(Duration::from_secs(10), rx.wait_for(|c| *c >= target))
            .await
            .expect("the supervisor kept probing")
            .unwrap();
    }
}

impl HealthProbe for FakeNode {
    fn check(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move { self.status().await.map(|_| ()) })
    }
    fn status(&self) -> BoxFuture<'_, Result<ExternalPenStatus, String>> {
        Box::pin(async move {
            match self.identify().await {
                NodeAnswer::Go(s) | NodeAnswer::Rust(s) => Ok(s),
                NodeAnswer::Absent(e) | NodeAnswer::Unverified(e) => Err(e),
            }
        })
    }
    fn identify(&self) -> BoxFuture<'_, NodeAnswer> {
        let once = self.once.lock().unwrap().pop_front();
        let answer = once.unwrap_or_else(|| self.answer.lock().unwrap().clone());
        self.probes.send_modify(|c| *c += 1);
        Box::pin(async move { answer })
    }
    fn yield_rust(&self) -> BoxFuture<'_, Result<(), String>> {
        self.yields.fetch_add(1, Ordering::SeqCst);
        let result = match &self.after_yield {
            Some(next) => {
                self.set(next.clone());
                Ok(())
            }
            None => Err("pen impl: yield refused".to_owned()),
        };
        Box::pin(async move { result })
    }
    fn stop_external(&self, _pid: Option<u32>) -> BoxFuture<'_, Result<(), String>> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
}

/// A child that runs until it is terminated.
struct Child(
    Option<tokio::sync::oneshot::Receiver<()>>,
    Option<tokio::sync::oneshot::Sender<()>>,
);

impl PenProcess for Child {
    fn pid(&self) -> Option<u32> {
        Some(4242)
    }
    fn wait(&mut self) -> Pin<Box<dyn Future<Output = PenExitInfo> + Send + '_>> {
        Box::pin(async move {
            if let Some(rx) = self.0.take() {
                let _ = rx.await;
            }
            PenExitInfo {
                code: Some(0),
                reason: "terminated".into(),
                stderr_tail: None,
            }
        })
    }
    fn probe_health(&mut self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(async { true })
    }
    fn terminate(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.1.take().map(|tx| tx.send(()));
        Box::pin(async {})
    }
}

#[derive(Default)]
struct Spawner(AtomicUsize);

impl ProcessSpawner for Spawner {
    fn spawn(&self, _config: &SupervisorConfig) -> Result<Box<dyn PenProcess>, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = tokio::sync::oneshot::channel();
        Ok(Box::new(Child(Some(rx), Some(tx))))
    }
}

type Reports = Arc<Mutex<Vec<Option<String>>>>;

fn config(home: &Path, implementation: PenImpl, reports: &Reports) -> SupervisorConfig {
    let mut c = SupervisorConfig::new(
        "/nonexistent/goat2-pen".into(),
        home.into(),
        PenChannel::Release,
    );
    c.health_probe_interval = Duration::from_millis(20);
    c.health_probe_timeout = Duration::from_millis(200);
    c.graceful_stop_timeout = Duration::from_millis(500);
    c.initial_backoff = Duration::from_millis(10);
    c.bundled_version = Some("1.2.0".into());
    c.pen_impl = implementation;
    let r = reports.clone();
    c.impl_report = Some(Report(Arc::new(move |p| r.lock().unwrap().push(p))));
    c
}

fn status(version: Option<&str>) -> ExternalPenStatus {
    ExternalPenStatus {
        version: version.map(str::to_owned),
        pid: Some(77),
        features: None,
    }
}

async fn wait_for(
    rx: &mut watch::Receiver<PenHealthSnapshot>,
    pred: impl Fn(&PenHealthSnapshot) -> bool,
) -> PenHealthSnapshot {
    tokio::time::timeout(Duration::from_secs(10), rx.wait_for(|s| pred(s)))
        .await
        .expect("the supervisor reached the state")
        .unwrap()
        .clone()
}

fn last(reports: &Reports) -> Option<String> {
    reports.lock().unwrap().last().cloned().flatten()
}

struct Run {
    sup: PenSupervisor,
    rx: watch::Receiver<PenHealthSnapshot>,
    spawner: Arc<Spawner>,
    reports: Reports,
    _home: tempfile::TempDir,
    home: std::path::PathBuf,
}

fn start(
    node: &Arc<FakeNode>,
    implementation: PenImpl,
    tweak: impl FnOnce(&mut SupervisorConfig),
) -> Run {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let reports: Reports = Arc::default();
    let mut c = config(&home, implementation, &reports);
    tweak(&mut c);
    let spawner = Arc::new(Spawner::default());
    let sup = PenSupervisor::start_with_spawner_and_probe(c, spawner.clone(), node.clone());
    let rx = sup.subscribe();
    Run {
        sup,
        rx,
        spawner,
        reports,
        _home: dir,
        home,
    }
}

// Rows of the GOAT_PEN_IMPL=rust precedence (first match wins).

#[tokio::test]
async fn row2_a_stop_marker_keeps_standby_even_with_a_rust_daemon() {
    let node = FakeNode::new(NodeAnswer::Rust(status(Some("1.2.0"))), None);
    let mut run = start(&node, PenImpl::Rust, |c| {
        std::fs::write(c.pen_home.join("down"), "").unwrap()
    });
    node.probed(3).await;
    let snap = wait_for(&mut run.rx, |s| s.state == PenHealthState::Stopped).await;
    assert!(!snap.external, "not adopted");
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 0);
    assert_eq!(node.yields.load(Ordering::SeqCst), 0);
    assert!(last(&run.reports).unwrap().contains("down or left marker"));
    run.sup.stop().await;
}

#[tokio::test]
async fn row3_a_rust_daemon_that_passed_is_adopted_without_catch_up() {
    // older than the executable: reported, never restarted or stopped (D6)
    let node = FakeNode::new(NodeAnswer::Rust(status(Some("1.1.0"))), None);
    let mut run = start(&node, PenImpl::Rust, |_| {});
    let snap = wait_for(&mut run.rx, |s| {
        s.state == PenHealthState::Healthy && s.external
    })
    .await;
    assert!(snap.external);
    node.probed(3).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 0);
    assert_eq!(
        (
            node.stops.load(Ordering::SeqCst),
            node.yields.load(Ordering::SeqCst)
        ),
        (0, 0)
    );
    let note = run
        .reports
        .lock()
        .unwrap()
        .first()
        .cloned()
        .flatten()
        .unwrap();
    assert!(
        note.contains("1.1.0") && note.contains("restart it"),
        "{note}"
    );
    run.sup.stop().await;
}

#[tokio::test]
async fn row4_a_go_daemon_is_a_mismatch_standby_and_is_rechecked() {
    let node = FakeNode::new(NodeAnswer::Go(status(Some("1.0.0"))), None);
    let mut run = start(&node, PenImpl::Rust, |_| {});
    node.probed(3).await;
    let snap = wait_for(&mut run.rx, |s| s.state == PenHealthState::Stopped).await;
    assert!(!snap.external);
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 0);
    assert_eq!(
        (
            node.stops.load(Ordering::SeqCst),
            node.yields.load(Ordering::SeqCst)
        ),
        (0, 0)
    );
    assert_eq!(last(&run.reports).as_deref(), Some(IMPL_MISMATCH_GO));
    // the Go daemon goes away: the next round finds nothing and spawns goat2-pen-rust
    node.set(NodeAnswer::Absent("gone".into()));
    wait_for(&mut run.rx, |s| s.pid == Some(4242)).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 1);
    assert_eq!(last(&run.reports), None);
    run.sup.stop().await;
}

#[tokio::test]
async fn row5_an_unverified_socket_is_standby_without_a_spawn() {
    let node = FakeNode::new(NodeAnswer::Unverified("no answer in time".into()), None);
    let mut run = start(&node, PenImpl::Rust, |_| {});
    node.probed(3).await;
    wait_for(&mut run.rx, |s| s.state == PenHealthState::Stopped).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 0);
    assert!(
        last(&run.reports)
            .unwrap()
            .contains("did not pass the implementation check")
    );
    run.sup.stop().await;
}

#[tokio::test]
async fn row6_an_installed_go_service_is_standby_without_a_spawn() {
    let node = FakeNode::new(NodeAnswer::Absent("no socket".into()), None);
    let mut run = start(&node, PenImpl::Rust, |c| c.external_service_managed = true);
    node.probed(3).await;
    wait_for(&mut run.rx, |s| s.state == PenHealthState::Stopped).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 0);
    assert!(
        last(&run.reports)
            .unwrap()
            .contains("Go goat2-pen service is installed")
    );
    run.sup.stop().await;
}

#[tokio::test]
async fn row7_nothing_answers_spawns_the_rust_child() {
    let node = FakeNode::new(NodeAnswer::Absent("no socket".into()), None);
    let mut run = start(&node, PenImpl::Rust, |_| {});
    wait_for(&mut run.rx, |s| s.pid == Some(4242)).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 1);
    assert_eq!(last(&run.reports), None);
    run.sup.stop().await;
}

// The default path.

#[tokio::test]
async fn default_a_go_daemon_is_adopted_as_before_and_nothing_is_yielded() {
    let node = FakeNode::new(NodeAnswer::Go(status(Some("1.2.0"))), None);
    let mut run = start(&node, PenImpl::Go, |_| {});
    wait_for(&mut run.rx, |s| {
        s.state == PenHealthState::Healthy && s.external
    })
    .await;
    node.probed(3).await;
    assert_eq!(
        (
            node.yields.load(Ordering::SeqCst),
            run.spawner.0.load(Ordering::SeqCst)
        ),
        (0, 0)
    );
    assert!(run.reports.lock().unwrap().iter().all(Option::is_none));
    assert!(!rust_daemon_reported(&run.home));
    run.sup.stop().await;
}

/// Whatever its version (a release, `pen dev`, none), a Rust daemon on the default path is yielded before any version
/// comparison, and once it went away the host goes on as if nothing answered (here: it spawns Go).
#[tokio::test]
async fn default_a_rust_leftover_is_yielded_whatever_its_version_then_go_runs() {
    for version in [Some("9.9.9"), Some("pen dev"), None] {
        let node = FakeNode::new(
            NodeAnswer::Rust(status(version)),
            Some(NodeAnswer::Absent("gone".into())),
        );
        let mut run = start(&node, PenImpl::Go, |_| {});
        wait_for(&mut run.rx, |s| s.pid == Some(4242)).await;
        assert_eq!(node.yields.load(Ordering::SeqCst), 1, "{version:?}");
        assert_eq!(
            node.stops.load(Ordering::SeqCst),
            0,
            "{version:?}: no stop, no down marker"
        );
        assert_eq!(run.spawner.0.load(Ordering::SeqCst), 1, "{version:?}");
        assert!(!rust_daemon_reported(&run.home));
        assert!(!run.home.join("down").exists());
        run.sup.stop().await;
    }
}

#[tokio::test]
async fn default_a_rust_daemon_that_refuses_to_yield_stays_in_standby_unadopted() {
    let node = FakeNode::new(NodeAnswer::Rust(status(Some("1.2.0"))), None);
    let mut run = start(&node, PenImpl::Go, |_| {});
    node.probed(4).await;
    let snap = wait_for(&mut run.rx, |s| s.state == PenHealthState::Stopped).await;
    assert!(!snap.external, "never adopted");
    assert_eq!(
        run.spawner.0.load(Ordering::SeqCst),
        0,
        "no competing Go child"
    );
    assert!(node.yields.load(Ordering::SeqCst) >= 1);
    assert!(last(&run.reports).unwrap().contains("goat2-pen-rust yield"));
    // the pipe fallback is paused for this node while it lasts
    assert!(rust_daemon_reported(&run.home));
    // a Go daemon answers again: adopted as before, the pause and the report end
    node.set(NodeAnswer::Go(status(Some("1.2.0"))));
    wait_for(&mut run.rx, |s| {
        s.state == PenHealthState::Healthy && s.external
    })
    .await;
    assert!(!rust_daemon_reported(&run.home));
    assert_eq!(
        last(&run.reports),
        None,
        "the yield diagnostic is cleared once Go answers"
    );
    run.sup.stop().await;
}

#[tokio::test]
async fn default_a_go_daemon_replaced_by_rust_while_attached_is_yielded() {
    let node = FakeNode::new(
        NodeAnswer::Go(status(Some("1.2.0"))),
        Some(NodeAnswer::Absent("gone".into())),
    );
    let mut run = start(&node, PenImpl::Go, |_| {});
    wait_for(&mut run.rx, |s| {
        s.state == PenHealthState::Healthy && s.external
    })
    .await;
    node.set(NodeAnswer::Rust(status(Some("1.2.0"))));
    wait_for(&mut run.rx, |s| s.pid == Some(4242)).await;
    assert_eq!(node.yields.load(Ordering::SeqCst), 1);
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 1);
    run.sup.stop().await;
}

/// Review r1 finding 1: an adopted Rust daemon whose probes turn unverified is not a spawn; the switch's rules run
/// again (row 5: standby).
#[tokio::test]
async fn rust_an_attached_daemon_that_turns_unverified_goes_back_to_the_rules() {
    let node = FakeNode::new(NodeAnswer::Rust(status(Some("1.2.0"))), None);
    let mut run = start(&node, PenImpl::Rust, |_| {});
    wait_for(&mut run.rx, |s| {
        s.state == PenHealthState::Healthy && s.external
    })
    .await;
    node.set(NodeAnswer::Unverified("no answer in time".into()));
    node.probed(6).await;
    wait_for(&mut run.rx, |s| s.state == PenHealthState::Stopped).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 0);
    assert!(
        last(&run.reports)
            .unwrap()
            .contains("did not pass the implementation check")
    );
    run.sup.stop().await;
}

/// Review r1 finding 2: an acknowledged yield whose socket then answers nothing usable is not proof the daemon went:
/// standby, the pipe stays paused, and no Go child competes with it.
#[tokio::test]
async fn default_an_acknowledged_yield_without_a_gone_socket_stays_in_standby() {
    let node = FakeNode::new(
        NodeAnswer::Rust(status(Some("1.2.0"))),
        Some(NodeAnswer::Unverified("no answer in time".into())),
    );
    let mut run = start(&node, PenImpl::Go, |_| {});
    wait_for(&mut run.rx, |s| s.state == PenHealthState::Stopped).await;
    node.probed(12).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 0);
    assert_eq!(
        node.yields.load(Ordering::SeqCst),
        1,
        "no second yield to a socket that does not answer"
    );
    assert!(rust_daemon_reported(&run.home));
    assert!(last(&run.reports).unwrap().contains("did not go away"));
    // the socket is gone for certain: the pause and the report end, and Go runs
    node.set(NodeAnswer::Absent("no socket".into()));
    wait_for(&mut run.rx, |s| s.pid == Some(4242)).await;
    assert!(!rust_daemon_reported(&run.home));
    assert_eq!(last(&run.reports), None);
    run.sup.stop().await;
}

/// Review r1 finding 2: a Go daemon that answers once the Rust one yielded (an installed service started it) is
/// attached, never raced by a Go child of the host.
#[tokio::test]
async fn default_a_go_daemon_that_answers_after_the_yield_is_attached() {
    let node = FakeNode::new(
        NodeAnswer::Rust(status(Some("1.2.0"))),
        Some(NodeAnswer::Go(status(Some("1.2.0")))),
    );
    let mut run = start(&node, PenImpl::Go, |_| {});
    wait_for(&mut run.rx, |s| {
        s.state == PenHealthState::Healthy && s.external
    })
    .await;
    node.probed(3).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 0);
    assert_eq!(node.yields.load(Ordering::SeqCst), 1);
    assert!(!rust_daemon_reported(&run.home));
    run.sup.stop().await;
}

/// Review r1 finding 5: a standalone config or probe made in a process with GOAT_PEN_IMPL=rust follows it. The
/// selection is read once per process, so the check runs in a child test process with the variable set.
#[cfg(unix)]
#[test]
fn the_process_selection_reaches_standalone_configs_and_probes() {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "standalone_selection_child",
            "--ignored",
            "--nocapture",
        ])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GOAT_PEN_IMPL", "rust")
        .env("P1C_SELECTION_CHILD", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("1 passed"), "{stdout}");
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "run by the_process_selection_reaches_standalone_configs_and_probes with GOAT_PEN_IMPL=rust"]
async fn standalone_selection_child() {
    use goat2_host::pen_supervisor::ControlSocketProbe;
    use goat2_mesh::pen::{IMPL_CHECK_LINE, PenNode};
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
    assert_eq!(
        std::env::var_os("P1C_SELECTION_CHILD").as_deref(),
        Some("1".as_ref())
    );
    let dir = tempfile::Builder::new()
        .prefix("p1cs")
        .tempdir_in("/tmp")
        .unwrap();
    std::fs::write(dir.path().join("channel"), "release\n").unwrap();
    let config = SupervisorConfig::new(
        "/x/goat2-pen-rust".into(),
        dir.path().into(),
        PenChannel::Release,
    );
    assert_eq!(config.pen_impl, PenImpl::Rust);
    let node = PenNode {
        dir: dir.path().into(),
        channel: PenChannel::Release,
    };
    let listener = tokio::net::UnixListener::bind(node.socket_path()).unwrap();
    let go = tokio::spawn(async move {
        let (s, _) = listener.accept().await.unwrap();
        let mut r = BufReader::new(s);
        let mut seen = Vec::new();
        r.read_until(b'\n', &mut seen).await.unwrap();
        r.get_mut()
            .write_all(b"{\"nodeId\":\"n\",\"version\":\"1.2.0\"}\n")
            .await
            .unwrap();
        r.get_mut().shutdown().await.unwrap();
        let _ = r.read_to_end(&mut seen).await;
        seen
    });
    let probe = ControlSocketProbe::new(node, Duration::from_secs(2));
    assert!(matches!(probe.identify().await, NodeAnswer::Go(_)));
    assert!(
        probe.check().await.is_err(),
        "a Go daemon is never healthy under rust"
    );
    assert_eq!(go.await.unwrap(), IMPL_CHECK_LINE);
}

/// Review r2 finding 1: an attached Go daemon, then one Rust status, then a socket that answers nothing usable. The
/// Rust daemon seen once keeps the node in standby with the pipe paused; no Go child is started beside it.
#[tokio::test]
async fn default_a_rust_daemon_seen_once_while_attached_then_silent_is_never_raced() {
    let node = FakeNode::new(NodeAnswer::Go(status(Some("1.2.0"))), None);
    let mut run = start(&node, PenImpl::Go, |_| {});
    wait_for(&mut run.rx, |s| {
        s.state == PenHealthState::Healthy && s.external
    })
    .await;
    *node.once.lock().unwrap() = [NodeAnswer::Rust(status(Some("1.2.0")))].into();
    node.set(NodeAnswer::Unverified("no answer in time".into()));
    wait_for(&mut run.rx, |s| s.state == PenHealthState::Stopped).await;
    node.probed(8).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 0);
    assert_eq!(
        node.yields.load(Ordering::SeqCst),
        0,
        "a silent socket gets no yield"
    );
    assert!(rust_daemon_reported(&run.home));
    run.sup.stop().await;
}
