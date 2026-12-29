use std::sync::OnceLock;

use super::RemoteHostInfo;

/// Normalized names that identify this local machine for confirming Remote Control locality.
#[derive(Debug, Clone, Default)]
pub(super) struct LocalMachineIdentity {
    names: Vec<String>,
}

impl LocalMachineIdentity {
    pub(super) fn current() -> &'static Self {
        static LOCAL: OnceLock<LocalMachineIdentity> = OnceLock::new();
        LOCAL.get_or_init(Self::detect)
    }

    #[cfg(test)]
    fn from_names(raw: &[&str]) -> Self {
        let mut names = Vec::new();
        for item in raw {
            if let Some(norm) = normalize_machine_name(item)
                && !names.contains(&norm)
            {
                names.push(norm);
            }
        }
        Self { names }
    }

    fn detect() -> Self {
        let mut names = Vec::new();
        let mut push = |raw: Option<String>| {
            if let Some(norm) = raw.as_deref().and_then(normalize_machine_name)
                && !names.contains(&norm)
            {
                names.push(norm);
            }
        };
        push(os_hostname());
        #[cfg(target_os = "macos")]
        {
            push(read_macos_scutil("LocalHostName"));
            push(read_macos_scutil("ComputerName"));
        }
        #[cfg(target_os = "linux")]
        {
            push(read_linux_pretty_hostname());
        }
        Self { names }
    }

    fn matches(&self, candidate: &str) -> bool {
        normalize_machine_name(candidate).is_some_and(|norm| self.names.contains(&norm))
    }
}

fn normalize_machine_name(raw: &str) -> Option<String> {
    let lower = raw.trim().trim_end_matches('.').to_lowercase();
    let stripped = lower.strip_suffix(".local").unwrap_or(&lower).trim();
    if stripped.is_empty() || is_generic_machine_name(stripped) {
        return None;
    }
    Some(stripped.to_owned())
}

fn is_generic_machine_name(normalized: &str) -> bool {
    matches!(
        normalized,
        "localhost"
            | "localhost.localdomain"
            | "127.0.0.1"
            | "::1"
            | "mac"
            | "macbook"
            | "macbook pro"
            | "macbook-pro"
            | "macbook air"
            | "macbook-air"
            | "imac"
            | "mac mini"
            | "mac-mini"
            | "mac studio"
            | "mac-studio"
            | "mac pro"
            | "mac-pro"
            | "desktop"
            | "laptop"
            | "pc"
            | "computer"
            | "unknown"
    )
}

fn os_hostname() -> Option<String> {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: `gethostname` writes at most `buf.len()` bytes into `buf`.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
            return None;
        }
        let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
        let name = String::from_utf8_lossy(&buf[..end]).trim().to_owned();
        (!name.is_empty()).then_some(name)
    }
    #[cfg(windows)]
    {
        std::env::var("COMPUTERNAME")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
fn read_macos_scutil(key: &str) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};

    let mut cmd = Command::new("/usr/sbin/scutil");
    cmd.no_console_window();
    cmd.args(["--get", key])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = spawn_locked(|| cmd.spawn()).ok()?;
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut out = String::new();
                child.stdout.take()?.read_to_string(&mut out).ok()?;
                let trimmed = out.trim();
                return (!trimmed.is_empty()).then(|| trimmed.to_owned());
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn read_linux_pretty_hostname() -> Option<String> {
    let raw = std::fs::read_to_string("/etc/machine-info").ok()?;
    for line in raw.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("PRETTY_HOSTNAME=") else {
            continue;
        };
        let val = rest.trim();
        let unquoted = if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            &val[1..val.len() - 1]
        } else {
            val
        };
        let clean = unquoted.trim();
        if !clean.is_empty() {
            return Some(clean.to_owned());
        }
    }
    None
}

fn host_matches_local_name(host: &RemoteHostInfo, local: &LocalMachineIdentity) -> bool {
    if let Some(hostname) = host
        .hostname
        .as_deref()
        .filter(|value| normalize_machine_name(value).is_some())
    {
        return local.matches(hostname);
    }
    host.device_name
        .as_deref()
        .is_some_and(|name| local.matches(name))
}

