//! Dynamic Win32 `webauthn.dll` FFI driver (`LOAD_LIBRARY_SEARCH_SYSTEM32`).
//!
//! Struct layouts and constants match Windows SDK `um\webauthn.h` API versions 1–7.

use super::windows::{
    WIN_S_OK, WindowsWebAuthnDriver, decode_windows_transports, is_interactive_windows_session,
    map_windows_hresult,
};
use super::*;
use std::ffi::c_void;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Instant;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Console::GetConsoleWindow;
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::StationsAndDesktops::{
    GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetDesktopWindow, GetForegroundWindow, WSF_VISIBLE,
};
use windows_sys::core::GUID;
use zeroize::Zeroizing;

const CANCEL_RETRY_INTERVAL: Duration = Duration::from_millis(25);
const CANCEL_COORDINATOR_MAX_WAIT: Duration = Duration::from_secs(5);

const WEBAUTHN_RP_ENTITY_INFORMATION_CURRENT_VERSION: u32 = 1;
const WEBAUTHN_USER_ENTITY_INFORMATION_CURRENT_VERSION: u32 = 1;
const WEBAUTHN_CLIENT_DATA_CURRENT_VERSION: u32 = 1;
const WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION: u32 = 1;
const WEBAUTHN_CREDENTIAL_CURRENT_VERSION: u32 = 1;
const WEBAUTHN_MAKE_CRED_OPTIONS_V2: u32 = 2;
const WEBAUTHN_MAKE_CRED_OPTIONS_V4: u32 = 4;
const WEBAUTHN_GET_ASSERT_OPTIONS_V3: u32 = 3;
const WEBAUTHN_COSE_ALG_ES256: i32 = -7;
const WEBAUTHN_COSE_ALG_RS256: i32 = -257;
const WEBAUTHN_AUTHENTICATOR_ATTACHMENT_ANY: u32 = 0;
const WEBAUTHN_UV_REQUIRED: u32 = 1;
const WEBAUTHN_UV_PREFERRED: u32 = 2;
const WEBAUTHN_UV_DISCOURAGED: u32 = 3;
const WEBAUTHN_ATTESTATION_NONE: u32 = 1;
const WEBAUTHN_ATTESTATION_INDIRECT: u32 = 2;
const WEBAUTHN_ATTESTATION_DIRECT: u32 = 3;

#[repr(C)]
struct WebAuthnRpEntityInformation {
    dw_version: u32,
    pwsz_id: *const u16,
    pwsz_name: *const u16,
    pwsz_icon: *const u16,
}

#[repr(C)]
struct WebAuthnUserEntityInformation {
    dw_version: u32,
    cb_id: u32,
    pb_id: *mut u8,
    pwsz_name: *const u16,
    pwsz_icon: *const u16,
    pwsz_display_name: *const u16,
}

#[repr(C)]
struct WebAuthnClientData {
    dw_version: u32,
    cb_client_data_json: u32,
    pb_client_data_json: *mut u8,
    pwsz_hash_alg_id: *const u16,
}

#[repr(C)]
struct WebAuthnCoseCredentialParameter {
    dw_version: u32,
    pwsz_credential_type: *const u16,
    l_alg: i32,
}

#[repr(C)]
struct WebAuthnCoseCredentialParameters {
    c_credential_parameters: u32,
    p_credential_parameters: *mut WebAuthnCoseCredentialParameter,
}

#[repr(C)]
struct WebAuthnCredential {
    dw_version: u32,
    cb_id: u32,
    pb_id: *mut u8,
    pwsz_credential_type: *const u16,
}

#[repr(C)]
struct WebAuthnCredentials {
    c_credentials: u32,
    p_credentials: *mut WebAuthnCredential,
}

#[repr(C)]
struct WebAuthnExtension {
    pwsz_extension_identifier: *const u16,
    cb_extension: u32,
    pv_extension: *mut c_void,
}

#[repr(C)]
struct WebAuthnExtensions {
    c_extensions: u32,
    p_extensions: *mut WebAuthnExtension,
}

#[repr(C)]
struct WebAuthnMakeCredentialOptions {
    dw_version: u32,
    dw_timeout_milliseconds: u32,
    credential_list: WebAuthnCredentials,
    extensions: WebAuthnExtensions,
    dw_authenticator_attachment: u32,
    b_require_resident_key: i32,
    dw_user_verification_requirement: u32,
    dw_attestation_conveyance_preference: u32,
    dw_flags: u32,
    p_cancellation_id: *mut GUID,
    p_exclude_credential_list: *mut c_void,
    dw_enterprise_attestation: u32,
    dw_large_blob_support: u32,
    b_prefer_resident_key: i32,
}

