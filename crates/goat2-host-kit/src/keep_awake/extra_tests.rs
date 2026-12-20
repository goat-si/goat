//! Deterministic unit tests for KeepAwake ActivityLease, low-battery <20% guard, and Level::Display setting.

#[cfg(unix)]
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(unix)]
use tokio::sync::mpsc;
use tokio::sync::watch;

use super::*;
#[cfg(unix)]
use crate::power::{PowerState, PowerStateProvider};

#[cfg(unix)]
struct MockPower {
    state: Mutex<PowerState>,
    polls: Mutex<usize>,
    poll_tx: mpsc::UnboundedSender<PowerState>,
}

#[cfg(unix)]
impl MockPower {
    fn new(
        on_battery: Option<bool>,
        battery_percent: Option<u8>,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<PowerState>) {
        let (poll_tx, poll_rx) = mpsc::unbounded_channel();
        let this = Arc::new(Self {
            state: Mutex::new(PowerState {
                on_battery,
                battery_percent,
            }),
            polls: Mutex::new(0),
            poll_tx,
        });
        (this, poll_rx)
    }

    fn set(&self, on_battery: Option<bool>, battery_percent: Option<u8>) {
        *self.state.lock().unwrap() = PowerState {
            on_battery,
            battery_percent,
        };
    }

    fn poll_count(&self) -> usize {
        *self.polls.lock().unwrap()
    }
}

#[cfg(unix)]
impl PowerStateProvider for MockPower {
    fn power_state(&self) -> PowerState {
        let state = *self.state.lock().unwrap();
        *self.polls.lock().unwrap() += 1;
        let _ = self.poll_tx.send(state);
        state
    }
}

#[tokio::test(start_paused = true)]
async fn activity_lease_releases_immediately_on_drop_and_expires_on_ttl() {
    let registry = ActivityLeaseRegistry::with_limits(2, Duration::from_secs(60));
    let (runs_tx, runs_rx) = watch::channel(0usize);
    let (mut active_rx, bridge) = watch_combined_activity(runs_rx, registry.clone());

    assert!(!*active_rx.borrow());

    let lease_a = registry.acquire(Duration::from_secs(30)).unwrap();
    active_rx.changed().await.unwrap();
    assert!(*active_rx.borrow_and_update());

    let lease_b = registry.acquire(Duration::from_secs(10)).unwrap();
    // Capacity cap = 2: third lease is refused while both are active.
    assert!(registry.acquire(Duration::from_secs(10)).is_none());

    // Dropping lease_a leaves lease_b active.
    drop(lease_a);
    tokio::task::yield_now().await;
    assert!(*active_rx.borrow());

    // Dropping lease_b immediately flips combined activity to false.
    drop(lease_b);
    active_rx.changed().await.unwrap();
    assert!(!*active_rx.borrow_and_update());

    // TTL expiration releases without explicit drop.
    let lease_c = registry.acquire(Duration::from_secs(20)).unwrap();
    active_rx.changed().await.unwrap();
    assert!(*active_rx.borrow_and_update());

    // Refresh extends TTL before expiry.
    tokio::time::advance(Duration::from_secs(15)).await;
    tokio::task::yield_now().await;
    assert!(*active_rx.borrow());
    assert!(lease_c.refresh(Duration::from_secs(20)));

    tokio::time::advance(Duration::from_secs(15)).await;
    tokio::task::yield_now().await;
    assert!(*active_rx.borrow());

    // Advance past refreshed deadline -> expires automatically.
    tokio::time::advance(Duration::from_secs(6)).await;
    active_rx.changed().await.unwrap();
    assert!(!*active_rx.borrow_and_update());

    // Resuming active interaction on the same persistent connection re-activates the lease.
    assert!(lease_c.refresh(Duration::from_secs(15)));
    active_rx.changed().await.unwrap();
    assert!(*active_rx.borrow_and_update());

    // Dropping the re-activated lease releases immediately.
    drop(lease_c);
    active_rx.changed().await.unwrap();
    assert!(!*active_rx.borrow_and_update());

    // Local active runs still drive activity independently of expired leases.
    runs_tx.send_replace(1);
    active_rx.changed().await.unwrap();
    assert!(*active_rx.borrow_and_update());

    drop(runs_tx);
    bridge.abort();
    let _ = bridge.await;
}

#[cfg(unix)]
async fn wait_for_reap(pid: i32) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while unsafe { libc::kill(pid, 0) } == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("inhibitor child reaped");
}

