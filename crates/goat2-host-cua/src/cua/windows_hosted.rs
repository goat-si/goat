//! Packaged (UWP / MSIX) app ids, and which app a window of the shared `ApplicationFrameHost.exe` shows.
//!
//! One frame host process owns the top-level windows of many unrelated apps, so nothing known about that
//! process (its path, its `list_apps` row) says which app a window belongs to. The app's own process owns a
//! child window inside the frame, and Windows attests that process's Application User Model ID.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;

use super::approvals::is_excluded;
use super::manifest::{parse_window_grant_key, window_grant_key};
use super::windows_identity::{
    LiveProbeOutcome, WindowsRowIdentity, is_shared_uwp_host_executable, probe_windows_process,
};

const APPS_FOLDER_PREFIX: &str = r"shell:appsfolder\";

/// The app id in `Family_publisher!App`, `Family_publisher` or `shell:appsFolder\...`, without the shell prefix.
/// `None` for anything that is not a packaged app id.
pub fn packaged_app_id(raw: &str) -> Option<&str> {
    let raw = raw.trim();
    let id = match raw.get(..APPS_FOLDER_PREFIX.len()) {
        Some(prefix) if prefix.eq_ignore_ascii_case(APPS_FOLDER_PREFIX) => {
            &raw[APPS_FOLDER_PREFIX.len()..]
        }
        _ => raw,
    };
    let (family, app) = match id.split_once('!') {
        Some((family, app)) => (family, Some(app)),
        None => (id, None),
    };
    let part = |text: &str| {
        !text.is_empty()
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    };
    // A package family ends in the 13-character hash of its publisher.
    let (name, publisher) = family.rsplit_once('_')?;
    (part(name)
        && publisher.len() == 13
        && publisher.bytes().all(|b| b.is_ascii_alphanumeric())
        && app.is_none_or(part))
    .then_some(id)
}

/// Whether `wanted` names the running app `aumid`: the same app, or its package when no app is named.
pub fn names_packaged_app(wanted: &str, aumid: &str) -> bool {
    packaged_app_id(wanted).is_some_and(|wanted| {
        if wanted.contains('!') {
            wanted.eq_ignore_ascii_case(aumid)
        } else {
            aumid
                .split_once('!')
                .is_some_and(|(family, _)| family.eq_ignore_ascii_case(wanted))
        }
    })
}

/// The full ids (`Family_publisher!App`) of the apps `package` has in a `list_apps` listing.
pub fn apps_of_package<'a>(
    rows: impl IntoIterator<Item = &'a serde_json::Value>,
    package: &str,
) -> Vec<String> {
    let mut apps: Vec<String> = rows
        .into_iter()
        .filter_map(serde_json::Value::as_object)
        .filter_map(super::windows_identity::bundle_of_row)
        .filter(|id| names_packaged_app(package, id))
        .collect();
    apps.sort();
    apps.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    apps
}

/// A process with a window inside a frame.
#[derive(Debug, Clone)]
pub struct HostedProcess {
    pub pid: u32,
    pub aumid: Option<String>,
    pub probe: LiveProbeOutcome,
}

/// Which app the frame `window_id` of the frame host `frame_pid` shows. An app Windows does not name is scoped
/// to this one window, never to the frame host, whose other windows belong to other apps.
pub fn resolve_hosted_window_with(
    frame_pid: u32,
    window_id: u64,
    window_owner: &dyn Fn(u64) -> Option<u32>,
    hosted: &dyn Fn(u64) -> Vec<HostedProcess>,
    is_host_owned: &dyn Fn(u32) -> bool,
) -> WindowsRowIdentity {
    if window_id == 0 || window_owner(window_id) != Some(frame_pid) {
        return WindowsRowIdentity::StaleWindowOwner;
    }
    let hosted = hosted(window_id);
    if window_owner(window_id) != Some(frame_pid) {
        return WindowsRowIdentity::StaleWindowOwner;
    }
    let mut unreadable = false;
    for process in &hosted {
        let image_excluded = match &process.probe {
            LiveProbeOutcome::Alive(info) => {
                unreadable |= !info.same_or_lower_privilege;
                is_excluded(&info.image_path)
            }
            LiveProbeOutcome::AccessDenied | LiveProbeOutcome::Unavailable => {
                unreadable = true;
                false
            }
        };
        if image_excluded
            || is_host_owned(process.pid)
            || process.aumid.as_deref().is_some_and(is_excluded)
        {
            return WindowsRowIdentity::Excluded;
        }
    }
    if unreadable {
        return WindowsRowIdentity::Unresolved;
    }
    let mut aumids = hosted.iter().map(|process| process.aumid.as_deref());
    let app = match aumids.next() {
        Some(Some(first)) if aumids.all(|other| other == Some(first)) => Some(first.to_owned()),
        _ => None,
    };
    WindowsRowIdentity::HostedWindow {
        app,
        window: window_grant_key(frame_pid, window_id),
    }
}

