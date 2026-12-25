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
/// A dotted name is also judged by its first DNS label, so a cloud FQDN ("ip-172-16-255-2.us-west-2.compute.internal")
/// and Pen's 32-byte cut of one ("ip-172-16-255-2.us-west-2.comput", #5611) count like the bare label.
pub fn looks_like_image_hostname(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    let n = n.strip_suffix(".local").unwrap_or(&n);
    let first_label = n.split('.').next().unwrap_or(n);
    image_label(n) || (first_label != n && image_label(first_label))
}

fn image_label(n: &str) -> bool {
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

/// Safe, bounded reason describing why [TailscaleRead::state] has its current value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailscaleStatusReason {
    Running,
    NotInstalled,
    NotRunning,
    NotLoggedIn,
    Timeout,
}

impl TailscaleStatusReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::NotInstalled => "not_installed",
            Self::NotRunning => "not_running",
            Self::NotLoggedIn => "not_logged_in",
            Self::Timeout => "timeout",
        }
    }
}

/// True when `ip` lies inside Tailscale's CGNAT allocation (`100.64.0.0/10`, i.e. `100.64.0.0`–`100.127.255.255`).
pub fn is_tailscale_cgnat_ipv4(ip: std::net::Ipv4Addr) -> bool {
    (u32::from(ip) & 0xffc0_0000) == 0x6440_0000
}

/// What "tailscale status --json" says about this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailscaleRead {
    pub state: TailscaleState,
    /// Safe machine-readable reason (`running | not_installed | not_running | not_logged_in | timeout`).
    pub status_reason: TailscaleStatusReason,
    /// This machine's Tailscale CGNAT IPv4 (`100.64.0.0/10`) when running.
    pub self_ipv4: Option<String>,
    /// This machine's trimmed MagicDNS hostname (without trailing dot) when running.
    pub magic_dns: Option<String>,
    /// Whether Tailscale HTTPS / Serve certs are advertised for this node when running.
    pub https_serve_enabled: bool,
    /// The signed-in Tailscale user's display name (the anonymous owner-name suggestion).
    pub user_display_name: Option<String>,
    /// The other tailnet devices' host names.
    pub peer_host_names: Vec<String>,
    /// The other tailnet devices with their tailnet addresses and whether Tailscale sees them online
    /// (tailnet_peers_list).
    pub peers: Vec<TailnetDevice>,
}

/// One other device on this machine's tailnet ("Peer" in "tailscale status --json").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailnetDevice {
    /// Its "HostName" (may be empty).
    pub host_name: String,
    /// Its Tailscale MagicDNS name ("DNSName", lowercased without trailing dot), when present.
    pub dns_name: Option<String>,
    /// Its "TailscaleIPs" that parse, in Tailscale's order.
    pub ips: Vec<std::net::IpAddr>,
    /// Its "Online" (absent reads as offline).
    pub online: bool,
    /// Its "OS" ("macOS", "linux", "windows", "iOS", ...; empty when absent).
    pub os: String,
}

impl TailscaleRead {
    pub fn missing() -> Self {
        Self {
            state: TailscaleState::Missing,
            status_reason: TailscaleStatusReason::NotInstalled,
            self_ipv4: None,
            magic_dns: None,
            https_serve_enabled: false,
            user_display_name: None,
            peer_host_names: Vec::new(),
            peers: Vec::new(),
        }
    }

    pub fn timeout() -> Self {
        Self {
            state: TailscaleState::Stopped,
            status_reason: TailscaleStatusReason::Timeout,
            self_ipv4: None,
            magic_dns: None,
            https_serve_enabled: false,
            user_display_name: None,
            peer_host_names: Vec::new(),
            peers: Vec::new(),
        }
    }
}

