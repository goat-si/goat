//! Open the daemon's 0600 redirect file to keep the token off the command line. Print the link
//! only if no browser opens it. The daemon deletes the file on token use, expiry or shutdown.

use std::io::Write;

use goat2_pen_node::dashboard::verbs::{self, Io};
use goat2_pen_store::Home;

use super::Invocation;
use super::common::{Flags, open_state};

#[cfg(all(test, unix))]
mod tests;

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let ch = inv.channel;
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    run_with(
        inv.args,
        &|| open_state(ch),
        &open_in_browser,
        &mut out,
        &mut err,
    )
}

fn run_with(
    args: &[String],
    open: &dyn Fn() -> Result<Home, String>,
    browser: &dyn Fn(&str) -> Result<(), String>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let mut f = Flags::new("dashboard")
        .bool(
            "no-open",
            false,
            "print the address without opening a browser",
        )
        .bool("stop", false, "close the dashboard and end every session");
    let Ok(pos) = f.parse(args) else {
        return 2;
    };
    let call = |home: &Home, req: &serde_json::Value| {
        super::revoke::call(home, req, None).map_err(|e| e.text())
    };
    verbs::dashboard(
        f.get_bool("no-open"),
        f.get_bool("stop"),
        !pos.is_empty(),
        open,
        &call,
        browser,
        &mut Io { out, err },
    )
}

#[cfg(not(target_os = "macos"))]
const NO_DESKTOP: &str = "no desktop to open a browser on";

#[cfg(unix)]
/// Runs `program path` (never with this host's runtime variables) and reports its end as Go's `exec` does.
fn run_opener(
    program: &str,
    path: &str,
    configure: impl FnOnce(&mut std::process::Command),
) -> Result<(), String> {
    let mut cmd = std::process::Command::new(program);
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    configure(&mut cmd);
    let spawned = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn());
    let status = spawned.and_then(|mut child| child.wait()).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("exec: \"{program}\": executable file not found in $PATH")
        } else {
            format!("fork/exec {program}: {e}")
        }
    })?;
    if status.success() {
        return Ok(());
    }
    Err(match status.code() {
        Some(c) => format!("exit status {c}"),
        None => "signal: killed".into(),
    })
}

#[cfg(target_os = "macos")]
fn open_in_browser(path: &str) -> Result<(), String> {
    run_opener("open", path, |_| {})
}

/// `openInBrowser` (other unix): only on a desktop session.
#[cfg(all(unix, not(target_os = "macos")))]
fn open_in_browser(path: &str) -> Result<(), String> {
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if !set("DISPLAY") && !set("WAYLAND_DISPLAY") {
        return Err(NO_DESKTOP.into());
    }
    run_opener("xdg-open", path, |_| {})
}

/// Windows session 0 has no desktop for the default browser.
#[cfg(windows)]
fn open_in_browser(path: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt as _;
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    let mut session = 0u32;
    // SAFETY: session is a valid out pointer for the call's duration.
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) } != 0 && session == 0 {
        return Err(NO_DESKTOP.into());
    }
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new("rundll32");
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.args(["url.dll,FileProtocolHandler", path])
        .creation_flags(CREATE_NO_WINDOW);
    let status = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
        .and_then(|mut child| child.wait())
        .map_err(|e| format!("exec: \"rundll32\": {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("exit status {}", status.code().unwrap_or(1)))
    }
}
