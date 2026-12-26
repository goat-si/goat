//! Fail-first unit tests for Pi engine isolated pre-compaction readiness & failure latch.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{Barrier, Notify};

use super::pre_compaction::{
    ContextUsageSnapshot, DEFAULT_PRE_COMPACTION_THRESHOLD_PCT, PreCompactionClock,
    PreCompactionCoordinator, PreCompactionOutcome, PreCompactionPolicy, PreCompactionReport,
    PreCompactionRequest, PreCompactionRunError, PreCompactionRunner, SkipReason, TurnBudget,
    classify_rpc_compact_error,
};

struct ManualClock {
    fire_tx: tokio::sync::watch::Sender<bool>,
    armed_tx: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    armed_rx: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    recorded_durations: Mutex<Vec<Duration>>,
}

impl ManualClock {
    fn new() -> Arc<Self> {
        let (fire_tx, _) = tokio::sync::watch::channel(false);
        let (armed_tx, armed_rx) = tokio::sync::oneshot::channel();
        Arc::new(Self {
            fire_tx,
            armed_tx: Mutex::new(Some(armed_tx)),
            armed_rx: Mutex::new(Some(armed_rx)),
            recorded_durations: Mutex::new(Vec::new()),
        })
    }

    async fn wait_armed(&self) {
        let rx = self
            .armed_rx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(rx) = rx {
            let _ = rx.await;
        }
    }

    fn trigger_timeout(&self) {
        let _ = self.fire_tx.send(true);
    }

    fn recorded(&self) -> Vec<Duration> {
        self.recorded_durations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

#[async_trait]
impl PreCompactionClock for ManualClock {
    async fn wait_timeout(&self, duration: Duration) {
        self.recorded_durations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(duration);
        if let Some(tx) = self
            .armed_tx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            let _ = tx.send(());
        }
        let mut rx = self.fire_tx.subscribe();
        let _ = rx.wait_for(|fired| *fired).await;
    }
}

struct StubRunner {
    calls: AtomicUsize,
    outcome: Mutex<Result<PreCompactionReport, PreCompactionRunError>>,
}

impl StubRunner {
    fn ok(tokens_before: Option<u64>, tokens_after: Option<u64>) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            outcome: Mutex::new(Ok(PreCompactionReport {
                tokens_before,
                tokens_after,
            })),
        }
    }

    fn err(error: PreCompactionRunError) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            outcome: Mutex::new(Err(error)),
        }
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl PreCompactionRunner for StubRunner {
    async fn run_compact(
        &self,
        _request: &PreCompactionRequest,
    ) -> Result<PreCompactionReport, PreCompactionRunError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.outcome.lock().unwrap_or_else(|p| p.into_inner())
    }
}

struct BlockingRunner {
    calls: AtomicUsize,
    entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: Notify,
    dropped: AtomicBool,
}

impl BlockingRunner {
    fn new() -> (Arc<Self>, tokio::sync::oneshot::Receiver<()>) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        (
            Arc::new(Self {
                calls: AtomicUsize::new(0),
                entered: Mutex::new(Some(tx)),
                release: Notify::new(),
                dropped: AtomicBool::new(false),
            }),
            rx,
        )
    }
}

struct DropFlag<'a>(&'a AtomicBool);
impl Drop for DropFlag<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[async_trait]
impl PreCompactionRunner for BlockingRunner {
    async fn run_compact(
        &self,
        _request: &PreCompactionRequest,
    ) -> Result<PreCompactionReport, PreCompactionRunError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let _drop_guard = DropFlag(&self.dropped);
        if let Some(tx) = self
            .entered
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            let _ = tx.send(());
        }
        self.release.notified().await;
        Ok(PreCompactionReport {
            tokens_before: Some(900),
            tokens_after: Some(150),
        })
    }
}

fn s(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| (*v).to_owned()).collect()
}

