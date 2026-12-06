use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Mutex as AsyncMutex, RwLock};

use super::{DeviceService, android_adb};

type Snapshot = HashSet<(String, String)>;
type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
type SnapshotHook = Arc<dyn Fn(&str) -> BoxFuture<Snapshot> + Send + Sync>;
type CleanupHook = Arc<dyn Fn(&str, &Snapshot) -> BoxFuture<usize> + Send + Sync>;

pub(crate) const DEFAULT_SERVE_EMU_IDLE_GRACE: Duration = Duration::from_secs(15);

struct ServeEmuIdleHooks {
    snapshot: SnapshotHook,
    cleanup: CleanupHook,
}

impl Default for ServeEmuIdleHooks {
    fn default() -> Self {
        Self {
            snapshot: Arc::new(|serial| {
                let serial = serial.to_owned();
                Box::pin(async move { android_adb::owned_forwards_for_serial(&serial) })
            }),
            cleanup: Arc::new(|serial, _owned| {
                let serial = serial.to_owned();
                Box::pin(async move { android_adb::cleanup_goat_owned_forwards(&serial).await })
            }),
        }
    }
}

#[derive(Default)]
struct TrackerState {
    entries: HashMap<String, SerialEntry>,
    unknown_viewers: usize,
}

#[derive(Default)]
struct SerialEntry {
    active: usize,
    generation: u64,
    baseline: Option<Snapshot>,
    serial_lock: Arc<AsyncMutex<()>>,
    /// This entry holds one Android keep-awake reference (released by the idle cleanup).
    keep_awake: bool,
}

struct TrackerInner {
    grace: Duration,
    hooks: ServeEmuIdleHooks,
    state: Mutex<TrackerState>,
    cleanup_gate: RwLock<()>,
}

#[derive(Clone)]
pub(crate) struct ServeEmuViewerTracker(Arc<TrackerInner>);

impl Default for ServeEmuViewerTracker {
    fn default() -> Self {
        Self(Arc::new(TrackerInner {
            grace: DEFAULT_SERVE_EMU_IDLE_GRACE,
            hooks: ServeEmuIdleHooks::default(),
            state: Mutex::new(TrackerState::default()),
            cleanup_gate: RwLock::new(()),
        }))
    }
}

impl ServeEmuViewerTracker {
    #[cfg(test)]
    pub(super) fn with_snapshot_hook(snapshot: SnapshotHook) -> Self {
        Self(Arc::new(TrackerInner {
            grace: DEFAULT_SERVE_EMU_IDLE_GRACE,
            hooks: ServeEmuIdleHooks {
                snapshot,
                ..Default::default()
            },
            state: Mutex::new(TrackerState::default()),
            cleanup_gate: RwLock::new(()),
        }))
    }
    pub(crate) async fn acquire(
        &self,
        serial: Option<&str>,
        service: Arc<DeviceService>,
    ) -> ServeEmuViewerGuard {
        let serial = serial.filter(|s| !s.is_empty()).map(str::to_owned);
        if let Some(s) = &serial {
            let lock = {
                let mut state = self.0.state.lock().unwrap_or_else(|p| p.into_inner());
                state
                    .entries
                    .entry(s.clone())
                    .or_default()
                    .serial_lock
                    .clone()
            };
            let _op = lock.lock().await;
            let (needs_baseline, needs_keep_awake) = {
                let mut state = self.0.state.lock().unwrap_or_else(|p| p.into_inner());
                let entry = state
                    .entries
                    .entry(s.clone())
                    .or_insert_with(|| SerialEntry {
                        serial_lock: lock.clone(),
                        ..Default::default()
                    });
                entry.active += 1;
                entry.generation = entry.generation.wrapping_add(1);
                let needs_keep_awake = !entry.keep_awake;
                entry.keep_awake = true;
                (entry.baseline.is_none(), needs_keep_awake)
            };
            let guard = ServeEmuViewerGuard {
                tracker: self.clone(),
                serial: serial.clone(),
                service: service.clone(),
            };
            if needs_keep_awake {
                service.android_keep_awake().acquire(s).await;
            }
            if needs_baseline {
                let baseline = (self.0.hooks.snapshot)(s).await;
                let mut state = self.0.state.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(entry) = state.entries.get_mut(s) {
                    entry.baseline = Some(baseline);
                }
            }
            return guard;
        } else {
            let _gate = self.0.cleanup_gate.write().await;
            self.0
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .unknown_viewers += 1;
        }
        ServeEmuViewerGuard {
            tracker: self.clone(),
            serial,
            service,
        }
    }
}

