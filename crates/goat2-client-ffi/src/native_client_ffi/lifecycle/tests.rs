use super::*;
use crate::native_client_ffi::pen_bridge::pump_supervisor_commands_internal;
use crate::native_client_ffi::types::default_native_client_config;
use crate::supervisor_ffi::tests_link_recovery::host;
use crate::supervisor_ffi::{
    FfiSupervisorChangeSignal, FfiSupervisorCommand, FfiSupervisorEvictionReason,
    FfiSupervisorFreezeReason, FfiSupervisorListenerError, SupervisorChangeListener,
};
use goat2_client_core::supervisor::ConnectionSupervisor;
use std::cell::RefCell;
use std::sync::atomic::AtomicBool;

type Pause = (u8, Box<dyn FnOnce()>);
thread_local!(static PAUSE: RefCell<Option<Pause>> = const { RefCell::new(None) });

/// Production calls this right before each publication of a lifecycle step, with no lock held.
pub(super) fn before_publish() {
    let due = PAUSE.with_borrow_mut(|pause| match pause {
        Some((0, _)) => pause.take(),
        Some((steps, _)) => {
            *steps -= 1;
            None
        }
        None => None,
    });
    if let Some((_, run)) = due {
        run();
    }
}

fn client() -> (tempfile::TempDir, Arc<MegazordInner>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("lifecycle.sqlite");
    let config = default_native_client_config(path.to_string_lossy().into_owned());
    (dir, MegazordInner::new(config).expect("inner"))
}

fn runtime_in_front(inner: &MegazordInner) -> bool {
    let guard = inner.lock_runtime().expect("runtime");
    guard.runtime.is_foreground()
}

/// Resumes or quiesces.
fn go(inner: &MegazordInner, front: bool, now_ms: u64) {
    if front {
        inner.resume_writes_internal(now_ms).expect("resume");
    } else {
        inner
            .quiesce_and_close_internal(0, now_ms)
            .expect("quiesce");
    }
}

/// What does not belong to an app that is in front, or is not.
fn wrong_for(inner: &MegazordInner, front: bool) -> Vec<&'static str> {
    let phase = inner.supervisor.lifecycle_phase().expect("phase");
    let focus = inner.workspace.focus_state().expect("focus");
    [
        ("phase", phase == FfiSupervisorLifecyclePhase::Active),
        ("workspace", focus.is_foreground),
        ("runtime", runtime_in_front(inner)),
        ("failback", !inner.pen.is_failback_paused()),
        ("cache", inner.cache_writes_enabled.load(Ordering::SeqCst)),
    ]
    .into_iter()
    .filter_map(|(what, is_front)| (is_front != front).then_some(what))
    .collect()
}

fn freezes(commands: &[FfiSupervisorCommand]) -> Vec<FfiSupervisorFreezeReason> {
    let reason = |c: &FfiSupervisorCommand| match c {
        FfiSupervisorCommand::FreezeSubscriptions { reason } => Some(*reason),
        _ => None,
    };
    commands.iter().filter_map(reason).collect()
}

/// One link of the process, to a relay that answers every ping.
async fn link() -> impl Sized {
    use futures_util::{SinkExt, StreamExt};
    use goat2_mobile_transport::svc::tunnel_v2::{TunnelConfig, Tunnels};
    use goat2_mobile_transport::svc::{Cancel, SystemSvcClock};
    let relay = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("ws://{}", relay.local_addr().expect("address"));
    tokio::spawn(async move {
        let (tcp, _) = relay.accept().await.expect("accept");
        let mut ws = tokio_tungstenite::accept_async(tcp).await.expect("upgrade");
        while let Some(Ok(message)) = ws.next().await {
            if message.to_text().is_ok_and(|text| text == "ping") {
                let _ = ws.send("pong".into()).await;
            }
        }
    });
    let tunnels = Tunnels::new(TunnelConfig::default(), Arc::new(SystemSvcClock::new()));
    let socket = tunnels.socket(&url, "node", false, &Cancel::new()).await;
    (socket.expect("socket"), tunnels)
}