fn env_map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[tokio::test]
async fn triggers_at_or_above_85_percent_and_skips_below_or_zero_window() {
    let clock = ManualClock::new();
    let coordinator = PreCompactionCoordinator::with_clock(clock);
    let policy = PreCompactionPolicy::default();
    assert_eq!(policy.threshold_pct, DEFAULT_PRE_COMPACTION_THRESHOLD_PCT);

    // Zero context window skips safely without division/panic.
    let runner = StubRunner::ok(Some(100), Some(10));
    assert_eq!(
        coordinator
            .maybe_pre_compact(
                &policy,
                "pi-1",
                "sess-1",
                ContextUsageSnapshot {
                    used_tokens: 900,
                    context_window: 0,
                },
                &runner,
            )
            .await,
        PreCompactionOutcome::Skipped(SkipReason::BelowThreshold)
    );
    assert_eq!(runner.call_count(), 0);

    // 849 / 1000 = 84.9% -> skips.
    assert_eq!(
        coordinator
            .maybe_pre_compact(
                &policy,
                "pi-1",
                "sess-1",
                ContextUsageSnapshot {
                    used_tokens: 849,
                    context_window: 1_000,
                },
                &runner,
            )
            .await,
        PreCompactionOutcome::Skipped(SkipReason::BelowThreshold)
    );
    assert_eq!(runner.call_count(), 0);

    // 850 / 1000 = 85.0% -> triggers.
    assert_eq!(
        coordinator
            .maybe_pre_compact(
                &policy,
                "pi-1",
                "sess-1",
                ContextUsageSnapshot {
                    used_tokens: 850,
                    context_window: 1_000,
                },
                &runner,
            )
            .await,
        PreCompactionOutcome::Compacted(PreCompactionReport {
            tokens_before: Some(100),
            tokens_after: Some(10),
        })
    );
    assert_eq!(runner.call_count(), 1);

    // u64::MAX does not overflow integer ratio math.
    assert_eq!(
        coordinator
            .maybe_pre_compact(
                &policy,
                "pi-1",
                "sess-1",
                ContextUsageSnapshot {
                    used_tokens: u64::MAX,
                    context_window: u64::MAX,
                },
                &runner,
            )
            .await,
        PreCompactionOutcome::Compacted(PreCompactionReport {
            tokens_before: Some(100),
            tokens_after: Some(10),
        })
    );
    assert_eq!(runner.call_count(), 2);

    // threshold_pct == 0 clamps to 1 and does not fire at 0/1000.
    let zero_threshold = PreCompactionPolicy::new(true, 0, Duration::from_secs(5));
    assert_eq!(zero_threshold.threshold_pct, 1);
    assert_eq!(
        coordinator
            .maybe_pre_compact(
                &zero_threshold,
                "pi-1",
                "sess-1",
                ContextUsageSnapshot {
                    used_tokens: 0,
                    context_window: 1_000,
                },
                &runner,
            )
            .await,
        PreCompactionOutcome::Skipped(SkipReason::BelowThreshold)
    );
    assert_eq!(runner.call_count(), 2);
}

