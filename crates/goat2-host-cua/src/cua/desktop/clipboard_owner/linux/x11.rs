//! Linux X11 XFixes `CLIPBOARD` selection-notify counter watcher.

use std::ffi::{CStr, c_char, c_int, c_ulong, c_void};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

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
type XFixesQueryExtension = unsafe extern "C" fn(*mut Display, *mut c_int, *mut c_int) -> c_int;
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
                close_display: std::mem::transmute::<*mut c_void, CloseDisplay>(close_display),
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
                fixes_query: std::mem::transmute::<*mut c_void, XFixesQueryExtension>(fixes_query),
                fixes_select: std::mem::transmute::<*mut c_void, XFixesSelectSelectionInput>(
                    fixes_select,
                ),
            })
        }
    }
}

pub(super) fn start(initial: i64) -> Option<X11SyncClient> {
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
            let has_fixes =
                unsafe { (lib.fixes_query)(display, &mut event_base, &mut error_base) != 0 };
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
                if (pfds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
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
        Ok(true) => Some(X11SyncClient {
            wake_fd,
            sync_tx: Mutex::new(sync_tx),
            sync_lock: Mutex::new(()),
            alive,
        }),
        _ => {
            alive.store(false, Ordering::Release);
            None
        }
    }
}
