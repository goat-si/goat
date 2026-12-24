//! Linux computer-use preflight snapshot, pure evaluator, session gate, `XDG_RUNTIME_DIR`
//! validation, and live Wayland/X11/AT-SPI probes (`WL-203` / `WL-206` / `WL-209`).

use serde_json::Value;

use super::PlatformPreflightDiagnostics;
use super::status::LinuxPermissionStatus;

/// Pure input snapshot for Linux computer-use preflight evaluation (`WL-206` / `WL-209`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinuxPreflightSnapshot {
    pub xdg_session_type: Option<String>,
    pub wayland_display: Option<String>,
    pub display: Option<String>,
    /// Wayland compositor socket env vars detected even when `XDG_SESSION_TYPE=tty`.
    pub swaysock: Option<String>,
    pub hyprland_instance_signature: Option<String>,
    pub niri_socket: Option<String>,
    pub umbriel_socket: Option<String>,
    pub xdg_runtime_dir: Option<std::path::PathBuf>,
    /// Problem describing why `XDG_RUNTIME_DIR` is missing, not a real dir, wrong owner, or not `0700`.
    pub xdg_runtime_dir_issue: Option<String>,
    pub xdg_current_desktop: Option<String>,
    /// `Some(true)` when `$XDG_DATA_HOME/gnome-shell/extensions/winrects@cua/metadata.json` exists.
    pub gnome_winrects_installed: Option<bool>,
    /// Path to `wayland-helper/install.sh` (sibling of driver when known).
    pub wayland_install_script: Option<std::path::PathBuf>,
    /// `Some(false)` when `org.a11y.Status.IsEnabled` / `toolkit_accessibility` is disabled.
    pub a11y_enabled: Option<bool>,
    /// `Some(false)` when `DBUS_SESSION_BUS_ADDRESS` is absent in a live session (`WL-206`).
    pub dbus_session_bus_present: Option<bool>,
    /// Parsed GNOME Shell major version on pure Wayland GNOME (`>= 50` blocks, `WL-206`).
    pub gnome_shell_major: Option<u32>,
    /// `Some(false)` when `/dev/uinput` is not writable on X11/XWayland (foreground-only advisory).
    pub uinput_writable: Option<bool>,
    /// `Some(true)` when running under an Xvfb virtual X11 display (`WL-206`).
    pub is_xvfb: Option<bool>,
    /// Top-level `atspi` answer from Linux `check_permissions` (`WL-203` / `WL-206`).
    pub atspi_ok: Option<bool>,
    /// Top-level `wayland_enabled` answer from Linux `check_permissions` (`WL-204`).
    pub wayland_enabled: Option<bool>,
    /// `Some(false)` when `gdbus` is missing on the host while AT-SPI failed (`WL-206` / `WL-211`).
    pub gdbus_available: Option<bool>,
    /// Non-blocking Hyprland `>= 0.57` plugin ABI mismatch diagnostic reported by `cua-driver`
    /// (`linux-hyprland-plugin-abi` / `CWindow::getPID`).
    pub hyprland_plugin_abi_note: Option<String>,
}