#[repr(C)]
struct WebAuthnGetAssertionOptions {
    dw_version: u32,
    dw_timeout_milliseconds: u32,
    credential_list: WebAuthnCredentials,
    extensions: WebAuthnExtensions,
    dw_authenticator_attachment: u32,
    dw_user_verification_requirement: u32,
    dw_flags: u32,
    pwsz_u2f_app_id: *const u16,
    pb_u2f_app_id: *mut i32,
    p_cancellation_id: *mut GUID,
}

#[repr(C)]
struct WebAuthnCredentialAttestation {
    dw_version: u32,
    pwsz_format_type: *const u16,
    cb_authenticator_data: u32,
    pb_authenticator_data: *mut u8,
    cb_attestation: u32,
    pb_attestation: *mut u8,
    dw_attestation_decode_type: u32,
    pv_attestation_decode: *mut c_void,
    cb_attestation_object: u32,
    pb_attestation_object: *mut u8,
    cb_credential_id: u32,
    pb_credential_id: *mut u8,
    extensions: WebAuthnExtensions,
    dw_used_transport: u32,
}

#[repr(C)]
struct WebAuthnAssertion {
    dw_version: u32,
    cb_authenticator_data: u32,
    pb_authenticator_data: *mut u8,
    cb_signature: u32,
    pb_signature: *mut u8,
    credential: WebAuthnCredential,
    cb_user_id: u32,
    pb_user_id: *mut u8,
}

type FnGetApiVersionNumber = unsafe extern "system" fn() -> u32;
type FnIsUvPlatformAvailable = unsafe extern "system" fn(*mut i32) -> i32;
type FnMakeCredential = unsafe extern "system" fn(
    HWND,
    *const WebAuthnRpEntityInformation,
    *const WebAuthnUserEntityInformation,
    *const WebAuthnCoseCredentialParameters,
    *const WebAuthnClientData,
    *const WebAuthnMakeCredentialOptions,
    *mut *mut WebAuthnCredentialAttestation,
) -> i32;
type FnGetAssertion = unsafe extern "system" fn(
    HWND,
    *const u16,
    *const WebAuthnClientData,
    *const WebAuthnGetAssertionOptions,
    *mut *mut WebAuthnAssertion,
) -> i32;
type FnFreeAttestation = unsafe extern "system" fn(*mut WebAuthnCredentialAttestation);
type FnFreeAssertion = unsafe extern "system" fn(*mut WebAuthnAssertion);
type FnGetCancellationId = unsafe extern "system" fn(*mut GUID) -> i32;
type FnCancelCurrentOperation = unsafe extern "system" fn(*const GUID) -> i32;

struct WebAuthnApi {
    _library: libloading::Library,
    api_version: u32,
    is_uv_platform_available: FnIsUvPlatformAvailable,
    make_credential: FnMakeCredential,
    get_assertion: FnGetAssertion,
    free_attestation: FnFreeAttestation,
    free_assertion: FnFreeAssertion,
    get_cancellation_id: Option<FnGetCancellationId>,
    cancel_current_operation: Option<FnCancelCurrentOperation>,
}

// SAFETY: `webauthn.dll` exports thread-safe Win32 functions and `_library` lives for `'static`.
unsafe impl Send for WebAuthnApi {}
// SAFETY: function pointers resolved from the immutable loaded DLL are safe to share across threads.
unsafe impl Sync for WebAuthnApi {}

static SYSTEM_WEBAUTHN_API: OnceLock<Result<WebAuthnApi, String>> = OnceLock::new();

