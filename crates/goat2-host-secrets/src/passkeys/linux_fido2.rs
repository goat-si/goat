//! Native Linux Desktop Credentials Portal (D-Bus) & dynamically loaded `libfido2.so.1`
//! (>= 1.14) CTAP2 passkey driver.

use super::linux::{
    LinuxPasskeyDriver, LinuxPasskeyTransport, MIN_LIBFIDO2_VERSION, apply_attestation_conveyance,
    map_fido2_error,
};
use super::linux_portal::{
    PORTAL_CACHE_AVAILABLE, PORTAL_CACHE_UNKNOWN, assert_via_portal, has_graphical_desktop_session,
    probe_xdg_credential_portal, register_via_portal,
};
use super::*;
use sha2::{Digest, Sha256};
use std::ffi::{CStr, CString, c_char, c_int};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Instant;
use zeroize::Zeroizing;

const FIDO_OK: c_int = 0;
const COSE_ES256: c_int = -7;
const FIDO_OPT_OMIT: c_int = 0;
const FIDO_OPT_FALSE: c_int = 1;
const FIDO_OPT_TRUE: c_int = 2;
const MAX_FIDO2_DEVICES: usize = 8;
const CANCEL_RETRY_INTERVAL: Duration = Duration::from_millis(25);
const CANCEL_COORDINATOR_MAX_WAIT: Duration = Duration::from_secs(5);

#[repr(C)]
struct FidoDevInfo {
    _private: [u8; 0],
}
#[repr(C)]
struct FidoDev {
    _private: [u8; 0],
}
#[repr(C)]
struct FidoAssert {
    _private: [u8; 0],
}
#[repr(C)]
struct FidoCred {
    _private: [u8; 0],
}

type FnFidoInit = unsafe extern "C" fn(c_int);
type FnDevInfoNew = unsafe extern "C" fn(usize) -> *mut FidoDevInfo;
type FnDevInfoFree = unsafe extern "C" fn(*mut *mut FidoDevInfo, usize);
type FnDevInfoManifest = unsafe extern "C" fn(*mut FidoDevInfo, usize, *mut usize) -> c_int;
type FnDevInfoPtr = unsafe extern "C" fn(*const FidoDevInfo, usize) -> *const FidoDevInfo;
type FnDevInfoPath = unsafe extern "C" fn(*const FidoDevInfo) -> *const c_char;
type FnDevNew = unsafe extern "C" fn() -> *mut FidoDev;
type FnDevOpen = unsafe extern "C" fn(*mut FidoDev, *const c_char) -> c_int;
type FnDevClose = unsafe extern "C" fn(*mut FidoDev) -> c_int;
type FnDevFree = unsafe extern "C" fn(*mut *mut FidoDev);
type FnDevSetTimeout = unsafe extern "C" fn(*mut FidoDev, c_int) -> c_int;
type FnDevCancel = unsafe extern "C" fn(*mut FidoDev) -> c_int;
type FnAssertNew = unsafe extern "C" fn() -> *mut FidoAssert;
type FnAssertFree = unsafe extern "C" fn(*mut *mut FidoAssert);
type FnAssertSetCdHash = unsafe extern "C" fn(*mut FidoAssert, *const u8, usize) -> c_int;
type FnAssertSetRp = unsafe extern "C" fn(*mut FidoAssert, *const c_char) -> c_int;
type FnAssertAllowCred = unsafe extern "C" fn(*mut FidoAssert, *const u8, usize) -> c_int;
type FnAssertSetUp = unsafe extern "C" fn(*mut FidoAssert, c_int) -> c_int;
type FnAssertSetUv = unsafe extern "C" fn(*mut FidoAssert, c_int) -> c_int;
type FnDevGetAssert = unsafe extern "C" fn(*mut FidoDev, *mut FidoAssert, *const c_char) -> c_int;
type FnAssertCount = unsafe extern "C" fn(*const FidoAssert) -> usize;
type FnAssertBytesPtr = unsafe extern "C" fn(*const FidoAssert, usize) -> *const u8;
type FnAssertBytesLen = unsafe extern "C" fn(*const FidoAssert, usize) -> usize;
type FnCredNew = unsafe extern "C" fn() -> *mut FidoCred;
type FnCredFree = unsafe extern "C" fn(*mut *mut FidoCred);
type FnCredSetType = unsafe extern "C" fn(*mut FidoCred, c_int) -> c_int;
type FnCredSetCdHash = unsafe extern "C" fn(*mut FidoCred, *const u8, usize) -> c_int;
type FnCredSetRp = unsafe extern "C" fn(*mut FidoCred, *const c_char, *const c_char) -> c_int;
type FnCredSetUser = unsafe extern "C" fn(
    *mut FidoCred,
    *const u8,
    usize,
    *const c_char,
    *const c_char,
    *const c_char,
) -> c_int;
type FnCredSetRk = unsafe extern "C" fn(*mut FidoCred, c_int) -> c_int;
type FnCredSetUv = unsafe extern "C" fn(*mut FidoCred, c_int) -> c_int;
type FnDevMakeCred = unsafe extern "C" fn(*mut FidoDev, *mut FidoCred, *const c_char) -> c_int;
type FnCredBytesPtr = unsafe extern "C" fn(*const FidoCred) -> *const u8;
type FnCredBytesLen = unsafe extern "C" fn(*const FidoCred) -> usize;
type FnCredFmt = unsafe extern "C" fn(*const FidoCred) -> *const c_char;

