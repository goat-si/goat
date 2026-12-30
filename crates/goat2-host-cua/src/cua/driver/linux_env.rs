//! The Linux display environment the driver inherits: systemd user-session hydration and the Wayland opt-in.

#[cfg(target_os = "linux")]
use super::*;

/// Allowlisted Linux display/session/a11y variables hydrated from `systemctl --user
/// show-environment` when running under SSH or a `systemd --user` service without `DISPLAY` or
/// `WAYLAND_DISPLAY`. Never includes credentials or arbitrary environment variables.
#[cfg(any(target_os = "linux", test))]
pub(super) const LINUX_SYSTEMD_HYDRATED_ENV: &[&str] = &[
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "CUA_DRIVER_RS_ENABLE_WAYLAND",
    "XAUTHORITY",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_DESKTOP",
    "DESKTOP_SESSION",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_DATA_DIRS",
    "SWAYSOCK",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "NIRI_SOCKET",
    "UMBRIEL_SOCKET",
    "KDE_FULL_SESSION",
    "GNOME_SHELL_SESSION_MODE",
    "AT_SPI_BUS_ADDRESS",
    "QT_ACCESSIBILITY",
    "GTK_MODULES",
];

/// Parses `KEY=VALUE` lines from `systemctl --user show-environment` and fills ONLY missing
/// allowlisted display/session/a11y keys into `env` when both `WAYLAND_DISPLAY` and `DISPLAY` are
/// absent. Existing keys in `env` are never overwritten.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn merge_linux_systemd_display_env(
    env: &mut Vec<(String, String)>,
    systemd_output: &str,
) {
    let has_display = env
        .iter()
        .any(|(k, v)| (k == "WAYLAND_DISPLAY" || k == "DISPLAY") && !v.trim().is_empty());
    if has_display {
        return;
    }
    for line in systemd_output.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if value.is_empty() || !LINUX_SYSTEMD_HYDRATED_ENV.contains(&key) {
            continue;
        }
        if env
            .iter()
            .any(|(existing, val)| existing == key && !val.is_empty())
        {
            continue;
        }
        env.retain(|(existing, _)| existing != key);
        env.push((key.to_owned(), value.to_owned()));
    }
}

/// Returns whether `CUA_DRIVER_RS_ENABLE_WAYLAND=1` should be injected for a Linux session
/// (`WL-204`): pure Wayland (`WAYLAND_DISPLAY` set, `DISPLAY` unset), not already set explicitly,
/// and not running GNOME Shell 50+ unless its extension `winrects@cua` is known to be absent
/// (`winrects_present`): the driver would use an extension that must not run there.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn should_inject_wayland_opt_in(
    env: &[(String, String)],
    gnome_shell_major: Option<u32>,
    winrects_present: Option<bool>,
) -> bool {
    let lookup = |name: &str| {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.trim())
            .filter(|v| !v.is_empty())
    };
    if lookup("CUA_DRIVER_RS_ENABLE_WAYLAND").is_some() {
        return false;
    }
    let has_wayland = lookup("WAYLAND_DISPLAY").is_some();
    let has_x11 = lookup("DISPLAY").is_some();
    if !has_wayland || has_x11 {
        return false;
    }
    let is_gnome = lookup("XDG_CURRENT_DESKTOP")
        .or_else(|| lookup("XDG_SESSION_DESKTOP"))
        .or_else(|| lookup("DESKTOP_SESSION"))
        .is_some_and(|d| d.to_ascii_lowercase().contains("gnome"));
    let needs_absence = gnome_shell_major
        .is_some_and(|major| major >= crate::cua::permissions::GNOME_WITHOUT_WINRECTS);
    if is_gnome && needs_absence && winrects_present != Some(false) {
        return false;
    }
    true
}

/// Tells the driver which backend goat2 chose for a Wayland session: native (`1`) where
/// [should_inject_wayland_opt_in] says so, else X11 (`0`). An unset variable means X11 up to cua-driver 0.86 and native
/// Wayland on most compositors after it, while the preflight looks for the X11 display whenever `DISPLAY` is set.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn apply_linux_wayland_env(
    env: &mut Vec<(String, String)>,
    gnome_shell_major: Option<u32>,
    winrects_present: Option<bool>,
) {
    const SWITCH: &str = "CUA_DRIVER_RS_ENABLE_WAYLAND";
    let is_set = |name: &str| env.iter().any(|(k, v)| k == name && !v.trim().is_empty());
    if is_set(SWITCH) || !is_set("WAYLAND_DISPLAY") {
        return;
    }
    let native = should_inject_wayland_opt_in(env, gnome_shell_major, winrects_present);
    env.retain(|(k, _)| k != SWITCH);
    env.push((SWITCH.into(), if native { "1" } else { "0" }.into()));
}

