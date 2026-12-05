//! What a person sees and confirms as this machine's owner name and machine name on first run (PRD part10
//! identity.md "세 가지 이름" and "첫 실행"): name suggestions, the check that a machine name is not one many
//! machines share (an image hostname such as Cursor Cloud's "cursor", or another tailnet device's name), and the
//! Tailscale read behind the anonymous "Tailscale only" state. Pure apart from [read_tailscale] and
//! [system_full_name].

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use goat2_contracts::{SharedNameReason, TailscaleState};

/// Pen's node name rule (CONTRACT.md:23): 1 to 32 of a-z 0-9 - _ . starting with a letter or digit.
pub fn valid_machine_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_alphanumeric()
        && b.iter().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_' | b'.')
        })
}

/// A Pen machine name from a label people know ("Jun's MacBook Pro" -> "juns-macbook-pro"): lowercase, apostrophes
/// dropped, every other character outside the rule a dash, dashes collapsed, cut to 32. None when nothing is left.
pub fn machine_name_from_label(label: &str) -> Option<String> {
    let lower = label.trim().to_lowercase();
    let lower = lower.strip_suffix(".local").unwrap_or(&lower);
    let mut out = String::new();
    for c in lower.chars() {
        let mapped = match c {
            '\'' | '\u{2019}' => continue,
            'a'..='z' | '0'..='9' | '_' | '.' => c,
            _ => '-',
        };
        if mapped == '-' && out.ends_with('-') {
            continue;
        }
        out.push(mapped);
    }
    let trimmed: String = out
        .trim_matches(|c| matches!(c, '-' | '_' | '.'))
        .chars()
        .take(32)
        .collect();
    let trimmed = trimmed.trim_end_matches(['-', '_', '.']).to_owned();
    valid_machine_name(&trimmed).then_some(trimmed)
}

/// Names that cloud images and containers give every machine made from them, so a machine named this way is
/// almost never the only one with the name.
const IMAGE_HOSTNAMES: &[&str] = &[
    "cursor",
    "localhost",
    "node",
    "ubuntu",
    "debian",
    "fedora",
    "alpine",
    "linux",
    "devbox",
    "devcontainer",
    "codespace",
    "codespaces",
    "runner",
    "sandbox",
    "workspace",
    "container",
    "default",
    "vm",
    "instance",
    "host",
    "server",
    "machine",
    "computer",
    "pc",
    "mac",
    "raspberrypi",
    "kali",
    "archlinux",
    "arch",
    "gitpod",
    "coder",
];

/// True when "name" looks like a hostname an image gives every machine: a known image name (also with a number
/// after it, like "ubuntu-2"), a container id (12+ hex digits), or a cloud default like "ip-10-0-0-5".
pub fn looks_like_image_hostname(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    let n = n.strip_suffix(".local").unwrap_or(&n);
    let base = n.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-');
    if IMAGE_HOSTNAMES.contains(&n) || (!base.is_empty() && IMAGE_HOSTNAMES.contains(&base)) {
        return true;
    }
    if n.len() >= 12 && n.chars().all(|c| c.is_ascii_hexdigit()) {
        return true;
    }
    n.strip_prefix("ip-").is_some_and(|rest| {
        rest.split('-').count() == 4 && rest.split('-').all(|p| p.parse::<u8>().is_ok())
    })
}

/// What "tailscale status --json" says about this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailscaleRead {
    pub state: TailscaleState,
    /// The signed-in Tailscale user's display name (the anonymous owner-name suggestion).
    pub user_display_name: Option<String>,
    /// The other tailnet devices' host names.
    pub peer_host_names: Vec<String>,
}

impl TailscaleRead {
    pub fn missing() -> Self {
        Self {
            state: TailscaleState::Missing,
            user_display_name: None,
            peer_host_names: Vec::new(),
        }
    }
}

/// Reads "tailscale status --json" output (v1 packages/tailscale/src/tailscale.ts:217-230 @916b5ccc reads the
/// same fields). Anything unreadable is "stopped": Tailscale answered, so it is installed.
pub fn parse_tailscale_status(raw: &str) -> TailscaleRead {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) else {
        return TailscaleRead {
            state: TailscaleState::Stopped,
            user_display_name: None,
            peer_host_names: Vec::new(),
        };
    };
    let running = v.get("BackendState").and_then(|s| s.as_str()) == Some("Running");
    let user_display_name = v
        .get("Self")
        .and_then(|s| s.get("UserID"))
        .and_then(|id| {
            id.as_u64()
                .map(|n| n.to_string())
                .or_else(|| id.as_str().map(str::to_owned))
        })
        .and_then(|id| {
            v.get("User")?
                .get(&id)?
                .get("DisplayName")?
                .as_str()
                .map(str::trim)
                .map(str::to_owned)
        })
        .filter(|n| !n.is_empty() && n.chars().count() <= 64 && !n.chars().any(char::is_control));
    let peer_host_names = v
        .get("Peer")
        .and_then(|p| p.as_object())
        .map(|peers| {
            peers
                .values()
                .filter_map(|p| p.get("HostName")?.as_str().map(|h| h.trim().to_owned()))
                .filter(|h| !h.is_empty())
                .collect()
        })
        .unwrap_or_default();
    TailscaleRead {
        state: if running {
            TailscaleState::Running
        } else {
            TailscaleState::Stopped
        },
        user_display_name: if running { user_display_name } else { None },
        peer_host_names: if running { peer_host_names } else { Vec::new() },
    }
}

