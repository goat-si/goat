//! OS metered-network detection: bounded probes and parsers for Linux, macOS and Windows output.

use std::time::Duration;

pub(super) const OS_METERED_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Runs one OS metered-network probe and returns its stdout, or None when it cannot start, fails, exits
/// unsuccessfully or outlives [OS_METERED_PROBE_TIMEOUT] (then kill_on_drop kills it). It is spawned under
/// the host's spawn lock (goat2_engine_api::spawn_guard): its stdio pipes are made there, so no child
/// spawned meanwhile inherits them. stdout and stderr are piped, as tokio's `output()` set them.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(super) async fn run_metered_probe(cmd: &mut tokio::process::Command) -> Option<String> {
    finish_metered_probe(spawn_metered_probe(cmd)?).await
}

/// Spawns a metered-network probe under the spawn lock with the stdio `run_metered_probe` describes and
/// kill_on_drop; None when it cannot start.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(super) fn spawn_metered_probe(
    cmd: &mut tokio::process::Command,
) -> Option<tokio::process::Child> {
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()
}

/// Collects a spawned probe's stdout within [OS_METERED_PROBE_TIMEOUT]; None on a wait error, a timeout
/// (the dropped child is killed) or an unsuccessful exit.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(super) async fn finish_metered_probe(child: tokio::process::Child) -> Option<String> {
    let out = tokio::time::timeout(OS_METERED_PROBE_TIMEOUT, child.wait_with_output())
        .await
        .ok()?
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The system's own `name`, None when there is none.
#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn probe_command(name: &'static str) -> Option<tokio::process::Command> {
    goat2_host_kit::fenced_start::system_command_off_runtime(name)
        .await
        .inspect_err(|error| goat2_host_kit::fenced_start::log_refusal(name, error))
        .ok()
}

/// Best-effort OS metered-network probe (bounded to 2s, fails open to `false` when the OS probe
/// utility is unavailable so downloads still work in minimal containers).
pub(super) async fn detect_os_metered_network() -> bool {
    #[cfg(target_os = "linux")]
    {
        let Some(mut cmd) = probe_command("busctl").await else {
            return false;
        };
        cmd.args([
            "get-property",
            "org.freedesktop.NetworkManager",
            "/org/freedesktop/NetworkManager",
            "org.freedesktop.NetworkManager",
            "Metered",
        ]);
        let Some(stdout) = run_metered_probe(&mut cmd).await else {
            return false;
        };
        parse_linux_nm_metered_output(&stdout)
    }

    #[cfg(target_os = "macos")]
    {
        let Some(mut route_cmd) = probe_command("route").await else {
            return false;
        };
        route_cmd.args(["-n", "get", "default"]);
        let Some(route_text) = run_metered_probe(&mut route_cmd).await else {
            return false;
        };
        let Some(iface) = parse_macos_default_interface(&route_text) else {
            return false;
        };
        if iface.starts_with("pdp_ip") {
            return true;
        }
        let Some(mut if_cmd) = probe_command("ifconfig").await else {
            return false;
        };
        if_cmd.args(["-v", &iface]);
        let Some(if_text) = run_metered_probe(&mut if_cmd).await else {
            return false;
        };
        parse_macos_ifconfig_metered(&if_text)
    }

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut if_cmd = tokio::process::Command::new("netsh");
        if_cmd
            .args(["wlan", "show", "interfaces"])
            .creation_flags(CREATE_NO_WINDOW);
        let Some(if_text) = run_metered_probe(&mut if_cmd).await else {
            return false;
        };
        let Some(profile) = parse_windows_wlan_profile(&if_text) else {
            return false;
        };
        let mut prof_cmd = tokio::process::Command::new("netsh");
        prof_cmd
            .args(["wlan", "show", "profile", &format!("name={profile}")])
            .creation_flags(CREATE_NO_WINDOW);
        let Some(prof_text) = run_metered_probe(&mut prof_cmd).await else {
            return false;
        };
        parse_windows_netsh_metered(&prof_text)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        false
    }
}

/// Parses `busctl get-property ... Metered` output (`u 1` = YES, `u 3` = GUESS_YES).
#[cfg(any(target_os = "linux", test))]
pub(super) fn parse_linux_nm_metered_output(stdout: &str) -> bool {
    let mut parts = stdout.split_whitespace();
    if parts.next() != Some("u") {
        return false;
    }
    matches!(parts.next(), Some("1" | "3"))
}

/// Parses `route -n get default` output on macOS to extract the default route interface name.
#[cfg(any(target_os = "macos", test))]
pub(super) fn parse_macos_default_interface(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("interface:") {
            let iface = rest.trim();
            if !iface.is_empty()
                && iface.len() <= 32
                && iface
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            {
                return Some(iface.to_owned());
            }
        }
    }
    None
}

/// Parses `ifconfig -v <iface>` output on macOS for kernel `expensive`/`constrained`/Cellular flags.
#[cfg(any(target_os = "macos", test))]
pub(super) fn parse_macos_ifconfig_metered(stdout: &str) -> bool {
    for line in stdout.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("type: cellular") {
            return true;
        }
        if lower
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|tok| matches!(tok, "expensive" | "constrained"))
        {
            return true;
        }
    }
    false
}

/// Extracts the active WLAN profile name from `netsh wlan show interfaces`.
#[cfg(any(target_os = "windows", test))]
pub(super) fn parse_windows_wlan_profile(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some((key, val)) = trimmed.split_once(':')
            && key.trim().eq_ignore_ascii_case("Profile")
        {
            let name = val.trim();
            if !name.is_empty() && !name.contains(['\r', '\n']) {
                return Some(name.to_owned());
            }
        }
    }
    None
}

/// Parses `netsh wlan show profile name=<profile>` for metered Cost (`Fixed` or `Variable`).
#[cfg(any(target_os = "windows", test))]
pub(super) fn parse_windows_netsh_metered(stdout: &str) -> bool {
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some((key, val)) = trimmed.split_once(':')
            && key.trim().eq_ignore_ascii_case("Cost")
        {
            let cost = val.trim().to_ascii_lowercase();
            return matches!(cost.as_str(), "fixed" | "variable");
        }
    }
    false
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[path = "metered_fenced_tests.rs"]
mod fenced_tests;