pub(crate) struct ServeEmuViewerGuard {
    tracker: ServeEmuViewerTracker,
    serial: Option<String>,
    service: Arc<DeviceService>,
}

impl Drop for ServeEmuViewerGuard {
    fn drop(&mut self) {
        let mut state = self
            .tracker
            .0
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let jobs = if let Some(serial) = self.serial.clone() {
            let Some(entry) = state.entries.get_mut(&serial) else {
                return;
            };
            entry.active = entry.active.saturating_sub(1);
            if entry.active != 0 {
                return;
            }
            entry.generation = entry.generation.wrapping_add(1);
            vec![(serial, entry.generation, entry.serial_lock.clone())]
        } else {
            let was_last = state.unknown_viewers == 1;
            state.unknown_viewers = state.unknown_viewers.saturating_sub(1);
            if !was_last {
                return;
            }
            state
                .entries
                .iter_mut()
                .filter_map(|(serial, entry)| {
                    if entry.active != 0 || entry.baseline.is_none() {
                        return None;
                    }
                    entry.generation = entry.generation.wrapping_add(1);
                    Some((serial.clone(), entry.generation, entry.serial_lock.clone()))
                })
                .collect()
        };
        drop(state);
        for (serial, generation, lock) in jobs {
            let tracker = self.tracker.clone();
            let service = self.service.clone();
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move {
                    let mut events = service.subscribe();
                    loop {
                        tokio::time::sleep(tracker.0.grace).await;
                        let _gate = tracker.0.cleanup_gate.read().await;
                        let _op = lock.lock().await;
                        let (baseline, wait_for_session, release_keep_awake) = {
                            let mut state =
                                tracker.0.state.lock().unwrap_or_else(|p| p.into_inner());
                            if state.unknown_viewers != 0 {
                                return;
                            }
                            let Some(entry) = state.entries.get_mut(&serial) else {
                                return;
                            };
                            if entry.active != 0 || entry.generation != generation {
                                return;
                            }
                            if service.has_active_or_pending_session_for(&serial) {
                                (None, true, false)
                            } else {
                                let release = std::mem::take(&mut entry.keep_awake);
                                (entry.baseline.take(), false, release)
                            }
                        };
                        if wait_for_session {
                            drop(_op);
                            drop(_gate);
                            let _ = tokio::time::timeout(tracker.0.grace, events.recv()).await;
                            continue;
                        }
                        if let Some(baseline) = baseline {
                            (tracker.0.hooks.cleanup)(&serial, &baseline).await;
                        }
                        if release_keep_awake {
                            service.android_keep_awake().release(&serial).await;
                        }
                        let mut state = tracker.0.state.lock().unwrap_or_else(|p| p.into_inner());
                        if state.entries.get(&serial).is_some_and(|entry| {
                            entry.active == 0
                                && entry.generation == generation
                                && Arc::strong_count(&entry.serial_lock) == 2
                        }) {
                            state.entries.remove(&serial);
                        }
                        return;
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn fixture() -> (ServeEmuViewerTracker, Arc<AtomicUsize>, Arc<DeviceService>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let hooks = ServeEmuIdleHooks {
            snapshot: Arc::new(|_| {
                Box::pin(async { HashSet::from([("tcp:1".into(), "localabstract:scrcpy".into())]) })
            }),
            cleanup: Arc::new(move |serial, baseline| {
                assert_eq!(serial, "emulator-5554");
                assert!(baseline.contains(&("tcp:1".into(), "localabstract:scrcpy".into())));
                observed.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { 1 })
            }),
        };
        let tracker = ServeEmuViewerTracker(Arc::new(TrackerInner {
            grace: Duration::from_millis(30),
            hooks,
            state: Mutex::new(TrackerState::default()),
            cleanup_gate: RwLock::new(()),
        }));
        let service = DeviceService::new(
            std::path::PathBuf::from("/nonexistent/goat2-idle-test"),
            "test".into(),
        );
        (tracker, calls, service)
    }

    /// GAP-4: the first viewer of a serial applies Android keep-awake and the idle cleanup after
    /// the last viewer (once no session holds the device) restores the exact original value.
    #[tokio::test]
    async fn first_viewer_applies_android_keep_awake_and_idle_cleanup_restores_it() {
        let (tracker, calls, _unwritable) = fixture();
        // The fixture service has no writable data dir; keep-awake needs one for its restore records.
        let data = tempfile::tempdir().unwrap();
        let service = DeviceService::new(data.path().to_path_buf(), "test".into());
        let adb = crate::device::android_keep_awake::test_fake::FakeAdb::with(&[(
            "emulator-5554",
            "stay_on_while_plugged_in",
            "0",
        )]);
        service.android_keep_awake().set_adb_for_test(adb.clone());
        let stay_on = || adb.value("emulator-5554", "stay_on_while_plugged_in");

        let first = tracker
            .acquire(Some("emulator-5554"), service.clone())
            .await;
        assert_eq!(stay_on().as_deref(), Some("7"));
        let second = tracker
            .acquire(Some("emulator-5554"), service.clone())
            .await;
        drop(first);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(stay_on().as_deref(), Some("7"), "one viewer still open");
        drop(second);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(stay_on().as_deref(), Some("0"), "restored after idle grace");
        assert_eq!(
            service.android_keep_awake().holders("emulator-5554").await,
            0
        );

        // A viewer after cleanup applies again.
        let third = tracker
            .acquire(Some("emulator-5554"), service.clone())
            .await;
        assert_eq!(stay_on().as_deref(), Some("7"));
        drop(third);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(stay_on().as_deref(), Some("0"));
    }

    #[tokio::test]
    async fn dropping_unknown_viewer_reschedules_suppressed_cleanup() {
        let (tracker, calls, service) = fixture();
        let unknown = tracker.acquire(None, service.clone()).await;
        drop(tracker.acquire(Some("emulator-5554"), service).await);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        drop(unknown);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn cleanup_runs_once_with_baseline_and_reconnect_cancels_old_timer() {
        let (tracker, calls, service) = fixture();
        let first = tracker
            .acquire(Some("emulator-5554"), service.clone())
            .await;
        drop(first);
        let second = tracker.acquire(Some("emulator-5554"), service).await;
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        drop(second);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn unknown_viewer_and_active_or_pending_session_suppress_cleanup() {
        let (tracker, calls, service) = fixture();
        let unknown = tracker.acquire(None, service.clone()).await;
        drop(
            tracker
                .acquire(Some("emulator-5554"), service.clone())
                .await,
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        drop(unknown);
        let session = super::super::DeviceSession {
            thread_id: "thread".into(),
            host_id: "local".into(),
            device_id: "emulator-5554".into(),
            platform: super::super::DevicePlatform::Android,
            opened_at: String::new(),
        };
        service
            .inner
            .lock()
            .unwrap()
            .state
            .sessions
            .push(session.clone());
        drop(
            tracker
                .acquire(Some("emulator-5554"), service.clone())
                .await,
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        service.inner.lock().unwrap().state.sessions.clear();
        service.agent_releaser.track(&[session], &[]);
        drop(tracker.acquire(Some("emulator-5554"), service).await);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn clearing_active_session_resumes_suppressed_cleanup() {
        let (tracker, calls, service) = fixture();
        let session = super::super::DeviceSession {
            thread_id: "thread".into(),
            host_id: "local".into(),
            device_id: "emulator-5554".into(),
            platform: super::super::DevicePlatform::Android,
            opened_at: String::new(),
        };
        service.inner.lock().unwrap().state.sessions.push(session);
        drop(
            tracker
                .acquire(Some("emulator-5554"), service.clone())
                .await,
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        service.inner.lock().unwrap().state.sessions.clear();
        tokio::time::timeout(Duration::from_secs(2), async {
            while calls.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("cleanup should resume after active session clears");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn untracked_forwards_never_run_adb_cleanup() {
        assert_eq!(
            android_adb::cleanup_goat_owned_forwards("emulator-5554").await,
            0
        );
    }

    #[tokio::test]
    async fn unknown_viewer_waits_for_inflight_cleanup() {
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let hooks = ServeEmuIdleHooks {
            snapshot: Arc::new(|_| Box::pin(async { HashSet::new() })),
            cleanup: Arc::new({
                let entered = entered.clone();
                let release = release.clone();
                move |_, _| {
                    let entered = entered.clone();
                    let release = release.clone();
                    Box::pin(async move {
                        entered.notify_one();
                        release.notified().await;
                        0
                    })
                }
            }),
        };
        let tracker = ServeEmuViewerTracker(Arc::new(TrackerInner {
            grace: Duration::ZERO,
            hooks,
            state: Mutex::new(TrackerState::default()),
            cleanup_gate: RwLock::new(()),
        }));
        let service = DeviceService::new("/nonexistent/goat2-idle-test".into(), "test".into());
        drop(
            tracker
                .acquire(Some("emulator-5554"), service.clone())
                .await,
        );
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        let task_tracker = tracker.clone();
        let mut acquire = tokio::spawn(async move { task_tracker.acquire(None, service).await });
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut acquire)
                .await
                .is_err()
        );
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), acquire)
            .await
            .unwrap()
            .unwrap();
    }
}
