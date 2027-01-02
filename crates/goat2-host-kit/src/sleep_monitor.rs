//! Cross-platform 3-OS system sleep/wake detection hooks (`powerd` / `logind` / `PBT_APMSUSPEND`)
//! and monotonic wake-epoch event bus.
//!
//! Supported native backends:
//! - **macOS (`powerd` / IOKit)**: `IORegisterForSystemPower` + `CFRunLoop` (with `CFRetain` /
//!   `CFRelease` lifetime safety across shutdown) listening for `kIOMessageSystemWillSleep`
//!   (`0xe000_0280`) and `kIOMessageSystemHasPoweredOn` (`0xe000_0300`).
//! - **Linux (`logind`)**: `org.freedesktop.login1.Manager.PrepareForSleep(bool)` D-Bus signal
//!   via `gdbus monitor` (falling back to `dbus-monitor --system` with stateful two-line parsing).
//! - **Windows (`PBT_APMSUSPEND`)**: hidden top-level `WM_POWERBROADCAST` window (never
//!   `HWND_MESSAGE`, which Windows excludes from broadcast power notifications) handling
//!   `PBT_APMSUSPEND` (`0x0004`), `PBT_APMRESUMEAUTOMATIC` (`0x0012`), and
//!   `PBT_APMRESUMESUSPEND` (`0x0007`), with per-window `GWLP_USERDATA` ownership.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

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

/// Process-global shared [`SleepEventBus`] used by host keep-awake and PID wake guards.
pub fn global_sleep_event_bus() -> Arc<SleepEventBus> {
    static BUS: OnceLock<Arc<SleepEventBus>> = OnceLock::new();
    Arc::clone(BUS.get_or_init(|| Arc::new(SleepEventBus::new())))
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

/// Stateful parser for Linux `logind` `PrepareForSleep(bool)` output lines supporting BOTH
/// single-line `gdbus monitor` output and two-line `dbus-monitor --system` output.
#[derive(Debug, Default)]
pub struct LogindLineParser {
    awaiting_dbus_bool: bool,
}

impl LogindLineParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed_line(&mut self, line: &str) -> Option<SystemSleepEvent> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(ev) = parse_logind_prepare_for_sleep_line(trimmed) {
            self.awaiting_dbus_bool = false;
            return Some(ev);
        }
        if trimmed.contains("member=PrepareForSleep") {
            self.awaiting_dbus_bool = true;
            return None;
        }
        if self.awaiting_dbus_bool {
            self.awaiting_dbus_bool = false;
            if trimmed == "boolean true" || trimmed.starts_with("boolean true ") {
                return Some(SystemSleepEvent::WillSleep);
            }
            if trimmed == "boolean false" || trimmed.starts_with("boolean false ") {
                return Some(SystemSleepEvent::DidWake {
                    sleep_duration: None,
                });
            }
        }
        None
    }
}

