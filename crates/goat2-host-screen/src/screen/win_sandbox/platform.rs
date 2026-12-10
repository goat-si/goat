//! The Windows AppContainer sandbox for the screen cell: handles, Job Objects, profiles and the first-run probe.
use super::*;
use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::path::Path;
use std::ptr;
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, FALSE, HANDLE, HANDLE_FLAG_INHERIT,
    INVALID_HANDLE_VALUE, SetHandleInformation, TRUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{
    FreeSid, GetTokenInformation, PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES, TOKEN_GROUPS,
    TOKEN_QUERY, TokenCapabilities, TokenIsAppContainer,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOB_OBJECT_LIMIT_PROCESS_TIME, JOB_OBJECT_UILIMIT,
    JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD,
    JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
    JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, SetInformationJobObject,
    TerminateJobObject,
};
// winnt.h JOB_OBJECT_UILIMIT_ALL (0xFF); windows-sys 0.61 exports only the eight single flags.
const JOB_OBJECT_UILIMIT_ALL: JOB_OBJECT_UILIMIT = JOB_OBJECT_UILIMIT_HANDLES
    | JOB_OBJECT_UILIMIT_READCLIPBOARD
    | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
    | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
    | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
    | JOB_OBJECT_UILIMIT_GLOBALATOMS
    | JOB_OBJECT_UILIMIT_DESKTOP
    | JOB_OBJECT_UILIMIT_EXITWINDOWS;
const _: () = assert!(JOB_OBJECT_UILIMIT_ALL == 0xFF);
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    DETACHED_PROCESS, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetCurrentProcess, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    OpenProcessToken, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    STARTUPINFOW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: usize = 0x0002_0002;
const PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY: usize = 0x0002_0007;
const PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES: usize = 0x0002_0009;
const PROC_THREAD_ATTRIBUTE_JOB_LIST: usize = 0x0002_000D;
const PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY: usize = 0x0002_000E;
const PROCESS_CREATION_CHILD_PROCESS_RESTRICTED: u32 = 1;

const JOB_MEMORY_LIMIT_BYTES: usize = 512 * 1024 * 1024;
// 60 seconds in 100-nanosecond intervals.
const JOB_PROCESS_TIME_100NS: i64 = 60 * 10_000_000;

// Process mitigation policy queries for pre-flight verification.
const PROCESS_DYNAMIC_CODE_POLICY: i32 = 2;
const PROCESS_CHILD_PROCESS_POLICY: i32 = 13;

#[repr(C)]
struct ProcessMitigationDynamicCodePolicy {
    flags: u32,
}

#[repr(C)]
struct ProcessMitigationChildProcessPolicy {
    flags: u32,
}

#[link(name = "userenv")]
unsafe extern "system" {
    fn CreateAppContainerProfile(
        psz_app_container_name: *const u16,
        psz_display_name: *const u16,
        psz_description: *const u16,
        p_capabilities: *const core::ffi::c_void,
        dw_capability_count: u32,
        ppsid_app_container_sid: *mut PSID,
    ) -> i32;

    fn DeleteAppContainerProfile(psz_app_container_name: *const u16) -> i32;

    fn GetAppContainerFolderPath(
        psz_app_container_sid: *const u16,
        ppsz_path: *mut *mut u16,
    ) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemFree(pv: *const core::ffi::c_void);
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn ConvertSidToStringSidW(sid: PSID, string_sid: *mut *mut u16) -> i32;
}

