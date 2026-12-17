use super::manual::ManualClock;
use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const PRIMARY: &str = "https://primary.example";
const FALLBACK: &str = "https://fallback.example";

/// Answers each probe from a script per node (the last answer repeats) and records the probes.
#[derive(Default)]
struct ScriptProber {
    script: Mutex<HashMap<String, Vec<bool>>>,
    probed: Mutex<Vec<(String, String, Duration)>>,
    in_flight: Arc<AtomicUsize>,
    max_in_flight: AtomicUsize,
    hold: Mutex<Option<Arc<Notify>>>,
    clock: Mutex<Option<Arc<ManualClock>>>,
}

impl ScriptProber {
    fn answer(&self, node: &str, answers: &[bool]) {
        self.script
            .lock()
            .unwrap()
            .insert(node.to_owned(), answers.to_vec());
    }

    fn count(&self) -> usize {
        self.probed.lock().unwrap().len()
    }

    fn count_for(&self, node: &str) -> usize {
        self.probed
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _, _)| n == node)
            .count()
    }
}

impl RelayProber for ScriptProber {
    fn probe(
        &self,
        relay: String,
        node_id: String,
        _timeout: Duration,
    ) -> BoxFuture<Result<(), PenClientError>> {
        let now = self
            .clock
            .lock()
            .unwrap()
            .as_ref()
            .map(|c| c.now())
            .unwrap_or_default();
        let ok = {
            let mut probed = self.probed.lock().unwrap();
            probed.push((node_id.clone(), relay.clone(), now));
            let n = probed.iter().filter(|(n, _, _)| *n == node_id).count();
            let script = self.script.lock().unwrap();
            let answers = script.get(&node_id).cloned().unwrap_or_else(|| vec![false]);
            answers[(n - 1).min(answers.len() - 1)]
        };
        assert_eq!(relay, PRIMARY, "a probe only ever asks the primary relay");
        let hold = self.hold.lock().unwrap().clone();
        let in_flight = self.in_flight.fetch_add(1, Ordering::AcqRel) + 1;
        self.max_in_flight.fetch_max(in_flight, Ordering::AcqRel);
        let counter = Arc::clone(&self.in_flight);
        Box::pin(async move {
            if let Some(hold) = hold {
                hold.notified().await;
            }
            for _ in 0..3 {
                tokio::task::yield_now().await;
            }
            counter.fetch_sub(1, Ordering::AcqRel);
            if ok {
                Ok(())
            } else {
                Err(PenClientError::Offline)
            }
        })
    }
}

struct Fixture {
    clock: Arc<ManualClock>,
    prober: Arc<ScriptProber>,
    scheduler: FailbackScheduler,
}

fn fixture() -> Fixture {
    let clock = Arc::new(ManualClock::new());
    let prober = Arc::new(ScriptProber::default());
    *prober.clock.lock().unwrap() = Some(Arc::clone(&clock));
    let scheduler = FailbackScheduler::new(
        Arc::clone(&clock) as Arc<dyn FailbackClock>,
        Arc::clone(&prober) as Arc<dyn RelayProber>,
    );
    Fixture {
        clock,
        prober,
        scheduler,
    }
}

/// A move callback that records the clock time it ran at and answers accepted.
fn recorder(
    clock: &Arc<ManualClock>,
    log: &Arc<Mutex<Vec<(String, Duration)>>>,
    node: &str,
    accept: bool,
) -> MoveFn {
    let clock = Arc::clone(clock);
    let log = Arc::clone(log);
    let node = node.to_owned();
    Box::new(move || {
        log.lock().unwrap().push((node, clock.now()));
        accept
    })
}

fn node(i: usize) -> String {
    format!("{:a>26}", i)
}

/// Advances to the next armed deadline and waits until the driver armed its next sleep (or stopped).
async fn step(f: &Fixture) {
    let before = f.clock.armed_total();
    assert!(f.clock.advance_to_next(), "nothing was armed");
    settle(f, before).await;
}

