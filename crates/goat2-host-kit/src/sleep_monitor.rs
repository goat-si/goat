//! Cross-platform 3-OS system sleep/wake detection hooks (`powerd` / `logind` / `PBT_APMSUSPEND`)
//! and monotonic wake-epoch event bus.
//!
//! Supported native backends:
//! - **macOS (`powerd` / IOKit)**: `IORegisterForSystemPower` + `CFRunLoop` listening for
//!   `kIOMessageSystemWillSleep` (`0xe000_0280`) and `kIOMessageSystemHasPoweredOn` (`0xe000_0300`).
//! - **Linux (`logind`)**: `org.freedesktop.login1.Manager.PrepareForSleep(bool)` D-Bus signal.
//! - **Windows (`PBT_APMSUSPEND`)**: `WM_POWERBROADCAST` message-only window (`HWND_MESSAGE`)
//!   handling `PBT_APMSUSPEND` (`0x0004`), `PBT_APMRESUMEAUTOMATIC` (`0x0012`), and
//!   `PBT_APMRESUMESUSPEND` (`0x0007`).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{broadcast, watch};

/// macOS IOKit `powerd` message constants (`IOKit/IOMessage.h`).
pub const K_IO_MESSAGE_CAN_SYSTEM_SLEEP: u32 = 0xe000_0270;
pub const K_IO_MESSAGE_SYSTEM_WILL_SLEEP: u32 = 0xe000_0280;
pub const K_IO_MESSAGE_SYSTEM_HAS_POWERED_ON: u32 = 0xe000_0300;

/// Windows `WM_POWERBROADCAST` wParam constants (`winuser.h`).
pub const PBT_APMSUSPEND: usize = 0x0004;
pub const PBT_APMRESUMESUSPEND: usize = 0x0007;
pub const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

/// Native OS sleep-detection hook backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepHookBackend {
    MacOsPowerd,
    LinuxLogind,
    WindowsPbtApmSuspend,
    Synthetic,
}

/// System power state transition emitted by a sleep monitor hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemSleepEvent {
    /// OS announced the machine is entering sleep/suspend.
    WillSleep,
    /// OS announced the machine resumed from sleep/suspend.
    DidWake { sleep_duration: Option<Duration> },
}

/// Return the native sleep-detection hook backend for the current target OS.
pub const fn platform_sleep_hook_backend() -> SleepHookBackend {
    #[cfg(target_os = "macos")]
    {
        SleepHookBackend::MacOsPowerd
    }
    #[cfg(target_os = "linux")]
    {
        SleepHookBackend::LinuxLogind
    }
    #[cfg(windows)]
    {
        SleepHookBackend::WindowsPbtApmSuspend
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        SleepHookBackend::Synthetic
    }
}

/// Decode a macOS `powerd` / IOKit system-power message type into a [`SystemSleepEvent`].
pub const fn decode_macos_powerd_message(message_type: u32) -> Option<SystemSleepEvent> {
    match message_type {
        K_IO_MESSAGE_SYSTEM_WILL_SLEEP => Some(SystemSleepEvent::WillSleep),
        K_IO_MESSAGE_SYSTEM_HAS_POWERED_ON => Some(SystemSleepEvent::DidWake {
            sleep_duration: None,
        }),
        _ => None,
    }
}

/// Parse one output line from `gdbus monitor` or `dbus-monitor` watching Linux
/// `org.freedesktop.login1.Manager.PrepareForSleep(bool)`.
pub fn parse_logind_prepare_for_sleep_line(line: &str) -> Option<SystemSleepEvent> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mentions_signal = trimmed.contains("PrepareForSleep");
    if !mentions_signal {
        return None;
    }
    if trimmed.contains("(true") || trimmed.contains("boolean true") {
        Some(SystemSleepEvent::WillSleep)
    } else if trimmed.contains("(false") || trimmed.contains("boolean false") {
        Some(SystemSleepEvent::DidWake {
            sleep_duration: None,
        })
    } else {
        None
    }
}