#[tokio::test]
async fn respects_all_user_opt_out_sources_and_ignores_explicit_falsy_values() {
    let clock = ManualClock::new();
    let coordinator = PreCompactionCoordinator::with_clock(clock);
    let runner = StubRunner::ok(Some(900), Some(100));
    let high_usage = ContextUsageSnapshot {
        used_tokens: 900,
        context_window: 1_000,
    };

    // Explicit policy disabled.
    let disabled = PreCompactionPolicy {
        enabled: false,
        ..PreCompactionPolicy::default()
    };
    assert_eq!(
        coordinator
            .maybe_pre_compact(&disabled, "pi-1", "sess-1", high_usage, &runner)
            .await,
        PreCompactionOutcome::Skipped(SkipReason::Disabled)
    );
    assert_eq!(runner.call_count(), 0);

    // Launch env opt-outs (including GOAT_PI_DISABLE_PRE_COMPACTION before child strip).
    for (k, v) in [
        ("GOAT_PI_DISABLE_PRE_COMPACTION", "1"),
        ("GOAT_PI_DISABLE_PRE_COMPACTION", "true"),
        ("GOAT_PI_DISABLE_PRE_COMPACTION", "YES"),
        ("GOAT_PI_DISABLE_PRE_COMPACTION", "on"),
        ("PI_DISABLE_AUTO_COMPACT", "true"),
    ] {
        let p = PreCompactionPolicy::from_launch_with_host_env(&[], &env_map(&[(k, v)]), |_| None);
        assert!(!p.enabled, "expected disabled for launch env {k}={v}");
    }

    // Host process env opt-outs.
    let p_host = PreCompactionPolicy::from_launch_with_host_env(&[], &BTreeMap::new(), |k| {
        (k == "GOAT_PI_DISABLE_PRE_COMPACTION").then(|| OsString::from("1"))
    });
    assert!(!p_host.enabled);

    // Launch arg opt-outs.
    for argv in [
        s(&["--no-auto-compact"]),
        s(&["--disable-auto-compact"]),
        s(&["--no-auto-compact=true"]),
        s(&["--disable-auto-compact=1"]),
    ] {
        let p = PreCompactionPolicy::from_launch_with_host_env(&argv, &BTreeMap::new(), |_| None);
        assert!(!p.enabled, "expected disabled for args {argv:?}");
    }

    // Explicit falsy values stay enabled.
    for argv in [
        s(&["--no-auto-compact=false"]),
        s(&["--no-auto-compact=0"]),
        s(&["--disable-auto-compact=false"]),
        s(&["--disable-auto-compact=0"]),
    ] {
        let p = PreCompactionPolicy::from_launch_with_host_env(&argv, &BTreeMap::new(), |_| None);
        assert!(p.enabled, "expected enabled for falsy args {argv:?}");
    }
    for (k, v) in [
        ("GOAT_PI_DISABLE_PRE_COMPACTION", "0"),
        ("GOAT_PI_DISABLE_PRE_COMPACTION", "false"),
        ("PI_DISABLE_AUTO_COMPACT", "off"),
    ] {
        let p = PreCompactionPolicy::from_launch_with_host_env(&[], &env_map(&[(k, v)]), |_| None);
        assert!(p.enabled, "expected enabled for falsy env {k}={v}");
    }
}

#[tokio::test]
async fn deduplicates_concurrent_pre_compaction_per_session_and_releases_on_drop() {
    let clock = ManualClock::new();
    let coordinator = Arc::new(PreCompactionCoordinator::with_clock(clock));
    let policy = PreCompactionPolicy::default();
    let high = ContextUsageSnapshot {
        used_tokens: 900,
        context_window: 1_000,
    };

    let (blocking, entered_rx) = BlockingRunner::new();
    let coord1 = Arc::clone(&coordinator);
    let runner1 = Arc::clone(&blocking);
    let first = tokio::spawn(async move {
        coord1
            .maybe_pre_compact(&policy, "pi-1", "sess-a", high, runner1.as_ref())
            .await
    });

    entered_rx.await.expect("first runner entered");

    // Concurrent call on same session skips immediately.
    let second_runner = StubRunner::ok(Some(900), Some(100));
    assert_eq!(
        coordinator
            .maybe_pre_compact(&policy, "pi-1", "sess-a", high, &second_runner)
            .await,
        PreCompactionOutcome::Skipped(SkipReason::AlreadyInFlight)
    );
    assert_eq!(second_runner.call_count(), 0);

    // Concurrent call on a different session is allowed independently.
    assert!(matches!(
        coordinator
            .maybe_pre_compact(&policy, "pi-1", "sess-b", high, &second_runner)
            .await,
        PreCompactionOutcome::Compacted(_)
    ));
    assert_eq!(second_runner.call_count(), 1);

    // Release first task and verify slot is freed afterwards.
    blocking.release.notify_waiters();
    assert!(matches!(
        first.await.expect("join"),
        PreCompactionOutcome::Compacted(_)
    ));
    assert!(matches!(
        coordinator
            .maybe_pre_compact(&policy, "pi-1", "sess-a", high, &second_runner)
            .await,
        PreCompactionOutcome::Compacted(_)
    ));
    assert_eq!(second_runner.call_count(), 2);

    // Cancellation/drop of an in-flight future releases the RAII slot.
    let (blocking2, entered_rx2) = BlockingRunner::new();
    let barrier = Arc::new(Barrier::new(2));
    let coord_cancel = Arc::clone(&coordinator);
    let b_runner = Arc::clone(&blocking2);
    let b_sync = Arc::clone(&barrier);
    let handle = tokio::spawn(async move {
        b_sync.wait().await;
        coord_cancel
            .maybe_pre_compact(&policy, "pi-1", "sess-drop", high, b_runner.as_ref())
            .await
    });
    barrier.wait().await;
    entered_rx2.await.expect("second runner entered");
    handle.abort();
    let _ = handle.await;

    assert!(matches!(
        coordinator
            .maybe_pre_compact(&policy, "pi-1", "sess-drop", high, &second_runner)
            .await,
        PreCompactionOutcome::Compacted(_)
    ));
}