fn load_system_api() -> Result<&'static WebAuthnApi, &'static str> {
    SYSTEM_WEBAUTHN_API
        .get_or_init(|| {
            use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library as WinLibrary};

            // SAFETY: loading the OS `webauthn.dll` restricted to System32 prevents DLL planting.
            let lib = unsafe {
                WinLibrary::load_with_flags("webauthn.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)
            }
            .map(libloading::Library::from)
            .map_err(|_| "Windows WebAuthn (webauthn.dll) is not available".to_owned())?;

            // SAFETY: symbols and calling conventions match Windows SDK `webauthn.h`.
            unsafe {
                let get_ver: libloading::Symbol<'_, FnGetApiVersionNumber> = lib
                    .get(b"WebAuthNGetApiVersionNumber\0")
                    .map_err(|_| "webauthn.dll is missing WebAuthNGetApiVersionNumber".to_owned())?;
                let api_version = get_ver();
                if api_version < 1 {
                    return Err("webauthn.dll reported unsupported API version 0".to_owned());
                }
                let is_uv_platform_available = *lib
                    .get::<FnIsUvPlatformAvailable>(
                        b"WebAuthNIsUserVerifyingPlatformAuthenticatorAvailable\0",
                    )
                    .map_err(|_| {
                        "webauthn.dll is missing WebAuthNIsUserVerifyingPlatformAuthenticatorAvailable"
                            .to_owned()
                    })?;
                let make_credential = *lib
                    .get::<FnMakeCredential>(b"WebAuthNAuthenticatorMakeCredential\0")
                    .map_err(|_| {
                        "webauthn.dll is missing WebAuthNAuthenticatorMakeCredential".to_owned()
                    })?;
                let get_assertion = *lib
                    .get::<FnGetAssertion>(b"WebAuthNAuthenticatorGetAssertion\0")
                    .map_err(|_| {
                        "webauthn.dll is missing WebAuthNAuthenticatorGetAssertion".to_owned()
                    })?;
                let free_attestation = *lib
                    .get::<FnFreeAttestation>(b"WebAuthNFreeCredentialAttestation\0")
                    .map_err(|_| {
                        "webauthn.dll is missing WebAuthNFreeCredentialAttestation".to_owned()
                    })?;
                let free_assertion = *lib
                    .get::<FnFreeAssertion>(b"WebAuthNFreeAssertion\0")
                    .map_err(|_| "webauthn.dll is missing WebAuthNFreeAssertion".to_owned())?;
                let get_cancellation_id = lib
                    .get::<FnGetCancellationId>(b"WebAuthNGetCancellationId\0")
                    .ok()
                    .map(|s| *s);
                let cancel_current_operation = lib
                    .get::<FnCancelCurrentOperation>(b"WebAuthNCancelCurrentOperation\0")
                    .ok()
                    .map(|s| *s);

                Ok(WebAuthnApi {
                    _library: lib,
                    api_version,
                    is_uv_platform_available,
                    make_credential,
                    get_assertion,
                    free_attestation,
                    free_assertion,
                    get_cancellation_id,
                    cancel_current_operation,
                })
            }
        })
        .as_ref()
        .map_err(|err| err.as_str())
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn is_interactive_desktop() -> bool {
    let mut session_id: u32 = 0;
    // SAFETY: `GetCurrentProcessId` and `ProcessIdToSessionId` write into our stack `u32`.
    let session_ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) != 0 };
    if !session_ok {
        return false;
    }
    // SAFETY: `GetProcessWindowStation` returns the process's current station handle (do not close).
    let winsta = unsafe { GetProcessWindowStation() };
    if winsta.is_null() {
        return false;
    }
    let mut flags = USEROBJECTFLAGS {
        fInherit: 0,
        fReserved: 0,
        dwFlags: 0,
    };
    let mut needed: u32 = 0;
    // SAFETY: `flags` is sized `size_of::<USEROBJECTFLAGS>()` as required by `UOI_FLAGS`.
    let flags_ok = unsafe {
        GetUserObjectInformationW(
            winsta,
            UOI_FLAGS,
            (&raw mut flags).cast::<c_void>(),
            std::mem::size_of::<USEROBJECTFLAGS>() as u32,
            &mut needed,
        ) != 0
    };
    let visible = flags_ok && (flags.dwFlags & (WSF_VISIBLE as u32)) != 0;
    is_interactive_windows_session(session_id, visible)
}

fn resolve_owner_hwnd() -> Option<HWND> {
    if !is_interactive_desktop() {
        return None;
    }
    // SAFETY: querying window handles on an interactive non-Session-0 desktop has no side effects.
    let hwnd = unsafe {
        let fg = GetForegroundWindow();
        if !fg.is_null() {
            fg
        } else {
            let console = GetConsoleWindow();
            if !console.is_null() {
                console
            } else {
                GetDesktopWindow()
            }
        }
    };
    (!hwnd.is_null()).then_some(hwnd)
}

fn map_uv(req: UserVerificationRequirement) -> u32 {
    match req {
        UserVerificationRequirement::Required => WEBAUTHN_UV_REQUIRED,
        UserVerificationRequirement::Preferred => WEBAUTHN_UV_PREFERRED,
        UserVerificationRequirement::Discouraged => WEBAUTHN_UV_DISCOURAGED,
    }
}