/// Reads a NUL-terminated UTF-16 string.
///
/// # Safety
/// `ptr` must point to a valid NUL-terminated UTF-16 string.
unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
    let mut len = 0usize;
    // SAFETY: the caller guarantees a NUL terminator.
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` u16 values were just read from `ptr`.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
}

/// The folder Windows made for the AppContainer `sid` (`...\Packages\<name>\AC`).
fn container_folder_path(sid: PSID) -> io::Result<String> {
    let mut sid_str: *mut u16 = ptr::null_mut();
    // SAFETY: valid SID and out pointer; the string is freed with LocalFree below.
    if unsafe { ConvertSidToStringSidW(sid, &mut sid_str) } == 0 || sid_str.is_null() {
        return Err(io::Error::last_os_error());
    }
    let _sid_str_guard = LocalMemGuard(sid_str as *mut core::ffi::c_void);
    let mut path: *mut u16 = ptr::null_mut();
    // SAFETY: valid NUL-terminated SID string and out pointer.
    let hr = unsafe { GetAppContainerFolderPath(sid_str, &mut path) };
    if hr < 0 || path.is_null() {
        return Err(io::Error::other(format!(
            "GetAppContainerFolderPath failed: HRESULT 0x{:08x}",
            hr as u32
        )));
    }
    // SAFETY: Windows returned a NUL-terminated string allocated with CoTaskMemAlloc.
    let folder = unsafe { wide_ptr_to_string(path) };
    // SAFETY: frees the string Windows allocated above.
    unsafe { CoTaskMemFree(path as *const core::ffi::c_void) };
    Ok(folder)
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreatePipe(
        h_read_pipe: *mut HANDLE,
        h_write_pipe: *mut HANDLE,
        lp_pipe_attributes: *const SECURITY_ATTRIBUTES,
        n_size: u32,
    ) -> i32;

    fn CreateFileW(
        lp_file_name: *const u16,
        dw_desired_access: u32,
        dw_share_mode: u32,
        lp_security_attributes: *const SECURITY_ATTRIBUTES,
        dw_creation_disposition: u32,
        dw_flags_and_attributes: u32,
        h_template_file: HANDLE,
    ) -> HANDLE;

    fn GetProcessMitigationPolicy(
        h_process: HANDLE,
        mitigation_policy: i32,
        lp_buffer: *mut core::ffi::c_void,
        dw_length: usize,
    ) -> i32;
}

const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const OPEN_EXISTING: u32 = 3;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;

/// Global critical section protecting pipe inheritance & `CreateProcessW` so concurrent spawns
/// in the host can never inherit each other's pipe handles (W3).
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

/// Owned Win32 `HANDLE` closed on drop.
pub struct OwnedHandle(HANDLE);

// SAFETY: Win32 process/job/pipe handles are kernel handles safe to send across threads.
unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    pub fn raw(&self) -> HANDLE {
        self.0
    }

    fn into_raw(self) -> HANDLE {
        let h = self.0;
        std::mem::forget(self);
        h
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: owned valid handle.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// Guard for the child's Job Object: calls TerminateJobObject + CloseHandle on kill() / Drop.
/// It also owns the child's per-spawn AppContainer profile and a handle to the child process:
/// on drop it terminates the job, waits (bounded) for the child to exit, and only then deletes
/// the profile. A child that has not exited in time, or a delete that fails, leaves the
/// profile on the retry list (see [AppContainerProfile]).
pub struct WinJobGuard {
    handle: HANDLE,
    profile: Option<AppContainerProfile>,
    child: Option<OwnedHandle>,
}

/// How long dropping a job guard waits for its terminated child to exit before it leaves the
/// profile for a later retry.
const CHILD_EXIT_WAIT_MS: u32 = 2_000;

unsafe impl Send for WinJobGuard {}
unsafe impl Sync for WinJobGuard {}

impl WinJobGuard {
    pub fn raw(&self) -> HANDLE {
        self.handle
    }

    /// The name of the child's AppContainer profile, while it is registered.
    pub fn profile_name(&self) -> Option<String> {
        self.profile.as_ref().map(AppContainerProfile::name)
    }

    pub fn terminate(&self) {
        if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
            // SAFETY: valid job handle owned by this guard.
            unsafe {
                TerminateJobObject(self.handle, 1);
            }
        }
    }

    /// Keep a handle to the child so drop can wait for its exit.
    fn watch_child(&mut self, process: HANDLE) -> io::Result<()> {
        let mut dup: HANDLE = ptr::null_mut();
        // SAFETY: duplicates a valid process handle within this process.
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                process,
                GetCurrentProcess(),
                &mut dup,
                0,
                FALSE,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if ok == 0 || dup.is_null() {
            return Err(io::Error::last_os_error());
        }
        self.child = Some(OwnedHandle(dup));
        Ok(())
    }
}

impl Drop for WinJobGuard {
    fn drop(&mut self) {
        self.terminate();
        let child = self.child.take();
        // SAFETY: valid owned process handle.
        let exited = child.as_ref().is_none_or(|child| unsafe {
            WaitForSingleObject(child.raw(), CHILD_EXIT_WAIT_MS) == WAIT_OBJECT_0
        });
        if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
            // SAFETY: owned valid handle.
            unsafe {
                CloseHandle(self.handle);
            }
            self.handle = ptr::null_mut();
        }
        // The profile goes only after the child exited; otherwise it waits for a retry.
        if let Some(profile) = self.profile.take() {
            if exited {
                drop(profile);
            } else {
                tracing::warn!(
                    profile = %profile.name(),
                    "a terminated screen cell had not exited; its AppContainer profile is kept for a retry"
                );
                profile.defer(child);
            }
        }
    }
}

/// A per-spawn AppContainer profile registered with CreateAppContainerProfile, deleted on drop
/// together with its storage (%LOCALAPPDATA%\Packages\<name>).
///
/// CreateProcessW with PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES needs a registered
/// profile: a SID from DeriveAppContainerSidFromAppContainerName alone (no profile) makes
/// process creation fail with ERROR_FILE_NOT_FOUND (os error 2), which was every screen cell
/// on Windows (helper_unavailable).
///
/// A delete that fails is recorded and retried before the next profile is created, and by
/// every sweep; a profile left by a crashed host is deleted by the next host start's sweep.
pub struct AppContainerProfile {
    name: Vec<u16>,
    sid: OwnedSid,
}

// SAFETY: the SID is an immutable heap allocation owned by this value.
unsafe impl Send for AppContainerProfile {}
unsafe impl Sync for AppContainerProfile {}

impl AppContainerProfile {
    /// Registers a fresh random 0-capability profile owned by this process.
    pub fn create() -> io::Result<Self> {
        Self::create_named(&random_appcontainer_name())
    }

    /// Registers the profile with this name; fails when it already exists.
    pub(super) fn create_named(name: &str) -> io::Result<Self> {
        retry_pending_deletes();
        // Marked live before it exists, so a concurrent sweep in this process never takes it.
        profile_registry().live.insert(name.to_owned());
        let name_w = to_wide_nul(OsStr::new(name));
        let display_w = to_wide_nul(OsStr::new("GOAT screen cell"));
        let mut sid_raw: PSID = ptr::null_mut();
        // SAFETY: valid NUL-terminated UTF-16 strings, no capabilities, valid out pointer.
        let hr = unsafe {
            CreateAppContainerProfile(
                name_w.as_ptr(),
                display_w.as_ptr(),
                display_w.as_ptr(),
                ptr::null(),
                0,
                &mut sid_raw,
            )
        };
        if hr < 0 || sid_raw.is_null() {
            profile_registry().live.remove(name);
            // A random name never exists already; any failure (ERROR_ALREADY_EXISTS included)
            // is fail-closed, so a cell never joins another cell's profile.
            return Err(io::Error::other(format!(
                "CreateAppContainerProfile failed: HRESULT 0x{:08x}",
                hr as u32
            )));
        }
        Ok(Self {
            name: name_w,
            sid: OwnedSid(sid_raw),
        })
    }

    /// The profile's name without the trailing NUL.
    pub fn name(&self) -> String {
        String::from_utf16_lossy(&self.name[..self.name.len().saturating_sub(1)])
    }

    fn sid(&self) -> PSID {
        self.sid.0
    }

    /// Leave the profile registered and put it on the retry list with the handle of its cell,
    /// so it is deleted only after that cell exited. Transitions out of `live` and into
    /// `pending`/`overflow` under a single lock so a concurrent sweep sees zero gap.
    fn defer(self, child: Option<OwnedHandle>) {
        let name = self.name();
        let mut reg = profile_registry();
        reg.record_pending_locked(name.clone(), child);
        reg.live.remove(&name);
        drop(reg);
        std::mem::forget(self);
    }
}

impl Drop for AppContainerProfile {
    fn drop(&mut self) {
        let name = self.name();
        if let Err(err) = delete_profile(&name) {
            tracing::warn!(
                profile = %name,
                error = %err,
                "could not delete a cell AppContainer profile; it is retried later"
            );
            // The cell is gone by now (the job guard waited for it), so no handle is kept.
            // Transition atomically under the single registry lock so sweeps see no gap.
            let mut reg = profile_registry();
            reg.record_pending_locked(name.clone(), None);
            reg.live.remove(&name);
            return;
        }
        profile_registry().live.remove(&name);
    }
}

struct OwnedSid(PSID);
impl Drop for OwnedSid {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: SID allocated by `CreateAppContainerProfile`, freed with `FreeSid`.
            unsafe {
                FreeSid(self.0);
            }
        }
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LocalFree(h_mem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
}

struct LocalMemGuard(*mut core::ffi::c_void);
impl Drop for LocalMemGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: pointer allocated by Windows LocalAlloc-backed APIs.
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}

mod acl;
mod profiles;
mod spawn;

pub use self::acl::ensure_cell_binary_ace;
pub use self::profiles::{
    MAX_OVERFLOW_PROFILES, MAX_PENDING_DELETES, defer_profile_for_test, forget_live_for_test,
    is_live_for_test, leak_profile_for_test, overflow_count_for_test, owner_alive,
    pending_deletes_for_test, process_started, profile_exists_for_test, profile_storage_dir,
    record_pending_for_test, registered_profile_names, retry_pending_deletes, sweep_stale_profiles,
};
use self::profiles::{delete_profile, profile_registry};
use self::spawn::to_wide_nul;
pub use self::spawn::{
    SandboxedWinChild, process_alive_from_wait, spawn_sandboxed, verify_child_sandbox,
};

/// The Windows first-run probe body (no deadline of its own; [run_first_run_probe] and
/// [start_time_probe] bound it): the AppContainer read/execute ACE on the helper (on the
/// blocking pool), a real sandboxed child via ScreenChild::spawn (spawn_sandboxed verifies
/// AppContainer + 0 capabilities + Job Object + ProhibitDynamicCode + NoChildProcessCreation
/// before resume), the hello/boot/ready handshake and one trivial cell.
async fn probe_body(helper_path: std::path::PathBuf) -> Result<(), String> {
    let ace_path = helper_path.clone();
    tokio::task::spawn_blocking(move || ensure_cell_binary_ace(&ace_path))
        .await
        .map_err(|e| format!("cell_binary_ace_failed: {e}"))?
        .map_err(|e| format!("cell_binary_ace_failed: {e}"))?;
    let mut child = crate::screen::child::ScreenChild::spawn(&helper_path)
        .await
        .map_err(|e| format!("sandbox_spawn_failed: {e}"))?;
    let frame = child
        .run(crate::screen::child::CellRequest {
            run_id: "probe",
            turn_id: "probe",
            cell_id: "probe_1",
            code: "return 1 + 1;",
            reset: true,
            limits: serde_json::json!({}),
            wall_ms: 5_000,
            mode: crate::screen::goat_port::CellMode::Code,
            code_ctx: None,
            binding_hints: crate::screen::ScreenBindingHints::empty(),
            upload_roots: &[],
            brain_deadline: None,
        })
        .await
        .map_err(|e| format!("sandbox_probe_eval_failed: {e}"))?;
    child.kill().await;
    if frame["status"] != "completed" || frame["value"] != serde_json::json!(2) {
        return Err(format!(
            "sandbox_probe_unexpected_frame: {}",
            frame["status"]
        ));
    }
    Ok(())
}

/// Run the first-run probe once for this host start (memory only), bounded by the deadline.
pub async fn run_first_run_probe(
    probe_state: &SandboxProbeState,
    helper_path: &Path,
    deadline: std::time::Duration,
) -> Result<(), String> {
    let helper = helper_path.to_path_buf();
    outcome_result(
        probe_state
            .probe_once(deadline, move || probe_body(helper))
            .await,
    )
}

/// What Host::start runs on Windows, all of it under one deadline: delete cell profiles a
/// crashed host left behind (see [sweep_stale_profiles], on the blocking pool), then the probe
/// body.
pub async fn start_time_probe(
    probe_state: &SandboxProbeState,
    helper_path: &Path,
    deadline: std::time::Duration,
) -> Result<(), String> {
    let helper = helper_path.to_path_buf();
    let run = probe_state
        .probe_once(deadline, move || async move {
            match tokio::task::spawn_blocking(sweep_stale_profiles).await {
                Ok(Ok(report)) if !report.deleted.is_empty() => tracing::info!(
                    count = report.deleted.len(),
                    "deleted cell AppContainer profiles left by an earlier host"
                ),
                Ok(Ok(_)) => {}
                Ok(Err(err)) => tracing::warn!(
                    error = %err,
                    "could not sweep stale cell AppContainer profiles"
                ),
                Err(err) => {
                    tracing::warn!(error = %err, "cell AppContainer profile sweep panicked")
                }
            }
            probe_body(helper).await
        })
        .await;
    outcome_result(run)
}

fn outcome_result(run: ProbeRun) -> Result<(), String> {
    match run.outcome {
        SandboxProbeOutcome::Ok => Ok(()),
        SandboxProbeOutcome::Failed(reason) => Err(reason),
    }
}