/// [resolve_hosted_window_with] on the live desktop. `None` when `pid` is not the frame host.
pub fn resolve_hosted_window(pid: u64, window_id: u64) -> Option<WindowsRowIdentity> {
    let pid = u32::try_from(pid).ok().filter(|pid| *pid > 0)?;
    let LiveProbeOutcome::Alive(frame) = probe_windows_process(pid) else {
        return None;
    };
    if !is_shared_uwp_host_executable(&frame.image_path) {
        return None;
    }
    if !frame.same_or_lower_privilege {
        return Some(WindowsRowIdentity::Unresolved);
    }
    Some(resolve_hosted_window_with(
        pid,
        window_id,
        &super::windows_identity::live_window_owner,
        &live::hosted_processes,
        &super::pid_ownership::is_host_owned_pid,
    ))
}

/// Whether a window still shows the app it was bound as. `now` is [resolve_hosted_window]'s answer. Windows
/// reuses window handles, and the frame host process never changes, so a pid and a handle alone would
/// reach another app. A window bound without an app id is refused once Windows names one: it may be
/// another app's, and binding it again is approved under that name.
pub fn binding_holds(app_id: &str, now: Option<&WindowsRowIdentity>) -> bool {
    match now {
        Some(WindowsRowIdentity::HostedWindow { app: Some(app), .. }) => {
            app.eq_ignore_ascii_case(app_id)
        }
        Some(WindowsRowIdentity::HostedWindow { app: None, window }) => app_id == window,
        Some(_) => false,
        // Only a frame window is bound under a window key or a full package app id, so its frame
        // host is gone.
        None => parse_window_grant_key(app_id).is_none() && packaged_app_id(app_id).is_none(),
    }
}

/// The frame windows bound so far, by owner pid and handle, with the app each was approved as.
static FRAME_WINDOWS: std::sync::LazyLock<Mutex<HashMap<(u32, u64), String>>> =
    std::sync::LazyLock::new(Mutex::default);

/// Records what the frame window of `window` (a [window_grant_key]) was approved as.
pub fn remember_frame_window(window: &str, app_id: &str) {
    let Some(key) = parse_window_grant_key(window) else {
        return;
    };
    let mut windows = FRAME_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    windows.retain(|(pid, window_id), _| {
        super::windows_identity::live_window_owner(*window_id) == Some(*pid)
    });
    windows.insert(key, app_id.to_owned());
}

/// Removes a frame window's grant immediately (for example, when restoring a minimized frame
/// reveals a different app or an unverified identity).
pub fn revoke_frame_window(pid: u32, window_id: u64) {
    FRAME_WINDOWS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&(pid, window_id));
}

#[cfg(test)]
pub(crate) fn insert_frame_window_for_test(pid: u32, window_id: u64, app_id: &str) {
    FRAME_WINDOWS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((pid, window_id), app_id.to_owned());
}

/// The admission key of a frame window that was bound, for another driver that shows the same window.
pub fn bound_frame_window_key(pid: u32, window_id: u64) -> Option<String> {
    FRAME_WINDOWS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(&(pid, window_id))
        .then(|| window_grant_key(pid, window_id))
}

/// Whether `pid` is the shared frame host, whose windows belong to unrelated apps.
pub fn is_frame_host(pid: u64) -> bool {
    cfg!(windows)
        && u32::try_from(pid).is_ok_and(|pid| {
            matches!(probe_windows_process(pid), LiveProbeOutcome::Alive(frame)
                if is_shared_uwp_host_executable(&frame.image_path))
        })
}

