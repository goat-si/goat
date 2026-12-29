//! What the Linux preflight asks about GNOME Shell: its version, and its window geometry extension `winrects@cua`.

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

/// The first GNOME Shell version `winrects@cua` must not run on.
pub(crate) const GNOME_WITHOUT_WINRECTS: u32 = 50;

/// Whether any folder GNOME Shell loads extensions from holds `winrects@cua`, whatever its state: the user's
/// (`XDG_DATA_HOME`) and the system's (`XDG_DATA_DIRS`). None when a folder cannot be told or read.
pub(crate) fn gnome_winrects_present(env: &[(String, String)]) -> Option<bool> {
    let get = |name: &str| {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.trim())
            .filter(|v| !v.is_empty())
    };
    let user = match (get("XDG_DATA_HOME"), get("HOME")) {
        (Some(data), _) => std::path::PathBuf::from(data),
        (None, Some(home)) => std::path::Path::new(home).join(".local/share"),
        (None, None) => return None,
    };
    let system = get("XDG_DATA_DIRS").unwrap_or("/usr/local/share:/usr/share");
    let folders = std::iter::once(user).chain(
        system
            .split(':')
            .filter(|dir| !dir.is_empty())
            .map(std::path::PathBuf::from),
    );
    let mut unknown = false;
    for folder in folders {
        match std::fs::symlink_metadata(folder.join("gnome-shell/extensions/winrects@cua")) {
            Ok(_) => return Some(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => unknown = true,
        }
    }
    (!unknown).then_some(false)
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
///
/// The GNOME Shell major version is cached per process once probed so repeated preflight checks
/// and driver launches never re-spawn `gnome-shell --version`.
#[cfg(target_os = "linux")]
pub(crate) fn probe_gnome_shell_major_for_env(env: &[(String, String)]) -> Option<u32> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::sync::Mutex;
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
    static CACHED_MAJOR: Mutex<Option<u32>> = Mutex::new(None);
    if let Some(major) = *CACHED_MAJOR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
    {
        return Some(major);
    }
    let program = goat2_engine_api::vault_fence::program::unchangeable("gnome-shell").ok()?;
    let mut cmd = Command::new(program);
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()?;
    let deadline = Instant::now() + Duration::from_millis(500);
    let probed = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    break None;
                }
                let mut buf = Vec::new();
                if let Some(stdout) = child.stdout.take() {
                    let _ = stdout.take(1024).read_to_end(&mut buf);
                }
                break parse_gnome_shell_major(&String::from_utf8_lossy(&buf));
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    if let Some(major) = probed {
        *CACHED_MAJOR
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(major);
    }
    probed
}