/// Decode a Windows `WM_POWERBROADCAST` `wParam` value into a [`SystemSleepEvent`].
pub const fn decode_windows_power_broadcast(wparam: usize) -> Option<SystemSleepEvent> {
    match wparam {
        PBT_APMSUSPEND => Some(SystemSleepEvent::WillSleep),
        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => Some(SystemSleepEvent::DidWake {
            sleep_duration: None,
        }),
        _ => None,
    }
}

/// Broadcast bus tracking system sleep/wake transitions and a monotonic `wake_epoch` counter.
///
/// Every [`SystemSleepEvent::DidWake`] increments `wake_epoch` by 1 so PID wake guards and
/// deadline trackers can deterministically detect whether the host slept since a token was issued.
#[derive(Debug)]
pub struct SleepEventBus {
    tx: broadcast::Sender<SystemSleepEvent>,
    wake_epoch: AtomicU64,
    sleeping: AtomicBool,
    sleep_started_at: Mutex<Option<Instant>>,
}

impl Default for SleepEventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl SleepEventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(64);
        Self {
            tx,
            wake_epoch: AtomicU64::new(0),
            sleeping: AtomicBool::new(false),
            sleep_started_at: Mutex::new(None),
        }
    }

    /// Subscribe to live [`SystemSleepEvent`] notifications.
    pub fn subscribe(&self) -> broadcast::Receiver<SystemSleepEvent> {
        self.tx.subscribe()
    }

    /// Monotonic count of wake transitions observed since this bus started.
    pub fn wake_epoch(&self) -> u64 {
        self.wake_epoch.load(Ordering::SeqCst)
    }

    /// Returns `true` if a `WillSleep` transition was observed without a subsequent `DidWake`.
    pub fn is_sleeping(&self) -> bool {
        self.sleeping.load(Ordering::SeqCst)
    }

    /// Publish a system sleep or wake event, updating `is_sleeping` and `wake_epoch` atomically.
    pub fn publish(&self, event: SystemSleepEvent) -> SystemSleepEvent {
        let enriched = match event {
            SystemSleepEvent::WillSleep => {
                self.sleeping.store(true, Ordering::SeqCst);
                if let Ok(mut guard) = self.sleep_started_at.lock() {
                    *guard = Some(Instant::now());
                }
                SystemSleepEvent::WillSleep
            }
            SystemSleepEvent::DidWake { sleep_duration } => {
                self.sleeping.store(false, Ordering::SeqCst);
                let measured = self
                    .sleep_started_at
                    .lock()
                    .ok()
                    .and_then(|mut g| g.take())
                    .map(|started| started.elapsed());
                self.wake_epoch.fetch_add(1, Ordering::SeqCst);
                SystemSleepEvent::DidWake {
                    sleep_duration: sleep_duration.or(measured),
                }
            }
        };
        let _ = self.tx.send(enriched);
        enriched
    }
}

/// Active handle to a started OS sleep-monitor hook.
pub struct SleepMonitorHandle {
    backend: SleepHookBackend,
    shutdown_tx: watch::Sender<bool>,
}

impl SleepMonitorHandle {
    pub const fn backend(&self) -> SleepHookBackend {
        self.backend
    }

