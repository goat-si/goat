//! Opt-in Linux virtual-screen (`Xvfb`) launcher for headed Chromium sessions.
//!
//! Launches `Xvfb` with `-displayfd`, `-nolisten tcp`, `-terminate`, and a per-profile
//! `MIT-MAGIC-COOKIE-1` Xauthority file (`0600`), cleans up stale cookie files whose owning
//! process no longer matches `/proc/<pid>/stat`, and falls back cleanly to headless Chromium when
//! `Xvfb` is not installed.

use super::profile_lock::process_start_time;
use goat2_engine_api::spawn_guard::{NoConsoleWindow as _, spawn_locked};
use rand::RngCore;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

/// Xauthority address family for local Unix-domain display sockets (`FamilyLocal`).
pub(crate) const XAUTH_FAMILY_LOCAL: u16 = 256;
/// Xauthority wildcard address family (`FamilyWild`).
pub(crate) const XAUTH_FAMILY_WILD: u16 = 65535;
/// Standard X11 cookie authentication protocol name.
pub(crate) const XAUTH_PROTOCOL_NAME: &[u8] = b"MIT-MAGIC-COOKIE-1";
/// Default virtual screen geometry in physical pixels (matches 1440x900 DIP at 2x scale).
pub(crate) const VIRTUAL_SCREEN_GEOMETRY: &str = "2880x1800x24";
/// Maximum time to wait for `Xvfb -displayfd` to publish the allocated display number.
const XVFB_READY_TIMEOUT: Duration = Duration::from_secs(5);
/// Bounded wait for `Xvfb` to exit cleanly after `SIGTERM` before `SIGKILL`.
const XVFB_TERM_WAIT: Duration = Duration::from_secs(2);
/// File prefix for per-profile Xauthority cookie files managed by this module.
const XAUTH_FILE_PREFIX: &str = ".goat2-xvfb-";
/// Shell exec wrapper wiring `-displayfd 3` to the child stdout pipe without `pre_exec`.
const BECOME_XVFB: &str = r#"exec "$0" "$@" 3>&1 >/dev/null"#;

/// Outcome of attempting to start an opt-in Linux virtual screen.
#[derive(Debug)]
pub(crate) enum VirtualScreenStart {
    Started(Box<VirtualScreen>),
    FallbackHeadless { reason: &'static str },
}

/// Errors from starting `Xvfb` when the binary is present.
#[derive(Debug, thiserror::Error)]
pub(crate) enum VirtualScreenError {
    #[error("virtual screen I/O failed: {0}")]
    Io(String),
    #[error("Xvfb did not report a display number in time")]
    Timeout,
    #[error("Xvfb exited before reporting a display number")]
    Exited,
    #[error("Xvfb reported an invalid display number")]
    InvalidDisplay,
}

/// One binary record in an X11 `.Xauthority` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct XauthRecord {
    pub(crate) family: u16,
    pub(crate) address: Vec<u8>,
    pub(crate) number: Vec<u8>,
    pub(crate) name: Vec<u8>,
    pub(crate) data: Vec<u8>,
}

/// Encodes one Xauthority record using big-endian 16-bit length prefixes.
pub(crate) fn encode_xauth_record(record: &XauthRecord) -> Result<Vec<u8>, VirtualScreenError> {
    let push_field = |buf: &mut Vec<u8>, bytes: &[u8]| -> Result<(), VirtualScreenError> {
        let len = u16::try_from(bytes.len())
            .map_err(|_| VirtualScreenError::Io("xauth field exceeds u16 length".to_owned()))?;
        buf.extend_from_slice(&len.to_be_bytes());
        buf.extend_from_slice(bytes);
        Ok(())
    };
    let mut out = Vec::with_capacity(
        10 + record.address.len() + record.number.len() + record.name.len() + record.data.len(),
    );
    out.extend_from_slice(&record.family.to_be_bytes());
    push_field(&mut out, &record.address)?;
    push_field(&mut out, &record.number)?;
    push_field(&mut out, &record.name)?;
    push_field(&mut out, &record.data)?;
    Ok(out)
}

fn write_xauth_file(path: &Path, records: &[XauthRecord]) -> Result<(), VirtualScreenError> {
    let mut payload = Vec::new();
    for record in records {
        payload.extend_from_slice(&encode_xauth_record(record)?);
    }
    let tmp = path.with_extension(format!("tmp-{:016x}", rand::rng().next_u64()));
    let mut opts = OpenOptions::new();
    opts.write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW);
    let mut file = opts
        .open(&tmp)
        .map_err(|e| VirtualScreenError::Io(e.to_string()))?;
    if let Err(err) = file.write_all(&payload).and_then(|()| file.sync_all()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(VirtualScreenError::Io(err.to_string()));
    }
    drop(file);
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(VirtualScreenError::Io(err.to_string()));
    }
    Ok(())
}

