//! Host-side UIPI pre-refusal for Windows computer use input.
//!
//! Windows' User Interface Privilege Isolation drops input sent to a window whose process runs at a
//! higher integrity level (or elevated, from an unelevated sender) and still reports success. The
//! pinned driver refuses such input in its own preflight (`target_elevated`); the host checks the
//! same rule before it starts an input at all, so a doomed input never shows the agent cursor, opens
//! an input span or costs a driver round trip, and the answer is the same Tier 1
//! `elevated_window_restricted` refusal either way.
//!
//! Whose token: the host runs the driver as its own child (`cua-driver mcp --direct --embedded`,
//! manifest `asInvoker`, `uiAccess="false"`), so the driver's token is the host's, and computer use
//! never runs elevated (ADR-0023, `permissions.rs`). Comparing the target with the host's own token
//! therefore never refuses input the driver would deliver. A host token carrying uiAccess skips the
//! check, as the driver's rule does.
//!
//! The host refuses only on proof: a higher integrity level, an elevated target from an unelevated
//! host, or a target token Windows will not let this user read (the driver treats that as elevated
//! too). A window that is gone, a pid of 0 or a probe that fails for any other reason defers to the
//! driver, whose preflight stays fail-closed. Off Windows there is no UIPI and nothing is refused.

/// `SECURITY_MANDATORY_MEDIUM_RID` and friends, for naming integrity levels in refusals.
const UNTRUSTED_RID: u32 = 0;
const LOW_RID: u32 = 0x1000;
const MEDIUM_RID: u32 = 0x2000;
const MEDIUM_PLUS_RID: u32 = 0x2100;
const HIGH_RID: u32 = 0x3000;
const SYSTEM_RID: u32 = 0x4000;

/// The token facts UIPI decides on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenFacts {
    /// Mandatory integrity level RID (`TokenIntegrityLevel`).
    pub integrity_rid: u32,
    /// `TokenElevation`.
    pub elevated: bool,
    /// `TokenUIAccess`.
    pub ui_access: bool,
}

/// What probing the target process's token found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetProbe {
    Facts(TokenFacts),
    /// Windows refused to open the process or its token for this user: an elevated, protected or
    /// other-user process.
    AccessDenied,
    /// The process is gone or the probe failed for another reason: no evidence either way.
    Unknown,
}

/// A host-side UIPI refusal: nothing was sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UipiRefusal {
    /// Machine-readable cause, the driver's words: `integrity_higher`, `target_elevated` or
    /// `target_token_access_denied`.
    pub reason: &'static str,
    pub target_pid: u32,
    pub own_integrity: &'static str,
    pub target_integrity: Option<&'static str>,
}

impl UipiRefusal {
    /// The sentence for the agent and the person.
    pub fn message(&self) -> String {
        let target = match self.target_integrity {
            Some(level) => format!("{level} integrity"),
            None => "a privilege level this user cannot read".to_owned(),
        };
        format!(
            "The target window's process runs at {target}, above computer use ({} integrity, reason {}); Windows would drop this input without an error, so nothing was sent.",
            self.own_integrity, self.reason
        )
    }
}

/// The name Windows tools use for an integrity RID.
pub fn integrity_name(rid: u32) -> &'static str {
    match rid {
        UNTRUSTED_RID => "Untrusted",
        LOW_RID => "Low",
        MEDIUM_RID => "Medium",
        MEDIUM_PLUS_RID => "Medium+",
        HIGH_RID => "High",
        SYSTEM_RID => "System",
        _ => "unknown",
    }
}

/// The UIPI rule: refuse when Windows would silently drop input from `own` to `target`.
/// `own` is `None` when the host could not read its own token; the driver decides then.
pub fn decide(
    own: Option<TokenFacts>,
    target: TargetProbe,
    target_pid: u32,
) -> Option<UipiRefusal> {
    let own = own?;
    if own.ui_access {
        return None;
    }
    let (reason, target_integrity) = match target {
        TargetProbe::Unknown => return None,
        TargetProbe::AccessDenied => ("target_token_access_denied", None),
        TargetProbe::Facts(target) if target.integrity_rid > own.integrity_rid => (
            "integrity_higher",
            Some(integrity_name(target.integrity_rid)),
        ),
        TargetProbe::Facts(target) if target.elevated && !own.elevated => (
            "target_elevated",
            Some(integrity_name(target.integrity_rid)),
        ),
        TargetProbe::Facts(_) => return None,
    };
    Some(UipiRefusal {
        reason,
        target_pid,
        own_integrity: integrity_name(own.integrity_rid),
        target_integrity,
    })
}