fn map_attestation(att: AttestationConveyance) -> u32 {
    match att {
        AttestationConveyance::None => WEBAUTHN_ATTESTATION_NONE,
        AttestationConveyance::Indirect => WEBAUTHN_ATTESTATION_INDIRECT,
        AttestationConveyance::Direct => WEBAUTHN_ATTESTATION_DIRECT,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WinCancelState {
    Pending,
    InFlight,
    Aborted,
    Done,
}

/// Coordinates `WebAuthNCancelCurrentOperation` across worker startup through native completion.
/// Because Win32 ignores cancellation calls before the ceremony registers its cancellation GUID,
/// an in-flight abort retries periodically until the blocking call completes and notifies `done_cv`.
struct WinCancelSync {
    state: Mutex<WinCancelState>,
    done_cv: Condvar,
}

impl WinCancelSync {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(WinCancelState::Pending),
            done_cv: Condvar::new(),
        })
    }

    fn is_aborted(&self) -> bool {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) == WinCancelState::Aborted
    }

    fn enter_in_flight(self: &Arc<Self>) -> Option<WinInFlightGuard> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if *guard != WinCancelState::Pending {
            return None;
        }
        *guard = WinCancelState::InFlight;
        Some(WinInFlightGuard {
            sync: Arc::clone(self),
        })
    }

    fn mark_done(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        *guard = WinCancelState::Done;
        self.done_cv.notify_all();
    }
}

struct WinInFlightGuard {
    sync: Arc<WinCancelSync>,
}

impl Drop for WinInFlightGuard {
    fn drop(&mut self) {
        self.sync.mark_done();
    }
}

struct CancellationGuard {
    api: &'static WebAuthnApi,
    guid: Option<GUID>,
    sync: Arc<WinCancelSync>,
    deadline: Instant,
}

impl CancellationGuard {
    fn arm(api: &'static WebAuthnApi, deadline: Instant) -> (Self, Arc<WinCancelSync>) {
        let mut guid = GUID::from_u128(0);
        let armed = api.get_cancellation_id.is_some_and(|get_id| {
            // SAFETY: `guid` is a valid writable `GUID` struct.
            unsafe { get_id(&mut guid) == WIN_S_OK }
        });
        let sync = WinCancelSync::new();
        (
            Self {
                api,
                guid: armed.then_some(guid),
                sync: Arc::clone(&sync),
                deadline,
            },
            sync,
        )
    }

    fn guid(&self) -> Option<GUID> {
        self.guid
    }

    fn disarm(&mut self) {
        self.sync.mark_done();
    }
}

impl Drop for CancellationGuard {
    fn drop(&mut self) {
        let was_in_flight = {
            let mut guard = self.sync.state.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                WinCancelState::Pending => {
                    *guard = WinCancelState::Aborted;
                    self.sync.done_cv.notify_all();
                    false
                }
                WinCancelState::InFlight => {
                    *guard = WinCancelState::Aborted;
                    true
                }
                WinCancelState::Aborted | WinCancelState::Done => false,
            }
        };
        if was_in_flight
            && let (Some(cancel), Some(guid)) = (self.api.cancel_current_operation, self.guid)
        {
            // SAFETY: `guid` was initialized by `WebAuthNGetCancellationId`.
            unsafe {
                let _ = cancel(&guid);
            }
            let still_running =
                *self.sync.state.lock().unwrap_or_else(|e| e.into_inner()) != WinCancelState::Done;
            if still_running {
                let sync = Arc::clone(&self.sync);
                let stop_at = self
                    .deadline
                    .max(Instant::now() + CANCEL_COORDINATOR_MAX_WAIT);
                let _ = std::thread::Builder::new()
                    .name("goat-webauthn-cancel".to_owned())
                    .spawn(move || {
                        let mut guard = sync.state.lock().unwrap_or_else(|e| e.into_inner());
                        while *guard != WinCancelState::Done {
                            let now = Instant::now();
                            if now >= stop_at {
                                break;
                            }
                            let wait =
                                CANCEL_RETRY_INTERVAL.min(stop_at.saturating_duration_since(now));
                            let (next, _) = sync
                                .done_cv
                                .wait_timeout(guard, wait)
                                .unwrap_or_else(|e| e.into_inner());
                            guard = next;
                            if *guard == WinCancelState::Done {
                                break;
                            }
                            drop(guard);
                            // SAFETY: `guid` remains valid and Win32 treats repeat cancels as idempotent.
                            unsafe {
                                let _ = cancel(&guid);
                            }
                            guard = sync.state.lock().unwrap_or_else(|e| e.into_inner());
                        }
                    });
            }
        }
    }
}

fn remaining_timeout_ms(deadline: Instant, requested_ms: u32) -> Option<u32> {
    let left_ms = deadline.checked_duration_since(Instant::now())?.as_millis();
    let clamped = u32::try_from(left_ms).unwrap_or(u32::MAX).min(requested_ms);
    (clamped > 0).then_some(clamped)
}

struct AssertionPtrGuard {
    api: &'static WebAuthnApi,
    ptr: *mut WebAuthnAssertion,
}

