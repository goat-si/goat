//! Host-side launcher environment hygiene and `goat2-sandbox-exec --status-fd` status pipe.

/// Inherited Antigravity gateway/auth environment keys stripped unless explicitly configured.
pub const INHERITED_AGY_ENV_KEYS: &[&str] = &[
    "AGY_LLM_GATEWAY_API_KEY_HELPER",
    "AGY_LLM_GATEWAY_API_KEY_HELPER_TTL_SECONDS",
    "AGY_ADC_AUTH",
    "AGY_ACP_ENABLE_GATEWAY_AUTH",
    "AGY_ACCOUNT",
    "AGY_ALLOWED_DOMAINS",
    "AGY_CA_CERT",
];

/// Inherited Antigravity environment key prefixes stripped unless explicitly configured.
pub const INHERITED_AGY_ENV_PREFIXES: &[&str] = &["AGY_LLM_GATEWAY_"];

/// Non-interactive Git fail-fast defaults for sandboxed and agent shell executions.
pub const NON_INTERACTIVE_GIT_SHELL_ENV: [(&str, &str); 2] =
    [("GIT_TERMINAL_PROMPT", "0"), ("GIT_EDITOR", "true")];

/// Whether `key` is an inherited Antigravity gateway/auth override that should not leak into
/// sandboxed or child processes unless explicitly configured.
pub fn is_inherited_agy_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    INHERITED_AGY_ENV_KEYS.contains(&upper.as_str())
        || INHERITED_AGY_ENV_PREFIXES
            .iter()
            .any(|prefix| upper.starts_with(prefix))
}

/// Whether `key` is an OpenTelemetry (`OTEL_*`) configuration variable.
pub fn is_otel_env_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    bytes.len() >= 5 && bytes[..5].eq_ignore_ascii_case(b"OTEL_")
}

/// Whether `key` is an inherited agent-control or telemetry key that should be stripped unless
/// explicitly configured (`allow_keys` / `set`) or allowed by telemetry export.
pub fn is_default_stripped_inherited_agent_env_key(
    key: &str,
    telemetry_export_enabled: bool,
) -> bool {
    is_inherited_agy_env_key(key) || (!telemetry_export_enabled && is_otel_env_key(key))
}

/// Whether the dynamic loader reads this variable. It would act in the launcher before the launcher puts up anything.
fn is_loader_key(key: &std::ffi::OsStr) -> bool {
    let key = key.as_encoded_bytes();
    key.starts_with(b"LD_") || key.starts_with(b"DYLD_") || key == b"GLIBC_TUNABLES"
}

/// Sentinel D-Bus session bus address recognized by libdbus and GLib/GDBus to disable
/// `dbus-launch --autolaunch` without unsetting `DISPLAY`.
pub const DISABLED_DBUS_SESSION_BUS_ADDRESS: &str = "disabled:";

/// Whether a `DBUS_SESSION_BUS_ADDRESS` value requests autolaunch or points to an unusable socket.
fn is_usable_dbus_address(
    value: &std::ffi::OsStr,
    path_exists: &dyn Fn(&std::path::Path) -> bool,
) -> bool {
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
                    && (path.is_empty() || !path_exists(std::path::Path::new(path)))
                {
                    return false;
                }
            }
        }
    }
    any_entry
}