struct LibFido2 {
    _library: libloading::Library,
    dev_info_new: FnDevInfoNew,
    dev_info_free: FnDevInfoFree,
    dev_info_manifest: FnDevInfoManifest,
    dev_info_ptr: FnDevInfoPtr,
    dev_info_path: FnDevInfoPath,
    dev_new: FnDevNew,
    dev_open: FnDevOpen,
    dev_close: FnDevClose,
    dev_free: FnDevFree,
    dev_set_timeout: FnDevSetTimeout,
    dev_cancel: Option<FnDevCancel>,
    assert_new: FnAssertNew,
    assert_free: FnAssertFree,
    assert_set_cd_hash: FnAssertSetCdHash,
    assert_set_rp: FnAssertSetRp,
    assert_allow_cred: FnAssertAllowCred,
    assert_set_up: FnAssertSetUp,
    assert_set_uv: FnAssertSetUv,
    dev_get_assert: FnDevGetAssert,
    assert_count: FnAssertCount,
    assert_id_ptr: FnAssertBytesPtr,
    assert_id_len: FnAssertBytesLen,
    assert_authdata_raw_ptr: FnAssertBytesPtr,
    assert_authdata_raw_len: FnAssertBytesLen,
    assert_sig_ptr: FnAssertBytesPtr,
    assert_sig_len: FnAssertBytesLen,
    assert_user_id_ptr: FnAssertBytesPtr,
    assert_user_id_len: FnAssertBytesLen,
    cred_new: FnCredNew,
    cred_free: FnCredFree,
    cred_set_type: FnCredSetType,
    cred_set_cd_hash: FnCredSetCdHash,
    cred_set_rp: FnCredSetRp,
    cred_set_user: FnCredSetUser,
    cred_set_rk: FnCredSetRk,
    cred_set_uv: FnCredSetUv,
    dev_make_cred: FnDevMakeCred,
    cred_id_ptr: FnCredBytesPtr,
    cred_id_len: FnCredBytesLen,
    cred_authdata_raw_ptr: FnCredBytesPtr,
    cred_authdata_raw_len: FnCredBytesLen,
    cred_attstmt_ptr: FnCredBytesPtr,
    cred_attstmt_len: FnCredBytesLen,
    cred_fmt: FnCredFmt,
}

// SAFETY: `libfido2.so.1` symbols are immutable after load and kept alive for `'static`.
unsafe impl Send for LibFido2 {}
// SAFETY: device handles are created per ceremony on a dedicated blocking thread; cancel is synced.
unsafe impl Sync for LibFido2 {}

static LIBFIDO2: OnceLock<Result<LibFido2, String>> = OnceLock::new();