/// Inspects `XDG_RUNTIME_DIR`: must exist as a real (non-symlink) directory owned by current euid
/// with mode `0700`. Returns `None` when valid, or an actionable issue description.
pub fn validate_xdg_runtime_dir(path: Option<&std::path::Path>) -> Option<String> {
    let Some(dir) = path.filter(|p| !p.as_os_str().is_empty()) else {
        return Some(
            "XDG_RUNTIME_DIR is unset; set XDG_RUNTIME_DIR to a private 0700 directory owned by your user."
                .to_owned(),
        );
    };
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return Some(format!(
            "XDG_RUNTIME_DIR ({}) does not exist; create it with mode 0700 owned by your user.",
            dir.display()
        ));
    };
    if !meta.file_type().is_dir() {
        return Some(format!(
            "XDG_RUNTIME_DIR ({}) must be a real non-symlink directory with mode 0700.",
            dir.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        if meta.uid() != me {
            return Some(format!(
                "XDG_RUNTIME_DIR ({}) is owned by uid {}, expected current user uid {me}.",
                dir.display(),
                meta.uid()
            ));
        }
        let perms = meta.mode() & 0o777;
        if perms != 0o700 {
            return Some(format!(
                "XDG_RUNTIME_DIR ({}) has permissions {:04o}, expected 0700 (run: chmod 0700 {}).",
                dir.display(),
                perms,
                dir.display()
            ));
        }
        if let Err(err) = crate::cua::driver::unix_socket_guard::verify_ancestor_chain(dir) {
            return Some(format!(
                "XDG_RUNTIME_DIR ({}) has an unsafe ancestor directory: {err}.",
                dir.display()
            ));
        }
    }
    None
}

/// Checks whether GNOME Shell's `winrects@cua/metadata.json` is installed as a regular file.
pub fn gnome_winrects_extension_installed(
    xdg_data_home: Option<&std::path::Path>,
    home_dir: Option<&std::path::Path>,
) -> bool {
    let base = xdg_data_home
        .filter(|p| !p.as_os_str().is_empty())
        .map(std::path::Path::to_path_buf)
        .or_else(|| home_dir.map(|h| h.join(".local").join("share")));
    let Some(base) = base else {
        return false;
    };
    let metadata = base
        .join("gnome-shell")
        .join("extensions")
        .join("winrects@cua")
        .join("metadata.json");
    std::fs::symlink_metadata(&metadata).is_ok_and(|m| m.file_type().is_file())
}

/// Parses `busctl --user get-property ... org.a11y.Status IsEnabled` (`b true`/`b false`) or
/// `gdbus call ... Properties.Get org.a11y.Status IsEnabled` (`(<true>,)`/`(<false>,)`).
pub fn parse_a11y_is_enabled_output(output: &str) -> Option<bool> {
    let trimmed = output.trim();
    if trimmed == "b true" || trimmed.contains("<true>") {
        Some(true)
    } else if trimmed == "b false" || trimmed.contains("<false>") {
        Some(false)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn probe_linux_a11y_enabled(bus: &str) -> Option<bool> {
    use goat2_engine_api::vault_fence::program::unchangeable;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    fn run_short(mut cmd: Command, bus: &str) -> Option<String> {
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        cmd.env("DBUS_SESSION_BUS_ADDRESS", bus)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()?;
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        return None;
                    }
                    let mut buf = Vec::new();
                    if let Some(stdout) = child.stdout.take() {
                        use std::io::Read;
                        let _ = stdout.take(1024).read_to_end(&mut buf);
                    }
                    return String::from_utf8(buf).ok();
                }
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(15));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }

    let mut busctl = Command::new(unchangeable("busctl").ok()?);
    busctl.args([
        "--user",
        "get-property",
        "org.a11y.Bus",
        "/org/a11y/bus",
        "org.a11y.Status",
        "IsEnabled",
    ]);
    if let Some(out) = run_short(busctl, bus)
        && let Some(val) = parse_a11y_is_enabled_output(&out)
    {
        return Some(val);
    }

    let mut gdbus = Command::new(unchangeable("gdbus").ok()?);
    gdbus.args([
        "call",
        "--session",
        "--dest",
        "org.a11y.Bus",
        "--object-path",
        "/org/a11y/bus",
        "--method",
        "org.freedesktop.DBus.Properties.Get",
        "org.a11y.Status",
        "IsEnabled",
    ]);
    run_short(gdbus, bus).and_then(|out| parse_a11y_is_enabled_output(&out))
}

/// Parses `GNOME Shell <major>.<minor>` from `gnome-shell --version` output (`WL-206`).
pub fn parse_gnome_shell_major(output: &str) -> Option<u32> {
    let idx = output.find("GNOME Shell ")?;
    let rest = &output[idx + "GNOME Shell ".len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u32>().ok()
}

/// Probes `gnome-shell --version` with a short bounded timeout ONLY when `env` indicates a pure
/// Wayland GNOME session (`!DISPLAY && WAYLAND_DISPLAY && XDG_CURRENT_DESKTOP ~ GNOME`), matching
/// GOAT 1 `linuxSession.ts:137-142` (`WL-204` / `WL-206`).
#[cfg(target_os = "linux")]
pub(crate) fn probe_gnome_shell_major_for_env(env: &[(String, String)]) -> Option<u32> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let get = |name: &str| {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.trim())
            .filter(|v| !v.is_empty())
    };
    let pure_wayland_gnome = get("DISPLAY").is_none()
        && get("WAYLAND_DISPLAY").is_some()
        && get("XDG_CURRENT_DESKTOP")
            .or_else(|| get("XDG_SESSION_DESKTOP"))
            .or_else(|| get("DESKTOP_SESSION"))
            .is_some_and(|d| d.to_ascii_lowercase().contains("gnome"));
    if !pure_wayland_gnome {
        return None;
    }
    let mut cmd =
        Command::new(goat2_engine_api::vault_fence::program::unchangeable("gnome-shell").ok()?);
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()?;
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut buf = Vec::new();
                if let Some(stdout) = child.stdout.take() {
                    let _ = stdout.take(1024).read_to_end(&mut buf);
                }
                return parse_gnome_shell_major(&String::from_utf8_lossy(&buf));
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn is_dev_uinput_writable() -> bool {
    std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/uinput")
        .is_ok()
}

#[cfg(target_os = "linux")]
fn command_exists_in_path(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    goat2_engine_api::path_env::executable_folders(&path_var).any(|dir| {
        let candidate = dir.join(name);
        std::fs::metadata(&candidate).is_ok_and(|m| m.is_file())
    })
}