async fn settle(f: &Fixture, before: u64) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if !f.scheduler.driver_running() {
                return;
            }
            let wait = f.clock.wait_armed_after(before);
            tokio::select! {
                () = wait => return,
                () = tokio::task::yield_now() => {}
            }
        }
    })
    .await
    .expect("the driver neither slept again nor stopped");
}

async fn armed(f: &Fixture) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.clock.armed() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the driver never armed a sleep");
}

#[tokio::test]
async fn nothing_runs_without_a_socket_on_another_relay() {
    let f = fixture();
    assert!(!f.scheduler.driver_running());
    assert_eq!(f.clock.armed(), 0);
    let log = Arc::new(Mutex::new(Vec::new()));
    let handle = Handle::current();
    for used in [
        PRIMARY,
        "https://primary.example/",
        "https://PRIMARY.example:443",
        "wss://primary.example",
    ] {
        assert!(
            f.scheduler
                .watch(
                    &handle,
                    &node(1),
                    PRIMARY,
                    used,
                    recorder(&f.clock, &log, "x", true)
                )
                .is_none(),
            "a socket on {used} needs no failback"
        );
    }
    assert!(
        f.scheduler
            .watch(
                &handle,
                &node(1),
                "",
                FALLBACK,
                recorder(&f.clock, &log, "x", true)
            )
            .is_none()
    );
    assert!(!f.scheduler.driver_running());
    assert_eq!(f.clock.armed(), 0);
    assert_eq!(f.prober.count(), 0);
}

#[tokio::test]
async fn two_good_probes_in_a_row_move_the_socket_and_a_failure_resets_the_count() {
    let f = fixture();
    let n = node(1);
    f.prober.answer(&n, &[false, true, false, true, true]);
    let log = Arc::new(Mutex::new(Vec::new()));
    let watch = f
        .scheduler
        .watch(
            &Handle::current(),
            &n,
            PRIMARY,
            FALLBACK,
            recorder(&f.clock, &log, &n, true),
        )
        .expect("watch");
    armed(&f).await;
    // First probe 60 s after the socket landed, woken after the coalescing delay, never earlier.
    assert_eq!(
        f.clock.next_deadline(),
        Some(FAILBACK_EVERY + COALESCE_DELAY)
    );
    for _ in 0..5 {
        step(&f).await;
    }
    assert_eq!(f.prober.count(), 5);
    assert_eq!(
        log.lock().unwrap().len(),
        1,
        "moved exactly once, after the fifth probe"
    );
    assert!(
        !f.scheduler.driver_running(),
        "the driver ends with its last schedule"
    );
    assert_eq!(f.scheduler.watched_nodes(), 0);
    drop(watch);
}

