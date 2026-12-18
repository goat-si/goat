//! Fail-closed negative & resilience tests for G2-EXC-7 Layer 1 (`goat2-host-kit`):
//! - Non-screen parallel execution (cap 4) with single-screen exclusion (cap 1)
//! - 3-OS system sleep detection hooks (`powerd` / `logind` / `PBT_APMSUSPEND`)
//! - PID reservation wake guards fenced across wake epochs and PID reuse

use std::time::Duration;

use goat2_host_kit::exec_concurrency::{
    ConcurrencyError, ExecutionConcurrencyGate, ExecutionLane, NON_SCREEN_MAX_CONCURRENCY,
    SCREEN_MAX_CONCURRENCY,
};
use goat2_host_kit::pid_wake_guard::{PidWakeGuardError, PidWakeReservation};
use goat2_host_kit::sleep_monitor::{
    SleepEventBus, SleepHookBackend, SystemSleepEvent, decode_macos_powerd_message,
    decode_windows_power_broadcast, parse_logind_prepare_for_sleep_line,
    platform_sleep_hook_backend,
};

#[tokio::test]
async fn concurrency_gate_caps_non_screen_at_4_and_enforces_single_screen_exclusion() {
    assert_eq!(NON_SCREEN_MAX_CONCURRENCY, 4);
    assert_eq!(SCREEN_MAX_CONCURRENCY, 1);

    let gate = ExecutionConcurrencyGate::new();

    // Acquire 4 non-screen permits in parallel -> all 4 succeed; 5th fails try_acquire.
    let p1 = gate.try_acquire(ExecutionLane::NonScreen).unwrap();
    let p2 = gate.try_acquire(ExecutionLane::NonScreen).unwrap();
    let p3 = gate.try_acquire(ExecutionLane::NonScreen).unwrap();
    let p4 = gate.try_acquire(ExecutionLane::NonScreen).unwrap();
    assert_eq!(gate.active_non_screen(), 4);
    assert!(matches!(
        gate.try_acquire(ExecutionLane::NonScreen),
        Err(ConcurrencyError::NonScreenCapacityFull { cap: 4 })
    ));

    // Even with all 4 non-screen slots active, 1 screen slot acquires without starvation!
    let s1 = gate.try_acquire(ExecutionLane::Screen).unwrap();
    assert_eq!(gate.active_screen(), 1);

    // Second concurrent screen execution is strictly excluded.
    assert!(matches!(
        gate.try_acquire(ExecutionLane::Screen),
        Err(ConcurrencyError::ScreenBusy)
    ));

    // Dropping 1 non-screen permit immediately frees 1 non-screen slot while screen remains exclusive.
    drop(p1);
    assert_eq!(gate.active_non_screen(), 3);
    let p5 = gate.try_acquire(ExecutionLane::NonScreen).unwrap();
    assert_eq!(gate.active_non_screen(), 4);
    assert!(matches!(
        gate.try_acquire(ExecutionLane::Screen),
        Err(ConcurrencyError::ScreenBusy)
    ));

    // Releasing the screen permit allows the next screen waiter to proceed.
    drop(s1);
    assert_eq!(gate.active_screen(), 0);
    let s2 = gate.acquire(ExecutionLane::Screen).await.unwrap();
    assert_eq!(gate.active_screen(), 1);
    drop((p2, p3, p4, p5, s2));
    assert_eq!(gate.active_non_screen(), 0);
    assert_eq!(gate.active_screen(), 0);
}

#[test]
fn three_os_sleep_detection_decoders_handle_powerd_logind_and_pbt_apmsuspend() {
    // 1. macOS powerd IOKit message decoding
    assert_eq!(
        decode_macos_powerd_message(0xe000_0280), // kIOMessageSystemWillSleep
        Some(SystemSleepEvent::WillSleep)
    );
    assert_eq!(
        decode_macos_powerd_message(0xe000_0300), // kIOMessageSystemHasPoweredOn
        Some(SystemSleepEvent::DidWake {
            sleep_duration: None
        })
    );
    assert_eq!(decode_macos_powerd_message(0x1234_5678), None);

    // 2. Linux systemd-logind PrepareForSleep(bool) line parsing
    assert_eq!(
        parse_logind_prepare_for_sleep_line(
            "   boolean true  # org.freedesktop.login1.Manager.PrepareForSleep"
        ),
        Some(SystemSleepEvent::WillSleep)
    );
    assert_eq!(
        parse_logind_prepare_for_sleep_line(
            "/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (true,)"
        ),
        Some(SystemSleepEvent::WillSleep)
    );
    assert_eq!(
        parse_logind_prepare_for_sleep_line(
            "/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (false,)"
        ),
        Some(SystemSleepEvent::DidWake {
            sleep_duration: None
        })
    );
    assert_eq!(
        parse_logind_prepare_for_sleep_line("unrelated signal line"),
        None
    );

    // 3. Windows WM_POWERBROADCAST wParam decoding (PBT_APMSUSPEND / PBT_APMRESUMEAUTOMATIC)
    assert_eq!(
        decode_windows_power_broadcast(0x0004), // PBT_APMSUSPEND
        Some(SystemSleepEvent::WillSleep)
    );
    assert_eq!(
        decode_windows_power_broadcast(0x0012), // PBT_APMRESUMEAUTOMATIC
        Some(SystemSleepEvent::DidWake {
            sleep_duration: None
        })
    );
    assert_eq!(
        decode_windows_power_broadcast(0x0007), // PBT_APMRESUMESUSPEND
        Some(SystemSleepEvent::DidWake {
            sleep_duration: None
        })
    );
    assert_eq!(decode_windows_power_broadcast(0x9999), None);

    // Platform backend detection matches compile target.
    let backend = platform_sleep_hook_backend();
    #[cfg(target_os = "linux")]
    assert_eq!(backend, SleepHookBackend::LinuxLogind);
    #[cfg(target_os = "macos")]
    assert_eq!(backend, SleepHookBackend::MacOsPowerd);
    #[cfg(windows)]
    assert_eq!(backend, SleepHookBackend::WindowsPbtApmSuspend);
}