/// Why "machine_name" is likely shared by several machines, if it is: another tailnet device with the same name
/// (letter case and a ".local" ignored) wins over the image-name guess.
pub fn shared_name_reason(
    machine_name: &str,
    tailscale: &TailscaleRead,
) -> Option<SharedNameReason> {
    let key = |s: &str| {
        let l = s.trim().to_lowercase();
        l.strip_suffix(".local").map(str::to_owned).unwrap_or(l)
    };
    let mine = key(machine_name);
    if tailscale
        .peer_host_names
        .iter()
        .any(|p| key(p) == mine || machine_name_from_label(p).as_deref() == Some(&mine))
    {
        return Some(SharedNameReason::TailnetDuplicate);
    }
    looks_like_image_hostname(&mine).then_some(SharedNameReason::ImageHostname)
}

/// The owner-name suggestion: the Tailscale user's display name when Tailscale runs (PRD: anonymous start), else
/// the OS account's full name.
pub fn suggested_owner_name(
    tailscale: &TailscaleRead,
    system_full_name: Option<String>,
) -> Option<String> {
    tailscale.user_display_name.clone().or(system_full_name)
}

/// The Tailscale CLI on macOS ships inside the app; elsewhere it is on PATH.
fn tailscale_programs() -> Vec<String> {
    let mut out = Vec::new();
    if cfg!(target_os = "macos") {
        out.push("/Applications/Tailscale.app/Contents/MacOS/Tailscale".to_owned());
        out.push("/opt/homebrew/bin/tailscale".to_owned());
        out.push("/usr/local/bin/tailscale".to_owned());
    }
    out.push("tailscale".to_owned());
    out
}

/// Runs "tailscale status --json" (under the host's spawn lock, bounded to 3 s). Blocking.
pub fn read_tailscale() -> TailscaleRead {
    read_tailscale_from(&tailscale_programs(), Duration::from_secs(3))
}

/// [read_tailscale] over the given programs. The whole read is bounded: the child is killed at "limit", and its
/// output is awaited only a little past that, so a descendant that kept the stdout pipe open cannot hold the caller.
pub fn read_tailscale_from(programs: &[String], limit: Duration) -> TailscaleRead {
    for program in programs {
        if program.starts_with('/') && !std::path::Path::new(&program).exists() {
            continue;
        }
        let mut cmd = Command::new(program);
        cmd.args(["status", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let Ok(mut child) = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()) else {
            continue;
        };
        // Read stdout on its own thread so a large status cannot fill the pipe while we wait.
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            continue;
        };
        let (sent, output) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = Vec::new();
            let _ = stdout.take(4 * 1024 * 1024).read_to_end(&mut buf);
            let _ = sent.send(buf);
        });
        let deadline = Instant::now() + limit;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
        // A descendant holding the pipe keeps the reader thread alive; it is left to end on its own.
        let wait = deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(500);
        let out = output.recv_timeout(wait).unwrap_or_default();
        // A stopped tailscaled still answers with JSON (BackendState "Stopped"); no answer at all reads as stopped.
        return parse_tailscale_status(&String::from_utf8_lossy(&out));
    }
    TailscaleRead::missing()
}

/// The OS account's full name (the passwd GECOS field's first part), when it is set. Unix only.
#[cfg(unix)]
pub fn system_full_name() -> Option<String> {
    // SAFETY: getpwuid_r writes into pwd and buf only; buf outlives every pointer read from pwd.
    unsafe {
        let mut pwd: libc::passwd = std::mem::zeroed();
        let mut buf = vec![0 as libc::c_char; 16 * 1024];
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        if libc::getpwuid_r(
            libc::getuid(),
            &mut pwd,
            buf.as_mut_ptr(),
            buf.len(),
            &mut result,
        ) != 0
            || result.is_null()
            || pwd.pw_gecos.is_null()
        {
            return None;
        }
        let gecos = std::ffi::CStr::from_ptr(pwd.pw_gecos)
            .to_string_lossy()
            .into_owned();
        let name = gecos.split(',').next().unwrap_or("").trim().to_owned();
        (!name.is_empty() && name.chars().count() <= 64 && !name.chars().any(char::is_control))
            .then_some(name)
    }
}