/// Fail-closed check: true ONLY when `host` is confirmed to be THIS local machine.
///
/// Note: when `/remote/hosts` does not report a stable local host flag (`isLocal`), locality falls
/// back to a unique non-generic machine-name match against this host's OS hostname / friendly name.
pub(super) fn is_host_confirmed_local_in(
    host: &RemoteHostInfo,
    all_hosts: &[RemoteHostInfo],
    preferred_host: Option<&str>,
    local: &LocalMachineIdentity,
) -> bool {
    if preferred_host.is_some_and(|pref| pref.trim().eq_ignore_ascii_case("remote")) {
        return false;
    }
    if host.is_local == Some(false) {
        return false;
    }
    let is_explicit_local = host.is_local == Some(true) || host.id.eq_ignore_ascii_case("local");
    let other_explicit_local = all_hosts.iter().any(|other| {
        other.id != host.id
            && (other.is_local == Some(true) || other.id.eq_ignore_ascii_case("local"))
    });
    if other_explicit_local {
        return false;
    }
    if is_explicit_local {
        if let Some(hostname) = host
            .hostname
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            && !local.matches(hostname)
        {
            return false;
        }
        return true;
    }
    if !host_matches_local_name(host, local) {
        return false;
    }
    let matching_hosts = all_hosts
        .iter()
        .filter(|candidate| {
            candidate.is_local != Some(false) && host_matches_local_name(candidate, local)
        })
        .count();
    matching_hosts == 1
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn host_locality_confirmation_is_strict_and_fail_closed() {
        let local = LocalMachineIdentity::from_names(&["juns-studio.local", "Jun's Mac Studio"]);
        let host = |id: &str,
                    device_name: Option<&str>,
                    hostname: Option<&str>,
                    is_local: Option<bool>| RemoteHostInfo {
            id: id.to_owned(),
            device_name: device_name.map(str::to_owned),
            hostname: hostname.map(str::to_owned),
            is_local,
            online: true,
            remote_control_enabled: true,
        };

        let remote = host("host-r", Some("office-mac"), None, None);
        let mine = host("host-l", Some("juns-studio"), None, None);
        let pair = [remote.clone(), mine.clone()];
        assert!(is_host_confirmed_local_in(&mine, &pair, None, &local));
        assert!(!is_host_confirmed_local_in(&remote, &pair, None, &local));
        assert!(!is_host_confirmed_local_in(
            &mine,
            &pair,
            Some("remote"),
            &local
        ));

        let unnamed = host("host-x", None, None, None);
        assert!(!is_host_confirmed_local_in(
            &unnamed,
            std::slice::from_ref(&unnamed),
            None,
            &local
        ));

        let generic_local = LocalMachineIdentity::from_names(&["MacBook Pro", "localhost"]);
        let generic_host = host("host-g", Some("MacBook Pro"), None, None);
        assert!(!is_host_confirmed_local_in(
            &generic_host,
            std::slice::from_ref(&generic_host),
            None,
            &generic_local
        ));

        let dup_a = host("host-a", Some("Jun's Mac Studio"), None, None);
        let dup_b = host("host-b", Some("Jun's Mac Studio"), None, None);
        let dups = [dup_a.clone(), dup_b];
        assert!(!is_host_confirmed_local_in(&dup_a, &dups, None, &local));

        let flag_local = host("host-1", Some("other-label"), None, Some(true));
        let flag_remote = host("host-2", Some("juns-studio"), None, Some(false));
        assert!(is_host_confirmed_local_in(
            &flag_local,
            &[flag_local.clone(), flag_remote.clone()],
            None,
            &local
        ));
        assert!(!is_host_confirmed_local_in(
            &flag_remote,
            &[flag_local.clone(), flag_remote.clone()],
            None,
            &local
        ));

        let flag_local_2 = host("host-3", Some("another-label"), None, Some(true));
        assert!(!is_host_confirmed_local_in(
            &flag_local,
            &[flag_local.clone(), flag_local_2],
            None,
            &local
        ));

        let conflicting = host(
            "host-c",
            Some("juns-studio"),
            Some("other-box.local"),
            Some(true),
        );
        assert!(!is_host_confirmed_local_in(
            &conflicting,
            std::slice::from_ref(&conflicting),
            None,
            &local
        ));

        let mismatch = host("host-m", Some("juns-studio"), Some("other-box.local"), None);
        assert!(!is_host_confirmed_local_in(
            &mismatch,
            std::slice::from_ref(&mismatch),
            None,
            &local
        ));

        let parsed: Vec<RemoteHostInfo> = serde_json::from_value(json!([
            {
                "id": "host-1",
                "deviceName": "juns-studio",
                "hostname": 12345,
                "isLocal": "yes",
                "online": true,
                "remoteControlEnabled": true
            }
        ]))
        .expect("lenient deserialization preserves host entry");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].hostname, None);
        assert_eq!(parsed[0].is_local, None);
    }
}