impl Drop for AssertionPtrGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `self.ptr` was allocated by `WebAuthNAuthenticatorGetAssertion`.
            unsafe {
                (self.api.free_assertion)(self.ptr);
            }
        }
    }
}

struct AttestationPtrGuard {
    api: &'static WebAuthnApi,
    ptr: *mut WebAuthnCredentialAttestation,
}

impl Drop for AttestationPtrGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `self.ptr` was allocated by `WebAuthNAuthenticatorMakeCredential`.
            unsafe {
                (self.api.free_attestation)(self.ptr);
            }
        }
    }
}

unsafe fn copy_webauthn_bytes(
    ptr: *const u8,
    len: u32,
    max_len: usize,
) -> Result<Zeroizing<Vec<u8>>, Box<PasskeyError>> {
    let len = len as usize;
    if ptr.is_null() || len == 0 || len > max_len {
        return Err(Box::new(PasskeyError::Internal {
            code: "bridge_invalid_response",
        }));
    }
    // SAFETY: caller guarantees `ptr` is valid for `len` bytes from a non-null `webauthn.dll` output struct.
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    Ok(Zeroizing::new(slice.to_vec()))
}

/// Live Windows `webauthn.dll` driver.
pub struct NativeWindowsWebAuthnDriver {
    api: Result<&'static WebAuthnApi, &'static str>,
}

impl NativeWindowsWebAuthnDriver {
    pub fn load_system() -> Self {
        Self {
            api: load_system_api(),
        }
    }
}

#[async_trait]
impl WindowsWebAuthnDriver for NativeWindowsWebAuthnDriver {
    fn api_version(&self) -> Option<u32> {
        self.api.ok().map(|api| api.api_version)
    }

    fn is_platform_authenticator_available(&self) -> bool {
        let Ok(api) = self.api else {
            return false;
        };
        let mut available: i32 = 0;
        // SAFETY: `available` is a valid writable Win32 `BOOL` (`i32`).
        let hr = unsafe { (api.is_uv_platform_available)(&mut available) };
        hr == WIN_S_OK && available != 0
    }

    fn unavailable_reason(&self) -> Option<String> {
        match self.api {
            Err(reason) => Some(reason.to_owned()),
            Ok(_) if !self.is_platform_authenticator_available() => {
                Some("Windows Hello platform authenticator is not configured".to_owned())
            }
            Ok(_) => None,
        }
    }

