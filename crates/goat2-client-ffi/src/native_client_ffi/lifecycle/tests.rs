use super::*;
use crate::native_client_ffi::pen_bridge::pump_supervisor_commands_internal;
use crate::native_client_ffi::types::default_native_client_config;
use crate::supervisor_ffi::{
    FfiSupervisorChangeSignal, FfiSupervisorCommand, FfiSupervisorConnectionKind,
    FfiSupervisorDrainState, FfiSupervisorEvictionReason, FfiSupervisorHostInput,
    FfiSupervisorHostRole, FfiSupervisorListenerError, FfiSupervisorPeerReachability,
    FfiSupervisorRoutePreference, SupervisorChangeListener,
};
use std::sync::atomic::AtomicBool;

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

    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("lifecycle_r10.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        conv_path.to_string_lossy().into_owned(),
    ))
    .expect("inner");

    let _ = inner
        .supervisor
        .upsert_host(FfiSupervisorHostInput {
            environment_id: "env-life".into(),
            display_name: "Host".into(),
            role: FfiSupervisorHostRole::Linked,
            connection_kind: FfiSupervisorConnectionKind::Pen,
            is_hub: false,
            enabled: true,
            reachability: FfiSupervisorPeerReachability::Reachable,
            server_version: Some("0.2.0".into()),
            drain_state: FfiSupervisorDrainState::Active,
            route_preference: FfiSupervisorRoutePreference::Auto,
            direct_addresses: vec![],
            last_seen_ms: Some(1_000),
        })
        .expect("upsert");
    let _ = inner
        .supervisor
        .request_connect("env-life".into(), vec![], 1_000)
        .expect("dial");
    let _ = inner.supervisor.take_commands().expect("clear dial");
    let _ = inner.supervisor.drain_events(0).expect("drain events");

    let listener = Arc::new(ResumeOnSupervisorChange {
        inner: Arc::clone(&inner),
        fired: AtomicBool::new(false),
    });
    let _sub = inner
        .supervisor
        .subscribe(Arc::clone(&listener) as Arc<dyn SupervisorChangeListener>)
        .expect("subscribe");

    let report = inner
        .quiesce_and_close_internal(20, 2_000)
        .expect("quiesce");
    assert!(listener.fired.load(Ordering::SeqCst));
    assert!(!report.safe_to_suspend);
    assert!(
        !inner.pen.is_failback_paused(),
        "failback_paused must stay false after winning resume_writes"
    );
    assert!(
        inner
            .lock_runtime()
            .expect("runtime")
            .runtime
            .is_foreground(),
        "runtime foreground must stay true after winning resume_writes"
    );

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
    assert!(
        !pumped
            .iter()
            .any(|c| matches!(c, FfiSupervisorCommand::FreezeSubscriptions { .. })),
        "pumped commands must contain ZERO stale FreezeSubscriptions: {pumped:?}"
    );
}

#[test]
fn r_p1_10_concurrent_quiesce_and_resume_preserve_winning_epoch_failback_and_foreground() {
    use std::sync::Barrier;

    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("lifecycle_race_barrier.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        conv_path.to_string_lossy().into_owned(),
    ))
    .expect("inner");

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
    assert!(!inner.pen.is_failback_paused());
    assert!(
        inner
            .lock_runtime()
            .expect("runtime")
            .runtime
            .is_foreground()
    );

    // 2. Concurrent quiesce vs resume racing across 40 synchronized rounds: whichever epoch
    // won (`cache_writes_enabled`) MUST match `pen.is_failback_paused()` and `is_foreground()`.
    for iter in 0..40u64 {
        let barrier = Arc::new(Barrier::new(2));
        let b1 = Arc::clone(&barrier);
        let i1 = Arc::clone(&inner);
        let t_quiesce = std::thread::spawn(move || {
            b1.wait();
            let _ = i1.quiesce_and_close_internal(0, 1_000 + iter * 10);
        });
        let b2 = Arc::clone(&barrier);
        let i2 = Arc::clone(&inner);
        let t_resume = std::thread::spawn(move || {
            b2.wait();
            let _ = i2.resume_writes_internal(1_005 + iter * 10);
        });
        t_quiesce.join().expect("join quiesce");
        t_resume.join().expect("join resume");

        let resumed_won = inner.cache_writes_enabled.load(Ordering::SeqCst);
        let failback_paused = inner.pen.is_failback_paused();
        let is_fg = inner
            .lock_runtime()
            .expect("runtime")
            .runtime
            .is_foreground();
        assert_eq!(
            failback_paused, !resumed_won,
            "iter {iter}: failback_paused ({failback_paused}) diverged from winning epoch (resumed={resumed_won})"
        );
        assert_eq!(
            is_fg, resumed_won,
            "iter {iter}: runtime.is_foreground ({is_fg}) diverged from winning epoch (resumed={resumed_won})"
        );
    }
}

