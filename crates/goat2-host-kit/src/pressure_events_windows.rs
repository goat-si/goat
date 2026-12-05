//! Windows notifications are hints; the sampler reads the authoritative state.
use std::{
    collections::HashMap,
    ffi::c_void,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};
use tokio::sync::{Notify, watch};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Memory::{CreateMemoryResourceNotification, LowMemoryResourceNotification},
        Power::{
            DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, PowerSettingRegisterNotification,
            PowerSettingUnregisterNotification,
        },
        SystemServices::GUID_ACDC_POWER_SOURCE,
        Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject},
    },
    UI::WindowsAndMessaging::DEVICE_NOTIFY_CALLBACK,
};

// IDs are never reused, including after failed registration. Callback contexts are
// integer tokens, not pointers to memory whose lifetime depends on unregister.
static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
static CALLBACKS: OnceLock<Mutex<HashMap<usize, Weak<Notify>>>> = OnceLock::new();
fn callbacks() -> &'static Mutex<HashMap<usize, Weak<Notify>>> {
    CALLBACKS.get_or_init(|| Mutex::new(HashMap::new()))
}
unsafe extern "system" fn power_callback(context: *const c_void, _: u32, _: *const c_void) -> u32 {
    let notify = callbacks()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(context as usize))
        .and_then(Weak::upgrade);
    if let Some(notify) = notify {
        notify.notify_one();
    }
    0
}
struct Power {
    id: usize,
    handle: usize,
}
impl Power {
    fn register(notify: &Arc<Notify>) -> Option<Self> {
        let id = NEXT_ID
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok()?;
        callbacks()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, Arc::downgrade(notify));
        let mut params = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(power_callback),
            Context: id as *mut c_void,
        };
        let mut handle = std::ptr::null_mut();
        // SAFETY: params is valid during registration, and the callback context is an opaque token.
        let result = unsafe {
            PowerSettingRegisterNotification(
                &GUID_ACDC_POWER_SOURCE,
                DEVICE_NOTIFY_CALLBACK,
                (&mut params as *mut DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS).cast(),
                &mut handle,
            )
        };
        if result != 0 {
            callbacks()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            return None;
        }
        Some(Self {
            id,
            handle: handle as usize,
        })
    }
}
impl Drop for Power {
    fn drop(&mut self) {
        callbacks()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
        // SAFETY: handle is the successful registration and is unregistered once.
        unsafe {
            PowerSettingUnregisterNotification(self.handle as isize);
        }
    }
}

struct Handle(usize);
impl Handle {
    fn new(raw: HANDLE) -> Option<Self> {
        (!raw.is_null()).then_some(Self(raw as usize))
    }
    fn raw(&self) -> HANDLE {
        self.0 as HANDLE
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: this object uniquely owns the handle, after any wait has ended.
        unsafe {
            CloseHandle(self.raw());
        }
    }
}

#[derive(Default)]
struct MemoryState {
    low_seen: bool,
}
impl MemoryState {
    fn update(&mut self, low: bool) -> bool {
        let changed = low != self.low_seen;
        self.low_seen = low;
        changed
    }
}

// Low is level-signalled, so wait for it only while clear. While low is
// active, bounded rechecks detect recovery even when high never signals.
fn monitor(stop: Handle, low: Handle, notify: Arc<Notify>, mut observed: impl FnMut(bool)) -> bool {
    let mut state = MemoryState::default();
    loop {
        // SAFETY: low lives for the worker; a zero-time wait does not retain it.
        let result = unsafe { WaitForSingleObject(low.raw(), 0) };
        if result != WAIT_OBJECT_0 && result != WAIT_TIMEOUT {
            return false;
        }
        let signalled = result == WAIT_OBJECT_0;
        if state.update(signalled) {
            notify.notify_one();
        }
        observed(signalled);
        let handles = [stop.raw(), low.raw()];
        let count = if signalled { 1 } else { 2 };
        let timeout = if signalled { 1000 } else { u32::MAX };
        // SAFETY: all handles remain open until this wait has returned.
        let result = unsafe { WaitForMultipleObjects(count, handles.as_ptr(), 0, timeout) };
        if result == WAIT_OBJECT_0 {
            return true;
        }
        if result != WAIT_TIMEOUT && !(WAIT_OBJECT_0 + 1..WAIT_OBJECT_0 + count).contains(&result) {
            return false;
        }
    }
}
struct Worker {
    stop: Handle,
    thread: Option<thread::JoinHandle<()>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        // SAFETY: stop remains owned until the worker has returned.
        unsafe {
            SetEvent(self.stop.raw());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
fn start_memory(
    notify: Arc<Notify>,
    coverage: watch::Sender<crate::PressureEventCoverage>,
    power: bool,
) -> Option<Worker> {
    // SAFETY: unnamed manual-reset event with default security.
    let stop = Handle::new(unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) })?;
    // A separate event keeps ownership in the worker while the caller can signal it.
    // Use DuplicateHandle so neither side closes a handle another thread is waiting on.
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut duplicate = std::ptr::null_mut();
    // SAFETY: current process and event are valid, and duplicate receives a new owned handle.
    if unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            stop.raw(),
            GetCurrentProcess(),
            &mut duplicate,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return None;
    }
    let worker_stop = Handle::new(duplicate)?;
    // SAFETY: native registrations have no pointer arguments.
    let low =
        Handle::new(unsafe { CreateMemoryResourceNotification(LowMemoryResourceNotification) })?;
    coverage.send_replace(crate::PressureEventCoverage {
        essential: true,
        power,
    });
    let lost_coverage = coverage.clone();
    let thread = thread::Builder::new()
        .name("goat-pressure-windows".into())
        .spawn(move || {
            if !monitor(worker_stop, low, notify.clone(), |_| {}) {
                tracing::debug!("Windows memory event wait failed");
                lost_coverage.send_replace(crate::PressureEventCoverage {
                    essential: false,
                    power,
                });
                notify.notify_one();
            }
        });
    let thread = match thread {
        Ok(thread) => thread,
        Err(_) => {
            coverage.send_replace(crate::PressureEventCoverage {
                essential: false,
                power,
            });
            return None;
        }
    };
    Some(Worker {
        stop,
        thread: Some(thread),
    })
}