fn load_libfido2() -> Result<&'static LibFido2, &'static str> {
    LIBFIDO2
        .get_or_init(|| {
            // SAFETY: loading standard SONAME `libfido2.so.1` via system dynamic linker.
            let lib = unsafe { libloading::Library::new("libfido2.so.1") }
                .map_err(|_| "libfido2.so.1 is not installed".to_owned())?;
            // SAFETY: symbol names and signatures match libfido2 >= 1.14 C ABI (`fido.h`).
            unsafe {
                let init: libloading::Symbol<'_, FnFidoInit> = lib
                    .get(b"fido_init\0")
                    .map_err(|_| "libfido2.so.1 missing fido_init".to_owned())?;
                init(0);

                macro_rules! sym {
                    ($ty:ty, $name:literal) => {
                        *lib.get::<$ty>($name).map_err(|_| {
                            format!(
                                "libfido2.so.1 missing {}",
                                String::from_utf8_lossy($name).trim_end_matches('\0')
                            )
                        })?
                    };
                }

                let min_ver_err = || {
                    format!(
                        "libfido2.so.1 >= {MIN_LIBFIDO2_VERSION} is required for raw WebAuthn authenticatorData access"
                    )
                };
                let assert_authdata_raw_ptr = *lib
                    .get::<FnAssertBytesPtr>(b"fido_assert_authdata_raw_ptr\0")
                    .map_err(|_| min_ver_err())?;
                let assert_authdata_raw_len = *lib
                    .get::<FnAssertBytesLen>(b"fido_assert_authdata_raw_len\0")
                    .map_err(|_| min_ver_err())?;
                let cred_authdata_raw_ptr = *lib
                    .get::<FnCredBytesPtr>(b"fido_cred_authdata_raw_ptr\0")
                    .map_err(|_| min_ver_err())?;
                let cred_authdata_raw_len = *lib
                    .get::<FnCredBytesLen>(b"fido_cred_authdata_raw_len\0")
                    .map_err(|_| min_ver_err())?;

                Ok(LibFido2 {
                    dev_info_new: sym!(FnDevInfoNew, b"fido_dev_info_new\0"),
                    dev_info_free: sym!(FnDevInfoFree, b"fido_dev_info_free\0"),
                    dev_info_manifest: sym!(FnDevInfoManifest, b"fido_dev_info_manifest\0"),
                    dev_info_ptr: sym!(FnDevInfoPtr, b"fido_dev_info_ptr\0"),
                    dev_info_path: sym!(FnDevInfoPath, b"fido_dev_info_path\0"),
                    dev_new: sym!(FnDevNew, b"fido_dev_new\0"),
                    dev_open: sym!(FnDevOpen, b"fido_dev_open\0"),
                    dev_close: sym!(FnDevClose, b"fido_dev_close\0"),
                    dev_free: sym!(FnDevFree, b"fido_dev_free\0"),
                    dev_set_timeout: sym!(FnDevSetTimeout, b"fido_dev_set_timeout\0"),
                    dev_cancel: lib
                        .get::<FnDevCancel>(b"fido_dev_cancel\0")
                        .ok()
                        .map(|s| *s),
                    assert_new: sym!(FnAssertNew, b"fido_assert_new\0"),
                    assert_free: sym!(FnAssertFree, b"fido_assert_free\0"),
                    assert_set_cd_hash: sym!(
                        FnAssertSetCdHash,
                        b"fido_assert_set_clientdata_hash\0"
                    ),
                    assert_set_rp: sym!(FnAssertSetRp, b"fido_assert_set_rp\0"),
                    assert_allow_cred: sym!(FnAssertAllowCred, b"fido_assert_allow_cred\0"),
                    assert_set_up: sym!(FnAssertSetUp, b"fido_assert_set_up\0"),
                    assert_set_uv: sym!(FnAssertSetUv, b"fido_assert_set_uv\0"),
                    dev_get_assert: sym!(FnDevGetAssert, b"fido_dev_get_assert\0"),
                    assert_count: sym!(FnAssertCount, b"fido_assert_count\0"),
                    assert_id_ptr: sym!(FnAssertBytesPtr, b"fido_assert_id_ptr\0"),
                    assert_id_len: sym!(FnAssertBytesLen, b"fido_assert_id_len\0"),
                    assert_authdata_raw_ptr,
                    assert_authdata_raw_len,
                    assert_sig_ptr: sym!(FnAssertBytesPtr, b"fido_assert_sig_ptr\0"),
                    assert_sig_len: sym!(FnAssertBytesLen, b"fido_assert_sig_len\0"),
                    assert_user_id_ptr: sym!(FnAssertBytesPtr, b"fido_assert_user_id_ptr\0"),
                    assert_user_id_len: sym!(FnAssertBytesLen, b"fido_assert_user_id_len\0"),
                    cred_new: sym!(FnCredNew, b"fido_cred_new\0"),
                    cred_free: sym!(FnCredFree, b"fido_cred_free\0"),
                    cred_set_type: sym!(FnCredSetType, b"fido_cred_set_type\0"),
                    cred_set_cd_hash: sym!(FnCredSetCdHash, b"fido_cred_set_clientdata_hash\0"),
                    cred_set_rp: sym!(FnCredSetRp, b"fido_cred_set_rp\0"),
                    cred_set_user: sym!(FnCredSetUser, b"fido_cred_set_user\0"),
                    cred_set_rk: sym!(FnCredSetRk, b"fido_cred_set_rk\0"),
                    cred_set_uv: sym!(FnCredSetUv, b"fido_cred_set_uv\0"),
                    dev_make_cred: sym!(FnDevMakeCred, b"fido_dev_make_cred\0"),
                    cred_id_ptr: sym!(FnCredBytesPtr, b"fido_cred_id_ptr\0"),
                    cred_id_len: sym!(FnCredBytesLen, b"fido_cred_id_len\0"),
                    cred_authdata_raw_ptr,
                    cred_authdata_raw_len,
                    cred_attstmt_ptr: sym!(FnCredBytesPtr, b"fido_cred_attstmt_ptr\0"),
                    cred_attstmt_len: sym!(FnCredBytesLen, b"fido_cred_attstmt_len\0"),
                    cred_fmt: sym!(FnCredFmt, b"fido_cred_fmt\0"),
                    _library: lib,
                })
            }
        })
        .as_ref()
        .map_err(|err| err.as_str())
}

