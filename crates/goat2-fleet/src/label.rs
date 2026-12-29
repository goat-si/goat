//! Prefer the OS display name, then the hostname (qualified by distro on WSL).
//! The host has no meaningful working directory, so the final fallback is “GOAT environment”.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn normalize(value: Option<&str>) -> Option<String> {
    let trimmed = value?.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub fn machine_info_value(raw: &str, key: &str) -> Option<String> {
    for line in raw.lines() {
        let trimmed = line.trim();
        let prefix = format!("{key}=");
        if trimmed.is_empty() || trimmed.starts_with('#') || !trimmed.starts_with(&prefix) {
            continue;
        }
        let value = trimmed[prefix.len()..].trim();
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            return normalize(Some(&value[1..value.len() - 1]));
        }
        return normalize(Some(value));
    }
    None
}

/// Bound probes to five seconds because hostnamectl can block on D-Bus.
fn run_label_command(command: &str, args: &[&str]) -> Option<String> {
    // Create the pipe under the spawn lock to prevent inheritance. Wait outside the lock.
    let command = goat2_engine_api::vault_fence::program::unchangeable(command).ok()?;
    let mut cmd = Command::new(command);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    cmd.no_console_window();
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut out = String::new();
                use std::io::Read;
                child.stdout.take()?.read_to_string(&mut out).ok()?;
                return normalize(Some(&out));
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn friendly_label() -> Option<String> {
    if cfg!(target_os = "macos") {
        return run_label_command("scutil", &["--get", "ComputerName"]);
    }
    if cfg!(target_os = "linux") {
        if let Some(info) = normalize(std::fs::read_to_string("/etc/machine-info").ok().as_deref())
            && let Some(pretty) = machine_info_value(&info, "PRETTY_HOSTNAME")
        {
            return Some(pretty);
        }
        return run_label_command("hostnamectl", &["--pretty"]);
    }
    None
}

fn is_wsl() -> bool {
    cfg!(target_os = "linux")
        && std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|r| r.to_lowercase().contains("microsoft"))
            .unwrap_or(false)
}

/// Blocks while probing the OS display name.
pub fn machine_label() -> String {
    if let Some(label) = friendly_label() {
        return label;
    }
    if let Some(hostname) = normalize(crate::probe::hostname().as_deref()) {
        if is_wsl() {
            return match normalize(std::env::var("WSL_DISTRO_NAME").ok().as_deref()) {
                Some(distro) => format!("{hostname} WSL ({distro})"),
                None => format!("{hostname} WSL"),
            };
        }
        return hostname;
    }
    "GOAT environment".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_info_reads_v1_quoting_and_skips_comments() {
        let raw = "# comment\nCHASSIS=laptop\nPRETTY_HOSTNAME=\"Jun's Box\"\n";
        assert_eq!(
            machine_info_value(raw, "PRETTY_HOSTNAME").as_deref(),
            Some("Jun's Box")
        );
        assert_eq!(
            machine_info_value("PRETTY_HOSTNAME='  lab  '", "PRETTY_HOSTNAME").as_deref(),
            Some("lab")
        );
        assert_eq!(
            machine_info_value("PRETTY_HOSTNAME=plain", "PRETTY_HOSTNAME").as_deref(),
            Some("plain")
        );
        assert_eq!(
            machine_info_value("PRETTY_HOSTNAME=\"\"", "PRETTY_HOSTNAME"),
            None
        );
        assert_eq!(machine_info_value("OTHER=x", "PRETTY_HOSTNAME"), None);
    }

    #[test]
    fn this_machine_has_a_label() {
        assert!(!machine_label().trim().is_empty());
    }
}