/// Whether a driver keeps its grant of a frame window approved as `app`. A minimized app leaves its
/// frame without a name and comes back to it, so only another app or a closed window ends the grant.
pub fn frame_grant_holds(app: &str, now: Option<&WindowsRowIdentity>) -> bool {
    matches!(
        now,
        Some(WindowsRowIdentity::HostedWindow { app: None, .. })
    ) || binding_holds(app, now)
}

/// [frame_grant_holds] for one admitted id. Ids that are not a [window_grant_key] always hold.
pub fn admission_holds(admitted: &str) -> bool {
    let Some((pid, window_id)) = parse_window_grant_key(admitted).filter(|_| cfg!(windows)) else {
        return true;
    };
    let approved = FRAME_WINDOWS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(pid, window_id))
        .cloned();
    approved.is_some_and(|app| {
        frame_grant_holds(
            &app,
            resolve_hosted_window(u64::from(pid), window_id).as_ref(),
        )
    })
}

/// Whether a window with the identity `now` shows one of `apps`. Always true outside a frame.
pub fn shows_one_of(now: Option<&WindowsRowIdentity>, apps: &[String]) -> bool {
    now.is_none() || apps.iter().any(|app| binding_holds(app, now))
}

/// The windows a driver call names, its nested steps included, each with the pid beside it.
pub fn windows_of_call(args: &Value) -> Vec<(Option<u64>, u64)> {
    let number =
        |value: Option<&Value>| value.and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
    let mut windows = Vec::new();
    // Reads name the window themselves, most inputs in their "target".
    for named in [Some(args), args.get("target")].into_iter().flatten() {
        if let Some(window_id) = number(named.get("window_id")).filter(|id| *id > 0) {
            windows.push((number(named.get("pid")), window_id));
        }
    }
    for step in args
        .get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(args) = step.get("args") {
            windows.extend(windows_of_call(args));
        }
    }
    windows
}

/// Maximum time to wait for `ApplicationFrameHost` to reattach its child `CoreWindow`
/// after `bring_to_front` restores a minimized packaged window.
pub const CORE_WINDOW_REATTACH_TIMEOUT: Duration = Duration::from_millis(500);

const CORE_WINDOW_REATTACH_POLL: Duration = Duration::from_millis(25);

/// A minimized bound frame window permitted to run `bring_to_front` that must be re-verified
/// once Windows reattaches its child `CoreWindow`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoringFrameWindow {
    pub pid: u32,
    pub window_id: u64,
    pub approved: String,
}

/// Whether a call may reach a window: `approved` is what it was bound as, if it was a frame window,
/// and `now` is [resolve_hosted_window]'s answer. A frame window nobody bound is never reached.
pub fn frame_call_allowed(approved: Option<&str>, now: Option<&WindowsRowIdentity>) -> bool {
    match approved {
        Some(app) => now.is_some() && binding_holds(app, now),
        None => now.is_none(),
    }
}

/// Like [frame_call_allowed], additionally permitting `bring_to_front` on a bound minimized frame
/// window whose child `CoreWindow` detached while iconic (`HostedWindow { app: None, .. }`) and
/// whose grant still holds. Non-`bring_to_front` tools and non-minimized `app: None` frames remain
/// strictly fail-closed.
pub fn frame_call_allowed_for_tool(
    tool: &str,
    approved: Option<&str>,
    now: Option<&WindowsRowIdentity>,
    is_minimized: bool,
) -> bool {
    if frame_call_allowed(approved, now) {
        return true;
    }
    tool == "bring_to_front"
        && is_minimized
        && matches!(
            (approved, now),
            (
                Some(app),
                Some(WindowsRowIdentity::HostedWindow { app: None, window })
            ) if parse_window_grant_key(app).is_none_or(|_| app == window)
                && frame_grant_holds(app, now)
        )
}

/// [frame_call_allowed] for every window of a driver call ([windows_of_call]). The one check all driver
/// calls pass, so no caller can reach an app that took over a bound frame window.
pub fn windows_stay_bound(windows: &[(Option<u64>, u64)]) -> bool {
    check_windows_for_tool("", windows).is_ok()
}