fn first_fido2_device_path(api: &'static LibFido2) -> Option<CString> {
    // SAFETY: allocates a bounded `fido_dev_info_t` list freed before returning.
    unsafe {
        let mut list = (api.dev_info_new)(MAX_FIDO2_DEVICES);
        if list.is_null() {
            return None;
        }
        let mut found: usize = 0;
        let rc = (api.dev_info_manifest)(list, MAX_FIDO2_DEVICES, &mut found);
        let path = if rc == FIDO_OK && found > 0 {
            let entry = (api.dev_info_ptr)(list, 0);
            if entry.is_null() {
                None
            } else {
                let raw = (api.dev_info_path)(entry);
                if raw.is_null() {
                    None
                } else {
                    Some(CStr::from_ptr(raw).to_owned())
                }
            }
        } else {
            None
        };
        (api.dev_info_free)(&mut list, MAX_FIDO2_DEVICES);
        path
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FidoCancelPhase {
    Pending,
    InFlight(usize),
    AbortedInFlight(usize),
    Cancelled,
    Done,
}

struct FidoCancelInner {
    phase: FidoCancelPhase,
    cancelling: bool,
}

/// Coordinates `fido_dev_cancel` retries across worker startup through native completion while
/// guaranteeing `FidoDevGuard` never closes/frees `FidoDev` while a cancel call is active.
struct FidoCancelSync {
    inner: Mutex<FidoCancelInner>,
    cv: Condvar,
}

impl FidoCancelSync {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(FidoCancelInner {
                phase: FidoCancelPhase::Pending,
                cancelling: false,
            }),
            cv: Condvar::new(),
        })
    }

    fn is_cancelled(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        matches!(
            guard.phase,
            FidoCancelPhase::Cancelled | FidoCancelPhase::AbortedInFlight(_)
        )
    }

    fn enter_in_flight(self: &Arc<Self>, dev_addr: usize) -> Option<FidoInFlightGuard> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.phase != FidoCancelPhase::Pending {
            return None;
        }
        guard.phase = FidoCancelPhase::InFlight(dev_addr);
        Some(FidoInFlightGuard {
            sync: Arc::clone(self),
        })
    }

    fn finish_and_wait_for_cancels(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.phase = FidoCancelPhase::Done;
        self.cv.notify_all();
        while guard.cancelling {
            guard = self.cv.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
    }
}

struct FidoInFlightGuard {
    sync: Arc<FidoCancelSync>,
}

impl Drop for FidoInFlightGuard {
    fn drop(&mut self) {
        let mut guard = self.sync.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.phase = FidoCancelPhase::Done;
        self.sync.cv.notify_all();
    }
}

struct FidoCancelGuard {
    api: &'static LibFido2,
    sync: Arc<FidoCancelSync>,
    deadline: Instant,
}

impl FidoCancelGuard {
    fn arm(api: &'static LibFido2, deadline: Instant) -> (Self, Arc<FidoCancelSync>) {
        let sync = FidoCancelSync::new();
        (
            Self {
                api,
                sync: Arc::clone(&sync),
                deadline,
            },
            sync,
        )
    }

    fn disarm(&self) {
        let mut guard = self.sync.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.phase = FidoCancelPhase::Done;
        self.sync.cv.notify_all();
    }
}

impl Drop for FidoCancelGuard {
    fn drop(&mut self) {
        let dev_addr = {
            let mut guard = self.sync.inner.lock().unwrap_or_else(|e| e.into_inner());
            match guard.phase {
                FidoCancelPhase::Pending => {
                    guard.phase = FidoCancelPhase::Cancelled;
                    self.sync.cv.notify_all();
                    return;
                }
                FidoCancelPhase::InFlight(addr) => {
                    guard.phase = FidoCancelPhase::AbortedInFlight(addr);
                    if self.api.dev_cancel.is_none() {
                        return;
                    }
                    guard.cancelling = true;
                    addr
                }
                FidoCancelPhase::AbortedInFlight(_)
                | FidoCancelPhase::Cancelled
                | FidoCancelPhase::Done => return,
            }
        };

        let Some(cancel) = self.api.dev_cancel else {
            return;
        };
        // SAFETY: `cancelling == true` prevents `FidoDevGuard::drop` from closing/freeing `dev_addr`.
        unsafe {
            let _ = cancel(dev_addr as *mut FidoDev);
        }
        let still_in_flight = {
            let mut guard = self.sync.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.cancelling = false;
            self.sync.cv.notify_all();
            matches!(guard.phase, FidoCancelPhase::AbortedInFlight(_))
        };
        if still_in_flight {
            let sync = Arc::clone(&self.sync);
            let stop_at = self
                .deadline
                .max(Instant::now() + CANCEL_COORDINATOR_MAX_WAIT);
            let _ = std::thread::Builder::new()
                .name("goat-fido2-cancel".to_owned())
                .spawn(move || {
                    let mut guard = sync.inner.lock().unwrap_or_else(|e| e.into_inner());
                    while let FidoCancelPhase::AbortedInFlight(_) = guard.phase {
                        let now = Instant::now();
                        if now >= stop_at {
                            break;
                        }
                        let wait =
                            CANCEL_RETRY_INTERVAL.min(stop_at.saturating_duration_since(now));
                        let (next, _) = sync
                            .cv
                            .wait_timeout(guard, wait)
                            .unwrap_or_else(|e| e.into_inner());
                        guard = next;
                        let FidoCancelPhase::AbortedInFlight(live_addr) = guard.phase else {
                            break;
                        };
                        guard.cancelling = true;
                        drop(guard);
                        // SAFETY: `cancelling == true` holds `FidoDevGuard::drop` until cleared.
                        unsafe {
                            let _ = cancel(live_addr as *mut FidoDev);
                        }
                        guard = sync.inner.lock().unwrap_or_else(|e| e.into_inner());
                        guard.cancelling = false;
                        sync.cv.notify_all();
                    }
                });
        }
    }
}