/// Blocking bounded (<= 500 ms) `systemctl --user show-environment` hydration shared with
/// `permissions::probe_linux_preflight` so preflight checks and driver launches agree (`WL-209`).
#[cfg(target_os = "linux")]
pub(crate) fn hydrate_linux_display_env_sync(env: &mut Vec<(String, String)>) {
    use std::io::Read;
    let has_display = env
        .iter()
        .any(|(k, v)| (k == "WAYLAND_DISPLAY" || k == "DISPLAY") && !v.trim().is_empty());
    if has_display {
        return;
    }
    let Ok(systemctl) = goat2_engine_api::vault_fence::program::unchangeable("systemctl") else {
        return;
    };
    let mut cmd = std::process::Command::new(systemctl);
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.args(["--user", "show-environment"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(mut child) = spawn_locked(|| cmd.spawn()) else {
        return;
    };
    let deadline = std::time::Instant::now() + Duration::from_millis(500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return;
                }
                let mut buf = Vec::new();
                if let Some(stdout) = child.stdout.take() {
                    let _ = stdout.take(64 * 1024).read_to_end(&mut buf);
                }
                let text = String::from_utf8_lossy(&buf);
                merge_linux_systemd_display_env(env, &text);
                return;
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
    }
}

/// Bounded (<= 500 ms), read-only `systemctl --user show-environment` probe used on Linux when
/// `WAYLAND_DISPLAY` and `DISPLAY` are both unset (e.g. SSH or `systemd --user` service shells).
#[cfg(target_os = "linux")]
pub(super) async fn hydrate_linux_display_env_if_needed(env: &mut Vec<(String, String)>) {
    let has_display = env
        .iter()
        .any(|(k, v)| (k == "WAYLAND_DISPLAY" || k == "DISPLAY") && !v.trim().is_empty());
    if has_display {
        return;
    }
    let Ok(systemctl) = goat2_engine_api::vault_fence::program::unchangeable("systemctl") else {
        return;
    };
    let mut cmd = tokio::process::Command::new(systemctl);
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    cmd.args(["--user", "show-environment"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let Ok(child) = spawn_locked(|| cmd.spawn()) else {
        return;
    };
    let Ok(Ok(output)) =
        tokio::time::timeout(Duration::from_millis(500), child.wait_with_output()).await
    else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    merge_linux_systemd_display_env(env, &text);
}

/// Do not decode arbitrary inherited values. In particular an unrelated non-UTF-8
/// variable must not panic the probe or either transport. Never hydrate over a
/// malformed explicit display selection and silently connect to a different desktop.
#[cfg(target_os = "linux")]
pub(crate) fn linux_environment() -> Result<Vec<(String, String)>, &'static str> {
    let mut env = Vec::new();
    for &key in PASSED_ENV {
        let Some(value) = std::env::var_os(key) else {
            continue;
        };
        match value.into_string() {
            Ok(value) => env.push((key.to_owned(), value)),
            Err(_)
                if matches!(
                    key,
                    "DISPLAY"
                        | "WAYLAND_DISPLAY"
                        | "XAUTHORITY"
                        | "XDG_RUNTIME_DIR"
                        | "XDG_SESSION_TYPE"
                        | "CUA_DRIVER_RS_ENABLE_WAYLAND"
                        | "DBUS_SESSION_BUS_ADDRESS"
                ) =>
            {
                return Err("display_unavailable");
            }
            Err(_) => {}
        }
    }
    Ok(env)
}

#[cfg(target_os = "linux")]
impl DriverLaunch {
    pub(super) async fn linux_environment_with_extra(
        &self,
        extra_env: &[(String, String)],
    ) -> Result<Vec<(String, String)>, CuaError> {
        let host = if let Some(desktop) = LinuxDesktop::current() {
            if !desktop.still_current() {
                return Err(CuaError::Start(
                    "Linux display changed before driver startup".into(),
                ));
            }
            desktop.env.clone()
        } else {
            let mut env = linux_environment()
                .map_err(|_| CuaError::Start("Invalid Linux display environment".into()))?;
            hydrate_linux_display_env_if_needed(&mut env).await;
            env
        };
        let mut env = self.environment_with_extra(host, extra_env);
        let probe_env = env.clone();
        let (major, winrects) = tokio::task::spawn_blocking(move || {
            (
                crate::cua::permissions::probe_gnome_shell_major_for_env(&probe_env),
                crate::cua::permissions::gnome_winrects_present(&probe_env),
            )
        })
        .await
        .unwrap_or((None, None));
        apply_linux_wayland_env(&mut env, major, winrects);
        Ok(env)
    }
}

/// The readiness gate, its permission driver and the later app driver use the same
/// allowlisted session. A service's systemd environment can change between those steps.
#[cfg(target_os = "linux")]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct LinuxDesktop {
    pub(crate) display: Option<crate::cua::permissions::LinuxDisplay>,
    pub(crate) env: Vec<(String, String)>,
}

#[cfg(target_os = "linux")]
tokio::task_local! {
    static ADMITTED_DESKTOP: std::sync::Arc<LinuxDesktop>;
}

#[cfg(target_os = "linux")]
impl LinuxDesktop {
    pub(crate) fn current() -> Option<std::sync::Arc<Self>> {
        ADMITTED_DESKTOP.try_with(std::sync::Arc::clone).ok()
    }

    pub(crate) async fn scope<F: std::future::Future>(
        self: std::sync::Arc<Self>,
        work: F,
    ) -> F::Output {
        ADMITTED_DESKTOP.scope(self, work).await
    }

    pub(crate) fn still_current(&self) -> bool {
        self.display.as_ref().is_none_or(|d| d.still_current())
    }
}