#[test]
fn r_p1_10_resume_preserves_deferred_hidden_tab_freeze_while_purging_app_background_freeze() {
    use crate::supervisor_ffi::FfiSupervisorFreezeReason;

    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("lifecycle_hidden_tab.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        conv_path.to_string_lossy().into_owned(),
    ))
    .expect("inner");

    // Hide tab (emits FreezeSubscriptions { HiddenTab }), then quiesce (moves HiddenTab into
    // deferred_supervisor_commands) and resume_writes.
    inner.supervisor.set_tab_visible(false).expect("hide tab");
    let _ = inner
        .quiesce_and_close_internal(20, 1_000)
        .expect("quiesce");
    // Also inject a stale AppBackground freeze alongside HiddenTab to prove selective purge.
    {
        let mut guard = inner.lock_runtime().expect("runtime");
        guard.push_deferred_supervisor_command(FfiSupervisorCommand::FreezeSubscriptions {
            reason: FfiSupervisorFreezeReason::AppBackground,
        });
    }

    let _ = inner.resume_writes_internal(2_000).expect("resume");
    let pumped = pump_supervisor_commands_internal(&inner, 2_100).expect("pump");
    assert!(
        pumped.iter().any(|c| matches!(
            c,
            FfiSupervisorCommand::FreezeSubscriptions {
                reason: FfiSupervisorFreezeReason::HiddenTab
            }
        )),
        "HiddenTab FreezeSubscriptions must survive resume_writes: {pumped:?}"
    );
    assert!(
        !pumped.iter().any(|c| matches!(
            c,
            FfiSupervisorCommand::FreezeSubscriptions {
                reason: FfiSupervisorFreezeReason::AppBackground
                    | FfiSupervisorFreezeReason::AppResigning
            }
        )),
        "AppBackground/AppResigning FreezeSubscriptions must be purged on resume_writes: {pumped:?}"
    );
}

#[test]
fn r1_resume_during_pre_quiesce_shell_flush_wakes_immediately_without_epoch_inversion() {
    use std::sync::{Condvar, Mutex};

    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("lifecycle_flush_race.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        conv_path.to_string_lossy().into_owned(),
    ))
    .expect("inner");

    // Block `goat-shell-writer` inside a gate job so `quiesce_and_close_internal(500)` enters
    // `wait_drained_until_while`.
    let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let g_worker = Arc::clone(&gate);
    inner.shell_cache.shell_write_queue().enqueue(move || {
        let (m, cv) = &*g_worker;
        let mut st = m.lock().expect("gate lock");
        st.0 = true;
        cv.notify_all();
        while !st.1 {
            let (next, _) = cv.wait_timeout(st, Duration::from_secs(5)).expect("wait");
            st = next;
        }
    });
    {
        let (m, cv) = &*gate;
        let mut st = m.lock().expect("gate lock");
        while !st.0 {
            st = cv.wait(st).expect("wait started");
        }
    }

    // Start `quiesce_and_close_internal(500)` on a worker thread, then fire `resume_writes`
    // while it is waiting on `wait_drained_until_while`.
    let i_q = Arc::clone(&inner);
    let q_handle = std::thread::spawn(move || {
        let t0 = Instant::now();
        let rep = i_q.quiesce_and_close_internal(500, 1_000).expect("quiesce");
        (rep, t0.elapsed())
    });

    // Give quiesce a brief moment to enter `wait_drained_until_while`, then resume!
    // discipline-allow: test-fixed-sleep overlap so resume_writes interrupts quiesce during wait_drained_until_while
    std::thread::sleep(Duration::from_millis(20));
    let _ = inner.resume_writes_internal(1_050).expect("resume");

    let (q_rep, elapsed) = q_handle.join().expect("join quiesce");

    // Release gate job so `goat-shell-writer` exits cleanly.
    {
        let (m, cv) = &*gate;
        let mut st = m.lock().expect("gate lock");
        st.1 = true;
        cv.notify_all();
    }

    assert!(
        elapsed < Duration::from_millis(200),
        "resume_writes must wake quiesce's pre-flush wait immediately without stalling 250ms+: {elapsed:?}"
    );
    assert!(
        !q_rep.safe_to_suspend,
        "superseded quiesce must return safe_to_suspend=false: {q_rep:?}"
    );
    assert!(
        inner.cache_writes_enabled.load(Ordering::SeqCst),
        "winning resume_writes must keep cache_writes_enabled=true"
    );
    assert!(
        !inner.pen.is_failback_paused(),
        "winning resume_writes must keep failback_paused=false"
    );
    assert!(
        inner
            .lock_runtime()
            .expect("runtime")
            .runtime
            .is_foreground(),
        "winning resume_writes must keep runtime foreground=true"
    );
}
