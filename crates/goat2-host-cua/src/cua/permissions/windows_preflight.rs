//! Windows computer-use preflight snapshot, pure evaluator, and Win32 session/desktop
//! probes (`WL-102` / `WL-105` / ADR-0023).

use serde_json::Value;

use super::PlatformPreflightDiagnostics;
use super::status::WindowsPermissionStatus;

/// Pure input snapshot for Windows computer-use preflight evaluation (`WL-105`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowsPreflightSnapshot {
    /// `Some(false)` when running in a non-interactive Windows session (e.g. Session 0 / Services).
    pub interactive_session: Option<bool>,
    /// Windows `SESSIONNAME` environment variable when set (e.g. `"Console"`, `"Services"`).
    pub session_name: Option<String>,
    /// True when UIPI elevation mismatch prevents interacting with elevated/unelevated targets.
    pub uipi_elevation_mismatch: bool,
    /// `Some(false)` when sibling `cua-driver-uia.exe` is missing beside `cua-driver.exe`.
    pub uia_helper_present: Option<bool>,
    /// Expected path to sibling `cua-driver-uia.exe`, if known.
    pub uia_helper_path: Option<std::path::PathBuf>,
    /// Whether the Windows driver or helper is running elevated (Administrator / High IL).
    /// ADR-0023 forbids running CUA elevated (`Some(true)` blocks; `None` when the Windows driver
    /// answered also fails closed).
    pub elevated: Option<bool>,
    /// True when the Windows driver answered `check_permissions`, so missing `elevated` fails closed.
    pub driver_windows_reported: bool,
    /// Whether Windows UI Automation answered (`Some(false)` blocks).
    pub uia_available: Option<bool>,
    /// Active Windows input desktop name (e.g. `"Default"`, `"Winlogon"`, `"unavailable"`).
    /// Anything other than `"Default"` indicates a lock screen or UAC secure desktop and blocks.
    pub input_desktop: Option<String>,
    /// WTS session connect state (e.g. `"active"`, `"disconnected"`). `"disconnected"` blocks.
    pub connect_state: Option<String>,
    /// True when the latest driver start was refused because another account can change the driver's
    /// state folder or the folder that holds it.
    pub state_dir_foreign_control: bool,
}

pub(crate) fn windows_preflight_next_step(code: &str) -> Option<&'static str> {
    Some(match code {
        "windows_preflight_failed" => "Run the Windows desktop preflight again.",
        "windows_non_interactive" => {
            "Launch GOAT 2 from an interactive Windows desktop session (not as a background Session 0 service), then check again."
        }
        "windows_elevated" => "Restart GOAT 2 without Run as administrator, then check again.",
        "windows_elevation_unknown" => {
            "Restart GOAT 2 from a standard (non-Administrator) Windows session, then check again."
        }
        "windows_disconnected" => "Reconnect to your Windows desktop session, then check again.",
        "windows_secure_desktop" => {
            "Unlock the Windows screen or dismiss the Windows security prompt, then check again."
        }
        "windows_token_parent_foreign_control" => {
            "Remove other accounts' permission to change GOAT's data folder and the folder that holds it (Properties, Security), then check again."
        }
        "windows_uia_unavailable" => {
            "Ensure your Windows desktop session is active and retry computer use."
        }
        "windows_uia_helper_missing" => {
            "Reinstall a complete GOAT 2 Windows build (or re-provision the pinned cua-driver archive) so cua-driver-uia.exe sits beside cua-driver.exe, then check again."
        }
        _ => return None,
    })
}