fn local_hostname() -> Vec<u8> {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is valid writable storage of length `buf.len()`.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return Vec::new();
    }
    let len = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    buf[..len].to_vec()
}

/// Parses `(pid, start_time)` from a managed `.goat2-xvfb-<pid>-<start_time>-<nonce>.*.xauth` name.
pub(crate) fn parse_xauth_cookie_owner(file_name: &str) -> Option<(u32, u64)> {
    let rest = file_name.strip_prefix(XAUTH_FILE_PREFIX)?;
    if !rest.ends_with(".xauth") {
        return None;
    }
    let mut parts = rest.split('-');
    let pid = parts.next()?.parse::<u32>().ok()?;
    let start_time = parts.next()?.parse::<u64>().ok()?;
    Some((pid, start_time))
}

/// Removes stale per-profile `.Xauthority` cookie files whose recorded owner PID is no longer
/// running with the same `/proc/<pid>/stat` start time. Returns the number of removed files.
pub(crate) fn cleanup_stale_xauth_files(profile_dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(profile_dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some((pid, recorded_start)) = parse_xauth_cookie_owner(name_str) else {
            continue;
        };
        let still_same_owner =
            pid != 0 && process_start_time(pid).is_some_and(|actual| actual == recorded_start);
        if !still_same_owner && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Resolves the `Xvfb` binary path from an explicit override, `PATH`, or `/usr/bin/Xvfb`.
pub(crate) fn resolve_xvfb(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return path.is_file().then(|| path.to_path_buf());
    }
    if let Some(path_env) = std::env::var_os("PATH") {
        for dir in goat2_engine_api::path_env::split_paths(&path_env) {
            let candidate = dir.join("Xvfb");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let fallback = Path::new("/usr/bin/Xvfb");
    fallback.is_file().then(|| fallback.to_path_buf())
}

/// A running `Xvfb` display server bound to a per-profile `MIT-MAGIC-COOKIE-1` Xauthority file.
pub(crate) struct VirtualScreen {
    display: String,
    client_xauthority: PathBuf,
    server_xauthority: PathBuf,
    child: Child,
    pid: Option<u32>,
    reaped: bool,
}

impl std::fmt::Debug for VirtualScreen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VirtualScreen")
            .field("display", &self.display)
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

impl VirtualScreen {
    /// Starts an isolated `Xvfb` instance for `profile_dir`, falling back cleanly to headless
    /// mode when `Xvfb` is absent.
    pub(crate) async fn start(
        profile_dir: &Path,
        explicit_xvfb: Option<&Path>,
    ) -> Result<VirtualScreenStart, VirtualScreenError> {
        let Some(xvfb_bin) = resolve_xvfb(explicit_xvfb) else {
            return Ok(VirtualScreenStart::FallbackHeadless {
                reason: "xvfb_not_found",
            });
        };
        let _ = cleanup_stale_xauth_files(profile_dir);

        let mut cookie = [0u8; 16];
        rand::rng().fill_bytes(&mut cookie);
        let owner_pid = std::process::id();
        let owner_start = process_start_time(owner_pid).unwrap_or(0);
        let nonce = format!("{:016x}", rand::rng().next_u64());
        let stem = format!("{XAUTH_FILE_PREFIX}{owner_pid}-{owner_start}-{nonce}");
        let server_xauthority = profile_dir.join(format!("{stem}.srv.xauth"));
        let client_xauthority = profile_dir.join(format!("{stem}.cli.xauth"));

        let server_record = XauthRecord {
            family: XAUTH_FAMILY_WILD,
            address: Vec::new(),
            number: Vec::new(),
            name: XAUTH_PROTOCOL_NAME.to_vec(),
            data: cookie.to_vec(),
        };
        write_xauth_file(&server_xauthority, &[server_record])?;

        let mut command = Command::new("/bin/sh");
        command.no_console_window();
        command
            .args(["-c", BECOME_XVFB])
            .arg(&xvfb_bin)
            .args(["-displayfd", "3", "-nolisten", "tcp", "-terminate", "-auth"])
            .arg(&server_xauthority)
            .args(["-screen", "0", VIRTUAL_SCREEN_GEOMETRY])
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        for key in ["PATH", "TMPDIR", "HOME"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }

        let mut child = match spawn_locked(|| command.spawn()) {
            Ok(child) => child,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let _ = std::fs::remove_file(&server_xauthority);
                return Ok(VirtualScreenStart::FallbackHeadless {
                    reason: "xvfb_not_found",
                });
            }
            Err(err) => {
                let _ = std::fs::remove_file(&server_xauthority);
                return Err(VirtualScreenError::Io(err.to_string()));
            }
        };

        let pid = child.id();
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(_)) = lines.next_line().await {}
            });
        }
        let Some(stdout) = child.stdout.take() else {
            Self::cleanup_failed_start(&mut child, pid, &server_xauthority, &client_xauthority)
                .await;
            return Err(VirtualScreenError::Io(
                "Xvfb displayfd pipe missing".to_owned(),
            ));
        };

        let mut lines = BufReader::new(stdout).lines();
        let display_line = match tokio::time::timeout(XVFB_READY_TIMEOUT, lines.next_line()).await {
            Ok(Ok(Some(line))) => line,
            Ok(Ok(None)) | Ok(Err(_)) => {
                Self::cleanup_failed_start(&mut child, pid, &server_xauthority, &client_xauthority)
                    .await;
                return Err(VirtualScreenError::Exited);
            }
            Err(_) => {
                Self::cleanup_failed_start(&mut child, pid, &server_xauthority, &client_xauthority)
                    .await;
                return Err(VirtualScreenError::Timeout);
            }
        };

        let Ok(display_num) = display_line.trim().parse::<u32>() else {
            Self::cleanup_failed_start(&mut child, pid, &server_xauthority, &client_xauthority)
                .await;
            return Err(VirtualScreenError::InvalidDisplay);
        };
        let display = format!(":{display_num}");
        let number_bytes = display_num.to_string().into_bytes();
        let host_bytes = local_hostname();
        let mut client_records = Vec::with_capacity(2);
        if !host_bytes.is_empty() {
            client_records.push(XauthRecord {
                family: XAUTH_FAMILY_LOCAL,
                address: host_bytes,
                number: number_bytes.clone(),
                name: XAUTH_PROTOCOL_NAME.to_vec(),
                data: cookie.to_vec(),
            });
        }
        client_records.push(XauthRecord {
            family: XAUTH_FAMILY_WILD,
            address: Vec::new(),
            number: number_bytes,
            name: XAUTH_PROTOCOL_NAME.to_vec(),
            data: cookie.to_vec(),
        });
        if let Err(err) = write_xauth_file(&client_xauthority, &client_records) {
            Self::cleanup_failed_start(&mut child, pid, &server_xauthority, &client_xauthority)
                .await;
            return Err(err);
        }

        Ok(VirtualScreenStart::Started(Box::new(Self {
            display,
            client_xauthority,
            server_xauthority,
            child,
            pid,
            reaped: false,
        })))
    }

    async fn cleanup_failed_start(
        child: &mut Child,
        pid: Option<u32>,
        server_xauthority: &Path,
        client_xauthority: &Path,
    ) {
        if let Some(pid) = pid
            && let Ok(pgid) = i32::try_from(pid)
        {
            // SAFETY: child is still unreaped, pinning its process group.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
        let _ = std::fs::remove_file(server_xauthority);
        let _ = std::fs::remove_file(client_xauthority);
    }

    /// `DISPLAY` string (e.g. `":99"`).
    pub(crate) fn display(&self) -> &str {
        &self.display
    }

    /// Path to the client `MIT-MAGIC-COOKIE-1` Xauthority file (`0600`).
    pub(crate) fn xauthority(&self) -> &Path {
        &self.client_xauthority
    }

    /// Gracefully terminates `Xvfb` (`SIGTERM` -> `SIGKILL`) and removes its Xauthority files.
    pub(crate) async fn shutdown(mut self) {
        if !self.reaped
            && let Some(pid) = self.pid
            && let Ok(pgid) = i32::try_from(pid)
        {
            // SAFETY: child is unreaped, pinning its process group.
            unsafe {
                libc::kill(-pgid, libc::SIGTERM);
            }
            if matches!(
                tokio::time::timeout(XVFB_TERM_WAIT, self.child.wait()).await,
                Ok(Ok(_))
            ) {
                self.reaped = true;
            }
        }
        self.kill_now();
        if !self.reaped
            && matches!(
                tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await,
                Ok(Ok(_))
            )
        {
            self.reaped = true;
        }
        self.remove_xauth_files();
    }

    fn kill_now(&mut self) {
        if !self.reaped
            && let Some(pid) = self.pid
            && let Ok(pgid) = i32::try_from(pid)
        {
            // SAFETY: child is unreaped, pinning its process group.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        let _ = self.child.start_kill();
        if let Ok(Some(_)) = self.child.try_wait() {
            self.reaped = true;
        }
    }

    fn remove_xauth_files(&self) {
        let _ = std::fs::remove_file(&self.server_xauthority);
        let _ = std::fs::remove_file(&self.client_xauthority);
    }
}

impl Drop for VirtualScreen {
    fn drop(&mut self) {
        self.kill_now();
        self.remove_xauth_files();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn xvfb_falls_back_cleanly_when_binary_absent() {
        let dir = tempfile::tempdir().unwrap();
        let outcome = VirtualScreen::start(
            dir.path(),
            Some(Path::new("/nonexistent/goat2-xvfb-missing")),
        )
        .await
        .unwrap();
        assert!(matches!(
            outcome,
            VirtualScreenStart::FallbackHeadless {
                reason: "xvfb_not_found"
            }
        ));
    }

    #[test]
    fn xauth_binary_encoding_and_stale_cookie_proc_cleanup() {
        let record = XauthRecord {
            family: XAUTH_FAMILY_LOCAL,
            address: b"host".to_vec(),
            number: b"99".to_vec(),
            name: XAUTH_PROTOCOL_NAME.to_vec(),
            data: vec![0xAB; 16],
        };
        let encoded = encode_xauth_record(&record).unwrap();
        assert_eq!(&encoded[0..2], &XAUTH_FAMILY_LOCAL.to_be_bytes());
        assert_eq!(&encoded[2..4], &4u16.to_be_bytes());
        assert_eq!(&encoded[4..8], b"host");
        assert_eq!(&encoded[8..10], &2u16.to_be_bytes());
        assert_eq!(&encoded[10..12], b"99");
        assert_eq!(&encoded[12..14], &18u16.to_be_bytes());
        assert_eq!(&encoded[14..32], XAUTH_PROTOCOL_NAME);
        assert_eq!(&encoded[32..34], &16u16.to_be_bytes());
        assert_eq!(&encoded[34..50], &[0xAB; 16]);

        let dir = tempfile::tempdir().unwrap();
        let own_pid = std::process::id();
        let own_start = process_start_time(own_pid).unwrap();
        let live_cookie = dir.path().join(format!(
            "{XAUTH_FILE_PREFIX}{own_pid}-{own_start}-live.cli.xauth"
        ));
        let stale_pid_cookie = dir
            .path()
            .join(format!("{XAUTH_FILE_PREFIX}99999999-1-dead.cli.xauth"));
        let mismatched_start_cookie = dir.path().join(format!(
            "{XAUTH_FILE_PREFIX}{own_pid}-{}-recycled.cli.xauth",
            own_start.wrapping_add(1)
        ));
        std::fs::write(&live_cookie, b"live").unwrap();
        std::fs::write(&stale_pid_cookie, b"dead").unwrap();
        std::fs::write(&mismatched_start_cookie, b"recycled").unwrap();

        assert_eq!(cleanup_stale_xauth_files(dir.path()), 2);
        assert!(live_cookie.exists());
        assert!(!stale_pid_cookie.exists());
        assert!(!mismatched_start_cookie.exists());
    }

    #[tokio::test]
    async fn xvfb_headed_browser_preserves_native_dpr_2_and_disables_printing() {
        use crate::direct_cdp::{DirectCdpConfig, DirectCdpTabPort, process, test_support};
        if resolve_xvfb(None).is_none() || process::resolve_browser(None, None).is_none() {
            eprintln!("NOT RUN: Xvfb or Chromium missing on this machine");
            return;
        }
        let data_dir = tempfile::tempdir().unwrap();
        let server = test_support::Server::start(test_support::html(
            "<html><body><p id=dpr>-</p><script>document.getElementById('dpr').textContent='dpr:'+window.devicePixelRatio;</script></body></html>",
        ))
        .await;
        let port = DirectCdpTabPort::new(
            DirectCdpConfig::for_host(None, None)
                .with_persistent_profile(data_dir.path().to_path_buf(), "xvfb-e2e")
                .with_virtual_screen(true),
        );
        let tab = test_support::open(&port, &server.url("/")).await;
        assert!(test_support::read_until(&port, &tab, "dpr:2").await);
        let prefs: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(
                data_dir
                    .path()
                    .join("browser-profiles")
                    .join("xvfb-e2e")
                    .join("Default")
                    .join("Preferences"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(prefs["printing"]["enabled"], false);
        port.shutdown().await;
    }
}