#[test]
fn pid_reservation_wake_guard_blocks_stale_post_wake_and_reused_pid_signals() {
    let bus = SleepEventBus::new();
    let mut rx = bus.subscribe();
    assert_eq!(bus.wake_epoch(), 0);
    assert!(!bus.is_sleeping());

    let mut guard =
        PidWakeReservation::reserve(4242, "2026-12-18T10:00:00Z helper", bus.wake_epoch()).unwrap();

    // Same wake epoch + matching identity passes.
    assert!(
        guard
            .verify_before_wake(bus.wake_epoch(), |_| Some(
                "2026-12-18T10:00:00Z helper".into()
            ))
            .is_ok()
    );

    // System enters sleep -> wakes up -> wake_epoch advances.
    bus.publish(SystemSleepEvent::WillSleep);
    assert!(bus.is_sleeping());
    bus.publish(SystemSleepEvent::DidWake {
        sleep_duration: Some(Duration::from_secs(600)),
    });
    assert!(!bus.is_sleeping());
    assert_eq!(bus.wake_epoch(), 1);
    assert_eq!(rx.try_recv().unwrap(), SystemSleepEvent::WillSleep);
    assert!(matches!(
        rx.try_recv().unwrap(),
        SystemSleepEvent::DidWake { .. }
    ));

    // After system wake, if the PID was reused by a different process identity, fail closed!
    assert!(matches!(
        guard.verify_before_wake(bus.wake_epoch(), |_| Some(
            "2026-12-18T10:15:00Z unrelated".into()
        )),
        Err(PidWakeGuardError::PidReusedAfterWake { pid: 4242, .. })
    ));

    // If identity cannot be probed after wake (process exited/unreadable), fail closed!
    assert!(matches!(
        guard.verify_before_wake(bus.wake_epoch(), |_| None),
        Err(PidWakeGuardError::ProcessGoneOrUnverifiable { pid: 4242 })
    ));

    // If live identity still matches after wake, re-verification succeeds and refreshes epoch!
    assert!(
        guard
            .verify_before_wake(bus.wake_epoch(), |_| Some(
                "2026-12-18T10:00:00Z helper".into()
            ))
            .is_ok()
    );
    assert_eq!(guard.verified_wake_epoch(), 1);

    // Once released/reaped, any subsequent wake check fails closed.
    guard.release();
    assert!(matches!(
        guard.verify_before_wake(bus.wake_epoch(), |_| Some(
            "2026-12-18T10:00:00Z helper".into()
        )),
        Err(PidWakeGuardError::ReservationReleased { pid: 4242 })
    ));

    // P2-3 regression: huge custom non_screen_cap clamps safely without panicking.
    let huge = ExecutionConcurrencyGate::with_non_screen_cap(usize::MAX);
    assert_eq!(
        huge.non_screen_cap(),
        goat2_host_kit::exec_concurrency::MAX_CUSTOM_NON_SCREEN_CAP
    );

    // P2-6 regression: stateful two-line dbus-monitor PrepareForSleep parsing.
    let mut parser = goat2_host_kit::sleep_monitor::LogindLineParser::new();
    assert_eq!(
        parser.feed_line(
            "signal time=1.0 sender=:1.0 -> destination=(null) path=/org/freedesktop/login1 interface=org.freedesktop.login1.Manager member=PrepareForSleep"
        ),
        None
    );
    assert_eq!(
        parser.feed_line("   boolean true"),
        Some(SystemSleepEvent::WillSleep)
    );
    assert_eq!(parser.feed_line("signal member=PrepareForSleep"), None);
    assert_eq!(
        parser.feed_line("   boolean false"),
        Some(SystemSleepEvent::DidWake {
            sleep_duration: None
        })
    );

    // P2-4 regression: on Linux, reserving a nonexistent dead PID fails closed with ESRCH, and
    // probing our own PID yields a stable kernel starttime token.
    #[cfg(target_os = "linux")]
    {
        let dead = PidWakeReservation::reserve_live(u32::MAX / 2, "dead-proc", 0);
        assert!(matches!(
            dead,
            Err(PidWakeGuardError::ProcessGoneOrUnverifiable { .. })
        ));
        let me = std::process::id();
        let token = goat2_host_kit::pid_wake_guard::probe_live_process_identity(me)
            .expect("linux /proc/self/stat starttime token");
        assert!(token.starts_with("linux-starttime:"));
        let verified = PidWakeReservation::reserve_live_verified(
            me,
            token.clone(),
            0,
            goat2_host_kit::pid_wake_guard::probe_live_process_identity,
        );
        assert!(
            verified.is_ok(),
            "reserve_live_verified failed: {verified:?}"
        );
    }
}