#[cfg(unix)]
#[tokio::test]
async fn low_battery_guard_declines_releases_and_recovers() {
    let (power, mut poll_rx) = MockPower::new(Some(true), Some(15));
    let (enabled_tx, mut enabled) = watch::channel(true);
    let (active_tx, mut active) = watch::channel(true);
    let (_ds_tx, mut display_setting) = watch::channel(false);
    let (_do_tx, mut display_override) = watch::channel(false);
    let (shutdown_tx, mut shutdown) = watch::channel(false);

    let (acq_tx, mut acq_rx) = mpsc::unbounded_channel::<(Level, i32)>();
    let task = tokio::spawn({
        let power = power.clone();
        async move {
            run_with_power(
                &mut enabled,
                &mut active,
                &mut display_setting,
                &mut display_override,
                &mut shutdown,
                power,
                Duration::from_millis(25),
                move |lvl| {
                    let hold = spawn("sh", &["-c".into(), "exec sleep 300".into()])?;
                    let pid = hold.child.id().unwrap() as i32;
                    let _ = acq_tx.send((lvl, pid));
                    Ok(hold)
                },
                Duration::from_secs(60),
                Duration::from_millis(50),
            )
            .await;
        }
    });

    // Battery at 15% on battery -> declines acquisition on initial poll.
    let first_poll = tokio::time::timeout(Duration::from_secs(5), poll_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(first_poll.is_low_battery());
    assert!(acq_rx.try_recv().is_err());

    // Plugged into AC at 15% -> recovers on next poll and acquires Level::Idle.
    power.set(Some(false), Some(15));
    let (lvl1, pid1) = tokio::time::timeout(Duration::from_secs(5), acq_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lvl1, Level::Idle);
    assert_eq!(unsafe { libc::kill(pid1, 0) }, 0);

    // Unplugged at 25% -> still >= 20%, keeps existing hold without re-acquiring.
    power.set(Some(true), Some(25));
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(state) = poll_rx.recv().await {
            if state.battery_percent == Some(25) {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(unsafe { libc::kill(pid1, 0) }, 0);
    assert!(acq_rx.try_recv().is_err());

    // Drops to 19% on battery -> immediately releases and reaps child (bypasses 60s grace).
    power.set(Some(true), Some(19));
    wait_for_reap(pid1).await;

    // Recovers to 20% on battery -> re-acquires cleanly.
    power.set(Some(true), Some(20));
    let (lvl2, pid2) = tokio::time::timeout(Duration::from_secs(5), acq_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lvl2, Level::Idle);
    assert_ne!(pid2, pid1);

    drop((enabled_tx, active_tx));
    shutdown_tx.send_replace(true);
    task.await.unwrap();
    wait_for_reap(pid2).await;
    assert!(power.poll_count() >= 4);
}

#[cfg(unix)]
#[tokio::test]
async fn display_setting_upgrades_active_hold_but_never_holds_when_idle() {
    let (power, _poll_rx) = MockPower::new(Some(false), Some(100));
    let (_enabled_tx, mut enabled) = watch::channel(true);
    let (active_tx, mut active) = watch::channel(false);
    let (ds_tx, mut display_setting) = watch::channel(true);
    let (_do_tx, mut display_override) = watch::channel(false);
    let (shutdown_tx, mut shutdown) = watch::channel(false);

    let (acq_tx, mut acq_rx) = mpsc::unbounded_channel::<(Level, i32)>();
    let task = tokio::spawn({
        let power = power.clone();
        async move {
            run_with_power(
                &mut enabled,
                &mut active,
                &mut display_setting,
                &mut display_override,
                &mut shutdown,
                power,
                Duration::from_secs(30),
                move |lvl| {
                    let hold = spawn("sh", &["-c".into(), "exec sleep 300".into()])?;
                    let pid = hold.child.id().unwrap() as i32;
                    let _ = acq_tx.send((lvl, pid));
                    Ok(hold)
                },
                Duration::from_secs(60),
                Duration::from_millis(50),
            )
            .await;
        }
    });

    // Idle with keep_awake_display=true -> must NOT acquire display hold or poll power.
    tokio::task::yield_now().await;
    assert!(acq_rx.try_recv().is_err());
    assert_eq!(power.poll_count(), 0);

    // Activity starts -> acquires Level::Display.
    active_tx.send_replace(true);
    let (lvl1, pid1) = tokio::time::timeout(Duration::from_secs(5), acq_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lvl1, Level::Display);

    // Toggle keep_awake_display=false mid-run -> reaps Display hold and acquires Level::Idle.
    ds_tx.send_replace(false);
    let (lvl2, pid2) = tokio::time::timeout(Duration::from_secs(5), acq_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lvl2, Level::Idle);
    wait_for_reap(pid1).await;

    shutdown_tx.send_replace(true);
    task.await.unwrap();
    wait_for_reap(pid2).await;
}