#[cfg(target_os = "linux")]
fn detect_xvfb_display(display: Option<&str>) -> Option<bool> {
    let display = display.map(str::trim).filter(|s| !s.is_empty())?;
    let disp_num = display.strip_prefix(':')?.split('.').next()?;
    if disp_num.is_empty() || !disp_num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let lock_path = format!("/tmp/.X{disp_num}-lock");
    let pid_text = std::fs::read_to_string(&lock_path).ok()?;
    let pid: u32 = pid_text.trim().parse().ok()?;
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(comm.trim().eq_ignore_ascii_case("xvfb"))
}

/// Pure evaluator for Linux computer-use preflight diagnostics.
///
/// Wayland sessions using `xdg-desktop-portal` + `libei` are treated as valid out of the box
/// without requiring `/dev/uinput` write access. Wayland compositors launched from a TTY
/// (`SWAYSOCK`, `HYPRLAND_INSTANCE_SIGNATURE`, `NIRI_SOCKET`, `UMBRIEL_SOCKET`) are recognized
/// even when `XDG_SESSION_TYPE=tty`.
pub fn evaluate_linux_preflight(snapshot: &LinuxPreflightSnapshot) -> PlatformPreflightDiagnostics {
    let mut out = PlatformPreflightDiagnostics::default();
    let session = snapshot
        .xdg_session_type
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase());
    let has_wayland_display = snapshot
        .wayland_display
        .as_deref()
        .is_some_and(|v| !v.trim().is_empty());
    let has_wayland_compositor_socket = snapshot
        .swaysock
        .as_deref()
        .is_some_and(|v| !v.trim().is_empty())
        || snapshot
            .hyprland_instance_signature
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty())
        || snapshot
            .niri_socket
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty())
        || snapshot
            .umbriel_socket
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty());
    let has_wayland = has_wayland_display || has_wayland_compositor_socket;
    let has_x11 = snapshot
        .display
        .as_deref()
        .is_some_and(|v| !v.trim().is_empty());

    if !has_wayland && !has_x11 {
        let session_desc = session.as_deref().unwrap_or("unset");
        out.blocking_issues.push(format!(
            "No graphical Linux display session detected (XDG_SESSION_TYPE={session_desc}, WAYLAND_DISPLAY and DISPLAY are both unset)."
        ));
        out.blocking_code.get_or_insert("no_display");
        out.next_step = Some(
            "Start GOAT 2 inside an active Wayland or X11 desktop session with WAYLAND_DISPLAY or DISPLAY set, then check again."
                .to_owned(),
        );
    } else if session.as_deref() == Some("wayland") && !has_wayland {
        out.blocking_issues.push(
            "XDG_SESSION_TYPE=wayland but WAYLAND_DISPLAY is unset; Wayland desktop access cannot connect."
                .to_owned(),
        );
        out.blocking_code.get_or_insert("display_unavailable");
        out.next_step = Some(
            "Export WAYLAND_DISPLAY from your Wayland session (or launch GOAT 2 from your desktop session), then check again."
                .to_owned(),
        );
    } else if session.as_deref() == Some("x11") && !has_x11 {
        out.blocking_issues.push(
            "XDG_SESSION_TYPE=x11 but DISPLAY is unset; X11 desktop access cannot connect."
                .to_owned(),
        );
        out.blocking_code.get_or_insert("display_unavailable");
        out.next_step = Some(
            "Export DISPLAY from your X11 session (for example DISPLAY=:0), then check again."
                .to_owned(),
        );
    }

    if (has_wayland || has_x11) && snapshot.dbus_session_bus_present == Some(false) {
        out.blocking_issues.push(
            "No D-Bus session bus is set (DBUS_SESSION_BUS_ADDRESS); AT-SPI2 and desktop portals require a session bus."
                .to_owned(),
        );
        out.blocking_code.get_or_insert("dbus_session_unavailable");
        if out.next_step.is_none() {
            out.next_step = Some(
                "Start GOAT 2 inside a session with DBUS_SESSION_BUS_ADDRESS set (for example via dbus-run-session or your desktop login), then check again."
                    .to_owned(),
            );
        }
    }

    if let Some(issue) = &snapshot.xdg_runtime_dir_issue {
        out.blocking_issues.push(issue.clone());
        out.blocking_code.get_or_insert("xdg_runtime_dir_invalid");
        if out.next_step.is_none() {
            out.next_step = Some(
                "Ensure XDG_RUNTIME_DIR points to a private 0700 directory owned by your user, then check again."
                    .to_owned(),
            );
        }
    }

    let is_wayland = match session.as_deref() {
        Some("wayland") => true,
        Some("x11") => false,
        _ => has_wayland,
    };
    let is_pure_wayland = is_wayland && !has_x11;
    let is_gnome = snapshot
        .xdg_current_desktop
        .as_deref()
        .is_some_and(|d| d.to_ascii_lowercase().contains("gnome"));
    let gnome_50_plus_wayland =
        is_pure_wayland && is_gnome && snapshot.gnome_shell_major.is_some_and(|v| v >= 50);

    if gnome_50_plus_wayland {
        let major = snapshot.gnome_shell_major.unwrap_or(50);
        out.blocking_issues.push(format!(
            "GNOME Shell {major} on Wayland is unsupported for session safety (winrects@cua only supports GNOME Shell 45-49)."
        ));
        out.blocking_code
            .get_or_insert("wayland_session_unsupported");
        if out.next_step.is_none() {
            out.next_step = Some(
                "Switch to an X11 session (or GNOME Shell 45-49 on Wayland) to use desktop computer use, then check again."
                    .to_owned(),
            );
        }
    } else if is_wayland && is_gnome && snapshot.gnome_winrects_installed == Some(false) {
        let install_sh = snapshot
            .wayland_install_script
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "wayland-helper/install.sh".to_owned());
        out.advisory_notes.push(format!(
            "GNOME Wayland window-geometry extension (winrects@cua/metadata.json) is not installed; run `{install_sh}` and restart GNOME Shell for accurate window bounds."
        ));
    }

    if is_pure_wayland && !gnome_50_plus_wayland && snapshot.wayland_enabled == Some(false) {
        out.blocking_issues.push(
            "Native Wayland backend is disabled in cua-driver (CUA_DRIVER_RS_ENABLE_WAYLAND=1 is required for pure Wayland sessions)."
                .to_owned(),
        );
        out.blocking_code.get_or_insert("wayland_backend_disabled");
        if out.next_step.is_none() {
            out.next_step = Some(
                "Ensure CUA_DRIVER_RS_ENABLE_WAYLAND=1 is enabled for this Wayland session, then check again."
                    .to_owned(),
            );
        }
    }

    if has_x11 && snapshot.uinput_writable == Some(false) {
        out.advisory_notes.push(
            "Foreground-only input on X11: /dev/uinput is not writable by this user, so background input (MPX/uinput) is unavailable."
                .to_owned(),
        );
    }

    if snapshot.is_xvfb == Some(true) {
        out.advisory_notes.push(
            "Xvfb virtual X11 display detected; run a compositor (for example xcompmgr or picom) for reliable window capture and note input runs foreground-only."
                .to_owned(),
        );
    }

    if snapshot.a11y_enabled == Some(false) {
        out.advisory_notes.push(
            "Linux accessibility bus is disabled (org.a11y.Status.IsEnabled=false); enable toolkit accessibility for semantic UI inspection (run: gsettings set org.gnome.desktop.interface toolkit-accessibility true)."
                .to_owned(),
        );
    } else if snapshot.atspi_ok == Some(false) {
        if snapshot.gdbus_available == Some(false) {
            out.advisory_notes.push(
                "AT-SPI did not answer and gdbus is not installed; install libglib2.0-bin (Debian/Ubuntu) or glib2 (Fedora/Arch) and at-spi2-core."
                    .to_owned(),
            );
        } else {
            out.advisory_notes.push(
                "AT-SPI did not answer on the session bus; turn on assistive technologies or install at-spi2-core for semantic UI inspection."
                    .to_owned(),
            );
        }
    }

    if let Some(note) = snapshot
        .hyprland_plugin_abi_note
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        out.advisory_notes.push(format!(
            "Hyprland >= 0.57 plugin ABI mismatch (linux-hyprland-plugin-abi): {note} Rebuild the Hyprland plugin against Hyprland >= 0.57 (window->backend().pid()) or use AT-SPI / app.bringToFront()."
        ));
    }
    out.linux_session = Some(linux_session_checks(snapshot, &out));
    out
}