/// Pure evaluator for Windows computer-use preflight diagnostics (`WL-105`).
pub fn evaluate_windows_preflight(
    snapshot: &WindowsPreflightSnapshot,
) -> PlatformPreflightDiagnostics {
    let mut out = PlatformPreflightDiagnostics::default();
    let non_interactive_by_name = snapshot
        .session_name
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("services"));
    if snapshot.interactive_session == Some(false) || non_interactive_by_name {
        let msg = "Windows session is non-interactive (Session 0 / service session); desktop input and screen capture require an interactive user desktop session.".to_owned();
        out.blocking_issues.push(msg);
        out.blocking_code.get_or_insert("windows_non_interactive");
    }
    if snapshot.elevated == Some(true) {
        out.blocking_issues.push(
            "GOAT 2 is running as Administrator; computer use never runs elevated (ADR-0023)."
                .to_owned(),
        );
        out.blocking_code.get_or_insert("windows_elevated");
    } else if snapshot.driver_windows_reported && snapshot.elevated.is_none() {
        out.blocking_issues.push(
            "Could not confirm whether the Windows computer use driver is running unelevated (ADR-0023 fail-closed)."
                .to_owned(),
        );
        out.blocking_code.get_or_insert("windows_elevation_unknown");
    }
    if snapshot
        .connect_state
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("disconnected"))
    {
        out.blocking_issues.push(
            "This Windows session is disconnected, so there is no active desktop to capture or control."
                .to_owned(),
        );
        out.blocking_code.get_or_insert("windows_disconnected");
    }
    if let Some(desktop) = snapshot
        .input_desktop
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !desktop.eq_ignore_ascii_case("Default")
    {
        out.secure_desktop = true;
        out.blocking_issues.push(format!(
            "Windows input desktop is '{desktop}' (lock screen or UAC secure desktop); computer use is paused until the normal Default desktop returns."
        ));
        out.blocking_code.get_or_insert("windows_secure_desktop");
    }
    if snapshot.state_dir_foreign_control {
        out.blocking_issues.push(
            "Another Windows account can change GOAT's computer use folder or the folder that holds it, so the driver was not started."
                .to_owned(),
        );
        out.blocking_code
            .get_or_insert(goat2_engine_api::private_fs::ForeignControl::CODE);
    }
    if snapshot.uia_available == Some(false) {
        out.blocking_issues
            .push("Windows UI Automation did not answer on this desktop.".to_owned());
        out.blocking_code.get_or_insert("windows_uia_unavailable");
    }
    if snapshot.uia_helper_present == Some(false) {
        let location = snapshot
            .uia_helper_path
            .as_ref()
            .map(|p| format!(" at {}", p.display()))
            .unwrap_or_default();
        let msg =
            format!("Missing sibling Windows UI Automation helper cua-driver-uia.exe{location}.");
        out.blocking_issues.push(msg);
        out.blocking_code
            .get_or_insert("windows_uia_helper_missing");
    }
    out.next_step = out
        .blocking_code
        .and_then(windows_preflight_next_step)
        .map(str::to_owned);
    if snapshot.uipi_elevation_mismatch {
        out.advisory_notes.push(
            "Windows UIPI elevation mismatch detected: an unelevated host cannot send input to Administrator windows. Run target apps unelevated or match privilege levels."
                .to_owned(),
        );
    }
    out
}

