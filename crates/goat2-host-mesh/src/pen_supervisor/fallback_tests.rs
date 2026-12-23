//! The supervisor's bounds before a default Rust Pen gives way to Go, and that a forced one never does.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::pen_node::FallbackPlan;
use goat2_mesh::pen::PenImpl;

type Falls = Arc<Mutex<Vec<ImplFallback>>>;

/// A child that cannot start, or exits at once with a line on stderr.
struct Failing {
    spawns: AtomicUsize,
    starts: bool,
}

struct Exited;

impl PenProcess for Exited {
    fn pid(&self) -> Option<u32> {
        Some(4243)
    }
    fn wait(&mut self) -> Pin<Box<dyn Future<Output = PenExitInfo> + Send + '_>> {
        Box::pin(async {
            PenExitInfo {
                code: Some(1),
                reason: "exit status: 1".into(),
                stderr_tail: Some("starting\npen: config.json: no\n\n".into()),
            }
        })
    }
    fn probe_health(&mut self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(async { false })
    }
    fn terminate(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }
}

impl ProcessSpawner for Failing {
    fn spawn(&self, _config: &SupervisorConfig) -> Result<Box<dyn PenProcess>, String> {
        self.spawns.fetch_add(1, Ordering::SeqCst);
        if self.starts {
            Ok(Box::new(Exited))
        } else {
            Err("failed to spawn goat2-pen-rust: Exec format error".into())
        }
    }
}

/// Answers every probe the same way.
struct Says(NodeAnswer);

impl HealthProbe for Says {
    fn check(&self) -> BoxFuture<'_, Result<(), String>> {
        let ok = matches!(self.0, NodeAnswer::Rust(_));
        Box::pin(async move { if ok { Ok(()) } else { Err("no".into()) } })
    }
    fn identify(&self) -> BoxFuture<'_, NodeAnswer> {
        let answer = self.0.clone();
        Box::pin(async move { answer })
    }
}

fn config(home: &Path, go_found: bool) -> (SupervisorConfig, Falls) {
    let falls: Falls = Arc::default();
    let mut c = SupervisorConfig::new(
        "/nonexistent/goat2-pen-rust".into(),
        home.into(),
        PenChannel::Release,
    );
    c.pen_impl = PenImpl::Rust;
    c.bundled_version = Some("1.2.0".into());
    c.initial_backoff = Duration::from_millis(5);
    c.max_backoff = Duration::from_millis(10);
    c.health_probe_interval = Duration::from_millis(10);
    c.health_probe_timeout = Duration::from_millis(200);
    let seen = falls.clone();
    c.fallback = Some(FallbackPlan::new(go_found, move |f| {
        seen.lock().unwrap().push(f)
    }));
    (c, falls)
}

/// Runs a supervisor until it ends by itself (it handed the node to Go).
async fn run_until_it_hands_over(c: SupervisorConfig, spawner: Arc<Failing>, answer: NodeAnswer) {
    let sup = PenSupervisor::start_with_spawner_and_probe(c, spawner, Arc::new(Says(answer)));
    let mut rx = sup.subscribe();
    tokio::time::timeout(Duration::from_secs(10), async {
        while rx.changed().await.is_ok() {}
    })
    .await
    .expect("the supervisor handed over");
    assert_eq!(rx.borrow().state, PenHealthState::Stopped);
}

fn absent() -> NodeAnswer {
    NodeAnswer::Absent("no socket".into())
}

#[tokio::test]
async fn a_child_that_keeps_failing_gives_way_to_go_after_the_bound() {
    for starts in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let (c, falls) = config(home.path(), true);
        let spawner = Arc::new(Failing {
            spawns: AtomicUsize::new(0),
            starts,
        });
        run_until_it_hands_over(c, spawner.clone(), absent()).await;
        assert_eq!(
            spawner.spawns.load(Ordering::SeqCst),
            MAX_RUST_START_FAILURES as usize
        );
        let falls = falls.lock().unwrap().clone();
        assert_eq!(falls.len(), 1, "{falls:?}");
        assert_eq!(falls[0].reason, PenImplFallbackReason::StartFailed);
        let why = if starts {
            "exit status: 1: pen: config.json: no"
        } else {
            "Exec format error"
        };
        assert!(falls[0].detail.contains(why), "{}", falls[0].detail);
    }
}