#[tokio::test]
async fn aborts_on_bounded_timeout_without_latching_unsupported_and_releases_slot() {
    let clock = ManualClock::new();
    let clock_dyn: Arc<dyn PreCompactionClock> = clock.clone();
    let coordinator = Arc::new(PreCompactionCoordinator::with_clock(clock_dyn));
    let policy = PreCompactionPolicy::new(true, 85, Duration::from_secs(7));
    let high = ContextUsageSnapshot {
        used_tokens: 950,
        context_window: 1_000,
    };

    let (blocking, entered_rx) = BlockingRunner::new();
    let coord1 = Arc::clone(&coordinator);
    let runner1 = Arc::clone(&blocking);
    let task = tokio::spawn(async move {
        coord1
            .maybe_pre_compact(&policy, "pi-1", "sess-timeout", high, runner1.as_ref())
            .await
    });

    entered_rx.await.expect("timeout runner entered");
    clock.wait_armed().await;
    clock.trigger_timeout();

    assert_eq!(task.await.expect("join"), PreCompactionOutcome::TimedOut);
    assert!(blocking.dropped.load(Ordering::SeqCst));
    assert_eq!(clock.recorded(), vec![Duration::from_secs(7)]);
    assert!(!coordinator.is_unsupported_latched("pi-1"));

    // Slot was released and instance was NOT latched, so next turn can succeed.
    let ok_runner = StubRunner::ok(Some(950), Some(120));
    assert!(matches!(
        coordinator
            .maybe_pre_compact(&policy, "pi-1", "sess-timeout", high, &ok_runner)
            .await,
        PreCompactionOutcome::Compacted(_)
    ));
    assert_eq!(ok_runner.call_count(), 1);
}

#[tokio::test]
async fn latches_unsupported_per_instance_while_transient_and_refused_errors_do_not_latch() {
    let clock = ManualClock::new();
    let coordinator = PreCompactionCoordinator::with_clock(clock);
    let policy = PreCompactionPolicy::default();
    let high = ContextUsageSnapshot {
        used_tokens: 900,
        context_window: 1_000,
    };

    // Transient Rejected / Transport / SendRefused do NOT latch.
    for (err, expected) in [
        (
            PreCompactionRunError::Rejected,
            PreCompactionOutcome::Failed("rejected"),
        ),
        (
            PreCompactionRunError::Transport,
            PreCompactionOutcome::Failed("transport"),
        ),
        (
            PreCompactionRunError::SendRefused,
            PreCompactionOutcome::SendRefused,
        ),
    ] {
        let runner = StubRunner::err(err);
        assert_eq!(
            coordinator
                .maybe_pre_compact(&policy, "pi-a", "sess-1", high, &runner)
                .await,
            expected
        );
        assert!(!coordinator.is_unsupported_latched("pi-a"));
    }

    // Unsupported trips the latch for "pi-a" only.
    let unsupported_runner = StubRunner::err(PreCompactionRunError::Unsupported);
    assert_eq!(
        coordinator
            .maybe_pre_compact(&policy, "pi-a", "sess-1", high, &unsupported_runner)
            .await,
        PreCompactionOutcome::UnsupportedLatched
    );
    assert!(coordinator.is_unsupported_latched("pi-a"));
    assert!(!coordinator.is_unsupported_latched("pi-b"));
    assert_eq!(unsupported_runner.call_count(), 1);

    // Subsequent turns on "pi-a" (even on a new session) degrade silently without invoking runner.
    let ok_runner = StubRunner::ok(Some(900), Some(100));
    assert_eq!(
        coordinator
            .maybe_pre_compact(&policy, "pi-a", "sess-2", high, &ok_runner)
            .await,
        PreCompactionOutcome::Skipped(SkipReason::UnsupportedLatched)
    );
    assert_eq!(ok_runner.call_count(), 0);

    // Independent instance "pi-b" is unaffected and still compacts.
    assert!(matches!(
        coordinator
            .maybe_pre_compact(&policy, "pi-b", "sess-3", high, &ok_runner)
            .await,
        PreCompactionOutcome::Compacted(_)
    ));
    assert_eq!(ok_runner.call_count(), 1);
}