/// The session checks Settings shows, from the same snapshot and blocking code
/// [evaluate_linux_preflight] decided on. Nothing here needs a driver: a working desktop reads
/// ready before one is installed, and a driver's own answer (`atspi`, `wayland_enabled`) only
/// sharpens a check when there is one.
fn linux_session_checks(
    snapshot: &LinuxPreflightSnapshot,
    diag: &PlatformPreflightDiagnostics,
) -> goat2_contracts::ComputerUseLinuxSession {
    use goat2_contracts::{ComputerUseDisplayServer as Ds, ComputerUseProbeStatus as St};
    let set = |v: &Option<String>| v.as_deref().is_some_and(|v| !v.trim().is_empty());
    let has_wayland = set(&snapshot.wayland_display)
        || set(&snapshot.swaysock)
        || set(&snapshot.hyprland_instance_signature)
        || set(&snapshot.niri_socket)
        || set(&snapshot.umbriel_socket);
    let has_x11 = set(&snapshot.display);
    let x11_session = snapshot
        .xdg_session_type
        .as_deref()
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("x11"));
    let display_server = match (has_wayland && !(x11_session && has_x11), has_x11) {
        (true, true) => Ds::Xwayland,
        (true, false) => Ds::Wayland,
        (false, true) => Ds::X11,
        (false, false) => Ds::Headless,
    };
    if display_server == Ds::Headless {
        return goat2_contracts::ComputerUseLinuxSession {
            display_server,
            session: St::Unavailable,
            atspi: St::Unavailable,
            capture: St::Unavailable,
            input: St::Unavailable,
            uinput_writable: snapshot.uinput_writable,
        };
    }
    let session = match diag.blocking_code {
        Some("no_display") => St::Unavailable,
        Some(
            "display_unavailable"
            | "dbus_session_unavailable"
            | "xdg_runtime_dir_invalid"
            | "wayland_session_unsupported",
        ) => St::ActionNeeded,
        // The rest (a driver's disabled Wayland backend) belongs to the driver, not the session.
        _ => St::Ready,
    };
    let atspi = if snapshot.dbus_session_bus_present == Some(false) {
        St::Unavailable
    } else if snapshot.a11y_enabled == Some(false) || snapshot.atspi_ok == Some(false) {
        St::ActionNeeded
    } else if snapshot.a11y_enabled == Some(true) || snapshot.atspi_ok == Some(true) {
        St::Ready
    } else {
        St::Waiting
    };
    let gnome_50_plus = display_server == Ds::Wayland
        && snapshot
            .xdg_current_desktop
            .as_deref()
            .is_some_and(|d| d.to_ascii_lowercase().contains("gnome"))
        && snapshot.gnome_shell_major.is_some_and(|v| v >= 50);
    let missing_display = diag.blocking_code == Some("display_unavailable");
    let capture = if missing_display || gnome_50_plus {
        St::Unavailable
    } else if display_server == Ds::Wayland && snapshot.wayland_enabled == Some(false) {
        St::ActionNeeded
    } else if display_server == Ds::X11 {
        if snapshot.is_xvfb == Some(true) {
            St::Limited
        } else {
            St::Ready
        }
    } else {
        // Wayland and XWayland sessions capture through the desktop portal, which asks once.
        St::Waiting
    };
    let input = if missing_display || gnome_50_plus {
        St::Unavailable
    } else if display_server == Ds::Wayland && snapshot.wayland_enabled == Some(false) {
        St::ActionNeeded
    } else if snapshot.uinput_writable == Some(true) {
        St::Ready
    } else if display_server == Ds::Wayland {
        // libei through the desktop portal, which asks once; /dev/uinput is not used.
        St::Waiting
    } else {
        // X11 input without /dev/uinput: foreground-only, still usable.
        St::Limited
    };
    goat2_contracts::ComputerUseLinuxSession {
        display_server,
        session,
        atspi,
        capture,
        input,
        uinput_writable: snapshot.uinput_writable,
    }
}