struct FidoDevGuard {
    api: &'static LibFido2,
    dev: *mut FidoDev,
    opened: bool,
    cancel_sync: Arc<FidoCancelSync>,
}

impl Drop for FidoDevGuard {
    fn drop(&mut self) {
        self.cancel_sync.finish_and_wait_for_cancels();
        if !self.dev.is_null() {
            // SAFETY: `finish_and_wait_for_cancels` guarantees no `fido_dev_cancel` is active or can start.
            unsafe {
                if self.opened {
                    let _ = (self.api.dev_close)(self.dev);
                }
                (self.api.dev_free)(&mut self.dev);
            }
        }
    }
}

struct FidoAssertGuard {
    api: &'static LibFido2,
    ptr: *mut FidoAssert,
}

impl Drop for FidoAssertGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `self.ptr` was allocated by `fido_assert_new`.
            unsafe {
                (self.api.assert_free)(&mut self.ptr);
            }
        }
    }
}

struct FidoCredGuard {
    api: &'static LibFido2,
    ptr: *mut FidoCred,
}

impl Drop for FidoCredGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `self.ptr` was allocated by `fido_cred_new`.
            unsafe {
                (self.api.cred_free)(&mut self.ptr);
            }
        }
    }
}

unsafe fn copy_fido_bytes(
    ptr: *const u8,
    len: usize,
    max_len: usize,
) -> Result<Zeroizing<Vec<u8>>, Box<PasskeyError>> {
    if ptr.is_null() || len == 0 || len > max_len {
        return Err(Box::new(PasskeyError::Internal {
            code: "bridge_invalid_response",
        }));
    }
    // SAFETY: caller guarantees `ptr` points to `len` valid bytes from a live libfido2 object.
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    Ok(Zeroizing::new(slice.to_vec()))
}

fn remaining_timeout_ms(deadline: Instant, requested_ms: u32) -> Option<c_int> {
    let left_ms = deadline.checked_duration_since(Instant::now())?.as_millis();
    let clamped = u32::try_from(left_ms).unwrap_or(u32::MAX).min(requested_ms);
    if clamped == 0 {
        None
    } else {
        c_int::try_from(clamped).ok()
    }
}

fn map_uv_opt(uv: UserVerificationRequirement) -> c_int {
    match uv {
        UserVerificationRequirement::Required => FIDO_OPT_TRUE,
        UserVerificationRequirement::Preferred => FIDO_OPT_OMIT,
        UserVerificationRequirement::Discouraged => FIDO_OPT_FALSE,
    }
}

fn map_rk_opt(rk: ResidentKeyRequirement) -> c_int {
    match rk {
        ResidentKeyRequirement::Required => FIDO_OPT_TRUE,
        ResidentKeyRequirement::Preferred => FIDO_OPT_OMIT,
        ResidentKeyRequirement::Discouraged => FIDO_OPT_FALSE,
    }
}

/// Live Linux passkey driver: prefers the XDG Desktop Credentials Portal over D-Bus
/// (`org.freedesktop.portal.Desktop` / `org.freedesktop.portal.experimental.Credential`),
/// falling back to dynamically loaded `libfido2.so.1` (>= 1.14) CTAP2 hardware authenticators,
/// and failing closed cleanly when neither is available.
pub struct NativeLinuxPasskeyDriver {
    cached_portal: Arc<AtomicU8>,
}

impl NativeLinuxPasskeyDriver {
    pub fn new() -> Self {
        let cached_portal = Arc::new(AtomicU8::new(PORTAL_CACHE_UNKNOWN));
        if has_graphical_desktop_session()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            let cache = Arc::clone(&cached_portal);
            handle.spawn(async move {
                let _ = probe_xdg_credential_portal(&cache).await;
            });
        }
        Self { cached_portal }
    }

    fn has_fido2_device(&self) -> bool {
        load_libfido2()
            .ok()
            .and_then(first_fido2_device_path)
            .is_some()
    }
}

#[async_trait]
impl LinuxPasskeyDriver for NativeLinuxPasskeyDriver {
    fn transport(&self) -> LinuxPasskeyTransport {
        if has_graphical_desktop_session()
            && self.cached_portal.load(Ordering::Acquire) == PORTAL_CACHE_AVAILABLE
        {
            LinuxPasskeyTransport::DesktopPortal
        } else if self.has_fido2_device() {
            LinuxPasskeyTransport::Fido2Hid
        } else {
            LinuxPasskeyTransport::Unavailable
        }
    }