    /// Signal the background sleep hook to stop cleanly.
    pub fn stop(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl Drop for SleepMonitorHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Start the native OS system-sleep monitor hook wired into `bus`.
///
/// If the host environment lacks D-Bus / IOKit / message-window permissions, the monitor logs a
/// diagnostic and degrades cleanly without crashing the host.
pub fn start_platform_sleep_monitor(bus: Arc<SleepEventBus>) -> SleepMonitorHandle {
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let backend = platform_sleep_hook_backend();

    #[cfg(target_os = "linux")]
    linux_hook::spawn(bus, shutdown_rx);
    #[cfg(target_os = "macos")]
    macos_hook::spawn(bus, shutdown_rx);
    #[cfg(windows)]
    windows_hook::spawn(bus, shutdown_rx);
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let _ = (bus, shutdown_rx);

    SleepMonitorHandle {
        backend,
        shutdown_tx,
    }
}

#[cfg(target_os = "linux")]
mod linux_hook {
    use super::*;
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::process::Command;

    pub(super) fn spawn(bus: Arc<SleepEventBus>, mut shutdown: watch::Receiver<bool>) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        tokio::spawn(async move {
            let mut cmd = Command::new("gdbus");
            goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
            cmd.args([
                "monitor",
                "--system",
                "--dest",
                "org.freedesktop.login1",
                "--object-path",
                "/org/freedesktop/login1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
            let Ok(mut child) = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()) else {
                tracing::debug!("logind sleep monitor unavailable (gdbus spawn failed)");
                return;
            };
            let Some(stdout) = child.stdout.take() else {
                return;
            };
            let mut lines = BufReader::new(stdout).lines();
            loop {
                tokio::select! {
                    biased;
                    _ = shutdown.changed() => {
                        let _ = child.kill().await;
                        break;
                    }
                    line = lines.next_line() => {
                        match line {
                            Ok(Some(text)) => {
                                if let Some(ev) = parse_logind_prepare_for_sleep_line(&text) {
                                    bus.publish(ev);
                                }
                            }
                            Ok(None) | Err(_) => break,
                        }
                    }
                }
            }
        });
    }
}

#[cfg(target_os = "macos")]
mod macos_hook {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::AtomicUsize;

    type CfRunLoopRef = *mut c_void;
    type IoConnect = u32;
    type IoObject = u32;
    type IoNotificationPortRef = *mut c_void;
    type Callback = unsafe extern "C" fn(*mut c_void, IoObject, u32, *mut c_void);

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRunLoopGetCurrent() -> CfRunLoopRef;
        fn CFRunLoopRun();
        fn CFRunLoopStop(rl: CfRunLoopRef);
        fn CFRunLoopAddSource(rl: CfRunLoopRef, source: *mut c_void, mode: *const c_void);
        static kCFRunLoopDefaultMode: *const c_void;
    }

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IORegisterForSystemPower(
            refcon: *mut c_void,
            notify_port: *mut IoNotificationPortRef,
            callback: Callback,
            notifier: *mut IoObject,
        ) -> IoConnect;
        fn IODeregisterForSystemPower(notifier: *mut IoObject) -> i32;
        fn IOServiceClose(connect: IoConnect) -> i32;
        fn IONotificationPortGetRunLoopSource(notify: IoNotificationPortRef) -> *mut c_void;
        fn IONotificationPortDestroy(notify: IoNotificationPortRef);
        fn IOAllowPowerChange(kernel_port: IoConnect, notification_id: isize) -> i32;
    }

    struct Context {
        bus: Arc<SleepEventBus>,
        root_port: AtomicUsize,
    }

    unsafe extern "C" fn power_callback(
        refcon: *mut c_void,
        _service: IoObject,
        message_type: u32,
        message_arg: *mut c_void,
    ) {
        if refcon.is_null() {
            return;
        }
        let ctx = unsafe { &*(refcon as *const Context) };
        if let Some(ev) = decode_macos_powerd_message(message_type) {
            ctx.bus.publish(ev);
        }
        if message_type == K_IO_MESSAGE_CAN_SYSTEM_SLEEP
            || message_type == K_IO_MESSAGE_SYSTEM_WILL_SLEEP
        {
            let port = ctx.root_port.load(Ordering::SeqCst) as IoConnect;
            if port != 0 {
                let _ = unsafe { IOAllowPowerChange(port, message_arg as isize) };
            }
        }
    }