/// The session-level part of the Linux preflight, read from an environment list alone: no display
/// (SSH, a headless service), a session type without its display variable, no D-Bus session bus or
/// an unusable `XDG_RUNTIME_DIR`. It starts nothing and reads only `XDG_RUNTIME_DIR`'s metadata, so
/// readiness can refuse such a session before it starts a driver that would wait on a display or a
/// portal prompt nobody can answer. It runs the same [evaluate_linux_preflight] decision (compositor
/// sockets, session type precedence, XWayland), leaving out the driver-dependent checks.
pub fn linux_session_gate(env: &[(String, String)]) -> Option<&'static str> {
    let env_nonempty = |k: &str| {
        env.iter()
            .find(|(name, _)| name == k)
            .map(|(_, v)| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let xdg_runtime_dir = env_nonempty("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
    let xdg_runtime_dir_issue = validate_xdg_runtime_dir(xdg_runtime_dir.as_deref());
    evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: env_nonempty("XDG_SESSION_TYPE"),
        wayland_display: env_nonempty("WAYLAND_DISPLAY"),
        display: env_nonempty("DISPLAY"),
        swaysock: env_nonempty("SWAYSOCK"),
        hyprland_instance_signature: env_nonempty("HYPRLAND_INSTANCE_SIGNATURE"),
        niri_socket: env_nonempty("NIRI_SOCKET"),
        umbriel_socket: env_nonempty("UMBRIEL_SOCKET"),
        xdg_runtime_dir,
        xdg_runtime_dir_issue,
        dbus_session_bus_present: Some(env_nonempty("DBUS_SESSION_BUS_ADDRESS").is_some()),
        ..LinuxPreflightSnapshot::default()
    })
    .blocking_code
}

/// Structured failure from [probe_linux_session_gate] preserving both the typed blocking code and
/// the specific underlying diagnostic cause/detail (`G2-DSK-5` 3c).
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinuxSessionGateError {
    pub(crate) code: &'static str,
    pub(crate) cause: &'static str,
    pub(crate) detail: String,
}