/// Apply Linux headless D-Bus autolaunch suppression to `command` using injectable host env and
/// socket existence probes (kept deterministic so macOS and Linux unit tests cover every branch).
///
/// Preserves any live, usable session bus address (including a systemd user bus without `DISPLAY`,
/// which never triggers `dbus-launch --autolaunch`), and sets `DBUS_SESSION_BUS_ADDRESS=disabled:`
/// plus clears `DBUS_STARTER_*` whenever the effective bus address is absent, empty, `autolaunch:`,
/// or points to a missing `unix:path=` socket.
fn apply_linux_dbus_autolaunch_guard(
    command: &mut std::process::Command,
    is_linux: bool,
    inherited: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    path_exists: &dyn Fn(&std::path::Path) -> bool,
) {
    if !is_linux {
        return;
    }
    let mut explicit_bus: Option<Option<std::ffi::OsString>> = None;
    for (key, val) in command.get_envs() {
        if key == "DBUS_SESSION_BUS_ADDRESS" {
            explicit_bus = Some(val.map(std::ffi::OsStr::to_os_string));
        }
    }
    let effective_bus = match explicit_bus {
        Some(v) => v,
        None => inherited("DBUS_SESSION_BUS_ADDRESS"),
    };
    if let Some(ref bus) = effective_bus
        && is_usable_dbus_address(bus, path_exists)
    {
        if bus.to_str().is_some_and(|s| {
            s.trim()
                .eq_ignore_ascii_case(DISABLED_DBUS_SESSION_BUS_ADDRESS)
        }) {
            command.env_remove("DBUS_STARTER_ADDRESS");
            command.env_remove("DBUS_STARTER_BUS_TYPE");
        }
        return;
    }
    command.env(
        "DBUS_SESSION_BUS_ADDRESS",
        DISABLED_DBUS_SESSION_BUS_ADDRESS,
    );
    command.env_remove("DBUS_STARTER_ADDRESS");
    command.env_remove("DBUS_STARTER_BUS_TYPE");
}

/// Suppress Linux `dbus-daemon` autolaunch for headless routine/engine subprocesses when no live
/// session bus is available (or when `DBUS_SESSION_BUS_ADDRESS` is empty/autolaunch/dead).
/// No-op on non-Linux Unix hosts.
pub fn suppress_linux_dbus_autolaunch(command: &mut std::process::Command) {
    apply_linux_dbus_autolaunch_guard(
        command,
        cfg!(target_os = "linux"),
        &|key| std::env::var_os(key),
        &|path| path.exists(),
    );
}

/// Remove inherited and explicit loader variables after all other launcher environment changes,
/// and suppress headless Linux `dbus-daemon` autolaunch.
pub fn scrub_loader_env(command: &mut std::process::Command) {
    let set = command.get_envs().map(|(key, _)| key.to_os_string());
    let keys: Vec<_> = set.chain(std::env::vars_os().map(|(key, _)| key)).collect();
    for key in keys.iter().filter(|key| is_loader_key(key)) {
        command.env_remove(key);
    }
    suppress_linux_dbus_autolaunch(command);
}

/// Strip inherited `AGY_LLM_GATEWAY_*`, Antigravity auth/domain/CA overrides, and (when telemetry
/// export is disabled) `OTEL_*` variables from `command`, while preserving keys explicitly set on
/// `command`.
pub fn scrub_inherited_agent_env(
    command: &mut std::process::Command,
    telemetry_export_enabled: bool,
) {
    let explicit: Vec<String> = command
        .get_envs()
        .filter(|&(_, v)| v.is_some())
        .map(|(k, _)| k.to_string_lossy().to_ascii_uppercase())
        .collect();
    let is_explicit = |name: &str| {
        let upper = name.to_ascii_uppercase();
        explicit.iter().any(|configured| configured == &upper)
    };
    for &key in INHERITED_AGY_ENV_KEYS {
        if !is_explicit(key) {
            command.env_remove(key);
        }
    }
    for (key, _) in std::env::vars_os() {
        let text = key.to_string_lossy();
        if is_default_stripped_inherited_agent_env_key(&text, telemetry_export_enabled)
            && !is_explicit(&text)
        {
            command.env_remove(&key);
        }
    }
}

/// Apply non-interactive Git fail-fast defaults (`GIT_TERMINAL_PROMPT=0`, `GIT_EDITOR=true`) on
/// `command` when not already explicitly configured.
pub fn apply_non_interactive_git_env(command: &mut std::process::Command) {
    let explicit: Vec<String> = command
        .get_envs()
        .filter(|&(_, v)| v.is_some())
        .map(|(k, _)| k.to_string_lossy().to_ascii_uppercase())
        .collect();
    for (key, value) in NON_INTERACTIVE_GIT_SHELL_ENV {
        if !explicit.iter().any(|configured| configured == key) {
            command.env(key, value);
        }
    }
}

/// Whether `goat2-sandbox-exec` got as far as exec'ing the program (`--status-fd`).
#[cfg(unix)]
#[derive(Debug)]
pub struct LaunchStatus(Option<std::io::PipeReader>);