#[test]
fn rpc_error_classifier_distinguishes_unsupported_without_retaining_raw_secrets() {
    let secret = "sk-secret-token-never-echo-99999";
    let err = classify_rpc_compact_error(&format!("Unknown command: compact ({secret})"));
    assert_eq!(err, PreCompactionRunError::Unsupported);
    assert!(!format!("{err:?}").contains(secret));

    let err2 = classify_rpc_compact_error(&format!("Method not found for {secret}"));
    assert_eq!(err2, PreCompactionRunError::Unsupported);

    let err3 = classify_rpc_compact_error(&format!("Already compacting session {secret}"));
    assert_eq!(err3, PreCompactionRunError::Rejected);
    assert!(!format!("{err3:?}").contains(secret));
}

fn budget(used: u64, window: u64, max_output: Option<u64>, pending: u64) -> TurnBudget {
    TurnBudget {
        usage: ContextUsageSnapshot {
            used_tokens: used,
            context_window: window,
        },
        max_output_tokens: max_output,
        pending_tokens: pending,
    }
}

#[test]
fn the_answer_and_a_buffer_keep_their_room() {
    let policy = PreCompactionPolicy::default();
    // 128,000 less an eighth for the answer and a twentieth as a buffer.
    assert!(!policy.should_trigger(budget(105_600, 128_000, Some(64_000), 0)));
    assert!(policy.should_trigger(budget(105_601, 128_000, Some(64_000), 0)));
    // A model that writes little leaves the percentage in charge.
    assert!(!policy.should_trigger(budget(108_799, 128_000, Some(4_096), 0)));
    assert!(policy.should_trigger(budget(108_800, 128_000, Some(4_096), 0)));
    // The reserves are capped, so a large window keeps its 85%.
    assert!(!policy.should_trigger(budget(849_999, 1_000_000, Some(128_000), 0)));
    assert!(policy.should_trigger(budget(850_000, 1_000_000, Some(128_000), 0)));
    // A small window keeps the plain percentage.
    assert!(!policy.should_trigger(budget(849, 1_000, Some(64_000), 0)));
    assert!(policy.should_trigger(budget(u64::MAX, u64::MAX, Some(u64::MAX), u64::MAX)));
}

#[test]
fn pending_input_counts_by_its_real_size_and_only_with_a_history() {
    let policy = PreCompactionPolicy::default();
    let image = goat2_engine_api::image_tokens::vision_tokens(1280, 720);
    assert!(!policy.should_trigger(budget(100_000, 128_000, None, image)));
    // The base64 text of the same two megabyte image would have compacted a third-full context.
    let from_base64_text = 2 * 1024 * 1024 / 3;
    assert!(policy.should_trigger(budget(40_000, 128_000, None, from_base64_text)));
    assert!(!policy.should_trigger(budget(40_000, 128_000, None, image)));
    assert!(policy.should_trigger(budget(100_000, 128_000, None, 20_000)));
    // Compacting a nearly empty history frees nothing for a large paste.
    assert!(!policy.should_trigger(budget(5_000, 128_000, None, 110_000)));
}