/// True for every typed Linux session/display blocking code that must be preserved end-to-end.
#[cfg(target_os = "linux")]
pub(crate) fn is_linux_blocking_code(code: &str) -> bool {
    matches!(
        code,
        "no_display"
            | "display_unavailable"
            | "dbus_session_unavailable"
            | "xdg_runtime_dir_invalid"
            | "wayland_session_unsupported"
            | "wayland_backend_disabled"
    )
}

#[cfg(target_os = "linux")]
pub(crate) fn linux_gate_join_error(err: tokio::task::JoinError) -> LinuxSessionGateError {
    LinuxSessionGateError {
        code: "computer_use_unavailable",
        cause: "linux_session_gate_task_failed",
        detail: format!("Linux desktop session gate task failed: {err}"),
    }
}

pub(crate) fn linux_preflight_task_failed(
    err: tokio::task::JoinError,
) -> PlatformPreflightDiagnostics {
    let code = "linux_preflight_failed";
    PlatformPreflightDiagnostics {
        blocking_issues: vec![format!("Linux desktop preflight did not finish: {err}")],
        blocking_code: Some(code),
        next_step: Some(linux_preflight_next_step(code).to_owned()),
        ..Default::default()
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn merge_linux_gate_preflight(
    existing: Option<PlatformPreflightDiagnostics>,
    gate_err: Option<LinuxSessionGateError>,
) -> Option<PlatformPreflightDiagnostics> {
    let Some(err) = gate_err else {
        return existing;
    };
    let mut diag = existing.unwrap_or_default();
    if !diag.has_blocking() {
        diag.blocking_code = Some(err.code);
        diag.next_step = Some(linux_preflight_next_step(err.code).to_owned());
    }
    let issue = if err.detail.contains(err.cause) {
        err.detail
    } else {
        format!("{} [{}]", err.detail, err.cause)
    };
    if !diag.blocking_issues.iter().any(|b| b == &issue) {
        diag.blocking_issues.push(issue);
    }
    Some(diag)
}

/// [linux_session_gate] on this process's environment, hydrated from `systemctl --user
/// show-environment` (bounded 500 ms) exactly as a driver launch would be.
#[cfg(target_os = "linux")]
pub(crate) fn probe_linux_session_gate()
-> Result<std::sync::Arc<crate::cua::driver::LinuxDesktop>, LinuxSessionGateError> {
    let mut env =
        crate::cua::driver::linux_environment().map_err(|code| LinuxSessionGateError {
            code,
            cause: code,
            detail: format!("Failed to read Linux session environment ({code})."),
        })?;
    crate::cua::driver::hydrate_linux_display_env_sync(&mut env);
    if let Some(code) = linux_session_gate(&env) {
        return Err(LinuxSessionGateError {
            code,
            cause: code,
            detail: linux_preflight_next_step(code).to_owned(),
        });
    }
    let display =
        super::linux_display::local_display(&env).map_err(|err| LinuxSessionGateError {
            code: err.code,
            cause: err.cause,
            detail: err.detail,
        })?;
    Ok(std::sync::Arc::new(crate::cua::driver::LinuxDesktop {
        display,
        env,
    }))
}

#[cfg(target_os = "linux")]
fn refuse_display(diag: &mut PlatformPreflightDiagnostics) {
    refuse_display_with_error(diag, None);
}

#[cfg(target_os = "linux")]
fn refuse_display_with_error(
    diag: &mut PlatformPreflightDiagnostics,
    err: Option<&super::linux_display::LinuxDisplayError>,
) {
    use goat2_contracts::ComputerUseProbeStatus as St;
    if !diag.has_blocking() {
        let code = err.map_or("display_unavailable", |e| e.code);
        let issue = err.map_or_else(
            || "The configured Linux display is unreachable or rejected the connection.".into(),
            ToString::to_string,
        );
        diag.blocking_code = Some(code);
        diag.blocking_issues.push(issue);
        diag.next_step = Some(linux_preflight_next_step(code).into());
    }
    if let Some(session) = diag.linux_session.as_mut() {
        session.session = St::ActionNeeded;
        session.capture = St::Unavailable;
        session.input = St::Unavailable;
    }
}

/// The next step readiness gives for a typed Linux preflight code (see
/// [PlatformPreflightDiagnostics::blocking_code]).
pub fn linux_preflight_next_step(code: &str) -> &'static str {
    match code {
        "no_display" => {
            "No graphical desktop session is available (WAYLAND_DISPLAY and DISPLAY are unset, as in SSH or a headless service), so computer use cannot see or control apps; nothing was sent. Start GOAT 2 inside a logged-in Wayland or X11 desktop session, then make a new request."
        }
        "display_unavailable" => {
            "The Linux display is unavailable or changed, so nothing was sent. If DISPLAY or WAYLAND_DISPLAY is unset, launch GOAT 2 from the desktop session. For a stale socket, restart the display session. If X11 rejected access, check XAUTHORITY. Then make a new request."
        }
        "dbus_session_unavailable" => {
            "No D-Bus session bus (DBUS_SESSION_BUS_ADDRESS) is set, so accessibility and desktop portals cannot answer; nothing was sent. Start GOAT 2 from the desktop login session, then make a new request."
        }
        "xdg_runtime_dir_invalid" => {
            "XDG_RUNTIME_DIR is missing or is not a private 0700 directory owned by this user; nothing was sent. Start GOAT 2 from the desktop login session, then make a new request."
        }
        "wayland_session_unsupported" => {
            "GNOME Shell 50 or newer on Wayland is not supported for computer use; nothing was sent. Log in to an X11 session (or GNOME Shell 45-49 on Wayland), then make a new request."
        }
        "wayland_backend_disabled" => {
            "The computer use driver's Wayland backend is off for this Wayland session; nothing was sent. Repair computer use in Settings > Computer use, then make a new request."
        }
        _ => {
            "Start GOAT 2 inside an interactive desktop session with display access configured, then make a new request."
        }
    }
}

/// Evaluates Linux preflight diagnostics from an explicit (optionally `systemctl --user`-hydrated)
/// environment list and top-level [LinuxPermissionStatus] (`WL-203` / `WL-206` / `WL-209` / `WL-211`).
#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason moved unchanged from permissions.rs
pub(crate) fn probe_linux_preflight_from_env(
    env: &[(String, String)],
    driver_exe: Option<&std::path::Path>,
    driver_source: Option<&Value>,
    linux_status: Option<&LinuxPermissionStatus>,
    gnome_shell_major: Option<u32>,
    uinput_writable: Option<bool>,
    is_xvfb: Option<bool>,
    gdbus_available: Option<bool>,
) -> PlatformPreflightDiagnostics {
    let env_nonempty = |k: &str| {
        env.iter()
            .find(|(name, _)| name == k)
            .map(|(_, v)| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let xdg_runtime_dir = env_nonempty("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
    let xdg_runtime_dir_issue = validate_xdg_runtime_dir(xdg_runtime_dir.as_deref());
    let xdg_data_home = env_nonempty("XDG_DATA_HOME").map(std::path::PathBuf::from);
    let home_dir = env_nonempty("HOME").map(std::path::PathBuf::from);
    let xdg_current_desktop = env_nonempty("XDG_CURRENT_DESKTOP")
        .or_else(|| env_nonempty("XDG_SESSION_DESKTOP"))
        .or_else(|| env_nonempty("DESKTOP_SESSION"));
    let gnome_winrects_installed = Some(gnome_winrects_extension_installed(
        xdg_data_home.as_deref(),
        home_dir.as_deref(),
    ));
    let wayland_install_script = driver_exe
        .and_then(|p| p.parent())
        .map(|d| d.join("wayland-helper").join("install.sh"));

    let dbus_present = env_nonempty("DBUS_SESSION_BUS_ADDRESS").is_some()
        || linux_status
            .and_then(|l| l.dbus_session_bus_address.as_deref())
            .is_some_and(|s| !s.trim().is_empty());

    // WL-203 / WL-211: Prefer driver's top-level `toolkit_accessibility` / `atspi` before falling
    // back to legacy `source` keys or external `busctl`/`gdbus` subprocesses.
    let driver_a11y = linux_status
        .and_then(|l| l.toolkit_accessibility)
        .or_else(|| {
            driver_source.and_then(|s| {
                s.get("a11y_enabled")
                    .or_else(|| s.get("atspi_enabled"))
                    .and_then(Value::as_bool)
            })
        });
    #[cfg(target_os = "linux")]
    let a11y_enabled = driver_a11y.or_else(|| {
        if linux_status.and_then(|l| l.atspi) == Some(true) {
            Some(true)
        } else {
            env_nonempty("DBUS_SESSION_BUS_ADDRESS")
                .as_deref()
                .and_then(probe_linux_a11y_enabled)
        }
    });
    #[cfg(not(target_os = "linux"))]
    let a11y_enabled = driver_a11y;

    let display = env_nonempty("DISPLAY");
    let wayland_display = env_nonempty("WAYLAND_DISPLAY");
    let has_x11 = display.is_some();
    let hyprland_plugin_abi_note = driver_source.and_then(|s| {
        s.get("hyprland_plugin_abi_note")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                s.get("compositor_note")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| {
                        !v.is_empty()
                            && (v.contains("linux-hyprland-plugin-abi")
                                || v.contains("linux_hyprland_plugin_abi")
                                || v.contains("CWindow::getPID"))
                    })
                    .map(str::to_owned)
            })
    });

    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut diag = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: env_nonempty("XDG_SESSION_TYPE"),
        wayland_display,
        display,
        swaysock: env_nonempty("SWAYSOCK"),
        hyprland_instance_signature: env_nonempty("HYPRLAND_INSTANCE_SIGNATURE"),
        niri_socket: env_nonempty("NIRI_SOCKET"),
        umbriel_socket: env_nonempty("UMBRIEL_SOCKET"),
        xdg_runtime_dir,
        xdg_runtime_dir_issue,
        xdg_current_desktop,
        gnome_winrects_installed,
        wayland_install_script,
        a11y_enabled,
        dbus_session_bus_present: Some(dbus_present),
        gnome_shell_major,
        uinput_writable: if has_x11 { uinput_writable } else { None },
        is_xvfb: if has_x11 { is_xvfb } else { None },
        atspi_ok: linux_status.and_then(|l| l.atspi),
        wayland_enabled: linux_status.and_then(|l| l.wayland_enabled),
        gdbus_available,
        hyprland_plugin_abi_note,
    });
    #[cfg(target_os = "linux")]
    if let Some(status) = linux_status
        && !diag.has_blocking()
    {
        let native = super::linux_display::native_wayland(env);
        if (!native && status.x11 == Some(false) && (has_x11 || status.wayland == Some(false)))
            || (native && status.wayland == Some(false))
        {
            refuse_display(&mut diag);
        } else if native && status.portal_capture == Some(false) {
            diag.advisory_notes.push("Wayland screen capture is unavailable. Check the ScreenCast portal and allow screen sharing when prompted.".into());
            if let Some(session) = diag.linux_session.as_mut() {
                session.capture = goat2_contracts::ComputerUseProbeStatus::ActionNeeded;
            }
        }
    }
    diag
}

