//! Runtime pieces both generations share: the server a session talks to and the HTTP and SSE
//! client to it.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use goat2_engine_sdk::process::Launch;

pub(crate) mod http;
pub(crate) mod server;
pub(crate) mod sse;

/// Sentinel D-Bus session bus address recognized by libdbus and GLib/GDBus to disable
/// `dbus-launch --autolaunch` in headless engine subprocesses.
pub(crate) const DISABLED_DBUS_SESSION_BUS_ADDRESS: &str = "disabled:";

fn is_usable_dbus_address(value: &OsStr, path_exists: &dyn Fn(&Path) -> bool) -> bool {
    let Some(text) = value.to_str() else {
        return false;
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.eq_ignore_ascii_case(DISABLED_DBUS_SESSION_BUS_ADDRESS) {
        return true;
    }
    let mut any_entry = false;
    for entry in trimmed.split(';') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        any_entry = true;
        if entry
            .get(..11)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("autolaunch:"))
        {
            return false;
        }
        if let Some(params) = entry
            .get(..5)
            .filter(|prefix| prefix.eq_ignore_ascii_case("unix:"))
            .map(|_| &entry[5..])
        {
            for param in params.split(',') {
                if let Some(path) = param.strip_prefix("path=")
                    && (path.is_empty() || !path_exists(Path::new(path)))
                {
                    return false;
                }
            }
        }
    }
    any_entry
}

fn apply_linux_dbus_autolaunch_guard(
    launch: &mut Launch,
    is_linux: bool,
    inherited: &dyn Fn(&str) -> Option<OsString>,
    path_exists: &dyn Fn(&Path) -> bool,
) {
    if !is_linux {
        return;
    }
    let explicit_val = |launch: &Launch, name: &str| -> Option<OsString> {
        launch
            .env_set
            .iter()
            .rev()
            .find(|(k, _)| k == OsStr::new(name))
            .map(|(_, v)| v.clone())
    };
    let removed = |launch: &Launch, name: &str| -> bool {
        launch.env_remove.iter().any(|k| k == OsStr::new(name))
    };
    let effective_bus = if let Some(v) = explicit_val(launch, "DBUS_SESSION_BUS_ADDRESS") {
        Some(v)
    } else if removed(launch, "DBUS_SESSION_BUS_ADDRESS") {
        None
    } else {
        inherited("DBUS_SESSION_BUS_ADDRESS")
    };
    if let Some(ref bus) = effective_bus
        && is_usable_dbus_address(bus, path_exists)
    {
        if bus.to_str().is_some_and(|s| {
            s.trim()
                .eq_ignore_ascii_case(DISABLED_DBUS_SESSION_BUS_ADDRESS)
        }) {
            remove_dbus_starter_vars(launch);
        }
        return;
    }
    launch
        .env_set
        .retain(|(k, _)| k != OsStr::new("DBUS_SESSION_BUS_ADDRESS"));
    launch.env_set.push((
        OsString::from("DBUS_SESSION_BUS_ADDRESS"),
        OsString::from(DISABLED_DBUS_SESSION_BUS_ADDRESS),
    ));
    remove_dbus_starter_vars(launch);
}

fn remove_dbus_starter_vars(launch: &mut Launch) {
    for key in ["DBUS_STARTER_ADDRESS", "DBUS_STARTER_BUS_TYPE"] {
        launch.env_set.retain(|(k, _)| k != OsStr::new(key));
        if !launch.env_remove.iter().any(|k| k == OsStr::new(key)) {
            launch.env_remove.push(OsString::from(key));
        }
    }
}

/// Suppress Linux `dbus-daemon` autolaunch for headless OpenCode engine/probe subprocesses.
pub(crate) fn suppress_linux_dbus_autolaunch(launch: &mut Launch) {
    apply_linux_dbus_autolaunch_guard(
        launch,
        cfg!(target_os = "linux"),
        &|key| std::env::var_os(key),
        &|path| path.exists(),
    );
}

#[cfg(test)]
mod dbus_guard_tests {
    use super::*;

    #[test]
    fn suppresses_dbus_autolaunch_for_headless_linux_opencode_launch() {
        let mut launch = Launch::new("opencode");
        launch.env_set.push((
            OsString::from("DBUS_STARTER_ADDRESS"),
            OsString::from("unix:path=/tmp/stale"),
        ));
        apply_linux_dbus_autolaunch_guard(&mut launch, true, &|_| None, &|_| false);
        assert!(launch.env_set.iter().any(|(k, v)| {
            k == OsStr::new("DBUS_SESSION_BUS_ADDRESS") && v == OsStr::new("disabled:")
        }));
        assert!(
            launch
                .env_remove
                .iter()
                .any(|k| k == OsStr::new("DBUS_STARTER_ADDRESS"))
        );
        assert!(
            launch
                .env_remove
                .iter()
                .any(|k| k == OsStr::new("DBUS_STARTER_BUS_TYPE"))
        );
        assert!(
            launch
                .env_set
                .iter()
                .all(|(k, _)| k != OsStr::new("DBUS_STARTER_ADDRESS"))
        );
    }

    #[test]
    fn replaces_explicit_autolaunch_address_and_preserves_live_desktop_bus() {
        let mut autolaunch = Launch::new("opencode");
        autolaunch.env_set.push((
            OsString::from("DBUS_SESSION_BUS_ADDRESS"),
            OsString::from("autolaunch:"),
        ));
        apply_linux_dbus_autolaunch_guard(
            &mut autolaunch,
            true,
            &|key| (key == "DISPLAY").then(|| OsString::from(":99")),
            &|_| false,
        );
        assert_eq!(
            autolaunch
                .env_set
                .iter()
                .find(|(k, _)| k == OsStr::new("DBUS_SESSION_BUS_ADDRESS"))
                .map(|(_, v)| v.as_os_str()),
            Some(OsStr::new("disabled:"))
        );

        let mut systemd_bus = Launch::new("opencode");
        apply_linux_dbus_autolaunch_guard(
            &mut systemd_bus,
            true,
            &|key| match key {
                "DBUS_SESSION_BUS_ADDRESS" => Some(OsString::from("unix:path=/run/user/1000/bus")),
                _ => None,
            },
            &|p| p == Path::new("/run/user/1000/bus"),
        );
        assert!(
            systemd_bus
                .env_set
                .iter()
                .all(|(k, _)| k != OsStr::new("DBUS_SESSION_BUS_ADDRESS"))
        );
    }
}