    async fn get_assertion(
        &self,
        request: PasskeyAssertionRequest,
        client_data_json: Vec<u8>,
    ) -> Result<PasskeyAssertionResponse, PasskeyError> {
        let api = self.api.map_err(|detail| PasskeyError::BridgeUnavailable {
            detail: detail.to_owned(),
        })?;
        let deadline = Instant::now() + Duration::from_millis(u64::from(request.timeout_ms));
        let (mut cancel_guard, cancel_sync) = CancellationGuard::arm(api, deadline);
        let cancel_guid = cancel_guard.guid();
        let result: Result<PasskeyAssertionResponse, Box<PasskeyError>> =
            tokio::task::spawn_blocking(move || {
                if cancel_sync.is_aborted() {
                    return Err(Box::new(PasskeyError::TimedOut));
                }
                let hwnd = resolve_owner_hwnd()
                    .ok_or_else(|| Box::new(PasskeyError::HumanPresenceRequired))?;
                let rp_id_wide = wide(&request.rp_id);
                let sha256_wide = wide("SHA-256");
                let pubkey_type_wide = wide("public-key");
                let mut client_data_buf = Zeroizing::new(client_data_json);
                let cb_client_data = u32::try_from(client_data_buf.len()).map_err(|_| {
                    Box::new(PasskeyError::InvalidRequest {
                        reason: "client data JSON exceeds Win32 buffer limit",
                    })
                })?;

                let mut decoded_allow_ids: Vec<Zeroizing<Vec<u8>>> =
                    Vec::with_capacity(request.allow_credential_ids_b64url.len());
                for encoded in &request.allow_credential_ids_b64url {
                    let bytes = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| {
                        Box::new(PasskeyError::InvalidRequest {
                            reason: "allow_credential_ids_b64url contains invalid base64url",
                        })
                    })?;
                    decoded_allow_ids.push(Zeroizing::new(bytes));
                }
                let mut cred_entries: Vec<WebAuthnCredential> = decoded_allow_ids
                    .iter_mut()
                    .map(|bytes| WebAuthnCredential {
                        dw_version: WEBAUTHN_CREDENTIAL_CURRENT_VERSION,
                        cb_id: bytes.len() as u32,
                        pb_id: bytes.as_mut_ptr(),
                        pwsz_credential_type: pubkey_type_wide.as_ptr(),
                    })
                    .collect();

                let client_data = WebAuthnClientData {
                    dw_version: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
                    cb_client_data_json: cb_client_data,
                    pb_client_data_json: client_data_buf.as_mut_ptr(),
                    pwsz_hash_alg_id: sha256_wide.as_ptr(),
                };
                let mut guid_storage = cancel_guid.unwrap_or_else(|| GUID::from_u128(0));
                let timeout_ms = remaining_timeout_ms(deadline, request.timeout_ms)
                    .ok_or_else(|| Box::new(PasskeyError::TimedOut))?;
                let options = WebAuthnGetAssertionOptions {
                    dw_version: WEBAUTHN_GET_ASSERT_OPTIONS_V3,
                    dw_timeout_milliseconds: timeout_ms,
                    credential_list: WebAuthnCredentials {
                        c_credentials: cred_entries.len() as u32,
                        p_credentials: if cred_entries.is_empty() {
                            std::ptr::null_mut()
                        } else {
                            cred_entries.as_mut_ptr()
                        },
                    },
                    extensions: WebAuthnExtensions {
                        c_extensions: 0,
                        p_extensions: std::ptr::null_mut(),
                    },
                    dw_authenticator_attachment: WEBAUTHN_AUTHENTICATOR_ATTACHMENT_ANY,
                    dw_user_verification_requirement: map_uv(request.user_verification),
                    dw_flags: 0,
                    pwsz_u2f_app_id: std::ptr::null(),
                    pb_u2f_app_id: std::ptr::null_mut(),
                    p_cancellation_id: if cancel_guid.is_some() {
                        &mut guid_storage
                    } else {
                        std::ptr::null_mut()
                    },
                };

                let in_flight = cancel_sync
                    .enter_in_flight()
                    .ok_or_else(|| Box::new(PasskeyError::TimedOut))?;
                let mut assertion_ptr: *mut WebAuthnAssertion = std::ptr::null_mut();
                // SAFETY: every pointer in `client_data`, `options`, and `rp_id_wide` remains live for the call.
                let hr = unsafe {
                    (api.get_assertion)(
                        hwnd,
                        rp_id_wide.as_ptr(),
                        &client_data,
                        &options,
                        &mut assertion_ptr,
                    )
                };
                drop(in_flight);
                let _guard = AssertionPtrGuard {
                    api,
                    ptr: assertion_ptr,
                };
                if hr != WIN_S_OK {
                    return Err(Box::new(map_windows_hresult(hr)));
                }
                if assertion_ptr.is_null() {
                    return Err(Box::new(PasskeyError::Internal {
                        code: "bridge_invalid_response",
                    }));
                }
                // SAFETY: `assertion_ptr` is non-null and initialized by `WebAuthNAuthenticatorGetAssertion` on `S_OK`.
                let assertion = unsafe { &*assertion_ptr };
                let cred_id = unsafe {
                    copy_webauthn_bytes(
                        assertion.credential.pb_id,
                        assertion.credential.cb_id,
                        MAX_CREDENTIAL_ID_BYTES,
                    )?
                };
                let auth_data = unsafe {
                    copy_webauthn_bytes(
                        assertion.pb_authenticator_data,
                        assertion.cb_authenticator_data,
                        MAX_RESPONSE_BLOB_BYTES,
                    )?
                };
                let signature = unsafe {
                    copy_webauthn_bytes(
                        assertion.pb_signature,
                        assertion.cb_signature,
                        MAX_RESPONSE_BLOB_BYTES,
                    )?
                };
                let user_handle_b64url =
                    if !assertion.pb_user_id.is_null() && assertion.cb_user_id > 0 {
                        let handle = unsafe {
                            copy_webauthn_bytes(
                                assertion.pb_user_id,
                                assertion.cb_user_id,
                                MAX_USER_ID_BYTES,
                            )?
                        };
                        Some(URL_SAFE_NO_PAD.encode(handle.as_slice()))
                    } else {
                        None
                    };
                Ok(PasskeyAssertionResponse {
                    credential_id_b64url: URL_SAFE_NO_PAD.encode(cred_id.as_slice()),
                    client_data_json_b64url: URL_SAFE_NO_PAD.encode(client_data_buf.as_slice()),
                    authenticator_data_b64url: URL_SAFE_NO_PAD.encode(auth_data.as_slice()),
                    signature_b64url: URL_SAFE_NO_PAD.encode(signature.as_slice()),
                    user_handle_b64url,
                })
            })
            .await
            .map_err(|_| PasskeyError::Internal {
                code: "windows_webauthn_task_failed",
            })?;
        cancel_guard.disarm();
        result.map_err(|err| *err)
    }

    async fn make_credential(
        &self,
        request: PasskeyRegistrationRequest,
        client_data_json: Vec<u8>,
    ) -> Result<PasskeyRegistrationResponse, PasskeyError> {
        let api = self.api.map_err(|detail| PasskeyError::BridgeUnavailable {
            detail: detail.to_owned(),
        })?;
        let deadline = Instant::now() + Duration::from_millis(u64::from(request.timeout_ms));
        let (mut cancel_guard, cancel_sync) = CancellationGuard::arm(api, deadline);
        let cancel_guid = cancel_guard.guid();
        let result: Result<PasskeyRegistrationResponse, Box<PasskeyError>> =
            tokio::task::spawn_blocking(move || {
                if cancel_sync.is_aborted() {
                    return Err(Box::new(PasskeyError::TimedOut));
                }
                let hwnd = resolve_owner_hwnd()
                    .ok_or_else(|| Box::new(PasskeyError::HumanPresenceRequired))?;
                let rp_id_wide = wide(&request.rp_id);
                let rp_name_wide = wide(&request.rp_name);
                let user_name_wide = wide(&request.user_name);
                let user_display_wide = wide(&request.user_display_name);
                let sha256_wide = wide("SHA-256");
                let pubkey_type_wide = wide("public-key");
                let mut user_id =
                    Zeroizing::new(URL_SAFE_NO_PAD.decode(&request.user_id_b64url).map_err(
                        |_| {
                            Box::new(PasskeyError::InvalidRequest {
                                reason: "user_id_b64url contains invalid base64url",
                            })
                        },
                    )?);
                let mut client_data_buf = Zeroizing::new(client_data_json);
                let cb_client_data = u32::try_from(client_data_buf.len()).map_err(|_| {
                    Box::new(PasskeyError::InvalidRequest {
                        reason: "client data JSON exceeds Win32 buffer limit",
                    })
                })?;

                let rp_info = WebAuthnRpEntityInformation {
                    dw_version: WEBAUTHN_RP_ENTITY_INFORMATION_CURRENT_VERSION,
                    pwsz_id: rp_id_wide.as_ptr(),
                    pwsz_name: rp_name_wide.as_ptr(),
                    pwsz_icon: std::ptr::null(),
                };
                let user_info = WebAuthnUserEntityInformation {
                    dw_version: WEBAUTHN_USER_ENTITY_INFORMATION_CURRENT_VERSION,
                    cb_id: user_id.len() as u32,
                    pb_id: user_id.as_mut_ptr(),
                    pwsz_name: user_name_wide.as_ptr(),
                    pwsz_icon: std::ptr::null(),
                    pwsz_display_name: user_display_wide.as_ptr(),
                };
                let mut cose_params = [
                    WebAuthnCoseCredentialParameter {
                        dw_version: WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION,
                        pwsz_credential_type: pubkey_type_wide.as_ptr(),
                        l_alg: WEBAUTHN_COSE_ALG_ES256,
                    },
                    WebAuthnCoseCredentialParameter {
                        dw_version: WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION,
                        pwsz_credential_type: pubkey_type_wide.as_ptr(),
                        l_alg: WEBAUTHN_COSE_ALG_RS256,
                    },
                ];
                let pub_key_params = WebAuthnCoseCredentialParameters {
                    c_credential_parameters: cose_params.len() as u32,
                    p_credential_parameters: cose_params.as_mut_ptr(),
                };
                let client_data = WebAuthnClientData {
                    dw_version: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
                    cb_client_data_json: cb_client_data,
                    pb_client_data_json: client_data_buf.as_mut_ptr(),
                    pwsz_hash_alg_id: sha256_wide.as_ptr(),
                };
                let (dw_version, b_require_rk, b_prefer_rk) = if api.api_version >= 3 {
                    match request.resident_key {
                        ResidentKeyRequirement::Required => (WEBAUTHN_MAKE_CRED_OPTIONS_V4, 1, 0),
                        ResidentKeyRequirement::Preferred => (WEBAUTHN_MAKE_CRED_OPTIONS_V4, 0, 1),
                        ResidentKeyRequirement::Discouraged => {
                            (WEBAUTHN_MAKE_CRED_OPTIONS_V4, 0, 0)
                        }
                    }
                } else {
                    let req = i32::from(request.resident_key == ResidentKeyRequirement::Required);
                    (WEBAUTHN_MAKE_CRED_OPTIONS_V2, req, 0)
                };
                let mut guid_storage = cancel_guid.unwrap_or_else(|| GUID::from_u128(0));
                let timeout_ms = remaining_timeout_ms(deadline, request.timeout_ms)
                    .ok_or_else(|| Box::new(PasskeyError::TimedOut))?;
                let options = WebAuthnMakeCredentialOptions {
                    dw_version,
                    dw_timeout_milliseconds: timeout_ms,
                    credential_list: WebAuthnCredentials {
                        c_credentials: 0,
                        p_credentials: std::ptr::null_mut(),
                    },
                    extensions: WebAuthnExtensions {
                        c_extensions: 0,
                        p_extensions: std::ptr::null_mut(),
                    },
                    dw_authenticator_attachment: WEBAUTHN_AUTHENTICATOR_ATTACHMENT_ANY,
                    b_require_resident_key: b_require_rk,
                    dw_user_verification_requirement: map_uv(request.user_verification),
                    dw_attestation_conveyance_preference: map_attestation(request.attestation),
                    dw_flags: 0,
                    p_cancellation_id: if cancel_guid.is_some() {
                        &mut guid_storage
                    } else {
                        std::ptr::null_mut()
                    },
                    p_exclude_credential_list: std::ptr::null_mut(),
                    dw_enterprise_attestation: 0,
                    dw_large_blob_support: 0,
                    b_prefer_resident_key: b_prefer_rk,
                };

                let in_flight = cancel_sync
                    .enter_in_flight()
                    .ok_or_else(|| Box::new(PasskeyError::TimedOut))?;
                let mut att_ptr: *mut WebAuthnCredentialAttestation = std::ptr::null_mut();
                // SAFETY: every pointer in `rp_info`, `user_info`, `pub_key_params`, `client_data`, and `options` remains live.
                let hr = unsafe {
                    (api.make_credential)(
                        hwnd,
                        &rp_info,
                        &user_info,
                        &pub_key_params,
                        &client_data,
                        &options,
                        &mut att_ptr,
                    )
                };
                drop(in_flight);
                let _guard = AttestationPtrGuard { api, ptr: att_ptr };
                if hr != WIN_S_OK {
                    return Err(Box::new(map_windows_hresult(hr)));
                }
                if att_ptr.is_null() {
                    return Err(Box::new(PasskeyError::Internal {
                        code: "bridge_invalid_response",
                    }));
                }
                // SAFETY: `att_ptr` is non-null and initialized by `WebAuthNAuthenticatorMakeCredential` on `S_OK`.
                let (cred_id, att_obj, transports) = unsafe {
                    let dw_version = std::ptr::addr_of!((*att_ptr).dw_version).read();
                    let cred_id = copy_webauthn_bytes(
                        std::ptr::addr_of!((*att_ptr).pb_credential_id).read(),
                        std::ptr::addr_of!((*att_ptr).cb_credential_id).read(),
                        MAX_CREDENTIAL_ID_BYTES,
                    )?;
                    let att_obj = copy_webauthn_bytes(
                        std::ptr::addr_of!((*att_ptr).pb_attestation_object).read(),
                        std::ptr::addr_of!((*att_ptr).cb_attestation_object).read(),
                        MAX_RESPONSE_BLOB_BYTES,
                    )?;
                    let transports = if dw_version >= 3 {
                        let mask = std::ptr::addr_of!((*att_ptr).dw_used_transport).read();
                        decode_windows_transports(mask)
                    } else {
                        Vec::new()
                    };
                    (cred_id, att_obj, transports)
                };
                Ok(PasskeyRegistrationResponse {
                    credential_id_b64url: URL_SAFE_NO_PAD.encode(cred_id.as_slice()),
                    client_data_json_b64url: URL_SAFE_NO_PAD.encode(client_data_buf.as_slice()),
                    attestation_object_b64url: URL_SAFE_NO_PAD.encode(att_obj.as_slice()),
                    transports,
                })
            })
            .await
            .map_err(|_| PasskeyError::Internal {
                code: "windows_webauthn_task_failed",
            })?;
        cancel_guard.disarm();
        result.map_err(|err| *err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win_cancel_sync_blocks_aborted_start_and_notifies_completion() {
        let sync = WinCancelSync::new();
        *sync.state.lock().unwrap() = WinCancelState::Aborted;
        assert!(sync.is_aborted());
        assert!(sync.enter_in_flight().is_none());

        let sync2 = WinCancelSync::new();
        let guard = sync2.enter_in_flight().unwrap();
        assert_eq!(*sync2.state.lock().unwrap(), WinCancelState::InFlight);
        drop(guard);
        assert_eq!(*sync2.state.lock().unwrap(), WinCancelState::Done);
    }
}