/// Reads "tailscale status --json" output (v1 packages/tailscale/src/tailscale.ts:217-230 @916b5ccc reads the
/// same fields). Anything unreadable is "stopped": Tailscale answered, so it is installed.
pub fn parse_tailscale_status(raw: &str) -> TailscaleRead {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) else {
        return TailscaleRead {
            state: TailscaleState::Stopped,
            status_reason: TailscaleStatusReason::NotRunning,
            self_ipv4: None,
            magic_dns: None,
            https_serve_enabled: false,
            user_display_name: None,
            peer_host_names: Vec::new(),
            peers: Vec::new(),
        };
    };
    let backend_state = v.get("BackendState").and_then(|s| s.as_str()).unwrap_or("");
    let running = backend_state == "Running";
    let status_reason = match backend_state {
        "Running" => TailscaleStatusReason::Running,
        "NeedsLogin" | "NeedsMachineAuth" | "NoState" => TailscaleStatusReason::NotLoggedIn,
        _ => TailscaleStatusReason::NotRunning,
    };
    let self_obj = v.get("Self");
    let self_ipv4 = self_obj
        .and_then(|s| s.get("TailscaleIPs"))
        .and_then(|ips| ips.as_array())
        .into_iter()
        .flatten()
        .filter_map(|ip| ip.as_str()?.trim().parse::<std::net::Ipv4Addr>().ok())
        .find(|ip| is_tailscale_cgnat_ipv4(*ip))
        .map(|ip| ip.to_string());
    let magic_dns = self_obj
        .and_then(|s| s.get("DNSName"))
        .and_then(|d| d.as_str())
        .map(|d| d.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|d| {
            !d.is_empty()
                && d.len() <= 253
                && !d.chars().any(|c| c.is_control() || c.is_whitespace())
        });
    let has_cert_domains = v
        .get("CertDomains")
        .and_then(|c| c.as_array())
        .is_some_and(|arr| {
            arr.iter()
                .any(|item| item.as_str().is_some_and(|s| !s.trim().is_empty()))
        });
    let has_https_cap = self_obj
        .and_then(|s| s.get("CapMap"))
        .and_then(|m| m.as_object())
        .is_some_and(|map| {
            map.contains_key("https") || map.contains_key("https://tailscale.com/cap/https")
        })
        || self_obj
            .and_then(|s| s.get("Capabilities"))
            .and_then(|c| c.as_array())
            .is_some_and(|arr| {
                arr.iter().any(|item| {
                    matches!(
                        item.as_str(),
                        Some("https" | "https://tailscale.com/cap/https")
                    )
                })
            });
    let https_serve_enabled = running && (has_cert_domains || has_https_cap);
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
    let peers = v
        .get("Peer")
        .and_then(|p| p.as_object())
        .map(|peers| {
            peers
                .values()
                .map(|p| TailnetDevice {
                    host_name: p
                        .get("HostName")
                        .and_then(|h| h.as_str())
                        .map(|h| h.trim().to_owned())
                        .unwrap_or_default(),
                    dns_name: p
                        .get("DNSName")
                        .and_then(|d| d.as_str())
                        .map(|d| d.trim().trim_end_matches('.').to_ascii_lowercase())
                        .filter(|d| {
                            !d.is_empty()
                                && d.len() <= 253
                                && !d.chars().any(|c| c.is_control() || c.is_whitespace())
                        }),
                    ips: p
                        .get("TailscaleIPs")
                        .and_then(|ips| ips.as_array())
                        .into_iter()
                        .flatten()
                        .filter_map(|ip| ip.as_str()?.parse().ok())
                        .collect(),
                    online: p.get("Online").and_then(|o| o.as_bool()) == Some(true),
                    os: p
                        .get("OS")
                        .and_then(|o| o.as_str())
                        .map(|o| o.trim().to_owned())
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    TailscaleRead {
        state: if running {
            TailscaleState::Running
        } else {
            TailscaleState::Stopped
        },
        status_reason,
        self_ipv4: if running { self_ipv4 } else { None },
        magic_dns: if running { magic_dns } else { None },
        https_serve_enabled,
        user_display_name: if running { user_display_name } else { None },
        peer_host_names: if running { peer_host_names } else { Vec::new() },
        peers: if running { peers } else { Vec::new() },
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

/// This machine's observed `(self_ipv4, magic_dns)` pair.
type SelfTailscale = (Option<String>, Option<String>);

/// Process-wide non-blocking cache of this machine's last observed Tailscale IPv4 and MagicDNS name.
/// Updated whenever [read_tailscale] runs (or explicitly via [record_self_tailscale]); read by peer
/// status snapshots without ever spawning a subprocess or adding state to `host_core::Inner`.
static SELF_TAILSCALE_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<SelfTailscale>>> =
    std::sync::OnceLock::new();

/// Record this machine's observed Tailscale IPv4 and MagicDNS name in the process cache.
pub fn record_self_tailscale(ipv4: Option<String>, dns_name: Option<String>) {
    let slot = SELF_TAILSCALE_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some((ipv4, dns_name));
    }
}

/// Non-blocking read of this machine's last observed `(self_ipv4, magic_dns)`. Returns `(None, None)`
/// before any [read_tailscale] has run or when Tailscale is not running.
pub fn cached_self_tailscale() -> SelfTailscale {
    let Some(slot) = SELF_TAILSCALE_CACHE.get() else {
        return (None, None);
    };
    slot.lock()
        .ok()
        .and_then(|guard| guard.clone())
        .unwrap_or((None, None))
}

/// Runs "tailscale status --json" (under the host's spawn lock, bounded to 4 s on Windows / 3 s elsewhere). Blocking.
pub fn read_tailscale() -> TailscaleRead {
    let limit = if cfg!(windows) {
        Duration::from_secs(4)
    } else {
        Duration::from_secs(3)
    };
    let read = read_tailscale_from(&tailscale_programs(), limit);
    record_self_tailscale(read.self_ipv4.clone(), read.magic_dns.clone());
    read
}

/// [read_tailscale] over the given programs. The whole read is bounded: the child is killed at "limit", and its
/// output is awaited only a little past that, so a descendant that kept the stdout pipe open cannot hold the caller.
pub fn read_tailscale_from(programs: &[String], limit: Duration) -> TailscaleRead {
    for program in programs {
        if program.starts_with('/') && !std::path::Path::new(&program).exists() {
            continue;
        }
        let Ok(program) = goat2_engine_api::vault_fence::program::unchangeable(program) else {
            continue;
        };
        let mut cmd = Command::new(program);
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        cmd.no_console_window();
        cmd.args(["status", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let Ok(child) = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()) else {
            continue;
        };
        let Some(out) = bounded_stdout(child, limit) else {
            continue;
        };
        if out.timed_out {
            return TailscaleRead::timeout();
        }
        // A stopped tailscaled still answers with JSON (BackendState "Stopped"); no answer at all reads as stopped.
        return parse_tailscale_status(&String::from_utf8_lossy(&out.bytes));
    }
    TailscaleRead::missing()
}

struct BoundedStdout {
    bytes: Vec<u8>,
    timed_out: bool,
}

/// The stdout of a child spawned with a piped stdout, bounded: the child is killed at "limit" from now, and its
/// output is awaited only a little past that, so a descendant that kept the stdout pipe open cannot hold the caller.
/// None when the child has no stdout pipe (it is killed and reaped).
fn bounded_stdout(mut child: std::process::Child, limit: Duration) -> Option<BoundedStdout> {
    // Read stdout on its own thread so a large status cannot fill the pipe while we wait.
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let (sent, output) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        let _ = stdout.take(4 * 1024 * 1024).read_to_end(&mut buf);
        let _ = sent.send(buf);
    });
    let deadline = Instant::now() + limit;
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                timed_out = true;
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    // A descendant holding the pipe keeps the reader thread alive; it is left to end on its own.
    let wait = deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(500);
    Some(BoundedStdout {
        bytes: output.recv_timeout(wait).unwrap_or_default(),
        timed_out,
    })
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
            // EC2 hostnames (#5611): the FQDN, Pen's 32-byte cut of it, and the us-east-1 form.
            "ip-172-16-255-2.us-west-2.compute.internal",
            "ip-172-16-255-2.us-west-2.comput",
            "ip-172-16-255-2.us-west-2",
            "ip-10-0-0-5.ec2.internal",
            "localhost.localdomain",
            "3f2a9c1b7d4e.internal",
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
            "juns-macbook-pro.lan",
            "apple-virtual-machine-1",
            "ip-172-16-255.corp",
            "ip-172-16-255-999.example",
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

    /// tailnet_peers_list reads every peer's addresses and online state; a stopped Tailscale lists none.
    #[test]
    fn tailscale_status_gives_each_peers_addresses_and_online_state() {
        let raw = r#"{"BackendState":"Running","Self":{"HostName":"cursor"},
            "Peer":{"k1":{"HostName":" mac-studio ","DNSName":"Mac-Studio.Tail1234.ts.net.","TailscaleIPs":["100.64.0.20","fd7a:115c:a1e0::20"],"Online":true,"OS":"macOS"},
                    "k2":{"HostName":"phone","TailscaleIPs":["100.64.0.40","bogus"],"Online":false},
                    "k3":{"TailscaleIPs":["100.64.0.50"]}}}"#;
        let mut peers = parse_tailscale_status(raw).peers;
        peers.sort_by(|a, b| a.ips.cmp(&b.ips));
        let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();
        assert_eq!(
            peers,
            vec![
                TailnetDevice {
                    host_name: "mac-studio".into(),
                    dns_name: Some("mac-studio.tail1234.ts.net".into()),
                    ips: vec![ip("100.64.0.20"), ip("fd7a:115c:a1e0::20")],
                    online: true,
                    os: "macOS".into(),
                },
                TailnetDevice {
                    host_name: "phone".into(),
                    dns_name: None,
                    ips: vec![ip("100.64.0.40")],
                    online: false,
                    os: String::new(),
                },
                TailnetDevice {
                    host_name: String::new(),
                    dns_name: None,
                    ips: vec![ip("100.64.0.50")],
                    online: false,
                    os: String::new(),
                },
            ]
        );
        let stopped = raw.replace("\"Running\"", "\"Stopped\"");
        assert!(parse_tailscale_status(&stopped).peers.is_empty());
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

    /// Writes an executable shell script at "path". The write runs under the spawn lock so no guarded spawn on
    /// another test thread can inherit the still-open file and make the exec fail with ETXTBSY.
    #[cfg(unix)]
    fn write_script(path: &std::path::Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        goat2_engine_api::spawn_guard::create_locked(|| {
            std::fs::write(path, body).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        });
    }

    /// A tailscale that exits but leaves a child holding stdout (review P2): the read still ends near its bound.
    /// AGENTS.md "Tests with a fake child and a short deadline": the bound is armed only after the fake proved it
    /// started the holder (its pid file), so a slow shell on a loaded machine cannot be killed before that.
    #[cfg(unix)]
    #[test]
    fn a_child_that_keeps_stdout_open_cannot_hold_the_read() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("tailscale");
        let pid_file = dir.path().join("holder.pid");
        // The pid file is written through a temp name and renamed, so a read never sees a half-written pid.
        write_script(
            &fake,
            &format!(
                "#!/bin/sh\necho '{{\"BackendState\":\"Stopped\"}}'\nsleep 30 &\necho $! > '{pid}.tmp'\nmv '{pid}.tmp' '{pid}'\nexit 0\n",
                pid = pid_file.display()
            ),
        );
        // Its own process group, so the shell and its holder are stopped together by group (no stale pid signalled).
        use std::os::unix::process::CommandExt;
        let mut cmd = Command::new(&fake);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).unwrap();
        let group = child.id() as i32;
        // SAFETY: kill(2) on the process group this test created; the group outlives the shell while its holder runs.
        let stop_group = || unsafe {
            libc::kill(-group, libc::SIGKILL);
        };
        // Proof the fake started the holder: its pid file (bounded wait, no deadline armed yet).
        let wait_until = Instant::now() + Duration::from_secs(10);
        let ready = loop {
            if std::fs::read_to_string(&pid_file)
                .ok()
                .is_some_and(|s| s.trim().parse::<i32>().is_ok())
            {
                break true;
            }
            if Instant::now() > wait_until {
                break false;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        if !ready {
            stop_group();
            let _ = child.wait();
            panic!("the fake tailscale did not record its background child within 10 s");
        }
        // Only now arm the bound under test. The holder keeps stdout open for 30 s; the read must not wait for it.
        let started = Instant::now();
        let out = bounded_stdout(child, Duration::from_millis(500));
        let took = started.elapsed();
        // The shell was reaped by bounded_stdout; the holder is reparented to init, which reaps it once killed.
        stop_group();
        assert!(took < Duration::from_secs(10), "read took {took:?}");
        assert!(out.is_some(), "the fake had a stdout pipe");
    }

    /// read_tailscale_from runs the program it is given and parses its answer; a missing path reads as missing.
    #[cfg(unix)]
    #[test]
    fn read_tailscale_from_runs_the_program_and_skips_missing_paths() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("tailscale");
        write_script(
            &fake,
            "#!/bin/sh\n[ \"$1 $2\" = 'status --json' ] || exit 1\necho '{\"BackendState\":\"Running\",\"Peer\":{\"k\":{\"HostName\":\"mac-studio\"}}}'\n",
        );
        // A generous bound: the fake exits at once, so the read ends at its exit and the bound never fires.
        let read = read_tailscale_from(
            &["/nonexistent/tailscale".into(), fake.display().to_string()],
            Duration::from_secs(20),
        );
        assert_eq!(read.state, TailscaleState::Running);
        assert_eq!(read.peer_host_names, vec!["mac-studio".to_owned()]);
        let absent = read_tailscale_from(
            &["/nonexistent/tailscale".into()],
            Duration::from_millis(100),
        );
        assert_eq!(absent.state, TailscaleState::Missing);
        assert_eq!(absent.status_reason, TailscaleStatusReason::NotInstalled);
    }

    #[test]
    fn tailscale_status_extracts_cgnat_ipv4_magic_dns_https_and_reasons() {
        let running = parse_tailscale_status(
            r#"{
                "BackendState": "Running",
                "CertDomains": ["mac-studio.tail1234.ts.net"],
                "Self": {
                    "HostName": "mac-studio",
                    "DNSName": "Mac-Studio.tail1234.ts.net.",
                    "TailscaleIPs": ["192.168.1.5", "100.63.99.9", "100.128.0.1", "100.88.12.34", "fd7a:115c:a1e0::1"]
                }
            }"#,
        );
        assert_eq!(running.state, TailscaleState::Running);
        assert_eq!(running.status_reason, TailscaleStatusReason::Running);
        assert_eq!(running.self_ipv4.as_deref(), Some("100.88.12.34"));
        assert_eq!(
            running.magic_dns.as_deref(),
            Some("mac-studio.tail1234.ts.net")
        );
        assert!(running.https_serve_enabled);

        let non_cgnat = parse_tailscale_status(
            r#"{
                "BackendState": "Running",
                "Self": {
                    "DNSName": "box.tail1.ts.net.",
                    "TailscaleIPs": ["100.63.255.255", "100.128.0.0", "10.0.0.1"]
                }
            }"#,
        );
        assert_eq!(non_cgnat.self_ipv4, None);
        assert!(!non_cgnat.https_serve_enabled);

        let needs_login = parse_tailscale_status(
            r#"{"BackendState":"NeedsLogin","Self":{"TailscaleIPs":["100.64.0.1"],"DNSName":"a.ts.net."}}"#,
        );
        assert_eq!(needs_login.state, TailscaleState::Stopped);
        assert_eq!(
            needs_login.status_reason,
            TailscaleStatusReason::NotLoggedIn
        );
        assert_eq!(needs_login.self_ipv4, None);
        assert_eq!(needs_login.magic_dns, None);
        assert!(!needs_login.https_serve_enabled);

        let stopped = parse_tailscale_status(r#"{"BackendState":"Stopped"}"#);
        assert_eq!(stopped.status_reason, TailscaleStatusReason::NotRunning);

        let timed_out = TailscaleRead::timeout();
        assert_eq!(timed_out.state, TailscaleState::Stopped);
        assert_eq!(timed_out.status_reason, TailscaleStatusReason::Timeout);
        assert_eq!(timed_out.status_reason.as_str(), "timeout");
    }

    #[cfg(unix)]
    #[test]
    fn read_tailscale_from_reports_timeout_when_child_hangs() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("tailscale");
        write_script(&fake, "#!/bin/sh\nsleep 10\n");
        let read = read_tailscale_from(&[fake.display().to_string()], Duration::from_millis(120));
        assert_eq!(read.state, TailscaleState::Stopped);
        assert_eq!(read.status_reason, TailscaleStatusReason::Timeout);
    }
}