#[cfg(target_os = "windows")]
fn probe_windows_input_desktop() -> Option<String> {
    use std::ffi::c_void;
    const DESKTOP_READOBJECTS: u32 = 0x0001;
    const UOI_NAME: i32 = 2;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenInputDesktop(dw_flags: u32, f_inherit: i32, dw_desired_access: u32) -> *mut c_void;
        fn GetUserObjectInformationW(
            h_obj: *mut c_void,
            n_index: i32,
            pv_info: *mut c_void,
            n_length: u32,
            lpn_length_needed: *mut u32,
        ) -> i32;
        fn CloseDesktop(h_desktop: *mut c_void) -> i32;
    }
    // SAFETY: Read-only Win32 desktop name query; desktop handle is closed when non-null.
    unsafe {
        let desk = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desk.is_null() {
            return Some("unavailable".to_owned());
        }
        let mut buf = [0u16; 256];
        let mut needed: u32 = 0;
        let ok = GetUserObjectInformationW(
            desk,
            UOI_NAME,
            buf.as_mut_ptr().cast(),
            (buf.len() * std::mem::size_of::<u16>()) as u32,
            &mut needed,
        );
        let _ = CloseDesktop(desk);
        if ok == 0 {
            return Some("unavailable".to_owned());
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

#[cfg(target_os = "windows")]
fn probe_windows_connect_state() -> Option<String> {
    use std::ffi::c_void;
    const WTS_CURRENT_SERVER_HANDLE: *mut c_void = std::ptr::null_mut();
    const WTS_CURRENT_SESSION: u32 = u32::MAX;
    const WTS_CONNECT_STATE: i32 = 8;
    #[link(name = "wtsapi32")]
    unsafe extern "system" {
        fn WTSQuerySessionInformationW(
            h_server: *mut c_void,
            session_id: u32,
            wts_info_class: i32,
            pp_buffer: *mut *mut c_void,
            p_bytes_returned: *mut u32,
        ) -> i32;
        fn WTSFreeMemory(p_memory: *mut c_void);
    }
    // SAFETY: Read-only WTS connect state query; returned buffer is freed via WTSFreeMemory.
    unsafe {
        let mut buf: *mut c_void = std::ptr::null_mut();
        let mut bytes: u32 = 0;
        if WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTS_CONNECT_STATE,
            &mut buf,
            &mut bytes,
        ) == 0
            || buf.is_null()
            || (bytes as usize) < std::mem::size_of::<i32>()
        {
            if !buf.is_null() {
                WTSFreeMemory(buf);
            }
            return None;
        }
        let state_code = std::ptr::read_unaligned(buf.cast::<i32>());
        WTSFreeMemory(buf);
        // WTS_CONNECTSTATE_CLASS: 0 = Active, 4 = Disconnected.
        let label = match state_code {
            0 => "active",
            4 => "disconnected",
            _ => "other",
        };
        Some(label.to_owned())
    }
}

/// Inspects live Windows session interactivity, elevation, secure desktop, RDP state, UIPI
/// signals, and sibling `cua-driver-uia.exe` (`WL-105`).
pub fn probe_windows_preflight(
    driver_exe: Option<&std::path::Path>,
    driver_source: Option<&Value>,
) -> PlatformPreflightDiagnostics {
    probe_windows_preflight_with_status(driver_exe, driver_source, None)
}

/// Like [probe_windows_preflight], directly wiring top-level [WindowsPermissionStatus] fields
/// (`elevated`, `uia`, `input_desktop`, `connect_state`, `session_interactive`) from
/// `check_permissions` (`WL-102` / `WL-105`).
pub fn probe_windows_preflight_with_status(
    driver_exe: Option<&std::path::Path>,
    driver_source: Option<&Value>,
    windows_status: Option<&WindowsPermissionStatus>,
) -> PlatformPreflightDiagnostics {
    let session_name = std::env::var("SESSIONNAME")
        .ok()
        .filter(|s| !s.trim().is_empty());
    #[cfg(target_os = "windows")]
    let host_interactive_session = {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcessId() -> u32;
            fn ProcessIdToSessionId(dw_process_id: u32, p_session_id: *mut u32) -> i32;
        }
        let mut session_id: u32 = 0;
        // SAFETY: passing valid pointer to local u32; kernel32 read-only query.
        let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) } != 0;
        if ok { Some(session_id != 0) } else { None }
    };
    #[cfg(not(target_os = "windows"))]
    let host_interactive_session: Option<bool> = None;

    let interactive_session = windows_status
        .and_then(|w| w.session_interactive)
        .or(host_interactive_session)
        .or_else(|| {
            driver_source
                .and_then(|s| s.get("session_interactive"))
                .and_then(Value::as_bool)
        });

    let elevated = resolve_elevation(
        windows_status.and_then(|w| w.elevated),
        windows_status.and_then(|w| w.helper_elevated),
        driver_source
            .and_then(|s| s.get("elevated"))
            .and_then(Value::as_bool),
        crate::cua::uipi::host_elevated(),
        windows_status.is_some(),
    );
    let uia_available = windows_status.and_then(|w| w.uia).or_else(|| {
        driver_source
            .and_then(|s| s.get("uia"))
            .and_then(Value::as_bool)
    });

    #[cfg(target_os = "windows")]
    let host_input_desktop = probe_windows_input_desktop();
    #[cfg(not(target_os = "windows"))]
    let host_input_desktop: Option<String> = None;

    let input_desktop = windows_status
        .and_then(|w| w.input_desktop.clone())
        .or_else(|| {
            driver_source
                .and_then(|s| s.get("input_desktop").or_else(|| s.get("inputDesktop")))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or(host_input_desktop);

    #[cfg(target_os = "windows")]
    let host_connect_state = probe_windows_connect_state();
    #[cfg(not(target_os = "windows"))]
    let host_connect_state: Option<String> = None;

    let connect_state = windows_status
        .and_then(|w| w.connect_state.clone())
        .or_else(|| {
            driver_source
                .and_then(|s| s.get("connect_state").or_else(|| s.get("connectState")))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or(host_connect_state);

    let source_uipi = driver_source.is_some_and(|s| {
        s.get("uipi_elevation_mismatch")
            .or_else(|| s.get("elevation_mismatch"))
            .or_else(|| s.get("uipi_elevated"))
            .and_then(Value::as_bool)
            == Some(true)
    });
    let (uia_helper_present, uia_helper_path) = match driver_exe.and_then(|p| p.parent()) {
        Some(dir) => {
            let uia = dir.join("cua-driver-uia.exe");
            let present = std::fs::symlink_metadata(&uia).is_ok_and(|m| m.file_type().is_file());
            (Some(present), Some(uia))
        }
        None => (None, None),
    };
    evaluate_windows_preflight(&WindowsPreflightSnapshot {
        interactive_session,
        session_name,
        uipi_elevation_mismatch: source_uipi,
        uia_helper_present,
        uia_helper_path,
        elevated,
        driver_windows_reported: windows_status.is_some(),
        uia_available,
        input_desktop,
        connect_state,
        state_dir_foreign_control: crate::cua::driver::win_token_guard::refused(),
    })
}

/// Merges the driver's, its helper's, the driver source's and the host's own elevation answers
/// (ADR-0023). Any `Some(true)` from any of them blocks; an elevated host token blocks even
/// before the driver answers (the driver inherits that token). When the driver answered
/// (`driver_reported`) without its elevation, no other "not elevated" stands in for it: the
/// answer stays unknown and fails closed.
pub(crate) fn resolve_elevation(
    driver: Option<bool>,
    helper: Option<bool>,
    source: Option<bool>,
    host: Option<bool>,
    driver_reported: bool,
) -> Option<bool> {
    if [driver, helper, source, host].contains(&Some(true)) {
        return Some(true);
    }
    match (driver, helper) {
        // Only "not elevated" is left here: every "elevated" returned above.
        (Some(answer), _) => Some(answer),
        (None, _) if driver_reported => None,
        // A helper's "not elevated" alone says nothing of the driver.
        (None, Some(_)) => None,
        (None, None) => source,
    }
}