/// Pre-dispatch frame binding check for `tool`. Returns any minimized bound frame windows allowed
/// solely for `bring_to_front` restoration so the caller re-verifies them after restore succeeds.
pub fn check_windows_for_tool(
    tool: &str,
    windows: &[(Option<u64>, u64)],
) -> Result<Vec<RestoringFrameWindow>, ()> {
    if !cfg!(windows) {
        return Ok(Vec::new());
    }
    let mut restoring = Vec::new();
    for &(pid, window_id) in windows {
        let owner = super::windows_identity::live_window_owner(window_id);
        let Some(pid) = owner.or_else(|| pid.and_then(|pid| u32::try_from(pid).ok())) else {
            continue;
        };
        let approved = FRAME_WINDOWS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(pid, window_id))
            .cloned();
        let is_minimized_before =
            tool == "bring_to_front" && approved.is_some() && live::is_window_minimized(window_id);
        let now = resolve_hosted_window(u64::from(pid), window_id);
        let is_minimized = is_minimized_before && live::is_window_minimized(window_id);
        if !frame_call_allowed_for_tool(tool, approved.as_deref(), now.as_ref(), is_minimized) {
            return Err(());
        }
        if tool == "bring_to_front"
            && !frame_call_allowed(approved.as_deref(), now.as_ref())
            && let Some(approved) = approved
        {
            restoring.push(RestoringFrameWindow {
                pid,
                window_id,
                approved,
            });
        }
    }
    Ok(restoring)
}

/// Polls `probe` up to `max_attempts` times waiting for a restored frame window's child
/// `CoreWindow` to reattach and satisfy [binding_holds]. Invokes `revoke` immediately if a
/// different app occupies the frame or identity cannot be verified within the attempt budget.
pub async fn verify_restored_frame_with<F, W, Fut, R>(
    approved: &str,
    max_attempts: usize,
    mut probe: F,
    mut wait_next: W,
    mut revoke: R,
) -> bool
where
    F: FnMut() -> Option<WindowsRowIdentity>,
    W: FnMut() -> Fut,
    Fut: Future<Output = ()>,
    R: FnMut(),
{
    let attempts = max_attempts.max(1);
    for attempt in 0..attempts {
        let live = probe();
        if binding_holds(approved, live.as_ref()) {
            return true;
        }
        if !frame_grant_holds(approved, live.as_ref()) {
            revoke();
            return false;
        }
        if attempt + 1 < attempts {
            wait_next().await;
        }
    }
    revoke();
    false
}

/// Re-verifies restored minimized frame windows after `bring_to_front` succeeds, revoking any
/// frame whose child `CoreWindow` fails to reattach as the approved app before the deadline.
pub async fn verify_restored_frame_windows(
    restoring: &[RestoringFrameWindow],
    deadline: tokio::time::Instant,
) -> bool {
    let reattach_deadline =
        (tokio::time::Instant::now() + CORE_WINDOW_REATTACH_TIMEOUT).min(deadline);
    for frame in restoring {
        let verified = verify_one_live_restored_frame(frame, reattach_deadline).await;
        if !verified {
            return false;
        }
    }
    true
}

/// Like [verify_restored_frame_windows], returning `None` if `abort_rx` fires while waiting.
pub async fn verify_restored_frame_windows_cancellable(
    restoring: &[RestoringFrameWindow],
    deadline: tokio::time::Instant,
    abort_rx: &mut tokio::sync::watch::Receiver<bool>,
) -> Option<bool> {
    if *abort_rx.borrow() {
        return None;
    }
    tokio::select! {
        biased;
        _ = abort_rx.wait_for(|stopped| *stopped) => None,
        ok = verify_restored_frame_windows(restoring, deadline) => Some(ok),
    }
}