/// Inspects live Linux display session env (including `systemctl --user` hydration for SSH/service
/// shells and TTY-launched Wayland compositors), `XDG_RUNTIME_DIR` (`0700` owned by euid), GNOME
/// 50+ Wayland safety, `DBUS_SESSION_BUS_ADDRESS`, `/dev/uinput`, Xvfb, and AT-SPI status.
pub fn probe_linux_preflight(
    driver_exe: Option<&std::path::Path>,
    driver_source: Option<&Value>,
) -> PlatformPreflightDiagnostics {
    probe_linux_preflight_with_status(driver_exe, driver_source, None)
}

/// Like [probe_linux_preflight], wiring top-level [LinuxPermissionStatus] fields directly and
/// hydrating SSH/`systemd --user` session env via `systemctl --user show-environment` (`WL-203` /
/// `WL-206` / `WL-209`).
pub fn probe_linux_preflight_with_status(
    driver_exe: Option<&std::path::Path>,
    driver_source: Option<&Value>,
    linux_status: Option<&LinuxPermissionStatus>,
) -> PlatformPreflightDiagnostics {
    #[cfg(not(target_os = "linux"))]
    let env: Vec<(String, String)> = std::env::vars().collect();
    #[cfg(target_os = "linux")]
    let Ok(mut env) = crate::cua::driver::linux_environment() else {
        let mut diag = PlatformPreflightDiagnostics::default();
        refuse_display(&mut diag);
        return diag;
    };
    #[cfg(target_os = "linux")]
    crate::cua::driver::hydrate_linux_display_env_sync(&mut env);
    linux_preflight_for_session(&env, driver_exe, driver_source, linux_status)
}