/// Runs itself in a process of its own: the signal of the links belongs to the process, and other tests change it.
#[test]
fn a_stale_transition_never_overwrites_a_newer_one() {
    const NAME: &str =
        "native_client_ffi::lifecycle::tests::a_stale_transition_never_overwrites_a_newer_one";
    if std::env::var_os("GOAT_LIFECYCLE_CHILD").is_none() {
        let mut child = std::process::Command::new(std::env::current_exe().expect("exe"));
        child
            .args(["--exact", NAME])
            .env_clear()
            .env("GOAT_LIFECYCLE_CHILD", "1");
        let out = child.output().expect("child");
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
        return;
    }
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _link = runtime.block_on(link());
    let mut wrong = Vec::new();
    for (newer, step) in [(true, 0), (true, 1), (false, 0), (false, 1)] {
        let (_dir, inner) = client();
        go(&inner, newer, 1_000);
        let other = Arc::clone(&inner);
        PAUSE.set(Some((step, Box::new(move || go(&other, newer, 2_100)))));
        go(&inner, !newer, 2_000);
        assert!(PAUSE.take().is_none(), "the stale call was paused");
        let mut found = wrong_for(&inner, newer);
        if (crate::pen_retire_stale_tunnels().links_probed > 0) != newer {
            found.push("probe admission");
        }
        wrong.extend(found.into_iter().map(|what| (newer, step, what)));
    }
    assert!(wrong.is_empty(), "(newer in front, step, wrong): {wrong:?}");
}

/// The epoch moves after the stale call compared it and before that call lets go of the lock it publishes under.
#[test]
fn a_transition_that_begins_during_a_publication_lands_last() {
    use FfiSupervisorLifecyclePhase::{Active, Background};
    for (newer, stale) in [(true, Background), (false, Active)] {
        for workspace in [true, false] {
            let (_dir, inner) = client();
            go(&inner, !newer, 1_000);
            let epoch = inner.lifecycle_epoch.load(Ordering::SeqCst);
            let mut racing = None;
            let is_current = || {
                let current = inner.is_epoch_current(epoch);
                let other = Arc::clone(&inner);
                racing = Some(std::thread::spawn(move || go(&other, newer, 2_100)));
                let give_up = Instant::now() + Duration::from_secs(10);
                while inner.is_epoch_current(epoch) && Instant::now() < give_up {
                    std::thread::yield_now();
                }
                assert!(!inner.is_epoch_current(epoch), "nothing raced");
                current
            };
            if workspace {
                let published = inner.workspace.set_foreground_if(!newer, is_current);
                published.expect("workspace");
            } else {
                let apply = |sup: &mut ConnectionSupervisor| {
                    sup.set_lifecycle_phase(stale.into(), 2_000);
                };
                let published = inner.supervisor.publish_lifecycle(stale, is_current, apply);
                published.expect("supervisor");
            }
            racing.expect("raced").join().expect("newer transition");
            assert_eq!(wrong_for(&inner, newer), Vec::<&str>::new());
        }
    }
}

#[test]
fn r_p1_10_reentrant_resume_during_quiesce_purges_stale_background_commands_and_keeps_foreground() {
    struct ResumeOnSupervisorChange {
        inner: Arc<MegazordInner>,
        fired: AtomicBool,
    }
    impl SupervisorChangeListener for ResumeOnSupervisorChange {
        fn on_changes_available(
            &self,
            _signal: FfiSupervisorChangeSignal,
        ) -> Result<(), FfiSupervisorListenerError> {
            if !self.fired.swap(true, Ordering::SeqCst) {
                let _ = self.inner.resume_writes_internal(2_500);
            }
            Ok(())
        }
    }

    let (_dir, inner) = client();

    let added = inner.supervisor.upsert_host(host("env-life"));
    added.expect("upsert");
    let dialed = inner
        .supervisor
        .request_connect("env-life".into(), vec![], 1_000);
    dialed.expect("dial");
    let _ = inner.supervisor.take_commands().expect("clear dial");
    let _ = inner.supervisor.drain_events(0).expect("drain events");

    let listener = Arc::new(ResumeOnSupervisorChange {
        inner: Arc::clone(&inner),
        fired: AtomicBool::new(false),
    });
    let subscribed = inner.supervisor.subscribe(listener.clone());
    subscribed.expect("subscribe");

    let report = inner
        .quiesce_and_close_internal(20, 2_000)
        .expect("quiesce");
    assert!(listener.fired.load(Ordering::SeqCst));
    assert!(!report.safe_to_suspend);
    assert_eq!(wrong_for(&inner, true), Vec::<&str>::new());

    let pumped = pump_supervisor_commands_internal(&inner, 2_600).expect("pump");
    assert!(
        !pumped.iter().any(|c| matches!(
            c,
            FfiSupervisorCommand::CloseSocket {
                reason: FfiSupervisorEvictionReason::Background,
                ..
            }
        )),
        "pumped commands must contain ZERO stale Background CloseSocket: {pumped:?}"
    );
    assert_eq!(freezes(&pumped), [], "stale freeze: {pumped:?}");
}