#[cfg(not(unix))]
pub fn system_full_name() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_become_pen_names() {
        assert_eq!(
            machine_name_from_label("Jun's MacBook Pro").as_deref(),
            Some("juns-macbook-pro")
        );
        assert_eq!(
            machine_name_from_label("studio.local").as_deref(),
            Some("studio")
        );
        assert_eq!(machine_name_from_label("  ### ").as_deref(), None);
        assert_eq!(machine_name_from_label("병준의 맥").as_deref(), None);
        let long = machine_name_from_label(&"a".repeat(40)).unwrap();
        assert_eq!(long.len(), 32);
        assert!(valid_machine_name("cc-11"));
        assert!(!valid_machine_name("-x"));
        assert!(!valid_machine_name("Mac"));
    }

    #[test]
    fn image_hostnames_are_flagged_and_real_names_are_not() {
        for shared in [
            "cursor",
            "Cursor",
            "cursor-2",
            "ubuntu",
            "localhost",
            "ip-10-0-12-5",
            "3f2a9c1b7d4e",
            "devbox.local",
        ] {
            assert!(looks_like_image_hostname(shared), "{shared}");
        }
        for own in [
            "juns-macbook-pro",
            "mac-studio",
            "cc-11",
            "epyc",
            "home-mac",
            "macmini-ts",
        ] {
            assert!(!looks_like_image_hostname(own), "{own}");
        }
    }

    #[test]
    fn tailscale_status_gives_the_user_and_the_peers() {
        let raw = r#"{"BackendState":"Running","Self":{"UserID":42,"HostName":"cursor"},
            "User":{"42":{"DisplayName":"Jun Kim","LoginName":"jun@example.com"}},
            "Peer":{"k1":{"HostName":"cursor"},"k2":{"HostName":"mac-studio"}}}"#;
        let read = parse_tailscale_status(raw);
        assert_eq!(read.state, TailscaleState::Running);
        assert_eq!(read.user_display_name.as_deref(), Some("Jun Kim"));
        assert_eq!(read.peer_host_names.len(), 2);
        assert_eq!(
            shared_name_reason("cursor", &read),
            Some(SharedNameReason::TailnetDuplicate)
        );
        assert_eq!(
            shared_name_reason("Mac-Studio", &read),
            Some(SharedNameReason::TailnetDuplicate)
        );
        assert_eq!(shared_name_reason("cc-11", &read), None);
        assert_eq!(
            suggested_owner_name(&read, Some("OS Name".into())).as_deref(),
            Some("Jun Kim")
        );
    }

    #[test]
    fn a_stopped_or_missing_tailscale_suggests_nothing_from_it() {
        let stopped = parse_tailscale_status(
            r#"{"BackendState":"Stopped","Self":{"UserID":1},"User":{"1":{"DisplayName":"X"}}}"#,
        );
        assert_eq!(stopped.state, TailscaleState::Stopped);
        assert_eq!(stopped.user_display_name, None);
        assert_eq!(
            parse_tailscale_status("not json").state,
            TailscaleState::Stopped
        );
        let missing = TailscaleRead::missing();
        assert_eq!(
            shared_name_reason("cursor", &missing),
            Some(SharedNameReason::ImageHostname)
        );
        assert_eq!(
            suggested_owner_name(&missing, Some("OS Name".into())).as_deref(),
            Some("OS Name")
        );
    }

    /// A tailscale that exits but leaves a child holding stdout (review P2): the read still ends near its bound.
    #[cfg(unix)]
    #[test]
    fn a_child_that_keeps_stdout_open_cannot_hold_the_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("tailscale");
        let pid_file = dir.path().join("holder.pid");
        // The background holder writes its pid so the test can reap it (AGENTS.md: a test reaps every child it starts).
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\necho '{{\"BackendState\":\"Stopped\"}}'\nsleep 30 &\necho $! > '{}'\nexit 0\n",
                pid_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let started = Instant::now();
        let read = read_tailscale_from(&[fake.display().to_string()], Duration::from_millis(500));
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "read took {:?}",
            started.elapsed()
        );
        assert_ne!(read.state, TailscaleState::Missing);
        // The script wrote the holder's pid before it exited; stop it (bounded wait for the file, then kill).
        let wait_until = Instant::now() + Duration::from_secs(10);
        let pid = loop {
            if let Some(pid) = std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
            {
                break Some(pid);
            }
            if Instant::now() > wait_until {
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let pid = pid.expect("the fake tailscale recorded its background child");
        // SAFETY: kill(2) on the test's own grandchild pid; it is reparented to init, so init reaps it.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        let absent = read_tailscale_from(
            &["/nonexistent/tailscale".into()],
            Duration::from_millis(100),
        );
        assert_eq!(absent.state, TailscaleState::Missing);
    }
}