    pub(super) fn spawn(bus: Arc<SleepEventBus>, mut shutdown: watch::Receiver<bool>) {
        let (rl_tx, rl_rx) = std::sync::mpsc::channel::<usize>();
        let _ = std::thread::Builder::new()
            .name("goat2-powerd-sleep".into())
            .spawn(move || unsafe {
                let ctx = Box::new(Context {
                    bus,
                    root_port: AtomicUsize::new(0),
                });
                let ctx_ptr = Box::into_raw(ctx);
                let mut notify_port: IoNotificationPortRef = std::ptr::null_mut();
                let mut notifier: IoObject = 0;
                let root_port = IORegisterForSystemPower(
                    ctx_ptr.cast(),
                    &mut notify_port,
                    power_callback,
                    &mut notifier,
                );
                if root_port != 0 && !notify_port.is_null() {
                    (*ctx_ptr)
                        .root_port
                        .store(root_port as usize, Ordering::SeqCst);
                    let rl = CFRunLoopGetCurrent();
                    let source = IONotificationPortGetRunLoopSource(notify_port);
                    CFRunLoopAddSource(rl, source, kCFRunLoopDefaultMode);
                    let _ = rl_tx.send(rl as usize);
                    CFRunLoopRun();
                    let _ = IODeregisterForSystemPower(&mut notifier);
                    let _ = IOServiceClose(root_port);
                    IONotificationPortDestroy(notify_port);
                } else {
                    let _ = rl_tx.send(0);
                }
                drop(Box::from_raw(ctx_ptr));
            });

        if tokio::runtime::Handle::try_current().is_ok() {
            tokio::spawn(async move {
                let _ = shutdown.changed().await;
                if let Ok(rl_addr) = rl_rx.try_recv()
                    && rl_addr != 0
                {
                    unsafe { CFRunLoopStop(rl_addr as CfRunLoopRef) };
                }
            });
        }
    }
}

#[cfg(windows)]
mod windows_hook {
    use super::*;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        HWND_MESSAGE, MSG, PostMessageW, RegisterClassW, WM_CLOSE, WM_POWERBROADCAST, WNDCLASSW,
    };

    static ACTIVE_BUS: OnceLock<Mutex<Option<Arc<SleepEventBus>>>> = OnceLock::new();

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_POWERBROADCAST
            && let Some(ev) = decode_windows_power_broadcast(wparam)
            && let Some(lock) = ACTIVE_BUS.get()
            && let Ok(guard) = lock.lock()
            && let Some(bus) = guard.as_ref()
        {
            bus.publish(ev);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub(super) fn spawn(bus: Arc<SleepEventBus>, mut shutdown: watch::Receiver<bool>) {
        let cell = ACTIVE_BUS.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = cell.lock() {
            *guard = Some(bus);
        }
        let (hwnd_tx, hwnd_rx) = std::sync::mpsc::channel::<usize>();
        let _ = std::thread::Builder::new()
            .name("goat2-win-power".into())
            .spawn(move || unsafe {
                let class_name: Vec<u16> = "GOAT2PowerMonitorClass\0".encode_utf16().collect();
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wnd_proc),
                    lpszClassName: class_name.as_ptr(),
                    ..std::mem::zeroed()
                };
                let _ = RegisterClassW(&wc);
                let hwnd = CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    class_name.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                );
                let _ = hwnd_tx.send(hwnd as usize);
                if hwnd.is_null() {
                    return;
                }
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, hwnd, 0, 0) > 0 {
                    DispatchMessageW(&msg);
                }
                let _ = DestroyWindow(hwnd);
            });

        if tokio::runtime::Handle::try_current().is_ok() {
            tokio::spawn(async move {
                let _ = shutdown.changed().await;
                if let Ok(addr) = hwnd_rx.try_recv()
                    && addr != 0
                {
                    unsafe { PostMessageW(addr as HWND, WM_CLOSE, 0, 0) };
                }
            });
        }
    }
}