#[cfg(unix)]
impl LaunchStatus {
    /// The read end of the pipe the launcher got as `--status-fd` (None: nothing to wait for).
    pub fn new(status: Option<std::io::PipeReader>) -> Self {
        Self(status)
    }

    /// Without a status pipe, return at once. Otherwise require `exec\n` then EOF. Return launcher
    /// errors (including text after the marker), early exit or timeout. A stray writer, possible
    /// during macOS pipe creation before CLOEXEC, must never turn failure into success.
    pub fn wait(self, timeout: std::time::Duration) -> Result<(), String> {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        let Some(mut reader) = self.0 else {
            return Ok(());
        };
        let deadline = std::time::Instant::now() + timeout;
        let mut said = Vec::new();
        let mut exec_said = false;
        let mut chunk = [0u8; 4096];
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let mut poll = libc::pollfd {
                fd: reader.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: polls one live descriptor owned by `reader`.
            let ready =
                unsafe { libc::poll(&mut poll, 1, left.as_millis().min(i32::MAX as u128) as i32) };
            if ready == 0 {
                return Err(if exec_said {
                    "the sandbox launcher's exec was not confirmed in time (its status pipe stayed open)"
                } else {
                    "the sandbox launcher did not start the program in time"
                }
                .into());
            }
            if ready < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("waiting for the sandbox launcher status: {error}"));
            }
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => said.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("reading the sandbox launcher status: {e}")),
            }
            if !exec_said && said.starts_with(b"exec\n") {
                exec_said = true;
                said.drain(..5);
            }
            let complete_line = said.contains(&b'\n');
            if complete_line && (exec_said || !b"exec\n".starts_with(&said)) {
                // A full line other than the first `exec`: the launcher's error.
                return Err(String::from_utf8_lossy(&said).trim().to_owned());
            }
            if said.len() > 64 * 1024 {
                break;
            }
        }
        match (exec_said, said.as_slice()) {
            (true, b"") => Ok(()),
            (false, b"") => Err("the sandbox launcher exited before starting the program".into()),
            (_, text) => Err(String::from_utf8_lossy(text).trim().to_owned()),
        }
    }
}
#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn the_loader_gets_nothing_from_the_environment() {
        let mut command = std::process::Command::new("/usr/bin/env");
        for key in [
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
            "DYLD_INSERT_LIBRARIES",
            "GLIBC_TUNABLES",
        ] {
            command.env(key, "planted");
        }
        command.env("LDFLAGS", "kept").env("PLAIN", "kept");
        super::scrub_loader_env(&mut command);
        let output = String::from_utf8(command.output().unwrap().stdout).unwrap();
        assert!(!output.contains("planted"), "{output}");
        assert!(output.contains("LDFLAGS=kept") && output.contains("PLAIN=kept"));
    }

    #[test]
    fn inherited_agy_and_otel_key_predicates_and_git_defaults_behave_as_expected() {
        let agy_keys = [
            "AGY_LLM_GATEWAY_API_KEY_HELPER",
            "AGY_LLM_GATEWAY_API_KEY_HELPER_TTL_SECONDS",
            "AGY_LLM_GATEWAY_URL",
            "agy_llm_gateway_custom",
            "AGY_ADC_AUTH",
            "AGY_ACP_ENABLE_GATEWAY_AUTH",
            "AGY_ACCOUNT",
            "AGY_ALLOWED_DOMAINS",
            "AGY_CA_CERT",
        ];
        for key in agy_keys {
            assert!(super::is_inherited_agy_env_key(key));
            assert!(super::is_default_stripped_inherited_agent_env_key(
                key, true
            ));
        }
        assert!(super::is_otel_env_key("OTEL_EXPORTER_OTLP_ENDPOINT"));
        assert!(super::is_otel_env_key("otel_service_name"));
        assert!(super::is_default_stripped_inherited_agent_env_key(
            "OTEL_EXPORTER_OTLP_HEADERS",
            false
        ));
        assert!(!super::is_default_stripped_inherited_agent_env_key(
            "OTEL_EXPORTER_OTLP_HEADERS",
            true
        ));
        assert!(!super::is_inherited_agy_env_key("PATH") && !super::is_otel_env_key("HOTEL_NAME"));

        let mut cmd = std::process::Command::new("echo");
        cmd.env("AGY_ACCOUNT", "explicit-account");
        super::scrub_inherited_agent_env(&mut cmd, false);
        super::apply_non_interactive_git_env(&mut cmd);
        let envs: std::collections::BTreeMap<_, _> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|x| x.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert_eq!(
            envs.get("AGY_ACCOUNT").and_then(Option::as_deref),
            Some("explicit-account")
        );
        assert_eq!(envs.get("AGY_ADC_AUTH"), Some(&None));
        assert_eq!(envs.get("AGY_LLM_GATEWAY_API_KEY_HELPER"), Some(&None));
        assert_eq!(
            envs.get("GIT_TERMINAL_PROMPT").and_then(Option::as_deref),
            Some("0")
        );
        assert_eq!(
            envs.get("GIT_EDITOR").and_then(Option::as_deref),
            Some("true")
        );
    }

    #[test]
    fn headless_linux_spawn_suppresses_dbus_autolaunch_and_clears_starter_vars() {
        let mut command = std::process::Command::new("/usr/bin/env");
        command.env("DBUS_STARTER_ADDRESS", "unix:path=/tmp/stale");
        command.env("DBUS_STARTER_BUS_TYPE", "session");
        super::apply_linux_dbus_autolaunch_guard(&mut command, true, &|_| None, &|_| false);
        let envs: std::collections::HashMap<_, _> = command
            .get_envs()
            .map(|(k, v)| (k.to_os_string(), v.map(std::ffi::OsStr::to_os_string)))
            .collect();
        assert_eq!(
            envs.get(std::ffi::OsStr::new("DBUS_SESSION_BUS_ADDRESS")),
            Some(&Some(std::ffi::OsString::from("disabled:")))
        );
        assert_eq!(
            envs.get(std::ffi::OsStr::new("DBUS_STARTER_ADDRESS")),
            Some(&None)
        );
        assert_eq!(
            envs.get(std::ffi::OsStr::new("DBUS_STARTER_BUS_TYPE")),
            Some(&None)
        );
    }

    #[test]
    fn linux_dbus_guard_suppresses_autolaunch_and_dead_socket_even_with_display() {
        for bad_bus in [
            None,
            Some(""),
            Some("autolaunch:"),
            Some("unix:path=/run/user/1000/missing-bus"),
        ] {
            let mut command = std::process::Command::new("/usr/bin/env");
            super::apply_linux_dbus_autolaunch_guard(
                &mut command,
                true,
                &|key| match key {
                    "DISPLAY" => Some(":99".into()),
                    "DBUS_SESSION_BUS_ADDRESS" => bad_bus.map(Into::into),
                    _ => None,
                },
                &|_| false,
            );
            let bus = command
                .get_envs()
                .find(|(k, _)| *k == "DBUS_SESSION_BUS_ADDRESS")
                .and_then(|(_, v)| v.and_then(|s| s.to_str()));
            assert_eq!(bus, Some("disabled:"), "bad_bus={bad_bus:?}");
        }
    }

    #[test]
    fn linux_dbus_guard_preserves_live_session_bus_even_without_display_and_is_noop_off_linux() {
        let mut systemd_user_cmd = std::process::Command::new("/usr/bin/env");
        super::apply_linux_dbus_autolaunch_guard(
            &mut systemd_user_cmd,
            true,
            &|key| match key {
                "DBUS_SESSION_BUS_ADDRESS" => Some("unix:path=/run/user/1000/bus".into()),
                _ => None,
            },
            &|p| p == std::path::Path::new("/run/user/1000/bus"),
        );
        assert!(
            systemd_user_cmd
                .get_envs()
                .all(|(k, _)| k != "DBUS_SESSION_BUS_ADDRESS"),
            "live systemd user bus without DISPLAY should remain inherited"
        );

        let mut mac_cmd = std::process::Command::new("/usr/bin/env");
        super::apply_linux_dbus_autolaunch_guard(&mut mac_cmd, false, &|_| None, &|_| false);
        assert!(
            mac_cmd
                .get_envs()
                .all(|(k, _)| k != "DBUS_SESSION_BUS_ADDRESS"),
            "non-Linux host should not inject DBUS_SESSION_BUS_ADDRESS"
        );
    }
}