#[test]
fn r_p1_10_concurrent_quiesce_and_resume_preserve_winning_epoch_failback_and_foreground() {
    let (_dir, inner) = client();

    // 1. Deterministic stale-epoch rejection under `apply_if_epoch_current`.
    let _ = inner.resume_writes_internal(100).expect("resume");
    let current_epoch = inner.lifecycle_epoch.load(Ordering::SeqCst);
    assert!(current_epoch >= 1);
    let applied = inner
        .apply_if_epoch_current(current_epoch - 1, false, || {
            inner.pen.set_failback_paused(true);
            inner.set_runtime_foreground(false)
        })
        .expect("stale apply");
    assert!(!applied, "stale epoch must never flip failback/foreground");
    assert_eq!(wrong_for(&inner, true), Vec::<&str>::new());

    // 2. Across 40 synchronized rounds, everything matches the epoch that won (`cache_writes_enabled`).
    for iter in 0..40u64 {
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|threads| {
            for (front, at) in [(false, 1_000), (true, 1_005)] {
                let (barrier, inner) = (&barrier, &inner);
                threads.spawn(move || {
                    barrier.wait();
                    go(inner, front, at + iter * 10);
                });
            }
        });
        let resumed_won = inner.cache_writes_enabled.load(Ordering::SeqCst);
        let wrong = wrong_for(&inner, resumed_won);
        assert!(
            wrong.is_empty(),
            "iter {iter}, resumed={resumed_won}: {wrong:?}"
        );
    }
}

#[test]
fn r_p1_10_resume_preserves_deferred_hidden_tab_freeze_while_purging_app_background_freeze() {
    let (_dir, inner) = client();

    // The quiesce moves the freeze of the hidden tab into `deferred_supervisor_commands`.
    inner.supervisor.set_tab_visible(false).expect("hide tab");
    let _ = inner
        .quiesce_and_close_internal(20, 1_000)
        .expect("quiesce");
    // Also inject a stale AppBackground freeze alongside HiddenTab to prove selective purge.
    let stale = FfiSupervisorCommand::FreezeSubscriptions {
        reason: FfiSupervisorFreezeReason::AppBackground,
    };
    let mut guard = inner.lock_runtime().expect("runtime");
    guard.push_deferred_supervisor_command(stale);
    drop(guard);

    let _ = inner.resume_writes_internal(2_000).expect("resume");
    let pumped = pump_supervisor_commands_internal(&inner, 2_100).expect("pump");
    assert_eq!(
        freezes(&pumped),
        [FfiSupervisorFreezeReason::HiddenTab],
        "only the freeze of the hidden tab survives: {pumped:?}"
    );
}

#[test]
fn r1_resume_during_pre_quiesce_shell_flush_wakes_immediately_without_epoch_inversion() {
    let (_dir, inner) = client();

    // Blocks `goat-shell-writer`, so that the quiesce waits in `wait_drained_until_while`.
    let (started, has_started) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    inner.shell_cache.shell_write_queue().enqueue(move || {
        started.send(()).expect("started");
        let _ = released.recv_timeout(Duration::from_secs(5));
    });
    has_started.recv().expect("wait started");

    let i_q = Arc::clone(&inner);
    let q_handle = std::thread::spawn(move || {
        let t0 = Instant::now();
        let rep = i_q.quiesce_and_close_internal(500, 1_000).expect("quiesce");
        (rep, t0.elapsed())
    });

    // discipline-allow: test-fixed-sleep overlap so resume_writes interrupts quiesce during wait_drained_until_while
    std::thread::sleep(Duration::from_millis(20));
    let _ = inner.resume_writes_internal(1_050).expect("resume");

    let (q_rep, elapsed) = q_handle.join().expect("join quiesce");
    release.send(()).expect("release");

    assert!(
        elapsed < Duration::from_millis(200),
        "resume_writes must wake quiesce's pre-flush wait immediately without stalling 250ms+: {elapsed:?}"
    );
    assert!(
        !q_rep.safe_to_suspend,
        "superseded quiesce must return safe_to_suspend=false: {q_rep:?}"
    );
    assert_eq!(wrong_for(&inner, true), Vec::<&str>::new());
}