/// Parse one single-line `PrepareForSleep(bool)` output line (`gdbus monitor` or annotated line).
pub fn parse_logind_prepare_for_sleep_line(line: &str) -> Option<SystemSleepEvent> {
    let trimmed = line.trim();
    if trimmed.is_empty() || !trimmed.contains("PrepareForSleep") {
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
#[derive(Debug)]
pub struct SleepEventBus {
    tx: broadcast::Sender<SystemSleepEvent>,
    wake_epoch: AtomicU64,
    sleeping: AtomicBool,
    sleep_started_at: Mutex<Option<SystemTime>>,
    total_slept_ms: AtomicU64,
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
            total_slept_ms: AtomicU64::new(0),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SystemSleepEvent> {
        self.tx.subscribe()
    }

    pub fn wake_epoch(&self) -> u64 {
        self.wake_epoch.load(Ordering::SeqCst)
    }

    pub fn is_sleeping(&self) -> bool {
        self.sleeping.load(Ordering::SeqCst)
    }

    /// Cumulative wall-clock milliseconds spent in system sleep observed by this bus.
    pub fn total_slept_ms(&self) -> u64 {
        self.total_slept_ms.load(Ordering::SeqCst)
    }

    pub fn publish(&self, event: SystemSleepEvent) -> SystemSleepEvent {
        let enriched = match event {
            SystemSleepEvent::WillSleep => {
                self.sleeping.store(true, Ordering::SeqCst);
                if let Ok(mut guard) = self.sleep_started_at.lock() {
                    *guard = Some(SystemTime::now());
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
                    .and_then(|started| SystemTime::now().duration_since(started).ok());
                let effective = sleep_duration.or(measured);
                if let Some(dur) = effective {
                    let ms = u64::try_from(dur.as_millis()).unwrap_or(u64::MAX);
                    self.total_slept_ms.fetch_add(ms, Ordering::SeqCst);
                }
                self.wake_epoch.fetch_add(1, Ordering::SeqCst);
                SystemSleepEvent::DidWake {
                    sleep_duration: effective,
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

    fn spawn_monitor_cmd(program: &str, args: &[&str]) -> std::io::Result<tokio::process::Child> {
        let program = goat2_engine_api::vault_fence::program::unchangeable(program)?;
        let mut cmd = Command::new(program);
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
    }

    pub(super) fn spawn(bus: Arc<SleepEventBus>, mut shutdown: watch::Receiver<bool>) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        tokio::spawn(async move {
            let child = spawn_monitor_cmd(
                "gdbus",
                &[
                    "monitor",
                    "--system",
                    "--dest",
                    "org.freedesktop.login1",
                    "--object-path",
                    "/org/freedesktop/login1",
                ],
            )
            .or_else(|_| {
                spawn_monitor_cmd(
                    "dbus-monitor",
                    &[
                        "--system",
                        "type='signal',interface='org.freedesktop.login1.Manager',member='PrepareForSleep'",
                    ],
                )
            });
            let Ok(mut child) = child else {
                tracing::debug!("logind sleep monitor unavailable (gdbus and dbus-monitor absent)");
                return;
            };
            let Some(stdout) = child.stdout.take() else {
                return;
            };
            let mut lines = BufReader::new(stdout).lines();
            let mut parser = LogindLineParser::new();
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
                                if let Some(ev) = parser.feed_line(&text) {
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
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    type CfRunLoopRef = *mut c_void;
    type IoConnect = u32;
    type IoObject = u32;
    type IoNotificationPortRef = *mut c_void;
    type Callback = unsafe extern "C" fn(*mut c_void, IoObject, u32, *mut c_void);

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRetain(cf: *const c_void) -> *const c_void;
        fn CFRelease(cf: *const c_void);
        fn CFRunLoopGetCurrent() -> CfRunLoopRef;
        fn CFRunLoopRunInMode(
            mode: *const c_void,
            seconds: f64,
            return_after_source_handled: u8,
        ) -> i32;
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
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let (rl_tx, rl_rx) = tokio::sync::oneshot::channel::<usize>();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_flag_thread = Arc::clone(&stop_flag);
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
                    // Retain the runloop for the async stopper task so CFRunLoopStop never UAFs.
                    let retained = CFRetain(rl.cast());
                    if rl_tx.send(retained as usize).is_err() {
                        CFRelease(retained);
                    } else {
                        // Bounded mode-loop closes the pre-entry shutdown race where
                        // `CFRunLoopStop` fires before `CFRunLoopRun` starts.
                        while !stop_flag_thread.load(Ordering::SeqCst) {
                            let _ = CFRunLoopRunInMode(kCFRunLoopDefaultMode, 1.0, 0);
                        }
                    }
                    let _ = IODeregisterForSystemPower(&mut notifier);
                    let _ = IOServiceClose(root_port);
                    IONotificationPortDestroy(notify_port);
                } else {
                    let _ = rl_tx.send(0);
                }
                drop(Box::from_raw(ctx_ptr));
            });

        tokio::spawn(async move {
            let Ok(rl_addr) = rl_rx.await else {
                return;
            };
            if rl_addr == 0 {
                return;
            }
            if !*shutdown.borrow() {
                let _ = shutdown.changed().await;
            }
            stop_flag.store(true, Ordering::SeqCst);
            unsafe {
                CFRunLoopStop(rl_addr as CfRunLoopRef);
                CFRelease(rl_addr as *const c_void);
            }
        });
    }
}

#[cfg(windows)]
mod windows_hook {
    use super::*;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
        GetMessageW, GetWindowLongPtrW, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
        SetWindowLongPtrW, WM_CLOSE, WM_DESTROY, WM_NCDESTROY, WM_POWERBROADCAST, WNDCLASSW,
        WS_OVERLAPPED,
    };

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_POWERBROADCAST => {
                let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const SleepEventBus;
                if !ptr.is_null()
                    && let Some(ev) = decode_windows_power_broadcast(wparam)
                {
                    let bus = unsafe { &*ptr };
                    bus.publish(ev);
                }
                1
            }
            WM_CLOSE => {
                unsafe { DestroyWindow(hwnd) };
                0
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                0
            }
            WM_NCDESTROY => {
                let ptr =
                    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *const SleepEventBus;
                if !ptr.is_null() {
                    // SAFETY: balances `Arc::into_raw` stored when creating this window.
                    drop(unsafe { Arc::from_raw(ptr) });
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    pub(super) fn spawn(bus: Arc<SleepEventBus>, mut shutdown: watch::Receiver<bool>) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let (hwnd_tx, hwnd_rx) = tokio::sync::oneshot::channel::<usize>();
        let _ = std::thread::Builder::new()
            .name("goat2-win-power".into())
            .spawn(move || unsafe {
                let class_name: Vec<u16> = "GOAT2PowerMonitorTopWindow\0".encode_utf16().collect();
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wnd_proc),
                    lpszClassName: class_name.as_ptr(),
                    ..std::mem::zeroed()
                };
                let _ = RegisterClassW(&wc);
                // Top-level hidden window (NOT HWND_MESSAGE): Windows delivers broadcast
                // WM_POWERBROADCAST messages only to top-level windows.
                let hwnd = CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    class_name.as_ptr(),
                    WS_OVERLAPPED,
                    0,
                    0,
                    0,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                );
                if hwnd.is_null() {
                    let _ = hwnd_tx.send(0);
                    return;
                }
                let raw_bus = Arc::into_raw(bus);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_bus as isize);
                if hwnd_tx.send(hwnd as usize).is_err() {
                    let _ = DestroyWindow(hwnd);
                    return;
                }
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    DispatchMessageW(&msg);
                }
            });

        tokio::spawn(async move {
            let Ok(addr) = hwnd_rx.await else {
                return;
            };
            if addr == 0 {
                return;
            }
            if !*shutdown.borrow() {
                let _ = shutdown.changed().await;
            }
            unsafe { PostMessageW(addr as HWND, WM_CLOSE, 0, 0) };
        });
    }
}