/// Which process to probe: the live owner of `window_id` when the window still exists (a bound pid
/// can be stale after a relaunch or reused), else the bound pid. `None` defers to the driver: no
/// target, the host itself, or a window that is gone.
pub fn target_pid(
    window_id: u64,
    bound_pid: u64,
    window_owner: Option<u32>,
    own_pid: u32,
) -> Option<u32> {
    let pid = if window_id != 0 {
        window_owner?
    } else {
        u32::try_from(bound_pid).ok()?
    };
    (pid != 0 && pid != own_pid).then_some(pid)
}

/// Checks the window an input is about to target. `None` lets the input go on to the driver.
pub fn preflight(window_id: u64, bound_pid: u64) -> Option<UipiRefusal> {
    #[cfg(windows)]
    {
        let own_pid = std::process::id();
        let pid = target_pid(window_id, bound_pid, win::window_owner(window_id), own_pid)?;
        decide(win::own_facts(), win::probe(pid), pid)
    }
    #[cfg(not(windows))]
    {
        let _ = (window_id, bound_pid);
        None
    }
}

/// Whether this host process runs elevated (`TokenElevation`). The driver runs as the host's
/// child with the host's token, so this is the driver's elevation too. `None` off Windows or
/// when the token cannot be read.
pub fn host_elevated() -> Option<bool> {
    #[cfg(windows)]
    {
        win::own_facts().map(|facts| facts.elevated)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Fail-closed single-handle privilege check for Windows host-side process identity resolution
/// (#5974). Returns `true` ONLY when both this host's token and `process_handle`'s token are
/// readable AND the target runs at the same or lower integrity level without elevated or
/// `uiAccess` privilege above the host. Any `AccessDenied`, probe error, null/sentinel handle,
/// or unreadable own token returns `false`.
///
/// # Safety
/// `process_handle` must be a live Win32 process `HANDLE` opened with at least
/// `PROCESS_QUERY_LIMITED_INFORMATION` (not null and not `INVALID_HANDLE_VALUE`).
#[cfg(windows)]
pub(crate) unsafe fn is_handle_same_or_lower_privilege(
    process_handle: *mut std::ffi::c_void,
) -> bool {
    // Defensively reject null and `INVALID_HANDLE_VALUE` (`-1`, which aliases `GetCurrentProcess()`
    // on Windows and would otherwise fail open against our own token).
    if process_handle.is_null() || process_handle == (-1isize as *mut std::ffi::c_void) {
        return false;
    }
    let Some(own) = win::own_facts() else {
        return false;
    };
    let Some(target) = win::facts_for_handle(process_handle) else {
        return false;
    };
    target.integrity_rid <= own.integrity_rid
        && (!target.elevated || own.elevated)
        && (!target.ui_access || own.ui_access)
}

/// Live owner PID of `window_id` (`GetWindowThreadProcessId`), `None` if invalid or gone.
#[cfg(windows)]
pub(crate) fn window_owner_pid(window_id: u64) -> Option<u32> {
    win::window_owner(window_id)
}

#[cfg(windows)]
mod win {
    use super::{TargetProbe, TokenFacts};
    use std::ffi::c_void;

    type Handle = *mut c_void;

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_ELEVATION_CLASS: u32 = 20;
    const TOKEN_INTEGRITY_LEVEL_CLASS: u32 = 25;
    const TOKEN_UI_ACCESS_CLASS: u32 = 26;
    const ERROR_ACCESS_DENIED: i32 = 5;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(desired_access: u32, inherit: i32, process_id: u32) -> Handle;
        fn GetCurrentProcess() -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: Handle, desired_access: u32, token: *mut Handle) -> i32;
        fn GetTokenInformation(
            token: Handle,
            class: u32,
            info: *mut c_void,
            info_len: u32,
            return_len: *mut u32,
        ) -> i32;
        fn GetSidSubAuthorityCount(sid: *mut c_void) -> *mut u8;
        fn GetSidSubAuthority(sid: *mut c_void, index: u32) -> *mut u32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowThreadProcessId(hwnd: isize, process_id: *mut u32) -> u32;
    }

    /// Closes a handle this module opened.
    struct Owned(Handle);
    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: the handle came from OpenProcess/OpenProcessToken and is closed once here.
            unsafe { CloseHandle(self.0) };
        }
    }

    enum ProbeError {
        AccessDenied,
        Failed,
    }

    fn last_error() -> ProbeError {
        if std::io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED) {
            ProbeError::AccessDenied
        } else {
            ProbeError::Failed
        }
    }

    pub(super) fn window_owner(window_id: u64) -> Option<u32> {
        if window_id == 0 {
            return None;
        }
        let hwnd = isize::try_from(window_id).ok()?;
        let mut pid = 0u32;
        // SAFETY: GetWindowThreadProcessId only reads the window handle value; an invalid handle
        // returns 0 and leaves pid at 0.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        (thread != 0 && pid != 0).then_some(pid)
    }

    /// Reads one fixed-size token information class.
    fn read_u32(token: Handle, class: u32) -> Result<u32, ProbeError> {
        let mut value = 0u32;
        let mut len = 0u32;
        // SAFETY: `value` is a writable 4-byte buffer and its size is passed.
        let ok = unsafe {
            GetTokenInformation(
                token,
                class,
                (&mut value as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
                &mut len,
            )
        };
        if ok == 0 {
            Err(last_error())
        } else {
            Ok(value)
        }
    }

    fn integrity_rid(token: Handle) -> Result<u32, ProbeError> {
        let mut len = 0u32;
        // SAFETY: a null buffer of length 0 asks only for the needed size.
        unsafe {
            GetTokenInformation(
                token,
                TOKEN_INTEGRITY_LEVEL_CLASS,
                std::ptr::null_mut(),
                0,
                &mut len,
            )
        };
        if len == 0 {
            return Err(last_error());
        }
        // u64 words keep the TOKEN_MANDATORY_LABEL (a pointer first) aligned.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: `buf` holds at least `len` writable bytes.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TOKEN_INTEGRITY_LEVEL_CLASS,
                buf.as_mut_ptr().cast(),
                len,
                &mut len,
            )
        };
        if ok == 0 {
            return Err(last_error());
        }
        // SAFETY: TOKEN_MANDATORY_LABEL starts with SID_AND_ATTRIBUTES, whose first field is the SID
        // pointer into `buf`, which stays alive for these reads. A mandatory label SID has at least
        // one sub-authority, the last of which is the integrity RID.
        unsafe {
            let sid = *(buf.as_ptr() as *const *mut c_void);
            if sid.is_null() {
                return Err(ProbeError::Failed);
            }
            let count = *GetSidSubAuthorityCount(sid);
            if count == 0 {
                return Err(ProbeError::Failed);
            }
            Ok(*GetSidSubAuthority(sid, u32::from(count) - 1))
        }
    }

    fn facts(process: Handle) -> Result<TokenFacts, ProbeError> {
        let mut token: Handle = std::ptr::null_mut();
        // SAFETY: `process` is a live process handle; `token` receives a new handle on success.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(last_error());
        }
        let token = Owned(token);
        Ok(TokenFacts {
            integrity_rid: integrity_rid(token.0)?,
            elevated: read_u32(token.0, TOKEN_ELEVATION_CLASS)? != 0,
            ui_access: read_u32(token.0, TOKEN_UI_ACCESS_CLASS)? != 0,
        })
    }

    pub(super) fn facts_for_handle(process: Handle) -> Option<TokenFacts> {
        facts(process).ok()
    }

    pub(super) fn own_facts() -> Option<TokenFacts> {
        // SAFETY: GetCurrentProcess returns a pseudo handle that needs no closing.
        facts(unsafe { GetCurrentProcess() }).ok()
    }

    pub(super) fn probe(pid: u32) -> TargetProbe {
        // SAFETY: OpenProcess returns null on failure and a handle we own on success.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return match last_error() {
                ProbeError::AccessDenied => TargetProbe::AccessDenied,
                ProbeError::Failed => TargetProbe::Unknown,
            };
        }
        let process = Owned(process);
        match facts(process.0) {
            Ok(facts) => TargetProbe::Facts(facts),
            Err(ProbeError::AccessDenied) => TargetProbe::AccessDenied,
            Err(ProbeError::Failed) => TargetProbe::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEDIUM: TokenFacts = TokenFacts {
        integrity_rid: MEDIUM_RID,
        elevated: false,
        ui_access: false,
    };
    const HIGH_ELEVATED: TokenFacts = TokenFacts {
        integrity_rid: HIGH_RID,
        elevated: true,
        ui_access: false,
    };

    #[test]
    fn refuses_only_on_proof_of_a_higher_target() {
        let refusal = decide(Some(MEDIUM), TargetProbe::Facts(HIGH_ELEVATED), 42).unwrap();
        assert_eq!(refusal.reason, "integrity_higher");
        assert_eq!(refusal.target_pid, 42);
        assert_eq!(refusal.own_integrity, "Medium");
        assert_eq!(refusal.target_integrity, Some("High"));
        assert!(
            refusal.message().contains("nothing was sent"),
            "{}",
            refusal.message()
        );

        // Elevated at the same integrity level (a filtered admin token raised to Medium).
        let elevated_same_level = TokenFacts {
            elevated: true,
            ..MEDIUM
        };
        assert_eq!(
            decide(Some(MEDIUM), TargetProbe::Facts(elevated_same_level), 7).map(|r| r.reason),
            Some("target_elevated")
        );
        // Windows would not let this user read the target's token: treated as elevated.
        let denied = decide(Some(MEDIUM), TargetProbe::AccessDenied, 7).unwrap();
        assert_eq!(denied.reason, "target_token_access_denied");
        assert_eq!(denied.target_integrity, None);
        assert!(denied.message().contains("cannot read"));

        // Same or lower levels pass.
        assert_eq!(decide(Some(MEDIUM), TargetProbe::Facts(MEDIUM), 7), None);
        let low = TokenFacts {
            integrity_rid: LOW_RID,
            ..MEDIUM
        };
        assert_eq!(decide(Some(MEDIUM), TargetProbe::Facts(low), 7), None);
        assert_eq!(
            decide(Some(HIGH_ELEVATED), TargetProbe::Facts(HIGH_ELEVATED), 7),
            None
        );
    }

    #[test]
    fn defers_to_the_driver_without_evidence() {
        // The target is gone or the probe failed: the driver's own fail-closed preflight decides.
        assert_eq!(decide(Some(MEDIUM), TargetProbe::Unknown, 7), None);
        // The host could not read its own token.
        assert_eq!(decide(None, TargetProbe::Facts(HIGH_ELEVATED), 7), None);
        assert_eq!(decide(None, TargetProbe::AccessDenied, 7), None);
        // A uiAccess sender may drive higher windows, as in the driver's rule.
        let ui_access = TokenFacts {
            ui_access: true,
            ..MEDIUM
        };
        assert_eq!(
            decide(Some(ui_access), TargetProbe::Facts(HIGH_ELEVATED), 7),
            None
        );
        assert_eq!(decide(Some(ui_access), TargetProbe::AccessDenied, 7), None);
    }

    /// #5973. Observe reads a closed bound window from its handle: a live window names its
    /// owner, a destroyed one names none.
    #[cfg(windows)]
    #[test]
    fn a_destroyed_window_has_no_owner() {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn CreateWindowExW(
                ex_style: u32,
                class: *const u16,
                name: *const u16,
                style: u32,
                x: i32,
                y: i32,
                width: i32,
                height: i32,
                parent: isize,
                menu: isize,
                instance: isize,
                param: *mut std::ffi::c_void,
            ) -> isize;
            fn DestroyWindow(hwnd: isize) -> i32;
        }
        const HWND_MESSAGE: isize = -3;
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: a message-only STATIC window; the class name is NUL-terminated and outlives
        // the call.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                0,
                0,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(hwnd, 0);
        assert_eq!(window_owner_pid(hwnd as u64), Some(std::process::id()));
        // SAFETY: destroys the window this thread created above, once.
        assert_ne!(unsafe { DestroyWindow(hwnd) }, 0);
        assert_eq!(window_owner_pid(hwnd as u64), None);
    }

    #[test]
    fn probes_the_live_window_owner() {
        // A bound window that still exists is checked through its live owner, never a stale pid.
        assert_eq!(target_pid(0x1234, 10, Some(20), 1), Some(20));
        // The window is gone: defer (the driver answers window_id_not_found).
        assert_eq!(target_pid(0x1234, 10, None, 1), None);
        // No window bound yet: the bound pid.
        assert_eq!(target_pid(0, 10, None, 1), Some(10));
        // No target, or the host itself.
        assert_eq!(target_pid(0, 0, None, 1), None);
        assert_eq!(target_pid(0x1234, 10, Some(1), 1), None);
        assert_eq!(target_pid(0, u64::MAX, None, 1), None);
    }

    #[test]
    fn names_integrity_levels_like_windows() {
        for (rid, name) in [
            (0, "Untrusted"),
            (0x1000, "Low"),
            (0x2000, "Medium"),
            (0x2100, "Medium+"),
            (0x3000, "High"),
            (0x4000, "System"),
            (0x2fff, "unknown"),
        ] {
            assert_eq!(integrity_name(rid), name);
        }
    }

    #[test]
    fn off_windows_nothing_is_refused() {
        if cfg!(windows) {
            return;
        }
        assert_eq!(preflight(0x1234, 4), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_probe_reads_real_tokens() {
        // The test process itself: readable facts, and never refused against itself.
        let own = win::own_facts().expect("own token is readable");
        assert_ne!(integrity_name(own.integrity_rid), "unknown");
        assert_eq!(decide(Some(own), win::probe(std::process::id()), 1), None);
        // A pid that does not exist defers to the driver.
        assert_eq!(win::probe(0xFFFF_FFF0), TargetProbe::Unknown);
        // A window handle that does not exist resolves to no owner.
        assert_eq!(win::window_owner(0x7FFF_FFF0), None);
        // System (pid 4): whatever this runner may read of it, the rule follows the facts.
        let expected = !own.ui_access
            && match win::probe(4) {
                TargetProbe::AccessDenied => true,
                TargetProbe::Facts(target) => {
                    target.integrity_rid > own.integrity_rid || (target.elevated && !own.elevated)
                }
                TargetProbe::Unknown => false,
            };
        assert_eq!(decide(Some(own), win::probe(4), 4).is_some(), expected);
    }
}