/// Dropping the watcher stops the wait before closing its handles.
pub async fn watch(notify: Arc<Notify>, coverage: watch::Sender<crate::PressureEventCoverage>) {
    let _power = Power::register(&notify);
    let _memory = start_memory(notify, coverage.clone(), _power.is_some());
    if _memory.is_none() {
        tracing::debug!("Windows memory event registration unavailable");
    }
    std::future::pending::<()>().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};
    use windows_sys::Win32::System::Memory::HighMemoryResourceNotification;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, ResetEvent};

    fn event() -> Handle {
        // SAFETY: default security, unnamed manual-reset event.
        Handle::new(unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) }).unwrap()
    }
    fn duplicate(handle: &Handle) -> Handle {
        let mut copy = std::ptr::null_mut();
        // SAFETY: handle belongs to this process and copy receives a new owned handle.
        assert_ne!(
            unsafe {
                DuplicateHandle(
                    GetCurrentProcess(),
                    handle.raw(),
                    GetCurrentProcess(),
                    &mut copy,
                    0,
                    0,
                    DUPLICATE_SAME_ACCESS,
                )
            },
            0
        );
        Handle::new(copy).unwrap()
    }
    fn await_state(rx: &mpsc::Receiver<bool>, wanted: bool) {
        loop {
            if rx.recv_timeout(Duration::from_secs(3)).unwrap() == wanted {
                break;
            }
        }
    }
    #[test]
    fn sustained_low_and_neutral_rearm() {
        let mut state = MemoryState::default();
        assert!(state.update(true));
        assert!(!state.update(true));
        assert!(state.update(false));
        assert!(state.update(true), "second low after neutral must notify");
    }

    #[tokio::test]
    async fn healthy_high_does_not_cause_periodic_wakes() {
        let stop = event();
        let low = event();
        let high = event();
        // SAFETY: high is a live test event.
        unsafe {
            SetEvent(high.raw());
        }
        let (tx, rx) = mpsc::channel();
        let worker_stop = duplicate(&stop);
        let worker_low = duplicate(&low);
        let worker = thread::spawn(move || {
            monitor(worker_stop, worker_low, Arc::new(Notify::new()), |state| {
                let _ = tx.send(state);
            });
        });
        assert!(!rx.recv_timeout(Duration::from_secs(3)).unwrap());
        let extra = rx.recv_timeout(Duration::from_millis(1400));
        // SAFETY: stop remains live until after the worker exits.
        unsafe {
            SetEvent(stop.raw());
        }
        worker.join().unwrap();
        assert!(
            matches!(extra, Err(mpsc::RecvTimeoutError::Timeout)),
            "healthy high must wait indefinitely"
        );
    }

    #[tokio::test]
    async fn level_wait_rearms_in_neutral_and_cancels() {
        let stop = event();
        let low = event();
        let (tx, rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let notify = Arc::new(Notify::new());
        let target = notify.clone();
        let worker_stop = duplicate(&stop);
        let worker_low = duplicate(&low);
        let worker = thread::spawn(move || {
            monitor(worker_stop, worker_low, target, |state| {
                let _ = tx.send(state);
            });
            let _ = done_tx.send(());
        });
        await_state(&rx, false);
        // SAFETY: test owns live manual-reset events.
        unsafe {
            SetEvent(low.raw());
        }
        tokio::time::timeout(Duration::from_secs(3), notify.notified())
            .await
            .unwrap();
        await_state(&rx, true);
        // A second observation while still signalled must not generate another hint.
        await_state(&rx, true);
        assert!(
            tokio::time::timeout(Duration::from_millis(150), notify.notified())
                .await
                .is_err()
        );
        unsafe {
            ResetEvent(low.raw());
        }
        await_state(&rx, false);
        tokio::time::timeout(Duration::from_secs(3), notify.notified())
            .await
            .expect("recovery hint");
        unsafe {
            SetEvent(low.raw());
        }
        tokio::time::timeout(Duration::from_secs(3), notify.notified())
            .await
            .unwrap();
        unsafe {
            SetEvent(stop.raw());
        }
        // A bounded receive verifies the worker exits before joining it.
        done_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.join().unwrap();
    }

    #[tokio::test]
    async fn native_registrations_and_teardown() {
        // SAFETY: registration takes a value, with no pointer arguments.
        let low =
            Handle::new(unsafe { CreateMemoryResourceNotification(LowMemoryResourceNotification) })
                .expect("low memory registration");
        let high = Handle::new(unsafe {
            CreateMemoryResourceNotification(HighMemoryResourceNotification)
        })
        .expect("high memory registration");
        drop((low, high));
        for _ in 0..3 {
            let first = Arc::new(Notify::new());
            let second = Arc::new(Notify::new());
            let a = Power::register(&first).expect("power registration");
            let b = Power::register(&second).expect("second power registration");
            tokio::time::timeout(Duration::from_secs(5), first.notified())
                .await
                .expect("initial power callback");
            tokio::time::timeout(Duration::from_secs(5), second.notified())
                .await
                .expect("second initial power callback");
            let (coverage, _) = watch::channel(crate::PressureEventCoverage::default());
            let memory = start_memory(first, coverage, true).expect("memory registration");
            drop(a);
            drop(memory);
            drop(b);
        }
    }
}