#[tokio::test]
async fn failed_probes_back_off_to_thirty_minutes_and_a_good_one_resets_the_wait() {
    let f = fixture();
    let n = node(2);
    let mut answers = vec![false; 7];
    answers.push(true);
    answers.push(false);
    f.prober.answer(&n, &answers);
    let log = Arc::new(Mutex::new(Vec::new()));
    let _watch = f
        .scheduler
        .watch(
            &Handle::current(),
            &n,
            PRIMARY,
            FALLBACK,
            recorder(&f.clock, &log, &n, true),
        )
        .expect("watch");
    armed(&f).await;
    let expected = [60u64, 120, 240, 480, 960, 1800, 1800, 60, 60];
    for (i, wait) in expected.iter().enumerate() {
        step(&f).await;
        let now = f.clock.now();
        let next = f.clock.next_deadline().expect("armed");
        assert_eq!(
            next - now,
            Duration::from_secs(*wait) + COALESCE_DELAY,
            "wait after probe {}",
            i + 1
        );
    }
    assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_failback_that_did_not_stick_doubles_the_next_first_wait() {
    let f = fixture();
    let n = node(3);
    f.prober.answer(&n, &[true]);
    let log = Arc::new(Mutex::new(Vec::new()));
    let handle = Handle::current();
    let mut first_waits = Vec::new();
    for _ in 0..3 {
        let watch = f
            .scheduler
            .watch(
                &handle,
                &n,
                PRIMARY,
                FALLBACK,
                recorder(&f.clock, &log, &n, true),
            )
            .expect("watch");
        armed(&f).await;
        first_waits.push(f.clock.next_deadline().unwrap() - f.clock.now() - COALESCE_DELAY);
        step(&f).await;
        step(&f).await;
        drop(watch);
    }
    assert_eq!(
        first_waits,
        vec![FAILBACK_EVERY, FAILBACK_EVERY * 2, FAILBACK_EVERY * 4]
    );
    assert_eq!(log.lock().unwrap().len(), 3);
    // Long after the last failback the first wait is back to 60 s.
    f.clock.advance(FAILBACK_FORGET + Duration::from_secs(1));
    let _watch = f
        .scheduler
        .watch(
            &handle,
            &n,
            PRIMARY,
            FALLBACK,
            recorder(&f.clock, &log, &n, true),
        )
        .expect("watch");
    armed(&f).await;
    assert_eq!(
        f.clock.next_deadline().unwrap() - f.clock.now(),
        FAILBACK_EVERY + COALESCE_DELAY
    );
}

#[tokio::test]
async fn a_move_no_socket_took_does_not_count_as_a_failback() {
    let f = fixture();
    let n = node(4);
    f.prober.answer(&n, &[true]);
    let log = Arc::new(Mutex::new(Vec::new()));
    let handle = Handle::current();
    let watch = f
        .scheduler
        .watch(
            &handle,
            &n,
            PRIMARY,
            FALLBACK,
            recorder(&f.clock, &log, &n, false),
        )
        .expect("watch");
    armed(&f).await;
    step(&f).await;
    step(&f).await;
    assert_eq!(log.lock().unwrap().len(), 1);
    drop(watch);
    let _watch = f
        .scheduler
        .watch(
            &handle,
            &n,
            PRIMARY,
            FALLBACK,
            recorder(&f.clock, &log, &n, true),
        )
        .expect("watch");
    armed(&f).await;
    assert_eq!(
        f.clock.next_deadline().unwrap() - f.clock.now(),
        FAILBACK_EVERY + COALESCE_DELAY
    );
}

#[tokio::test]
async fn probes_due_within_the_coalescing_delay_share_one_wake_and_none_runs_early() {
    let f = fixture();
    let log = Arc::new(Mutex::new(Vec::new()));
    let handle = Handle::current();
    let mut watches = Vec::new();
    // 20 machines whose sockets landed over 4 s: their probes fall due between 60 s and 64 s.
    for i in 0..20 {
        let n = node(100 + i);
        f.prober.answer(&n, &[false]);
        watches.push(
            f.scheduler
                .watch(
                    &handle,
                    &n,
                    PRIMARY,
                    FALLBACK,
                    recorder(&f.clock, &log, &n, true),
                )
                .expect("watch"),
        );
        if i % 5 == 4 {
            f.clock.advance(Duration::from_secs(1));
        }
    }
    armed(&f).await;
    let before = f.clock.armed_total();
    step(&f).await;
    assert_eq!(f.prober.count(), 20, "every due probe ran on the one wake");
    assert!(
        f.clock.armed_total() - before == 1,
        "one wake for the round, then one sleep"
    );
    let probed = f.prober.probed.lock().unwrap().clone();
    let first_due = FAILBACK_EVERY;
    for (_, _, at) in &probed {
        assert!(
            *at >= first_due + Duration::from_secs(4),
            "a probe ran before its node fell due ({at:?})"
        );
    }
    let max = f.prober.max_in_flight.load(Ordering::Acquire);
    assert!(
        (1..=MAX_CONCURRENT_PROBES).contains(&max),
        "{max} probes in flight"
    );
}

#[tokio::test]
async fn moves_of_many_machines_are_paced_apart() {
    let f = fixture();
    f.clock.set_jitter_permille(500);
    let log = Arc::new(Mutex::new(Vec::new()));
    let handle = Handle::current();
    let mut watches = Vec::new();
    for i in 0..20 {
        let n = node(200 + i);
        f.prober.answer(&n, &[true]);
        watches.push(
            f.scheduler
                .watch(
                    &handle,
                    &n,
                    PRIMARY,
                    FALLBACK,
                    recorder(&f.clock, &log, &n, true),
                )
                .expect("watch"),
        );
    }
    armed(&f).await;
    while f.scheduler.driver_running() {
        step(&f).await;
    }
    let moves = log.lock().unwrap().clone();
    assert_eq!(moves.len(), 20, "every machine moved once");
    for pair in moves.windows(2) {
        assert!(
            pair[1].1 - pair[0].1 >= MOVE_SPACING,
            "two moves {:?} apart",
            pair[1].1 - pair[0].1
        );
    }
    assert_eq!(f.prober.count(), 40, "two probes per machine");
}

#[tokio::test]
async fn sockets_of_one_node_share_its_schedule_and_move_together() {
    let f = fixture();
    let n = node(5);
    f.prober.answer(&n, &[true]);
    let log = Arc::new(Mutex::new(Vec::new()));
    let handle = Handle::current();
    let _a = f
        .scheduler
        .watch(
            &handle,
            &n,
            PRIMARY,
            FALLBACK,
            recorder(&f.clock, &log, "a", true),
        )
        .expect("watch a");
    let _b = f
        .scheduler
        .watch(
            &handle,
            &n,
            PRIMARY,
            "https://other.example",
            recorder(&f.clock, &log, "b", true),
        )
        .expect("watch b");
    assert_eq!(f.scheduler.watched_nodes(), 1);
    armed(&f).await;
    step(&f).await;
    step(&f).await;
    assert_eq!(
        f.prober.count_for(&n),
        2,
        "one probe per round for the node"
    );
    let mut moved: Vec<String> = log.lock().unwrap().iter().map(|(s, _)| s.clone()).collect();
    moved.sort();
    assert_eq!(moved, vec!["a".to_owned(), "b".to_owned()]);
}

#[tokio::test]
async fn a_socket_that_ends_during_a_probe_is_never_moved() {
    let f = fixture();
    let n = node(6);
    f.prober.answer(&n, &[true]);
    let hold = Arc::new(Notify::new());
    let log = Arc::new(Mutex::new(Vec::new()));
    let handle = Handle::current();
    let watch = f
        .scheduler
        .watch(
            &handle,
            &n,
            PRIMARY,
            FALLBACK,
            recorder(&f.clock, &log, &n, true),
        )
        .expect("watch");
    armed(&f).await;
    step(&f).await;
    // Second probe: held while the socket ends.
    *f.prober.hold.lock().unwrap() = Some(Arc::clone(&hold));
    assert!(f.clock.advance_to_next());
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.prober.count() < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("second probe started");
    drop(watch);
    hold.notify_waiters();
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.scheduler.driver_running() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the driver stops with its last socket");
    assert!(
        log.lock().unwrap().is_empty(),
        "a socket that ended was moved"
    );
    assert_eq!(f.clock.armed(), 0);
}

#[tokio::test]
async fn pausing_stops_every_timer_and_resuming_starts_again_without_old_answers() {
    let f = fixture();
    let n = node(7);
    f.prober.answer(&n, &[true]);
    let log = Arc::new(Mutex::new(Vec::new()));
    let handle = Handle::current();
    let _watch = f
        .scheduler
        .watch(
            &handle,
            &n,
            PRIMARY,
            FALLBACK,
            recorder(&f.clock, &log, &n, true),
        )
        .expect("watch");
    armed(&f).await;
    step(&f).await; // one good answer
    f.scheduler.set_paused(true);
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.scheduler.driver_running() || f.clock.armed() > 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("paused: no driver, no timer");
    f.clock.advance(Duration::from_secs(3600));
    assert_eq!(f.prober.count(), 1);
    f.scheduler.set_paused(false);
    // The probe that fell due meanwhile runs once; the good answer from before the pause does not count.
    // It runs at once on resume (it is overdue), together with any other overdue probe.
    let before = f.clock.armed_total();
    settle(&f, before).await;
    assert_eq!(f.prober.count(), 2);
    assert!(
        log.lock().unwrap().is_empty(),
        "moved on one good answer after a pause"
    );
    step(&f).await;
    assert_eq!(f.prober.count(), 3);
    assert_eq!(log.lock().unwrap().len(), 1);
}

#[test]
fn a_watch_needs_no_runtime_to_be_dropped() {
    let flag = Arc::new(AtomicBool::new(false));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let f = fixture();
    let n = node(8);
    let flag2 = Arc::clone(&flag);
    let watch = rt.block_on(async {
        f.scheduler.watch(
            &Handle::current(),
            &n,
            PRIMARY,
            FALLBACK,
            Box::new(move || {
                flag2.store(true, Ordering::Release);
                true
            }),
        )
    });
    drop(rt);
    drop(watch);
    assert_eq!(f.scheduler.watched_nodes(), 0);
    assert!(!flag.load(Ordering::Acquire));
}

#[tokio::test]
async fn a_move_decided_before_a_pause_needs_two_fresh_answers_after_it() {
    let f = fixture();
    let log = Arc::new(Mutex::new(Vec::new()));
    let handle = Handle::current();
    let (a, b) = (node(10), node(11));
    f.prober.answer(&a, &[true]);
    f.prober.answer(&b, &[true]);
    let _wa = f
        .scheduler
        .watch(
            &handle,
            &a,
            PRIMARY,
            FALLBACK,
            recorder(&f.clock, &log, &a, true),
        )
        .expect("watch a");
    let _wb = f
        .scheduler
        .watch(
            &handle,
            &b,
            PRIMARY,
            FALLBACK,
            recorder(&f.clock, &log, &b, true),
        )
        .expect("watch b");
    armed(&f).await;
    step(&f).await;
    step(&f).await;
    // One node moved; the other waits out the move spacing, ready.
    assert_eq!(log.lock().unwrap().len(), 1);
    let waiting = if log.lock().unwrap()[0].0 == a {
        b.clone()
    } else {
        a.clone()
    };
    let probes_before = f.prober.count_for(&waiting);
    f.scheduler.set_paused(true);
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.scheduler.driver_running() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("paused");
    f.clock.advance(Duration::from_secs(600));
    f.scheduler.set_paused(false);
    let before = f.clock.armed_total();
    settle(&f, before).await;
    assert_eq!(
        f.prober.count_for(&waiting),
        probes_before + 1,
        "a fresh probe after the pause"
    );
    assert_eq!(
        log.lock().unwrap().len(),
        1,
        "moved on an answer from before the pause"
    );
    step(&f).await;
    assert_eq!(f.prober.count_for(&waiting), probes_before + 2);
    assert_eq!(log.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_node_keeps_one_schedule_whatever_primary_its_later_sockets_name() {
    let f = fixture();
    let n = node(12);
    f.prober.answer(&n, &[false]);
    let log = Arc::new(Mutex::new(Vec::new()));
    let handle = Handle::current();
    let _a = f
        .scheduler
        .watch(
            &handle,
            &n,
            PRIMARY,
            FALLBACK,
            recorder(&f.clock, &log, "a", true),
        )
        .expect("watch a");
    // A later socket whose dial named another primary joins the schedule (the prober refuses any relay but
    // PRIMARY); one already on the schedule's primary needs no watch.
    let _b = f
        .scheduler
        .watch(
            &handle,
            &n,
            "https://second.example",
            FALLBACK,
            recorder(&f.clock, &log, "b", true),
        )
        .expect("watch b");
    assert!(
        f.scheduler
            .watch(
                &handle,
                &n,
                "https://second.example",
                PRIMARY,
                recorder(&f.clock, &log, "c", true)
            )
            .is_none()
    );
    assert_eq!(f.scheduler.watched_nodes(), 1);
    armed(&f).await;
    step(&f).await;
    assert_eq!(f.prober.count_for(&n), 1);
}
