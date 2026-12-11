//! Linux clipboard change counters (Wayland data-control + X11 XFixes).
//!
//! Never reads clipboard contents: only counts selection-owner change notifications so same-cell
//! clipboard ownership works on Linux X11, XWayland, and Wayland compositors exposing
//! `ext_data_control_manager_v1` or `zwlr_data_control_manager_v1`. Every unavailable, headless,
//! or disconnected path fails closed with `None`.

#[cfg(any(target_os = "linux", all(unix, test)))]
pub(super) mod wayland_wire {
    use std::io::{self, Read, Write};
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    pub(super) const WL_DISPLAY_ID: u32 = 1;
    pub(super) const WL_REGISTRY_ID: u32 = 2;
    pub(super) const WL_SYNC_CB_ID: u32 = 3;
    pub(super) const WL_SEAT_ID: u32 = 4;
    pub(super) const DATA_CONTROL_MGR_ID: u32 = 5;
    pub(super) const DATA_CONTROL_DEV_ID: u32 = 6;
    pub(super) const WL_SYNC_AFTER_BIND_ID: u32 = 7;

    pub(super) fn encode_msg(object_id: u32, opcode: u16, payload: &[u8]) -> Option<Vec<u8>> {
        let total = 8usize.checked_add(payload.len())?;
        if total > u16::MAX as usize || !total.is_multiple_of(4) {
            return None;
        }
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&object_id.to_ne_bytes());
        let size_op = ((total as u32) << 16) | u32::from(opcode);
        out.extend_from_slice(&size_op.to_ne_bytes());
        out.extend_from_slice(payload);
        Some(out)
    }

    pub(super) fn encode_wl_string(text: &str) -> Vec<u8> {
        let len_with_nul = text.len() + 1;
        let padded = (len_with_nul + 3) & !3;
        let mut out = Vec::with_capacity(4 + padded);
        out.extend_from_slice(&(len_with_nul as u32).to_ne_bytes());
        out.extend_from_slice(text.as_bytes());
        out.push(0);
        out.resize(4 + padded, 0);
        out
    }

    pub(super) fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
        let slice = bytes.get(offset..offset + 4)?;
        let arr: [u8; 4] = slice.try_into().ok()?;
        Some(u32::from_ne_bytes(arr))
    }

    pub(super) fn read_wl_string(bytes: &[u8], offset: usize) -> Option<(String, usize)> {
        let len = read_u32(bytes, offset)? as usize;
        if len == 0 {
            return None;
        }
        let start = offset + 4;
        let end = start.checked_add(len)?;
        let raw = bytes.get(start..end)?;
        let text = std::str::from_utf8(raw.strip_suffix(&[0]).unwrap_or(raw))
            .ok()?
            .to_owned();
        let padded = (len + 3) & !3;
        Some((text, start.checked_add(padded)?))
    }

    pub(super) fn read_next_event(stream: &mut UnixStream) -> io::Result<(u32, u16, Vec<u8>)> {
        let mut header = [0u8; 8];
        stream.read_exact(&mut header)?;
        let object_id = u32::from_ne_bytes([header[0], header[1], header[2], header[3]]);
        let size_op = u32::from_ne_bytes([header[4], header[5], header[6], header[7]]);
        let total = (size_op >> 16) as usize;
        let opcode = (size_op & 0xffff) as u16;
        if total < 8 || !total.is_multiple_of(4) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "malformed wayland message header",
            ));
        }
        let mut payload = vec![0u8; total - 8];
        if !payload.is_empty() {
            stream.read_exact(&mut payload)?;
        }
        Ok((object_id, opcode, payload))
    }

    fn send_msg(
        stream: &mut UnixStream,
        object_id: u32,
        opcode: u16,
        payload: &[u8],
    ) -> io::Result<()> {
        let Some(buf) = encode_msg(object_id, opcode, payload) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "wayland message too large",
            ));
        };
        stream.write_all(&buf)
    }

    /// Performs the `wl_display` -> `wl_registry` -> `ext_data_control_manager_v1` /
    /// `zwlr_data_control_manager_v1` handshake over an already-connected Wayland socket,
    /// returning the bound stream once the initial selection state has been delivered.
    pub(super) fn handshake_and_bind(mut stream: UnixStream) -> Option<UnixStream> {
        stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .ok()?;

        // wl_display.get_registry(id = WL_REGISTRY_ID) [opcode 1]
        send_msg(&mut stream, WL_DISPLAY_ID, 1, &WL_REGISTRY_ID.to_ne_bytes()).ok()?;
        // wl_display.sync(callback = WL_SYNC_CB_ID) [opcode 0]
        send_msg(&mut stream, WL_DISPLAY_ID, 0, &WL_SYNC_CB_ID.to_ne_bytes()).ok()?;

        let mut seat: Option<(u32, u32)> = None;
        let mut ext_mgr: Option<(u32, u32)> = None;
        let mut wlr_mgr: Option<(u32, u32)> = None;

        loop {
            let (obj, op, payload) = read_next_event(&mut stream).ok()?;
            if obj == WL_DISPLAY_ID && op == 0 {
                return None;
            }
            if obj == WL_REGISTRY_ID && op == 0 {
                let name = read_u32(&payload, 0)?;
                let (iface, next) = read_wl_string(&payload, 4)?;
                let version = read_u32(&payload, next)?;
                match iface.as_str() {
                    "wl_seat" if seat.is_none() => seat = Some((name, version.min(1))),
                    "ext_data_control_manager_v1" if ext_mgr.is_none() => {
                        ext_mgr = Some((name, version.min(1)));
                    }
                    "zwlr_data_control_manager_v1" if wlr_mgr.is_none() => {
                        wlr_mgr = Some((name, version.min(2)));
                    }
                    _ => {}
                }
            } else if obj == WL_SYNC_CB_ID && op == 0 {
                break;
            }
        }

        let (seat_name, seat_ver) = seat?;
        let (mgr_iface, mgr_name, mgr_ver) = if let Some((n, v)) = ext_mgr {
            ("ext_data_control_manager_v1", n, v)
        } else if let Some((n, v)) = wlr_mgr {
            ("zwlr_data_control_manager_v1", n, v)
        } else {
            return None;
        };

        // wl_registry.bind(name, interface, version, id) [opcode 0]
        let bind_payload = |name: u32, iface: &str, ver: u32, new_id: u32| {
            let mut p = Vec::new();
            p.extend_from_slice(&name.to_ne_bytes());
            p.extend_from_slice(&encode_wl_string(iface));
            p.extend_from_slice(&ver.to_ne_bytes());
            p.extend_from_slice(&new_id.to_ne_bytes());
            p
        };
        send_msg(
            &mut stream,
            WL_REGISTRY_ID,
            0,
            &bind_payload(seat_name, "wl_seat", seat_ver, WL_SEAT_ID),
        )
        .ok()?;
        send_msg(
            &mut stream,
            WL_REGISTRY_ID,
            0,
            &bind_payload(mgr_name, mgr_iface, mgr_ver, DATA_CONTROL_MGR_ID),
        )
        .ok()?;
        // *_data_control_manager_v1.get_data_device(id = DATA_CONTROL_DEV_ID, seat = WL_SEAT_ID) [opcode 1]
        let mut dev_payload = Vec::with_capacity(8);
        dev_payload.extend_from_slice(&DATA_CONTROL_DEV_ID.to_ne_bytes());
        dev_payload.extend_from_slice(&WL_SEAT_ID.to_ne_bytes());
        send_msg(&mut stream, DATA_CONTROL_MGR_ID, 1, &dev_payload).ok()?;
        // Flush initial selection offer via sync roundtrip before reporting ready.
        send_msg(
            &mut stream,
            WL_DISPLAY_ID,
            0,
            &WL_SYNC_AFTER_BIND_ID.to_ne_bytes(),
        )
        .ok()?;

        loop {
            let (obj, op, payload) = read_next_event(&mut stream).ok()?;
            if obj == WL_DISPLAY_ID && op == 0 {
                return None;
            }
            if obj == DATA_CONTROL_DEV_ID {
                if op == 0 {
                    // data_offer(id): immediately destroy unused offer so server IDs never leak.
                    if let Some(offer_id) = read_u32(&payload, 0) {
                        let _ = send_msg(&mut stream, offer_id, 1, &[]);
                    }
                } else if op == 2 {
                    // finished
                    return None;
                }
            } else if obj == WL_SYNC_AFTER_BIND_ID && op == 0 {
                break;
            }
        }

        // Clear timeout for long-lived blocking event read.
        stream.set_read_timeout(None).ok()?;
        Some(stream)
    }

    pub(super) type SyncWaiter = Arc<Mutex<Option<(u32, mpsc::SyncSender<Option<i64>>)>>>;

    /// Handle to a running Wayland data-control watcher that performs a synchronous
    /// `wl_display.sync` round-trip before returning the clipboard selection counter so no
    /// pending compositor selection event can be missed.
    pub(super) struct WaylandSyncClient {
        write_stream: Arc<Mutex<UnixStream>>,
        inflight: SyncWaiter,
        sync_lock: Mutex<()>,
        next_cb_id: AtomicU32,
        alive: Arc<AtomicBool>,
    }

    impl WaylandSyncClient {
        pub(super) fn spawn(bound: UnixStream, initial: i64) -> Option<Self> {
            let writer = bound.try_clone().ok()?;
            let write_stream = Arc::new(Mutex::new(writer));
            let inflight: SyncWaiter = Arc::new(Mutex::new(None));
            let counter = Arc::new(AtomicI64::new(initial));
            let alive = Arc::new(AtomicBool::new(true));

            let loop_writer = write_stream.clone();
            let loop_inflight = inflight.clone();
            let loop_alive = alive.clone();
            std::thread::Builder::new()
                .name("cua-clipboard-wayland".into())
                .spawn(move || {
                    run_event_loop(bound, loop_writer, loop_inflight, counter, loop_alive);
                })
                .ok()?;

            Some(Self {
                write_stream,
                inflight,
                sync_lock: Mutex::new(()),
                next_cb_id: AtomicU32::new(100),
                alive,
            })
        }

        pub(super) fn sync_count(&self, timeout: Duration) -> Option<i64> {
            if !self.alive.load(Ordering::Acquire) {
                return None;
            }
            let _serial = self.sync_lock.lock().unwrap_or_else(|e| e.into_inner());
            if !self.alive.load(Ordering::Acquire) {
                return None;
            }
            let cb_id = self
                .next_cb_id
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                    Some(if cur >= 0x00FF_FF00 { 100 } else { cur + 1 })
                })
                .unwrap_or(100);
            let (tx, rx) = mpsc::sync_channel::<Option<i64>>(1);
            {
                let mut slot = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
                *slot = Some((cb_id, tx));
            }
            let write_ok = {
                let mut stream = self.write_stream.lock().unwrap_or_else(|e| e.into_inner());
                send_msg(&mut stream, WL_DISPLAY_ID, 0, &cb_id.to_ne_bytes()).is_ok()
            };
            if !write_ok {
                let mut slot = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
                *slot = None;
                self.alive.store(false, Ordering::Release);
                self.shutdown_stream();
                return None;
            }
            match rx.recv_timeout(timeout) {
                Ok(Some(val)) => Some(val),
                _ => {
                    let mut slot = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
                    *slot = None;
                    self.alive.store(false, Ordering::Release);
                    self.shutdown_stream();
                    None
                }
            }
        }

        fn shutdown_stream(&self) {
            let stream = self.write_stream.lock().unwrap_or_else(|e| e.into_inner());
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    impl Drop for WaylandSyncClient {
        fn drop(&mut self) {
            self.alive.store(false, Ordering::Release);
            self.shutdown_stream();
        }
    }

    /// Reads selection events from a bound Wayland data-control stream, incrementing `counter` on
    /// every clipboard `selection` event (opcode 1), destroying unused `data_offer` objects
    /// without ever calling `receive`, and answering `wl_callback::done` sync barriers with the
    /// up-to-date counter. Sets `alive = false` when the compositor finishes or drops.
    pub(super) fn run_event_loop(
        mut stream: UnixStream,
        write_stream: Arc<Mutex<UnixStream>>,
        inflight: SyncWaiter,
        counter: Arc<AtomicI64>,
        alive: Arc<AtomicBool>,
    ) {
        while let Ok((obj, op, payload)) = read_next_event(&mut stream) {
            if obj == WL_DISPLAY_ID && op == 0 {
                break;
            }
            if obj == DATA_CONTROL_DEV_ID {
                match op {
                    0 => {
                        // data_offer(id): destroy offer without reading its MIME payload.
                        if let Some(offer_id) = read_u32(&payload, 0) {
                            let mut writer = write_stream.lock().unwrap_or_else(|e| e.into_inner());
                            let _ = send_msg(&mut writer, offer_id, 1, &[]);
                        }
                    }
                    1 => {
                        // selection(id): clipboard owner changed (or cleared when id == 0).
                        counter.fetch_add(1, Ordering::AcqRel);
                    }
                    2 => {
                        // finished: data control device invalidated.
                        break;
                    }
                    _ => {}
                }
            } else if op == 0 {
                let mut slot = inflight.lock().unwrap_or_else(|e| e.into_inner());
                if slot.as_ref().is_some_and(|(cb_id, _)| *cb_id == obj)
                    && let Some((_, tx)) = slot.take()
                {
                    let _ = tx.send(Some(counter.load(Ordering::Acquire)));
                }
            }
        }
        alive.store(false, Ordering::Release);
        if let Some((_, tx)) = inflight.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(None);
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::ffi::{CStr, c_char, c_int, c_ulong, c_void};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use super::wayland_wire;

    const SYNC_TIMEOUT: Duration = Duration::from_millis(250);

    enum ActiveWatcher {
        Wayland(wayland_wire::WaylandSyncClient),
        X11(x11_fixes::X11SyncClient),
    }

    impl ActiveWatcher {
        fn sync_count(&self) -> Option<i64> {
            match self {
                Self::Wayland(w) => w.sync_count(SYNC_TIMEOUT),
                Self::X11(x) => x.sync_count(SYNC_TIMEOUT),
            }
        }
    }

    struct WatcherState {
        watcher: Option<ActiveWatcher>,
        next_epoch: i64,
        last_failed_at: Option<Instant>,
    }

    static WATCHER: OnceLock<Mutex<WatcherState>> = OnceLock::new();
    const RETRY_COOLDOWN: Duration = Duration::from_secs(2);
    const EPOCH_STEP: i64 = 1_000_000;

    fn wayland_socket_path() -> Option<PathBuf> {
        let display = std::env::var("WAYLAND_DISPLAY").ok()?;
        let display = display.trim();
        if display.is_empty() {
            return None;
        }
        let path = PathBuf::from(display);
        if path.is_absolute() {
            Some(path)
        } else {
            let runtime = std::env::var("XDG_RUNTIME_DIR").ok()?;
            if runtime.trim().is_empty() {
                return None;
            }
            Some(PathBuf::from(runtime).join(display))
        }
    }

    fn start_wayland_watcher(initial: i64) -> Option<ActiveWatcher> {
        let socket = wayland_socket_path()?;
        let stream = UnixStream::connect(socket).ok()?;
        let bound = wayland_wire::handshake_and_bind(stream)?;
        wayland_wire::WaylandSyncClient::spawn(bound, initial).map(ActiveWatcher::Wayland)
    }

    mod x11_fixes {
        use super::*;

        type Display = c_void;
        type Window = c_ulong;
        type Atom = c_ulong;
        type IoExitHandler = unsafe extern "C" fn(*mut Display, *mut c_void);
        type IoErrorHandler = unsafe extern "C" fn(*mut Display) -> c_int;
        type InitThreads = unsafe extern "C" fn() -> c_int;
        type OpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut Display;
        type CloseDisplay = unsafe extern "C" fn(*mut Display) -> c_int;
        type DefaultRoot = unsafe extern "C" fn(*mut Display) -> Window;
        type SetIoExit = unsafe extern "C" fn(*mut Display, Option<IoExitHandler>, *mut c_void);
        type SetIoError = unsafe extern "C" fn(Option<IoErrorHandler>) -> Option<IoErrorHandler>;
        type InternAtom = unsafe extern "C" fn(*mut Display, *const c_char, c_int) -> Atom;
        type ConnectionNumber = unsafe extern "C" fn(*mut Display) -> c_int;
        type Pending = unsafe extern "C" fn(*mut Display) -> c_int;
        type NextEvent = unsafe extern "C" fn(*mut Display, *mut c_void) -> c_int;
        type Flush = unsafe extern "C" fn(*mut Display) -> c_int;
        type Sync = unsafe extern "C" fn(*mut Display, c_int) -> c_int;
        type XFixesQueryExtension =
            unsafe extern "C" fn(*mut Display, *mut c_int, *mut c_int) -> c_int;
        type XFixesSelectSelectionInput = unsafe extern "C" fn(*mut Display, Window, Atom, c_ulong);

        const XFIXES_SELECTION_NOTIFY_MASK: c_ulong = 0x7;

        pub(super) struct X11SyncClient {
            wake_fd: Arc<OwnedFd>,
            sync_tx: Mutex<mpsc::SyncSender<mpsc::SyncSender<Option<i64>>>>,
            sync_lock: Mutex<()>,
            alive: Arc<AtomicBool>,
        }

        impl X11SyncClient {
            pub(super) fn sync_count(&self, timeout: Duration) -> Option<i64> {
                if !self.alive.load(Ordering::Acquire) {
                    return None;
                }
                let _serial = self.sync_lock.lock().unwrap_or_else(|e| e.into_inner());
                if !self.alive.load(Ordering::Acquire) {
                    return None;
                }
                let (reply_tx, reply_rx) = mpsc::sync_channel::<Option<i64>>(1);
                {
                    let tx = self.sync_tx.lock().unwrap_or_else(|e| e.into_inner());
                    if tx.send(reply_tx).is_err() {
                        self.alive.store(false, Ordering::Release);
                        return None;
                    }
                }
                let one: u64 = 1;
                let wrote = unsafe {
                    libc::write(
                        self.wake_fd.as_raw_fd(),
                        (&one as *const u64).cast::<c_void>(),
                        std::mem::size_of::<u64>(),
                    )
                };
                if wrote < 0 {
                    self.alive.store(false, Ordering::Release);
                    return None;
                }
                match reply_rx.recv_timeout(timeout) {
                    Ok(Some(val)) => Some(val),
                    _ => {
                        self.alive.store(false, Ordering::Release);
                        None
                    }
                }
            }
        }

        impl Drop for X11SyncClient {
            fn drop(&mut self) {
                self.alive.store(false, Ordering::Release);
                let one: u64 = 1;
                let _ = unsafe {
                    libc::write(
                        self.wake_fd.as_raw_fd(),
                        (&one as *const u64).cast::<c_void>(),
                        std::mem::size_of::<u64>(),
                    )
                };
            }
        }

        #[repr(C)]
        struct XEventBuf {
            event_type: c_int,
            _pad: [c_ulong; 23],
        }

        struct Lib {
            open_display: OpenDisplay,
            close_display: CloseDisplay,
            default_root: DefaultRoot,
            set_io_exit: SetIoExit,
            intern_atom: InternAtom,
            connection_number: ConnectionNumber,
            pending: Pending,
            next_event: NextEvent,
            flush: Flush,
            sync: Sync,
            fixes_query: XFixesQueryExtension,
            fixes_select: XFixesSelectSelectionInput,
        }

        static XLIB_INIT: OnceLock<bool> = OnceLock::new();
        static OUR_DISPLAYS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
        static PREV_IO_ERR: OnceLock<Option<IoErrorHandler>> = OnceLock::new();

        unsafe extern "C" fn io_error(display: *mut Display) -> c_int {
            let ours = OUR_DISPLAYS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&(display as usize));
            match PREV_IO_ERR.get().copied().flatten() {
                Some(prev) if !ours => unsafe { prev(display) },
                _ => 0,
            }
        }

        unsafe extern "C" fn connection_lost(_display: *mut Display, flag: *mut c_void) {
            unsafe { (*flag.cast::<AtomicBool>()).store(true, Ordering::Release) };
        }

        fn dlopen(name: &CStr) -> Option<*mut c_void> {
            let h = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            (!h.is_null()).then_some(h)
        }

        fn dlsym(handle: *mut c_void, name: &CStr) -> Option<*mut c_void> {
            let s = unsafe { libc::dlsym(handle, name.as_ptr()) };
            (!s.is_null()).then_some(s)
        }

        impl Lib {
            fn load() -> Option<Self> {
                let x11 = dlopen(c"libX11.so.6")?;
                let fixes = dlopen(c"libXfixes.so.3")?;
                let init_threads = dlsym(x11, c"XInitThreads")?;
                let set_io_error = dlsym(x11, c"XSetIOErrorHandler")?;
                let open_display = dlsym(x11, c"XOpenDisplay")?;
                let close_display = dlsym(x11, c"XCloseDisplay")?;
                let default_root = dlsym(x11, c"XDefaultRootWindow")?;
                let set_io_exit = dlsym(x11, c"XSetIOErrorExitHandler")?;
                let intern_atom = dlsym(x11, c"XInternAtom")?;
                let connection_number = dlsym(x11, c"XConnectionNumber")?;
                let pending = dlsym(x11, c"XPending")?;
                let next_event = dlsym(x11, c"XNextEvent")?;
                let flush = dlsym(x11, c"XFlush")?;
                let sync = dlsym(x11, c"XSync")?;
                let fixes_query = dlsym(fixes, c"XFixesQueryExtension")?;
                let fixes_select = dlsym(fixes, c"XFixesSelectSelectionInput")?;
                unsafe {
                    let ok = *XLIB_INIT.get_or_init(|| {
                        let init: InitThreads = std::mem::transmute(init_threads);
                        let set: SetIoError = std::mem::transmute(set_io_error);
                        let threads = init() != 0;
                        PREV_IO_ERR.get_or_init(|| set(Some(io_error)));
                        threads
                    });
                    if !ok {
                        return None;
                    }
                    Some(Self {
                        open_display: std::mem::transmute::<*mut c_void, OpenDisplay>(open_display),
                        close_display: std::mem::transmute::<*mut c_void, CloseDisplay>(
                            close_display,
                        ),
                        default_root: std::mem::transmute::<*mut c_void, DefaultRoot>(default_root),
                        set_io_exit: std::mem::transmute::<*mut c_void, SetIoExit>(set_io_exit),
                        intern_atom: std::mem::transmute::<*mut c_void, InternAtom>(intern_atom),
                        connection_number: std::mem::transmute::<*mut c_void, ConnectionNumber>(
                            connection_number,
                        ),
                        pending: std::mem::transmute::<*mut c_void, Pending>(pending),
                        next_event: std::mem::transmute::<*mut c_void, NextEvent>(next_event),
                        flush: std::mem::transmute::<*mut c_void, Flush>(flush),
                        sync: std::mem::transmute::<*mut c_void, Sync>(sync),
                        fixes_query: std::mem::transmute::<*mut c_void, XFixesQueryExtension>(
                            fixes_query,
                        ),
                        fixes_select: std::mem::transmute::<*mut c_void, XFixesSelectSelectionInput>(
                            fixes_select,
                        ),
                    })
                }
            }
        }

        pub(super) fn start(initial: i64) -> Option<ActiveWatcher> {
            let has_display = std::env::var("DISPLAY")
                .ok()
                .is_some_and(|v| !v.trim().is_empty());
            if !has_display {
                return None;
            }
            let lib = Lib::load()?;
            let raw_wake_fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
            if raw_wake_fd < 0 {
                return None;
            }
            // SAFETY: raw_wake_fd is a freshly created, non-negative eventfd owned exclusively here.
            let wake_fd = Arc::new(unsafe { OwnedFd::from_raw_fd(raw_wake_fd) });
            let thread_wake_fd = wake_fd.clone();
            let counter = Arc::new(AtomicI64::new(initial));
            let alive = Arc::new(AtomicBool::new(true));
            let thread_counter = counter.clone();
            let thread_alive = alive.clone();
            let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(0);
            let (sync_tx, sync_rx) = mpsc::sync_channel::<mpsc::SyncSender<Option<i64>>>(4);
            let spawned = std::thread::Builder::new()
                .name("cua-clipboard-x11".into())
                .spawn(move || {
                    let display = unsafe { (lib.open_display)(std::ptr::null()) };
                    if display.is_null() {
                        let _ = ready_tx.send(false);
                        thread_alive.store(false, Ordering::Release);
                        return;
                    }
                    OUR_DISPLAYS
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(display as usize);
                    let lost = Box::into_raw(Box::new(AtomicBool::new(false)));
                    unsafe {
                        (lib.set_io_exit)(display, Some(connection_lost), lost.cast());
                    }
                    let mut event_base: c_int = 0;
                    let mut error_base: c_int = 0;
                    let has_fixes = unsafe {
                        (lib.fixes_query)(display, &mut event_base, &mut error_base) != 0
                    };
                    let clipboard = unsafe { (lib.intern_atom)(display, c"CLIPBOARD".as_ptr(), 0) };
                    let root = unsafe { (lib.default_root)(display) };
                    let io_lost = unsafe { (*lost).load(Ordering::Acquire) };
                    if !has_fixes || clipboard == 0 || io_lost {
                        let _ = ready_tx.send(false);
                        thread_alive.store(false, Ordering::Release);
                        OUR_DISPLAYS
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .retain(|d| *d != display as usize);
                        if !io_lost {
                            unsafe {
                                (lib.close_display)(display);
                                drop(Box::from_raw(lost));
                            }
                        }
                        return;
                    }
                    unsafe {
                        (lib.fixes_select)(display, root, clipboard, XFIXES_SELECTION_NOTIFY_MASK);
                        (lib.flush)(display);
                    }
                    if ready_tx.send(true).is_err() {
                        thread_alive.store(false, Ordering::Release);
                        unsafe {
                            (lib.close_display)(display);
                            drop(Box::from_raw(lost));
                        }
                        return;
                    }
                    let fd = unsafe { (lib.connection_number)(display) };
                    let wake_raw = thread_wake_fd.as_raw_fd();
                    let mut pfds = [
                        libc::pollfd {
                            fd,
                            events: libc::POLLIN,
                            revents: 0,
                        },
                        libc::pollfd {
                            fd: wake_raw,
                            events: libc::POLLIN,
                            revents: 0,
                        },
                    ];
                    let drain_events = |display: *mut Display, lost: *const AtomicBool| {
                        while unsafe { (lib.pending)(display) } > 0 {
                            let mut ev = XEventBuf {
                                event_type: 0,
                                _pad: [0; 23],
                            };
                            unsafe {
                                (lib.next_event)(display, (&mut ev as *mut XEventBuf).cast());
                            }
                            if unsafe { (*lost).load(Ordering::Acquire) } {
                                return false;
                            }
                            if ev.event_type == event_base {
                                thread_counter.fetch_add(1, Ordering::AcqRel);
                            }
                        }
                        !unsafe { (*lost).load(Ordering::Acquire) }
                    };
                    loop {
                        if !thread_alive.load(Ordering::Acquire)
                            || unsafe { (*lost).load(Ordering::Acquire) }
                        {
                            break;
                        }
                        if !drain_events(display, lost) {
                            break;
                        }
                        let mut sync_failed = false;
                        while let Ok(reply_tx) = sync_rx.try_recv() {
                            unsafe {
                                (lib.sync)(display, 0);
                            }
                            if !drain_events(display, lost) {
                                let _ = reply_tx.send(None);
                                sync_failed = true;
                                break;
                            }
                            let _ = reply_tx.send(Some(thread_counter.load(Ordering::Acquire)));
                        }
                        if sync_failed || !thread_alive.load(Ordering::Acquire) {
                            break;
                        }
                        pfds[0].revents = 0;
                        pfds[1].revents = 0;
                        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, 250) };
                        if rc < 0 {
                            let err = std::io::Error::last_os_error();
                            if err.kind() != std::io::ErrorKind::Interrupted {
                                break;
                            }
                        }
                        if (pfds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0
                        {
                            break;
                        }
                        if (pfds[1].revents & libc::POLLIN) != 0 {
                            let mut buf: u64 = 0;
                            let _ = unsafe {
                                libc::read(
                                    wake_raw,
                                    (&mut buf as *mut u64).cast::<c_void>(),
                                    std::mem::size_of::<u64>(),
                                )
                            };
                        }
                    }
                    thread_alive.store(false, Ordering::Release);
                    while let Ok(reply_tx) = sync_rx.try_recv() {
                        let _ = reply_tx.send(None);
                    }
                    OUR_DISPLAYS
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .retain(|d| *d != display as usize);
                    if !unsafe { (*lost).load(Ordering::Acquire) } {
                        unsafe {
                            (lib.close_display)(display);
                            drop(Box::from_raw(lost));
                        }
                    }
                });
            if spawned.is_err() {
                return None;
            }
            match ready_rx.recv_timeout(Duration::from_secs(2)) {
                Ok(true) => Some(ActiveWatcher::X11(X11SyncClient {
                    wake_fd,
                    sync_tx: Mutex::new(sync_tx),
                    sync_lock: Mutex::new(()),
                    alive,
                })),
                _ => {
                    alive.store(false, Ordering::Release);
                    None
                }
            }
        }
    }

    pub(in crate::cua::desktop::clipboard_owner) fn system_change_count() -> Option<i64> {
        let state = WATCHER.get_or_init(|| {
            Mutex::new(WatcherState {
                watcher: None,
                next_epoch: 1,
                last_failed_at: None,
            })
        });
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(active) = guard.watcher.as_ref() {
            if let Some(count) = active.sync_count() {
                return Some(count);
            }
            guard.watcher = None;
            guard.next_epoch = guard.next_epoch.saturating_add(EPOCH_STEP);
        }
        if guard
            .last_failed_at
            .is_some_and(|at| at.elapsed() < RETRY_COOLDOWN)
        {
            return None;
        }
        let initial = guard.next_epoch;
        let started = start_wayland_watcher(initial).or_else(|| x11_fixes::start(initial));
        match started {
            Some(active) => {
                if let Some(value) = active.sync_count() {
                    guard.watcher = Some(active);
                    guard.last_failed_at = None;
                    Some(value)
                } else {
                    guard.next_epoch = guard.next_epoch.saturating_add(EPOCH_STEP);
                    guard.last_failed_at = Some(Instant::now());
                    None
                }
            }
            None => {
                guard.last_failed_at = Some(Instant::now());
                None
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn system_change_count() -> Option<i64> {
    platform::system_change_count()
}

#[cfg(all(unix, test))]
mod tests {
    use super::wayland_wire::*;
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::time::Duration;

    fn send(stream: &mut UnixStream, obj: u32, op: u16, payload: &[u8]) {
        let msg = encode_msg(obj, op, payload).unwrap();
        stream.write_all(&msg).unwrap();
    }

    #[test]
    fn wayland_data_control_counts_selection_events_without_calling_receive() {
        let (client_sock, mut server_sock) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            // 1. Expect wl_display.get_registry + wl_display.sync
            let (obj1, op1, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((obj1, op1), (WL_DISPLAY_ID, 1));
            let (obj2, op2, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((obj2, op2), (WL_DISPLAY_ID, 0));

            // 2. Advertise wl_seat and ext_data_control_manager_v1, then sync done.
            let mut seat_global = Vec::new();
            seat_global.extend_from_slice(&10u32.to_ne_bytes());
            seat_global.extend_from_slice(&encode_wl_string("wl_seat"));
            seat_global.extend_from_slice(&7u32.to_ne_bytes());
            send(&mut server_sock, WL_REGISTRY_ID, 0, &seat_global);

            let mut mgr_global = Vec::new();
            mgr_global.extend_from_slice(&11u32.to_ne_bytes());
            mgr_global.extend_from_slice(&encode_wl_string("ext_data_control_manager_v1"));
            mgr_global.extend_from_slice(&1u32.to_ne_bytes());
            send(&mut server_sock, WL_REGISTRY_ID, 0, &mgr_global);

            send(&mut server_sock, WL_SYNC_CB_ID, 0, &0u32.to_ne_bytes());

            // 3. Expect bind seat, bind mgr, get_data_device, sync
            let (b1, bop1, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((b1, bop1), (WL_REGISTRY_ID, 0));
            let (b2, bop2, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((b2, bop2), (WL_REGISTRY_ID, 0));
            let (d1, dop1, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((d1, dop1), (DATA_CONTROL_MGR_ID, 1));
            let (s1, sop1, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((s1, sop1), (WL_DISPLAY_ID, 0));

            send(
                &mut server_sock,
                WL_SYNC_AFTER_BIND_ID,
                0,
                &0u32.to_ne_bytes(),
            );

            // 4. Emit two clipboard selection changes + an unused data_offer (must be destroyed, never received).
            let offer_id: u32 = 0xff00_0001;
            send(
                &mut server_sock,
                DATA_CONTROL_DEV_ID,
                0,
                &offer_id.to_ne_bytes(),
            );
            send(
                &mut server_sock,
                DATA_CONTROL_DEV_ID,
                1,
                &offer_id.to_ne_bytes(),
            );
            let (destroy_obj, destroy_op, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!(destroy_obj, offer_id);
            assert_eq!(
                destroy_op, 1,
                "client must destroy offer (opcode 1) and never call receive (opcode 0)"
            );

            send(
                &mut server_sock,
                DATA_CONTROL_DEV_ID,
                1,
                &0u32.to_ne_bytes(),
            );
            send(&mut server_sock, DATA_CONTROL_DEV_ID, 2, &[]);
        });

        let bound = handshake_and_bind(client_sock).expect("handshake succeeds");
        let writer = Arc::new(std::sync::Mutex::new(bound.try_clone().unwrap()));
        let inflight = Arc::new(std::sync::Mutex::new(None));
        let counter = Arc::new(AtomicI64::new(100));
        let alive = Arc::new(AtomicBool::new(true));
        run_event_loop(bound, writer, inflight, counter.clone(), alive.clone());
        server.join().unwrap();

        assert_eq!(counter.load(Ordering::Acquire), 102);
        assert!(
            !alive.load(Ordering::Acquire),
            "finished event must fail closed"
        );
    }

    #[test]
    fn wayland_sync_flushes_pending_selection_before_returning_count() {
        let (client_sock, mut server_sock) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let _ = read_next_event(&mut server_sock).unwrap();
            let _ = read_next_event(&mut server_sock).unwrap();
            let mut seat_global = Vec::new();
            seat_global.extend_from_slice(&10u32.to_ne_bytes());
            seat_global.extend_from_slice(&encode_wl_string("wl_seat"));
            seat_global.extend_from_slice(&7u32.to_ne_bytes());
            send(&mut server_sock, WL_REGISTRY_ID, 0, &seat_global);
            let mut mgr_global = Vec::new();
            mgr_global.extend_from_slice(&11u32.to_ne_bytes());
            mgr_global.extend_from_slice(&encode_wl_string("ext_data_control_manager_v1"));
            mgr_global.extend_from_slice(&1u32.to_ne_bytes());
            send(&mut server_sock, WL_REGISTRY_ID, 0, &mgr_global);
            send(&mut server_sock, WL_SYNC_CB_ID, 0, &0u32.to_ne_bytes());
            for _ in 0..4 {
                let _ = read_next_event(&mut server_sock).unwrap();
            }
            send(
                &mut server_sock,
                WL_SYNC_AFTER_BIND_ID,
                0,
                &0u32.to_ne_bytes(),
            );

            // Wait for sync request #1, emit a pending external selection right BEFORE answering done.
            let (obj, op, payload) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((obj, op), (WL_DISPLAY_ID, 0));
            let cb_id = read_u32(&payload, 0).unwrap();
            send(
                &mut server_sock,
                DATA_CONTROL_DEV_ID,
                1,
                &0u32.to_ne_bytes(),
            );
            send(&mut server_sock, cb_id, 0, &0u32.to_ne_bytes());

            // Wait for sync request #2, then send finished without done -> must fail closed (None).
            let (obj2, op2, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((obj2, op2), (WL_DISPLAY_ID, 0));
            send(&mut server_sock, DATA_CONTROL_DEV_ID, 2, &[]);
        });

        let bound = handshake_and_bind(client_sock).expect("handshake succeeds");
        let client = WaylandSyncClient::spawn(bound, 50).expect("spawn watcher");
        // Must observe the pending selection event (51), never the stale 50.
        assert_eq!(client.sync_count(Duration::from_secs(1)), Some(51));
        // Compositor finished -> must fail closed as None.
        assert_eq!(client.sync_count(Duration::from_secs(1)), None);
        server.join().unwrap();
    }

    #[test]
    fn wayland_handshake_fails_closed_when_data_control_global_missing() {
        let (client_sock, mut server_sock) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let _ = read_next_event(&mut server_sock);
            let _ = read_next_event(&mut server_sock);
            send(&mut server_sock, WL_SYNC_CB_ID, 0, &0u32.to_ne_bytes());
            std::thread::sleep(Duration::from_millis(10));
        });
        assert!(handshake_and_bind(client_sock).is_none());
        server.join().unwrap();
    }
}