pub(crate) fn linux_preflight_for_session(
    env: &[(String, String)],
    driver_exe: Option<&std::path::Path>,
    driver_source: Option<&Value>,
    linux_status: Option<&LinuxPermissionStatus>,
) -> PlatformPreflightDiagnostics {
    #[cfg(target_os = "linux")]
    let (gnome_shell_major, uinput_writable, is_xvfb, gdbus_available) = {
        let display_val = env
            .iter()
            .find(|(k, _)| k == "DISPLAY")
            .map(|(_, v)| v.as_str());
        let gnome_major = probe_gnome_shell_major_for_env(env);
        let uinput = Some(is_dev_uinput_writable());
        let xvfb = detect_xvfb_display(display_val);
        let gdbus = Some(command_exists_in_path("gdbus"));
        (gnome_major, uinput, xvfb, gdbus)
    };
    #[cfg(not(target_os = "linux"))]
    let (gnome_shell_major, uinput_writable, is_xvfb, gdbus_available) = (None, None, None, None);

    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut diag = probe_linux_preflight_from_env(
        env,
        driver_exe,
        driver_source,
        linux_status,
        gnome_shell_major,
        uinput_writable,
        is_xvfb,
        gdbus_available,
    );
    #[cfg(target_os = "linux")]
    if !diag.has_blocking()
        && let Err(err) = super::linux_display::local_display(env)
    {
        refuse_display_with_error(&mut diag, Some(&err));
    }
    diag
}

#[cfg(test)]
#[path = "linux_session_tests.rs"]
mod session_tests;