async fn verify_one_live_restored_frame(
    frame: &RestoringFrameWindow,
    reattach_deadline: tokio::time::Instant,
) -> bool {
    loop {
        let live = resolve_hosted_window(u64::from(frame.pid), frame.window_id);
        if binding_holds(&frame.approved, live.as_ref()) {
            return true;
        }
        if !frame_grant_holds(&frame.approved, live.as_ref()) {
            revoke_frame_window(frame.pid, frame.window_id);
            return false;
        }
        let remaining = reattach_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            revoke_frame_window(frame.pid, frame.window_id);
            return false;
        }
        tokio::time::sleep(remaining.min(CORE_WINDOW_REATTACH_POLL)).await;
    }
}

/// Whether `window_id` shows the packaged app `wanted`, in a frame or as the app's own window.
pub fn window_shows_packaged_app(wanted: &str, window_id: u64) -> bool {
    let Some(pid) = super::windows_identity::live_window_owner(window_id) else {
        return false;
    };
    let aumid = match resolve_hosted_window(u64::from(pid), window_id) {
        Some(WindowsRowIdentity::HostedWindow { app, .. }) => app,
        Some(_) => None,
        None => live::app_user_model_id(pid),
    };
    aumid.is_some_and(|aumid| names_packaged_app(wanted, &aumid))
}

#[cfg(not(windows))]
mod live {
    pub(super) fn hosted_processes(_window_id: u64) -> Vec<super::HostedProcess> {
        Vec::new()
    }

    pub(super) fn app_user_model_id(_pid: u32) -> Option<String> {
        None
    }

    pub(super) fn is_window_minimized(_window_id: u64) -> bool {
        false
    }
}

#[cfg(windows)]
mod live {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HWND, LPARAM};
    use windows_sys::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, GetWindowThreadProcessId, IsIconic,
    };

    use super::{HostedProcess, probe_windows_process};

    pub(super) fn is_window_minimized(window_id: u64) -> bool {
        let Some(window) = isize::try_from(window_id).ok().filter(|id| *id != 0) else {
            return false;
        };
        // SAFETY: `IsIconic` accepts any HWND and returns 0 for invalid or non-minimized handles.
        unsafe { IsIconic(window as HWND) != 0 }
    }

    unsafe extern "system" fn add_owner(window: HWND, pids: LPARAM) -> i32 {
        // SAFETY: "pids" is the list [hosted_processes] passes, and it outlives the enumeration.
        let pids = unsafe { &mut *(pids as *mut Vec<u32>) };
        let mut pid = 0u32;
        // SAFETY: "pid" is writable. A stale handle leaves it 0.
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        if pid != 0 && !pids.contains(&pid) {
            pids.push(pid);
        }
        1
    }

    pub(super) fn hosted_processes(window_id: u64) -> Vec<HostedProcess> {
        // Window 0 would list the windows of the whole desktop.
        let Some(window) = isize::try_from(window_id).ok().filter(|id| *id != 0) else {
            return Vec::new();
        };
        let window = window as HWND;
        let mut frame = 0u32;
        let mut pids: Vec<u32> = Vec::new();
        // SAFETY: both pointers are to live locals that neither call keeps.
        unsafe {
            GetWindowThreadProcessId(window, &mut frame);
            EnumChildWindows(window, Some(add_owner), &raw mut pids as LPARAM);
        }
        pids.into_iter()
            .filter(|pid| *pid != frame)
            .map(|pid| HostedProcess {
                pid,
                aumid: app_user_model_id(pid),
                probe: probe_windows_process(pid),
            })
            .collect()
    }

    pub(super) fn app_user_model_id(pid: u32) -> Option<String> {
        // SAFETY: returns null on failure and an owned handle on success.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return None;
        }
        // APPLICATION_USER_MODEL_ID_MAX_LENGTH is 130.
        let mut id = [0u16; 256];
        let mut length = id.len() as u32;
        // SAFETY: "process" is open, and "length" names the size of the writable buffer.
        let result = unsafe { GetApplicationUserModelId(process, &mut length, id.as_mut_ptr()) };
        // SAFETY: "process" was opened above and is closed once.
        unsafe { CloseHandle(process) };
        let id = id.split(|unit| *unit == 0).next()?;
        (result == ERROR_SUCCESS && !id.is_empty())
            .then(|| String::from_utf16(id).ok())
            .flatten()
    }
}

#[cfg(test)]
#[path = "windows_hosted_tests.rs"]
mod tests;