#[tokio::test]
async fn a_socket_that_never_passes_the_check_gives_way_to_go() {
    let home = tempfile::tempdir().unwrap();
    let (c, falls) = config(home.path(), true);
    let spawner = Arc::new(Failing {
        spawns: AtomicUsize::new(0),
        starts: true,
    });
    let hung = NodeAnswer::Unverified("no answer in time".into());
    run_until_it_hands_over(c, spawner.clone(), hung).await;
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 0);
    let falls = falls.lock().unwrap().clone();
    assert_eq!(falls.len(), 1);
    assert_eq!(falls[0].reason, PenImplFallbackReason::StartFailed);
}

/// GOAT_PEN_IMPL=rust (no plan) and a machine without Go (nothing to start instead) keep trying Rust.
#[tokio::test]
async fn a_forced_rust_and_one_without_go_keep_trying() {
    for forced in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let (mut c, falls) = config(home.path(), false);
        if forced {
            c.fallback = None;
        }
        let spawner = Arc::new(Failing {
            spawns: AtomicUsize::new(0),
            starts: true,
        });
        let sup = PenSupervisor::start_with_spawner_and_probe(
            c,
            spawner.clone(),
            Arc::new(Says(absent())),
        );
        tokio::time::timeout(Duration::from_secs(10), async {
            while spawner.spawns.load(Ordering::SeqCst) <= 2 * MAX_RUST_START_FAILURES as usize {
                // discipline-allow: test-fixed-sleep polls a counter inside a bounded timeout
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("it kept trying Rust");
        assert!(falls.lock().unwrap().is_empty());
        sup.stop().await;
    }
}

#[test]
fn standby_and_lost_counts_respect_a_stopped_node_and_a_stable_run() {
    let home = tempfile::tempdir().unwrap();
    let (c, _) = config(home.path(), true);
    let mut n = RustAttempts::default();
    for _ in 1..MAX_RUST_STANDBY_PROBES {
        assert_eq!(n.standby(&c), None);
    }
    std::fs::write(home.path().join("down"), "").unwrap();
    assert_eq!(n.standby(&c), None, "a person's down is no failure");
    std::fs::remove_file(home.path().join("down")).unwrap();
    assert_eq!(n.standby(&c), None, "and the count starts over");

    let short = Duration::from_secs(1);
    let mut n = RustAttempts::default();
    assert_eq!(n.lost(&c, short), None);
    assert_eq!(n.lost(&c, short), None);
    assert_eq!(n.lost(&c, c.stable_run_threshold), None, "it had worked");
    assert_eq!(n.lost(&c, short), None);
    assert_eq!(n.lost(&c, short), None);
    assert_eq!(
        n.lost(&c, short).map(|f| f.reason),
        Some(PenImplFallbackReason::StartFailed)
    );
}

/// Review P1: after a fallback, an installed Go service that never comes back (its job could not be loaded again) is not
/// waited for; without a fallback it is, as always.
#[tokio::test]
async fn after_a_fallback_a_service_that_stays_away_gives_way_to_a_child() {
    for after_fallback in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let (mut c, _) = config(home.path(), true);
        c.pen_impl = PenImpl::Go;
        c.fallback = None;
        c.external_service_managed = true;
        c.after_fallback = after_fallback;
        let interval = c.health_probe_interval;
        let spawner = Arc::new(Failing {
            spawns: AtomicUsize::new(0),
            starts: true,
        });
        let sup = PenSupervisor::start_with_spawner_and_probe(
            c,
            spawner.clone(),
            Arc::new(Says(absent())),
        );
        if after_fallback {
            // it exits at once here, and is started again although the service is installed
            tokio::time::timeout(Duration::from_secs(10), async {
                while spawner.spawns.load(Ordering::SeqCst) < 2 {
                    // discipline-allow: test-fixed-sleep polls a counter inside a bounded timeout
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("goat2-pen ran as a child");
        } else {
            // discipline-allow: test-fixed-sleep a window in which no spawn may happen, no fake child is waited for
            tokio::time::sleep(interval * 10 * MAX_RUST_STANDBY_PROBES).await;
            assert_eq!(spawner.spawns.load(Ordering::SeqCst), 0);
        }
        sup.stop().await;
    }
}
