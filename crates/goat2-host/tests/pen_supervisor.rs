//! What the supervisor does with each answer of the Pen node's socket, through goat2-host's public API. The fakes count every
//! probe they answer, and each "nothing was spawned" assertion waits for several probe rounds instead of a fixed sleep.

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
use goat2_mesh::pen::{LEGACY_GO_DAEMON, PenChannel};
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

fn config(home: &Path, reports: &Reports) -> SupervisorConfig {
    let mut c = SupervisorConfig::new(
        "/nonexistent/goat2-pen-rust".into(),
        home.into(),
        PenChannel::Release,
    );
    c.health_probe_interval = Duration::from_millis(20);
    c.health_probe_timeout = Duration::from_millis(200);
    c.graceful_stop_timeout = Duration::from_millis(500);
    c.initial_backoff = Duration::from_millis(10);
    c.bundled_version = Some("1.2.0".into());
    let r = reports.clone();
    c.report = Some(Report(Arc::new(move |p| r.lock().unwrap().push(p))));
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
}

fn start(node: &Arc<FakeNode>, tweak: impl FnOnce(&mut SupervisorConfig)) -> Run {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let reports: Reports = Arc::default();
    let mut c = config(&home, &reports);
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
    }
}

#[tokio::test]
async fn a_stop_marker_keeps_standby_even_with_a_rust_daemon() {
    let node = FakeNode::new(NodeAnswer::Rust(status(Some("1.2.0"))), None);
    let mut run = start(&node, |c| {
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
async fn an_older_rust_daemon_is_used_while_no_newer_program_is_here() {
    // older than the executable: reported, and left running because the test's goat2-pen-rust does not exist
    let node = FakeNode::new(NodeAnswer::Rust(status(Some("1.1.0"))), None);
    let mut run = start(&node, |_| {});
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
async fn a_go_daemon_that_cannot_be_replaced_is_used_until_it_goes() {
    let node = FakeNode::new(NodeAnswer::Go(status(Some("1.0.0"))), None);
    let mut run = start(&node, |_| {});
    // the test's goat2-pen-rust does not exist, so nothing may stop the daemon that works
    wait_for(&mut run.rx, |s| {
        s.state == PenHealthState::Healthy && s.external
    })
    .await;
    node.probed(3).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 0);
    assert_eq!(
        (
            node.stops.load(Ordering::SeqCst),
            node.yields.load(Ordering::SeqCst)
        ),
        (0, 0)
    );
    let said = last(&run.reports).unwrap();
    assert!(said.starts_with(LEGACY_GO_DAEMON), "{said}");
    // the Go daemon goes away: the next round finds nothing and spawns goat2-pen-rust
    node.set(NodeAnswer::Absent("gone".into()));
    wait_for(&mut run.rx, |s| s.pid == Some(4242)).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 1);
    assert_eq!(last(&run.reports), None);
    run.sup.stop().await;
}

#[tokio::test]
async fn an_unverified_socket_is_standby_without_a_spawn() {
    let node = FakeNode::new(NodeAnswer::Unverified("no answer in time".into()), None);
    let mut run = start(&node, |_| {});
    node.probed(3).await;
    wait_for(&mut run.rx, |s| s.state == PenHealthState::Stopped).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 0);
    assert!(
        last(&run.reports)
            .unwrap()
            .contains("gave no usable status")
    );
    run.sup.stop().await;
}

#[tokio::test]
async fn an_installed_service_is_waited_for() {
    let node = FakeNode::new(NodeAnswer::Absent("no socket".into()), None);
    let mut run = start(&node, |c| c.external_service_managed = true);
    node.probed(3).await;
    wait_for(&mut run.rx, |s| s.state == PenHealthState::Stopped).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 0);
    assert!(
        last(&run.reports)
            .unwrap()
            .contains("the host waits for it")
    );
    run.sup.stop().await;
}

#[tokio::test]
async fn nothing_answers_spawns_the_rust_child() {
    let node = FakeNode::new(NodeAnswer::Absent("no socket".into()), None);
    let mut run = start(&node, |_| {});
    wait_for(&mut run.rx, |s| s.pid == Some(4242)).await;
    assert_eq!(run.spawner.0.load(Ordering::SeqCst), 1);
    assert_eq!(last(&run.reports), None);
    run.sup.stop().await;
}

/// Review r1 finding 1: an adopted Rust daemon whose probes turn unverified is not a spawn; the switch's rules run
/// again (row 5: standby).
#[tokio::test]
async fn an_attached_daemon_that_turns_unverified_goes_back_to_the_rules() {
    let node = FakeNode::new(NodeAnswer::Rust(status(Some("1.2.0"))), None);
    let mut run = start(&node, |_| {});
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
            .contains("gave no usable status")
    );
    run.sup.stop().await;
}