async fn compact_with(
    coordinator: &PreCompactionCoordinator,
    runner: &StubRunner,
    budget: TurnBudget,
) -> PreCompactionOutcome {
    let policy = PreCompactionPolicy::default();
    coordinator
        .maybe_pre_compact(&policy, "pi-1", "sess-1", budget, runner)
        .await
}

const JUST_COMPACTED: PreCompactionOutcome =
    PreCompactionOutcome::Skipped(SkipReason::JustCompacted);

#[tokio::test]
async fn a_compaction_that_freed_too_little_is_not_repeated_every_turn() {
    let coordinator = PreCompactionCoordinator::with_clock(ManualClock::new());
    let runner = StubRunner::ok(Some(880_000), Some(860_000));
    let at = |used, pending| budget(used, 1_000_000, None, pending);
    compact_with(&coordinator, &runner, at(880_000, 0)).await;
    assert_eq!(runner.call_count(), 1);
    assert_eq!(
        compact_with(&coordinator, &runner, at(870_000, 0)).await,
        JUST_COMPACTED
    );
    assert_eq!(
        compact_with(&coordinator, &runner, at(909_999, 0)).await,
        JUST_COMPACTED
    );
    assert_eq!(runner.call_count(), 1);
    // Pending input is growth too.
    compact_with(&coordinator, &runner, at(905_000, 5_000)).await;
    assert_eq!(runner.call_count(), 2);
}

#[tokio::test]
async fn the_wait_never_holds_back_a_needed_compaction() {
    let coordinator = PreCompactionCoordinator::with_clock(ManualClock::new());
    // A smaller window after a model change.
    let runner = StubRunner::ok(Some(180_000), Some(90_000));
    compact_with(&coordinator, &runner, budget(180_000, 200_000, None, 0)).await;
    compact_with(&coordinator, &runner, budget(90_000, 100_000, None, 0)).await;
    assert_eq!(runner.call_count(), 2);

    // No room left for the answer.
    let coordinator = PreCompactionCoordinator::with_clock(ManualClock::new());
    let runner = StubRunner::ok(Some(115_000), Some(110_000));
    compact_with(&coordinator, &runner, budget(115_000, 128_000, None, 0)).await;
    compact_with(&coordinator, &runner, budget(112_000, 128_000, None, 1_000)).await;
    assert_eq!(runner.call_count(), 2);

    // A small window, where the threshold keeps no reserve.
    let coordinator = PreCompactionCoordinator::with_clock(ManualClock::new());
    let runner = StubRunner::ok(Some(15_000), Some(13_800));
    compact_with(&coordinator, &runner, budget(15_000, 16_000, None, 0)).await;
    compact_with(&coordinator, &runner, budget(13_900, 16_000, None, 0)).await;
    assert_eq!(runner.call_count(), 1);
    compact_with(&coordinator, &runner, budget(14_100, 16_000, None, 0)).await;
    assert_eq!(runner.call_count(), 2);

    // Compacted some other way in between: the old result says nothing any more.
    let coordinator = PreCompactionCoordinator::with_clock(ManualClock::new());
    let runner = StubRunner::ok(Some(880_000), Some(860_000));
    compact_with(&coordinator, &runner, budget(880_000, 1_000_000, None, 0)).await;
    compact_with(&coordinator, &runner, budget(100_000, 1_000_000, None, 0)).await;
    compact_with(&coordinator, &runner, budget(870_000, 1_000_000, None, 0)).await;
    assert_eq!(runner.call_count(), 2);
}

#[test]
fn an_engine_auto_compact_opt_out_disables_pre_compaction() {
    for name in ["OMO_DISABLE_AUTO_COMPACT", "SENPI_DISABLE_AUTO_COMPACT"] {
        let enabled = |value: &str| {
            let env = BTreeMap::from([(name.to_owned(), value.to_owned())]);
            PreCompactionPolicy::from_launch_with_host_env(&[], &env, |_| None).enabled
        };
        assert!(!enabled("1"), "{name}");
        assert!(enabled("0"), "{name}");
        let host = |key: &str| (key == name).then(|| "true".into());
        assert!(
            !PreCompactionPolicy::from_launch_with_host_env(&[], &BTreeMap::new(), host).enabled,
            "{name}"
        );
    }
}