    fn unavailable_reason(&self) -> Option<String> {
        match self.transport() {
            LinuxPasskeyTransport::DesktopPortal | LinuxPasskeyTransport::Fido2Hid => None,
            LinuxPasskeyTransport::Unavailable => match load_libfido2() {
                Err(reason) => Some(format!(
                    "Linux Desktop Credentials Portal is unavailable and {reason}"
                )),
                Ok(_) => Some(
                    "Linux Desktop Credentials Portal is unavailable and no FIDO2 security key was found"
                        .to_owned(),
                ),
            },
        }
    }

    async fn is_ready_async(&self) -> bool {
        if probe_xdg_credential_portal(&self.cached_portal)
            .await
            .is_some()
        {
            return true;
        }
        tokio::task::spawn_blocking(|| {
            load_libfido2()
                .ok()
                .and_then(first_fido2_device_path)
                .is_some()
        })
        .await
        .unwrap_or(false)
    }

    async fn assert(
        &self,
        request: PasskeyAssertionRequest,
        client_data_json: Vec<u8>,
    ) -> Result<PasskeyAssertionResponse, PasskeyError> {
        if let Some(conn) = probe_xdg_credential_portal(&self.cached_portal).await {
            return assert_via_portal(&conn, &request).await;
        }

        let api = load_libfido2().map_err(|reason| PasskeyError::BridgeUnavailable {
            detail: format!("Linux Desktop Credentials Portal is unavailable and {reason}"),
        })?;
        let deadline = Instant::now() + Duration::from_millis(u64::from(request.timeout_ms));
        let (cancel_guard, cancel_sync) = FidoCancelGuard::arm(api, deadline);
        let res: Result<PasskeyAssertionResponse, Box<PasskeyError>> =
            tokio::task::spawn_blocking(move || {
                if cancel_sync.is_cancelled() {
                    return Err(Box::new(PasskeyError::TimedOut));
                }
                let path = first_fido2_device_path(api).ok_or_else(|| {
                    Box::new(PasskeyError::BridgeUnavailable {
                        detail: "no FIDO2 security key was found".to_owned(),
                    })
                })?;
                let rp_cstr = CString::new(request.rp_id.as_str()).map_err(|_| {
                    Box::new(PasskeyError::InvalidRequest {
                        reason: "rp_id contains interior NUL byte",
                    })
                })?;
                let cd_hash = Sha256::digest(&client_data_json);

                // SAFETY: all libfido2 handles are guarded by Drop structs and pointers stay live.
                unsafe {
                    let dev = (api.dev_new)();
                    if dev.is_null() {
                        return Err(Box::new(PasskeyError::Internal {
                            code: "linux_fido2_alloc_failed",
                        }));
                    }
                    let mut dev_guard = FidoDevGuard {
                        api,
                        dev,
                        opened: false,
                        cancel_sync: Arc::clone(&cancel_sync),
                    };
                    let rc = (api.dev_open)(dev_guard.dev, path.as_ptr());
                    if rc != FIDO_OK {
                        return Err(Box::new(map_fido2_error(rc)));
                    }
                    dev_guard.opened = true;

                    let assert_ptr = (api.assert_new)();
                    if assert_ptr.is_null() {
                        return Err(Box::new(PasskeyError::Internal {
                            code: "linux_fido2_alloc_failed",
                        }));
                    }
                    let assert_guard = FidoAssertGuard {
                        api,
                        ptr: assert_ptr,
                    };
                    for rc in [
                        (api.assert_set_cd_hash)(assert_guard.ptr, cd_hash.as_ptr(), cd_hash.len()),
                        (api.assert_set_rp)(assert_guard.ptr, rp_cstr.as_ptr()),
                        (api.assert_set_up)(assert_guard.ptr, FIDO_OPT_TRUE),
                        (api.assert_set_uv)(
                            assert_guard.ptr,
                            map_uv_opt(request.user_verification),
                        ),
                    ] {
                        if rc != FIDO_OK {
                            return Err(Box::new(map_fido2_error(rc)));
                        }
                    }
                    for encoded in &request.allow_credential_ids_b64url {
                        let id = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| {
                            Box::new(PasskeyError::InvalidRequest {
                                reason: "allow_credential_ids_b64url contains invalid base64url",
                            })
                        })?;
                        let rc = (api.assert_allow_cred)(assert_guard.ptr, id.as_ptr(), id.len());
                        if rc != FIDO_OK {
                            return Err(Box::new(map_fido2_error(rc)));
                        }
                    }

                    let timeout_ms = remaining_timeout_ms(deadline, request.timeout_ms)
                        .ok_or_else(|| Box::new(PasskeyError::TimedOut))?;
                    let rc = (api.dev_set_timeout)(dev_guard.dev, timeout_ms);
                    if rc != FIDO_OK {
                        return Err(Box::new(map_fido2_error(rc)));
                    }
                    let in_flight = cancel_sync
                        .enter_in_flight(dev_guard.dev as usize)
                        .ok_or_else(|| Box::new(PasskeyError::TimedOut))?;
                    let rc =
                        (api.dev_get_assert)(dev_guard.dev, assert_guard.ptr, std::ptr::null());
                    drop(in_flight);
                    if rc != FIDO_OK {
                        return Err(Box::new(map_fido2_error(rc)));
                    }
                    if (api.assert_count)(assert_guard.ptr) == 0 {
                        return Err(Box::new(PasskeyError::CredentialNotFound));
                    }

                    let cred_id = copy_fido_bytes(
                        (api.assert_id_ptr)(assert_guard.ptr, 0),
                        (api.assert_id_len)(assert_guard.ptr, 0),
                        MAX_CREDENTIAL_ID_BYTES,
                    )?;
                    let auth_data = copy_fido_bytes(
                        (api.assert_authdata_raw_ptr)(assert_guard.ptr, 0),
                        (api.assert_authdata_raw_len)(assert_guard.ptr, 0),
                        MAX_RESPONSE_BLOB_BYTES,
                    )?;
                    let signature = copy_fido_bytes(
                        (api.assert_sig_ptr)(assert_guard.ptr, 0),
                        (api.assert_sig_len)(assert_guard.ptr, 0),
                        MAX_RESPONSE_BLOB_BYTES,
                    )?;
                    let uid_ptr = (api.assert_user_id_ptr)(assert_guard.ptr, 0);
                    let uid_len = (api.assert_user_id_len)(assert_guard.ptr, 0);
                    let user_handle_b64url = if !uid_ptr.is_null() && uid_len > 0 {
                        let handle = copy_fido_bytes(uid_ptr, uid_len, MAX_USER_ID_BYTES)?;
                        Some(URL_SAFE_NO_PAD.encode(handle.as_slice()))
                    } else {
                        None
                    };
                    Ok(PasskeyAssertionResponse {
                        credential_id_b64url: URL_SAFE_NO_PAD.encode(cred_id.as_slice()),
                        client_data_json_b64url: URL_SAFE_NO_PAD.encode(&client_data_json),
                        authenticator_data_b64url: URL_SAFE_NO_PAD.encode(auth_data.as_slice()),
                        signature_b64url: URL_SAFE_NO_PAD.encode(signature.as_slice()),
                        user_handle_b64url,
                    })
                }
            })
            .await
            .map_err(|_| PasskeyError::Internal {
                code: "linux_fido2_task_failed",
            })?;
        cancel_guard.disarm();
        res.map_err(|err| *err)
    }

    async fn register(
        &self,
        request: PasskeyRegistrationRequest,
        client_data_json: Vec<u8>,
    ) -> Result<PasskeyRegistrationResponse, PasskeyError> {
        if let Some(conn) = probe_xdg_credential_portal(&self.cached_portal).await {
            return register_via_portal(&conn, &request).await;
        }

        let api = load_libfido2().map_err(|reason| PasskeyError::BridgeUnavailable {
            detail: format!("Linux Desktop Credentials Portal is unavailable and {reason}"),
        })?;
        let deadline = Instant::now() + Duration::from_millis(u64::from(request.timeout_ms));
        let (cancel_guard, cancel_sync) = FidoCancelGuard::arm(api, deadline);
        let res: Result<PasskeyRegistrationResponse, Box<PasskeyError>> =
            tokio::task::spawn_blocking(move || {
                if cancel_sync.is_cancelled() {
                    return Err(Box::new(PasskeyError::TimedOut));
                }
                let path = first_fido2_device_path(api).ok_or_else(|| {
                    Box::new(PasskeyError::BridgeUnavailable {
                        detail: "no FIDO2 security key was found".to_owned(),
                    })
                })?;
                let rp_id = CString::new(request.rp_id.as_str()).map_err(|_| {
                    Box::new(PasskeyError::InvalidRequest {
                        reason: "rp_id contains interior NUL byte",
                    })
                })?;
                let rp_name = CString::new(request.rp_name.as_str()).map_err(|_| {
                    Box::new(PasskeyError::InvalidRequest {
                        reason: "rp_name contains interior NUL byte",
                    })
                })?;
                let user_name = CString::new(request.user_name.as_str()).map_err(|_| {
                    Box::new(PasskeyError::InvalidRequest {
                        reason: "user_name contains interior NUL byte",
                    })
                })?;
                let user_display =
                    CString::new(request.user_display_name.as_str()).map_err(|_| {
                        Box::new(PasskeyError::InvalidRequest {
                            reason: "user_display_name contains interior NUL byte",
                        })
                    })?;
                let user_id =
                    Zeroizing::new(URL_SAFE_NO_PAD.decode(&request.user_id_b64url).map_err(
                        |_| {
                            Box::new(PasskeyError::InvalidRequest {
                                reason: "user_id_b64url contains invalid base64url",
                            })
                        },
                    )?);
                let cd_hash = Sha256::digest(&client_data_json);

                // SAFETY: all libfido2 handles are guarded by Drop structs and pointers stay live.
                unsafe {
                    let dev = (api.dev_new)();
                    if dev.is_null() {
                        return Err(Box::new(PasskeyError::Internal {
                            code: "linux_fido2_alloc_failed",
                        }));
                    }
                    let mut dev_guard = FidoDevGuard {
                        api,
                        dev,
                        opened: false,
                        cancel_sync: Arc::clone(&cancel_sync),
                    };
                    let rc = (api.dev_open)(dev_guard.dev, path.as_ptr());
                    if rc != FIDO_OK {
                        return Err(Box::new(map_fido2_error(rc)));
                    }
                    dev_guard.opened = true;

                    let cred_ptr = (api.cred_new)();
                    if cred_ptr.is_null() {
                        return Err(Box::new(PasskeyError::Internal {
                            code: "linux_fido2_alloc_failed",
                        }));
                    }
                    let cred_guard = FidoCredGuard { api, ptr: cred_ptr };
                    for rc in [
                        (api.cred_set_type)(cred_guard.ptr, COSE_ES256),
                        (api.cred_set_cd_hash)(cred_guard.ptr, cd_hash.as_ptr(), cd_hash.len()),
                        (api.cred_set_rp)(cred_guard.ptr, rp_id.as_ptr(), rp_name.as_ptr()),
                        (api.cred_set_user)(
                            cred_guard.ptr,
                            user_id.as_ptr(),
                            user_id.len(),
                            user_name.as_ptr(),
                            user_display.as_ptr(),
                            std::ptr::null(),
                        ),
                        (api.cred_set_rk)(cred_guard.ptr, map_rk_opt(request.resident_key)),
                        (api.cred_set_uv)(cred_guard.ptr, map_uv_opt(request.user_verification)),
                    ] {
                        if rc != FIDO_OK {
                            return Err(Box::new(map_fido2_error(rc)));
                        }
                    }

                    let timeout_ms = remaining_timeout_ms(deadline, request.timeout_ms)
                        .ok_or_else(|| Box::new(PasskeyError::TimedOut))?;
                    let rc = (api.dev_set_timeout)(dev_guard.dev, timeout_ms);
                    if rc != FIDO_OK {
                        return Err(Box::new(map_fido2_error(rc)));
                    }
                    let in_flight = cancel_sync
                        .enter_in_flight(dev_guard.dev as usize)
                        .ok_or_else(|| Box::new(PasskeyError::TimedOut))?;
                    let rc = (api.dev_make_cred)(dev_guard.dev, cred_guard.ptr, std::ptr::null());
                    drop(in_flight);
                    if rc != FIDO_OK {
                        return Err(Box::new(map_fido2_error(rc)));
                    }

                    let cred_id = copy_fido_bytes(
                        (api.cred_id_ptr)(cred_guard.ptr),
                        (api.cred_id_len)(cred_guard.ptr),
                        MAX_CREDENTIAL_ID_BYTES,
                    )?;
                    let auth_data = copy_fido_bytes(
                        (api.cred_authdata_raw_ptr)(cred_guard.ptr),
                        (api.cred_authdata_raw_len)(cred_guard.ptr),
                        MAX_RESPONSE_BLOB_BYTES,
                    )?;
                    let attstmt_ptr = (api.cred_attstmt_ptr)(cred_guard.ptr);
                    let attstmt_len = (api.cred_attstmt_len)(cred_guard.ptr);
                    let attstmt = if !attstmt_ptr.is_null() && attstmt_len > 0 {
                        copy_fido_bytes(attstmt_ptr, attstmt_len, MAX_RESPONSE_BLOB_BYTES)?
                    } else {
                        Zeroizing::new(Vec::new())
                    };
                    let fmt_raw = (api.cred_fmt)(cred_guard.ptr);
                    let fmt_str = if fmt_raw.is_null() {
                        "none"
                    } else {
                        CStr::from_ptr(fmt_raw).to_str().unwrap_or("none")
                    };
                    let att_obj = Zeroizing::new(apply_attestation_conveyance(
                        request.attestation,
                        fmt_str,
                        attstmt.as_slice(),
                        auth_data.as_slice(),
                    ));
                    Ok(PasskeyRegistrationResponse {
                        credential_id_b64url: URL_SAFE_NO_PAD.encode(cred_id.as_slice()),
                        client_data_json_b64url: URL_SAFE_NO_PAD.encode(&client_data_json),
                        attestation_object_b64url: URL_SAFE_NO_PAD.encode(att_obj.as_slice()),
                        transports: vec!["usb".to_owned()],
                    })
                }
            })
            .await
            .map_err(|_| PasskeyError::Internal {
                code: "linux_fido2_task_failed",
            })?;
        cancel_guard.disarm();
        res.map_err(|err| *err)
    }
}
