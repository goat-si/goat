//! The macOS computer use helper lifecycle:
//! 1. Service mode protocol 1: hello handshake (`protocol == 1`, `bundleId`, `pid`) and
//!    `permissions` grant probes. Every helper GOAT 2 runs advertises GOAT 2's hello features
//!    ([GOAT2_HELPER_FEATURES]); an older generation is refused (owner 2026-12-05).
//! 2. Atomic update-and-rollback installer for GOAT 2's managed copy at
//!    `<dataDir>/computer-use-helper/GOAT Computer Use.app`, with active-restore on swap error
//!    and private-dir ownership checks, or the bundled helper in `Contents/Helpers/` in place.
//! 3. Only when GOAT 2 has no usable helper of its own: read-only adoption of an installed signed
//!    GOAT 1 helper at `~/.goat/desktop-nightly/userdata/computer-use-helper/GOAT Computer Use.app`
//!    (then stable `~/.goat/desktop/userdata/...`), verified strictly BEFORE executing any binary:
//!    Developer ID team `U9ATA49N28` + `--verify --strict --deep`, pinned `cua-driver` version
//!    (`cua/pin.rs`), then a protocol 1 greeting with GOAT 2's hello features. Never mutates the
//!    existing shared helper folders.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{ComputerUseHelperSource, ComputerUseHelperSourceKnown};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::driver::{HelperApp, HelperHello};
use super::permissions::{
    BundleTrustMode, CodeSignatureInfo, GOAT_DEVELOPER_ID_TEAM, GatekeeperAssessment,
    GatekeeperPolicy, evaluate_goat_signature, is_valid_cdhash, mode_for_enclosing_app,
    required_goat_requirement,
};
#[cfg(any(target_os = "macos", test))]
use super::pin;

/// Protocol version spoken with `GOAT Computer Use.app` over stdio.
pub const HELPER_PROTOCOL_VERSION: u64 = 1;

/// Hello features every helper GOAT 2 runs must advertise (owner 2026-12-05: GOAT 2's own helper
/// first, an older helper generation is refused, never used as a fallback):
/// - `sessions`: agent sessions (GOAT 1's helper advertises it too: v1
///   `computer-use-helper/main.swift:888-889` @ `916b5ccc1b2`).
/// - `overlayAck`: fd-3 overlay acks carry `ok` (`OverlayHideSync.ackLine`); this is what tells
///   GOAT 2's helper from GOAT 1's, which acks with a bare `{"ack":n}` (v1 `Overlay.swift:401`).
///   That reads as an unconfirmed hide, so every screenshot failed with `cursor_hide_unconfirmed`.
///
/// A helper that advertises `frames` must also advertise `framesPrivacy`
/// ([missing_goat2_helper_features]).
pub const GOAT2_HELPER_FEATURES: &[&str] = &["sessions", "overlayAck"];

/// The string entries of a hello's `features` array (absent or malformed: none).
pub fn hello_features(hello: &Value) -> Vec<String> {
    hello
        .get("features")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The GOAT 2 helper features a hello lacks: [GOAT2_HELPER_FEATURES], plus `framesPrivacy` when it
/// advertises `frames` (frames without live title privacy came from an older generation).
pub fn missing_goat2_helper_features(features: &[String]) -> Vec<&'static str> {
    let has = |name: &str| features.iter().any(|f| f == name);
    let mut missing: Vec<&'static str> = GOAT2_HELPER_FEATURES
        .iter()
        .copied()
        .filter(|name| !has(name))
        .collect();
    if has("frames") && !has("framesPrivacy") {
        missing.push("framesPrivacy");
    }
    missing
}

/// Refuses a helper whose hello lacks GOAT 2's features, naming what is missing.
pub fn require_goat2_helper_features(hello: &HelperHello) -> Result<(), String> {
    let missing = missing_goat2_helper_features(&hello.features);
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the computer use helper {} is older than GOAT 2 needs (missing: {}); GOAT 2 uses its own GOAT Computer Use",
        hello.bundle_id,
        missing.join(", ")
    ))
}

/// Fixed bundle directory name for managed helper installs.
pub const MANAGED_HELPER_APP_NAME: &str = "GOAT Computer Use.app";

/// Subdirectory under the host's data dir holding GOAT 2's managed helper and rollback generations.
pub const MANAGED_HELPER_DIR: &str = "computer-use-helper";

pub const HELPER_VERSION_FLOOR_FILE: &str = "version-floor.json";
pub const ALLOW_HELPER_DOWNGRADE_ENV: &str = "GOAT2_CUA_ALLOW_HELPER_DOWNGRADE";

fn version_parts(v: &str) -> Option<([u64; 3], Vec<&str>)> {
    let (core, pre) = v.split_once('-').map_or((v, None), |(a, b)| (a, Some(b)));
    let mut nums = core.split('.');
    let parse = |n: &str| -> Option<u64> {
        if n.is_empty()
            || !n.bytes().all(|b| b.is_ascii_digit())
            || (n.len() > 1 && n.starts_with('0'))
        {
            None
        } else {
            n.parse().ok()
        }
    };
    let core = [
        parse(nums.next()?)?,
        parse(nums.next()?)?,
        parse(nums.next()?)?,
    ];
    if nums.next().is_some() {
        return None;
    }
    let pre = match pre {
        None => Vec::new(),
        Some(p) => {
            let ids: Vec<_> = p.split('.').collect();
            if ids.iter().any(|id| {
                id.is_empty()
                    || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    || (id.bytes().all(|b| b.is_ascii_digit())
                        && id.len() > 1
                        && id.starts_with('0'))
            }) {
                return None;
            }
            ids
        }
    };
    Some((core, pre))
}
pub fn compare_helper_versions(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    let (ac, ap) = version_parts(a)?;
    let (bc, bp) = version_parts(b)?;
    let core = ac.cmp(&bc);
    if core != Ordering::Equal {
        return Some(core);
    }
    if ap.is_empty() || bp.is_empty() {
        return Some(ap.is_empty().cmp(&bp.is_empty()));
    }
    for (x, y) in ap.iter().zip(&bp) {
        let xn = x.bytes().all(|b| b.is_ascii_digit());
        let yn = y.bytes().all(|b| b.is_ascii_digit());
        let order = match (xn, yn) {
            (true, true) => x.len().cmp(&y.len()).then_with(|| x.cmp(y)),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            _ => x.cmp(y),
        };
        if order != Ordering::Equal {
            return Some(order);
        }
    }
    Some(ap.len().cmp(&bp.len()))
}
pub fn read_version_floor(root: &Path) -> Option<String> {
    use std::io::Read;
    let path = root.join(HELPER_VERSION_FLOOR_FILE);
    if !std::fs::symlink_metadata(&path).ok()?.file_type().is_file() {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path).ok()?;
    let mut data = String::new();
    file.by_ref().take(4096).read_to_string(&mut data).ok()?;
    let value: serde_json::Value = serde_json::from_str(&data).ok()?;
    let version = value.get("minVersion")?.as_str()?;
    version_parts(version)?;
    Some(version.to_owned())
}
pub fn write_version_floor(root: &Path, version: &str) -> Result<(), String> {
    use std::io::Write;
    if version_parts(version).is_none() {
        return Err("invalid helper version".into());
    }
    if !is_real_directory(root) {
        return Err("helper root is not a real directory".into());
    }
    // Serialize readers/writers that advance the floor, so concurrent installers cannot lower it.
    let mut lock_options = std::fs::OpenOptions::new();
    lock_options.write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        lock_options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = lock_options
        .open(root.join(".version-floor.lock"))
        .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    let destination = root.join(HELPER_VERSION_FLOOR_FILE);
    if let Ok(meta) = std::fs::symlink_metadata(&destination) {
        if !meta.file_type().is_file() {
            return Err("version floor is not a regular file".into());
        }
        let existing = read_version_floor(root).ok_or("invalid existing version floor")?;
        if compare_helper_versions(version, &existing) != Some(std::cmp::Ordering::Greater) {
            return Ok(());
        }
    }
    let temp = root.join(format!(
        ".version-floor-{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let result = (|| -> Result<(), String> {
        let mut f = options.open(&temp).map_err(|e| e.to_string())?;
        write!(f, "{}", json!({"minVersion": version})).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        std::fs::rename(&temp, &destination).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    drop(lock);
    result
}

/// Read-only shared signed helper candidates checked first for zero-regrant sharing (nightly before stable).
pub const SHARED_HELPER_CANDIDATES: &[(&str, &str, HelperSource)] = &[
    (
        ".goat/desktop-nightly/userdata/computer-use-helper/GOAT Computer Use.app",
        "si.goat.desktop.nightly.computer-use",
        HelperSource::SharedNightly,
    ),
    (
        ".goat/desktop/userdata/computer-use-helper/GOAT Computer Use.app",
        "si.goat.desktop.computer-use",
        HelperSource::SharedStable,
    ),
];

/// Where the active macOS computer use helper `.app` came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperSource {
    /// Read-only adoption of the existing installed nightly signed helper.
    SharedNightly,
    /// Read-only adoption of the existing installed stable signed helper.
    SharedStable,
    /// GOAT 2's managed copy installed at `<dataDir>/computer-use-helper/GOAT Computer Use.app`.
    Installed,
    /// Bundled helper inside GOAT 2's app bundle (`Contents/Helpers/`), or `GOAT2_CUA_HELPER`.
    Bundled,
}

impl HelperSource {
    pub fn to_contract(self) -> ComputerUseHelperSource {
        match self {
            Self::SharedNightly => {
                ComputerUseHelperSource::from(ComputerUseHelperSourceKnown::SharedGoat1Nightly)
            }
            Self::SharedStable => {
                ComputerUseHelperSource::from(ComputerUseHelperSourceKnown::SharedGoat1)
            }
            Self::Installed => {
                ComputerUseHelperSource::from(ComputerUseHelperSourceKnown::Installed)
            }
            Self::Bundled => ComputerUseHelperSource::from(ComputerUseHelperSourceKnown::Bundled),
        }
    }
}

/// The helper's own macOS privacy grants and grant-read diagnostics.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HelperGrants {
    pub accessibility: bool,
    pub screen_recording: bool,
    pub input_monitoring: Option<bool>,
    pub settled: Option<bool>,
    pub waited_ms: Option<u64>,
    pub accessibility_reads: Option<u32>,
    pub screen_recording_reads: Option<u32>,
    pub stderr_diagnostics: Option<String>,
}

impl HelperGrants {
    pub fn complete(&self) -> bool {
        self.accessibility && self.screen_recording
    }
}

/// Outcome of probing a helper's protocol 1 greeting or permissions query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperProbeError {
    Spawn(String),
    Timeout { stderr: Option<String> },
    Closed { stderr: Option<String> },
    Refused { reason: String, message: String },
    InvalidHello(String),
    InvalidReply(String),
}

impl HelperProbeError {
    fn with_stderr(self, stderr: Option<String>) -> Self {
        let Some(diag) = stderr.filter(|s| !s.is_empty()) else {
            return self;
        };
        match self {
            Self::Timeout { .. } => Self::Timeout { stderr: Some(diag) },
            Self::Closed { .. } => Self::Closed { stderr: Some(diag) },
            Self::InvalidHello(why) => Self::InvalidHello(format!("{why} (stderr: {diag})")),
            Self::InvalidReply(why) => Self::InvalidReply(format!("{why} (stderr: {diag})")),
            other => other,
        }
    }
}

impl std::fmt::Display for HelperProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(e) => write!(f, "helper failed to start: {e}"),
            Self::Timeout { stderr: Some(s) } => {
                write!(f, "helper did not answer in time (stderr: {s})")
            }
            Self::Timeout { stderr: None } => write!(f, "helper did not answer in time"),
            Self::Closed { stderr: Some(s) } => {
                write!(f, "helper exited before answering (stderr: {s})")
            }
            Self::Closed { stderr: None } => write!(f, "helper exited before answering"),
            Self::Refused { reason, message } => {
                write!(f, "helper refused parent ({reason}): {message}")
            }
            Self::InvalidHello(why) => write!(f, "invalid helper greeting: {why}"),
            Self::InvalidReply(why) => write!(f, "invalid helper permissions reply: {why}"),
        }
    }
}

/// Maximum bounded helper stderr diagnostics captured per probe.
const MAX_STDERR_BYTES: usize = 4096;
const MAX_STDERR_LINES: usize = 32;

/// Drains a helper child's stderr into a bounded single-line sanitized diagnostic string so the
/// pipe never fills and stderr grant-read diagnostics are never silently discarded.
pub fn spawn_stderr_drain(
    stderr: Option<tokio::process::ChildStderr>,
) -> tokio::task::JoinHandle<Option<String>> {
    tokio::spawn(async move {
        let stderr = stderr?;
        let mut reader = BufReader::new(stderr);
        let mut out = String::new();
        let mut lines = 0usize;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    lines += 1;
                    if lines > MAX_STDERR_LINES || out.len() >= MAX_STDERR_BYTES {
                        continue;
                    }
                    let line = String::from_utf8_lossy(&buf);
                    let cleaned: String = line
                        .chars()
                        .map(|c| {
                            if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
                                ' '
                            } else {
                                c
                            }
                        })
                        .collect();
                    let trimmed = cleaned.trim();
                    if !trimmed.is_empty() {
                        tracing::debug!(
                            target: "goat2_host::cua::helper",
                            "helper stderr: {trimmed}"
                        );
                        if !out.is_empty() {
                            out.push_str(" | ");
                        }
                        let remaining = MAX_STDERR_BYTES.saturating_sub(out.len());
                        out.extend(trimmed.chars().take(remaining));
                    }
                }
            }
        }
        (!out.is_empty()).then_some(out)
    })
}

pub async fn finish_stderr_drain(task: tokio::task::JoinHandle<Option<String>>) -> Option<String> {
    match tokio::time::timeout(Duration::from_millis(200), task).await {
        Ok(Ok(diag)) => diag,
        _ => None,
    }
}

/// One answer line is at most this long.
const MAX_LINE: usize = 1 << 20;

/// Timeout for helper greeting / grant probes during discovery and installation.
const PROBE_DEADLINE: Duration = Duration::from_secs(10);

/// Timeout for copying a helper bundle with `ditto`.
#[cfg(target_os = "macos")]
const COPY_TIMEOUT: Duration = Duration::from_secs(60);

/// Timeout for reading `cua-driver --version`.
#[cfg(target_os = "macos")]
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

pub fn helper_command(executable: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(executable);
    command
        .env_clear()
        .envs(std::env::vars().filter(|(k, _)| {
            [
                "PATH",
                "HOME",
                "USER",
                "LOGNAME",
                "SHELL",
                "TMPDIR",
                "LANG",
                "GOAT2_CUA_PRIVATE_MODE",
            ]
            .contains(&k.as_str())
        }))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Its own process group, terminated with this read. Unix only.
    #[cfg(unix)]
    command.process_group(0);
    command
}

/// Parses a protocol 1 greeting line or a helper refusal line.
fn parse_greeting_line(
    line: &str,
    expected_bundle_id: &str,
) -> Result<HelperHello, HelperProbeError> {
    if line.len() > MAX_LINE {
        return Err(HelperProbeError::InvalidHello(
            "hello line exceeds limit".into(),
        ));
    }
    let value: Value = serde_json::from_str(line)
        .map_err(|_| HelperProbeError::InvalidHello("non-JSON greeting".into()))?;
    match value.get("type").and_then(Value::as_str) {
        Some("refused") => {
            let reason = value
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("refused")
                .to_owned();
            let message = value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the helper refused this host")
                .to_owned();
            Err(HelperProbeError::Refused { reason, message })
        }
        Some("hello") => {
            let protocol = value.get("protocol").and_then(Value::as_u64);
            if protocol != Some(HELPER_PROTOCOL_VERSION) {
                return Err(HelperProbeError::InvalidHello(format!(
                    "expected protocol {HELPER_PROTOCOL_VERSION}, got {protocol:?}"
                )));
            }
            let pid = value
                .get("pid")
                .and_then(Value::as_u64)
                .and_then(|p| u32::try_from(p).ok())
                .ok_or_else(|| HelperProbeError::InvalidHello("missing or invalid pid".into()))?;
            let bundle_id = value
                .get("bundleId")
                .and_then(Value::as_str)
                .ok_or_else(|| HelperProbeError::InvalidHello("missing bundleId".into()))?;
            if bundle_id != expected_bundle_id {
                return Err(HelperProbeError::InvalidHello(format!(
                    "expected bundleId {expected_bundle_id}, got {bundle_id}"
                )));
            }
            Ok(HelperHello {
                pid,
                bundle_id: bundle_id.to_owned(),
                features: hello_features(&value),
            })
        }
        other => Err(HelperProbeError::InvalidHello(format!(
            "unexpected greeting type {other:?}"
        ))),
    }
}

/// Start a helper executable in service mode (no `--mcp`), verify its protocol 1 greeting
/// (`type == "hello"`, `protocol == 1`, `bundleId == expected_bundle_id`), and close it cleanly.
pub async fn probe_hello(
    executable: &Path,
    expected_bundle_id: &str,
    deadline: tokio::time::Instant,
) -> Result<HelperHello, HelperProbeError> {
    let mut command = helper_command(executable);
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
        .map_err(|e| HelperProbeError::Spawn(e.to_string()))?;
    let _group = child.id().map(super::driver::ProcessGroup);
    let stdin = child.stdin.take();
    let stderr_task = spawn_stderr_drain(child.stderr.take());
    let Some(stdout) = child.stdout.take() else {
        drop(stdin);
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        let stderr = finish_stderr_drain(stderr_task).await;
        return Err(HelperProbeError::Closed { stderr });
    };
    let mut lines = BufReader::new(stdout).lines();
    let result = match tokio::time::timeout_at(deadline, lines.next_line()).await {
        Err(_) => Err(HelperProbeError::Timeout { stderr: None }),
        Ok(Err(_)) | Ok(Ok(None)) => Err(HelperProbeError::Closed { stderr: None }),
        Ok(Ok(Some(line))) => parse_greeting_line(&line, expected_bundle_id),
    };
    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    let stderr = finish_stderr_drain(stderr_task).await;
    match result {
        Ok(hello) => Ok(hello),
        Err(err) => {
            let enriched = err.with_stderr(stderr);
            tracing::warn!(
                target: "goat2_host::cua::helper",
                "helper hello probe failed for {expected_bundle_id}: {enriched}"
            );
            Err(enriched)
        }
    }
}

/// Ask a fresh helper for its grants; with `prompt`, macOS shows its prompts for the missing
/// ones first. Returns a typed [HelperProbeError] when the helper does not start, times out,
/// closes early, refuses the host, or answers an unreadable payload, keeping helper failures
/// strictly distinct from missing grants.
pub async fn probe_grants(
    app: &HelperApp,
    prompt: bool,
    deadline: tokio::time::Instant,
) -> Result<HelperGrants, HelperProbeError> {
    let mut command = helper_command(&app.executable);
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
    let mut child =
        goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()).map_err(|e| {
            tracing::warn!(target: "goat2_host::cua::helper", "helper start: {e}");
            HelperProbeError::Spawn(e.to_string())
        })?;
    let _group = child.id().map(super::driver::ProcessGroup);
    let stderr_task = spawn_stderr_drain(child.stderr.take());
    let Some(mut stdin) = child.stdin.take() else {
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        let stderr = finish_stderr_drain(stderr_task).await;
        return Err(HelperProbeError::Closed { stderr });
    };
    let Some(stdout) = child.stdout.take() else {
        drop(stdin);
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        let stderr = finish_stderr_drain(stderr_task).await;
        return Err(HelperProbeError::Closed { stderr });
    };
    let mut lines = BufReader::new(stdout).lines();
    let answer = match tokio::time::timeout_at(deadline, async {
        let first = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) | Err(_) => return Err(HelperProbeError::Closed { stderr: None }),
        };
        // An older helper generation never gets the permissions request (with `prompt` it would
        // put up macOS prompts for a helper GOAT 2 refuses to run).
        parse_greeting_line(&first, &app.bundle_id)
            .and_then(|hello| {
                require_goat2_helper_features(&hello).map_err(HelperProbeError::InvalidHello)
            })
            .inspect_err(|err| {
                tracing::warn!(
                    target: "goat2_host::cua::helper",
                    "helper greeting failed for {}: {err}",
                    app.bundle_id
                );
            })?;
        let request =
            json!({"id": "grants", "method": "permissions", "params": {"prompt": prompt}});
        stdin
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(|_| HelperProbeError::Closed { stderr: None })?;
        stdin
            .flush()
            .await
            .map_err(|_| HelperProbeError::Closed { stderr: None })?;
        loop {
            let line = match lines.next_line().await {
                Ok(Some(line)) => line,
                Ok(None) | Err(_) => return Err(HelperProbeError::Closed { stderr: None }),
            };
            if line.len() > MAX_LINE {
                return Err(HelperProbeError::InvalidReply(
                    "reply line exceeds limit".into(),
                ));
            }
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value.get("id").and_then(Value::as_str) != Some("grants") {
                continue;
            }
            let Some(result) = value.get("result") else {
                return Err(HelperProbeError::InvalidReply(
                    "missing result object".into(),
                ));
            };
            let Some(accessibility) = result.get("accessibility").and_then(Value::as_bool) else {
                return Err(HelperProbeError::InvalidReply(
                    "missing accessibility flag".into(),
                ));
            };
            let Some(screen_recording) = result.get("screenRecording").and_then(Value::as_bool)
            else {
                return Err(HelperProbeError::InvalidReply(
                    "missing screenRecording flag".into(),
                ));
            };
            let input_monitoring = result
                .get("inputMonitoring")
                .or_else(|| result.get("input_monitoring"))
                .and_then(Value::as_bool);
            let settled = result.get("settled").and_then(Value::as_bool);
            let waited_ms = result
                .get("waitedMs")
                .or_else(|| result.get("waited_ms"))
                .and_then(Value::as_u64);
            let accessibility_reads = result
                .get("accessibilityReads")
                .or_else(|| result.get("accessibility_reads"))
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok());
            let screen_recording_reads = result
                .get("screenRecordingReads")
                .or_else(|| result.get("screen_recording_reads"))
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok());
            return Ok(HelperGrants {
                accessibility,
                screen_recording,
                input_monitoring,
                settled,
                waited_ms,
                accessibility_reads,
                screen_recording_reads,
                stderr_diagnostics: None,
            });
        }
    })
    .await
    {
        Ok(res) => res,
        Err(_) => Err(HelperProbeError::Timeout { stderr: None }),
    };
    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    let stderr = finish_stderr_drain(stderr_task).await;
    match answer {
        Ok(mut grants) => {
            grants.stderr_diagnostics = stderr;
            Ok(grants)
        }
        Err(err) => {
            let enriched = err.with_stderr(stderr);
            tracing::warn!(
                target: "goat2_host::cua::helper",
                "helper grants probe failed for {}: {enriched}",
                app.bundle_id
            );
            Err(enriched)
        }
    }
}

/// Ask a fresh helper for its grants; with `prompt`, macOS shows its prompts for the missing
/// ones first. None when the helper does not start, refuses, or answers nothing usable by
/// `deadline`.
pub async fn grants(
    app: &HelperApp,
    prompt: bool,
    deadline: tokio::time::Instant,
) -> Option<HelperGrants> {
    probe_grants(app, prompt, deadline).await.ok()
}

/// Path to the bundled `cua-driver` binary inside a macOS helper `.app`.
pub fn helper_driver_path(bundle: &Path) -> PathBuf {
    bundle
        .join("Contents")
        .join("Resources")
        .join("cua-driver")
        .join("cua-driver")
}

/// Checks that `path` is a regular file (not a symlink) inside a bundle.
fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

/// Checks that `path` is a real directory (not a symlink).
fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

/// Verifies the `cua-driver` binary inside a ALREADY SIGNATURE-VERIFIED helper bundle reports
/// the exact version pinned in `cua/pin.rs`. Never call before code signature verification!
#[cfg(target_os = "macos")]
fn verify_bundled_driver_version_sync(bundle: &Path) -> Result<(), String> {
    let driver = helper_driver_path(bundle);
    if !is_regular_non_symlink_file(&driver) {
        return Err("helper bundle lacks a regular cua-driver executable".into());
    }
    let out = super::permissions::run_bounded(
        std::process::Command::new(&driver)
            .env_clear()
            .arg("--version"),
        VERSION_TIMEOUT,
    )
    .ok_or_else(|| "cua-driver --version timed out or could not start".to_owned())?;
    if !out.status.success() {
        return Err("cua-driver --version exited non-zero".into());
    }
    let got = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let want = format!("cua-driver {}", pin::DRIVER_VERSION);
    if got != want {
        return Err(format!(
            "cua-driver version mismatch (found '{got}', expected '{want}')"
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn verify_bundled_driver_version_sync(_bundle: &Path) -> Result<(), String> {
    Err("helper verification is macOS only".into())
}

/// Operations used to verify and adopt an existing installed signed helper (read-only). Abstracted
/// so unit tests can verify strict ordering (never executing an unverified binary) without macOS certs.
#[async_trait]
pub trait SharedHelperOps: Send + Sync {
    async fn assess_gatekeeper(
        &self,
        _bundle: &Path,
        _info: &CodeSignatureInfo,
        _mode: BundleTrustMode,
    ) -> GatekeeperAssessment {
        GatekeeperAssessment::Unavailable {
            reason: "not checked".into(),
        }
    }
    fn gatekeeper_policy(&self) -> GatekeeperPolicy {
        GatekeeperPolicy::from_env()
    }

    /// Must verify strict deep code signature + Developer ID team `U9ATA49N28` + bundle id BEFORE
    /// any binary inside the bundle is executed.
    async fn verify_signed(
        &self,
        bundle: &Path,
        required_team: &str,
        expected_bundle_id: &str,
    ) -> Option<CodeSignatureInfo>;

    /// Resolves `Contents/MacOS/<CFBundleExecutable>` inside `bundle`, refusing symlinks or traversal.
    async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf>;

    /// Checks bundled `cua-driver --version` against `pin::DRIVER_VERSION`.
    async fn verify_driver_version(&self, bundle: &Path) -> Result<(), String>;

    /// Starts the helper and verifies protocol 1 greeting for `expected_bundle_id`.
    async fn probe_protocol1(
        &self,
        executable: &Path,
        expected_bundle_id: &str,
    ) -> Result<HelperHello, HelperProbeError>;
}

/// Real macOS read-only adoption checks. Never writes to or mutates shared helper folders.
pub struct MacSharedHelperOps;

#[async_trait]
impl SharedHelperOps for MacSharedHelperOps {
    async fn assess_gatekeeper(
        &self,
        bundle: &Path,
        info: &CodeSignatureInfo,
        mode: BundleTrustMode,
    ) -> GatekeeperAssessment {
        let bundle = bundle.to_path_buf();
        let info = info.clone();
        tokio::task::spawn_blocking(move || {
            super::permissions::assess_gatekeeper(&bundle, &info, mode)
        })
        .await
        .unwrap_or_else(|e| GatekeeperAssessment::Unavailable {
            reason: format!("assessment failed: {e}"),
        })
    }

    async fn verify_signed(
        &self,
        bundle: &Path,
        required_team: &str,
        expected_bundle_id: &str,
    ) -> Option<CodeSignatureInfo> {
        #[cfg(target_os = "macos")]
        {
            let bundle = bundle.to_path_buf();
            let team = required_team.to_owned();
            let id = expected_bundle_id.to_owned();
            tokio::task::spawn_blocking(move || {
                super::permissions::verify_signed_bundle(&bundle, Some(&team), Some(&id))
            })
            .await
            .ok()
            .flatten()
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (bundle, required_team, expected_bundle_id);
            None
        }
    }

    async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        {
            let bundle = bundle.to_path_buf();
            tokio::task::spawn_blocking(move || {
                let name = super::permissions::bundle_executable(&bundle)?;
                if name.is_empty() || name.contains('/') || name == "." || name == ".." {
                    return None;
                }
                let exe = bundle.join("Contents").join("MacOS").join(&name);
                is_regular_non_symlink_file(&exe).then_some(exe)
            })
            .await
            .ok()
            .flatten()
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = bundle;
            None
        }
    }

    async fn verify_driver_version(&self, bundle: &Path) -> Result<(), String> {
        let bundle = bundle.to_path_buf();
        tokio::task::spawn_blocking(move || verify_bundled_driver_version_sync(&bundle))
            .await
            .map_err(|e| format!("driver version check failed: {e}"))?
    }

    async fn probe_protocol1(
        &self,
        executable: &Path,
        expected_bundle_id: &str,
    ) -> Result<HelperHello, HelperProbeError> {
        let deadline = tokio::time::Instant::now() + PROBE_DEADLINE;
        probe_hello(executable, expected_bundle_id, deadline).await
    }
}

/// Attempts read-only adoption of an existing installed signed helper (Nightly first, then Stable).
/// Returns `(Some(HelperApp), None)` on adoption, or `(None, diagnostic_note)` if absent or
/// incompatible. Never writes to or mutates shared helper directories.
pub async fn adopt_shared_helper(
    home_dir: &Path,
    ops: &dyn SharedHelperOps,
) -> (Option<HelperApp>, Option<String>) {
    let mut diagnostics = Vec::new();
    for &(rel_path, expected_bundle_id, source) in SHARED_HELPER_CANDIDATES {
        let candidate = home_dir.join(rel_path);
        // Never follow a symlink planted at the candidate path, and never touch nonexistent paths.
        let Ok(meta) = std::fs::symlink_metadata(&candidate) else {
            continue;
        };
        if !meta.file_type().is_dir() {
            diagnostics.push(format!(
                "skipped shared signed helper at {}: not a real bundle directory",
                candidate.display()
            ));
            continue;
        }
        // Step (a): strict deep code signature + Developer ID team U9ATA49N28 BEFORE executing anything!
        let Some(sig) = ops
            .verify_signed(&candidate, GOAT_DEVELOPER_ID_TEAM, expected_bundle_id)
            .await
        else {
            diagnostics.push(format!(
                "skipped shared signed helper ({expected_bundle_id}): code signature or Developer ID team {GOAT_DEVELOPER_ID_TEAM} verification failed"
            ));
            continue;
        };
        if let Err(refusal) = evaluate_goat_signature(
            &sig,
            Some(expected_bundle_id),
            BundleTrustMode::StrictTeamPin,
        ) {
            diagnostics.push(format!(
                "skipped shared signed helper ({expected_bundle_id}): {refusal}"
            ));
            continue;
        }
        let assessment = ops
            .assess_gatekeeper(&candidate, &sig, BundleTrustMode::StrictTeamPin)
            .await;
        if assessment.is_blocking(expected_bundle_id, ops.gatekeeper_policy()) {
            diagnostics.push(
                assessment
                    .diagnostic_note(expected_bundle_id)
                    .unwrap_or_default(),
            );
            continue;
        }
        if let Some(note) = assessment.diagnostic_note(expected_bundle_id) {
            tracing::warn!("{note}");
        }
        let Some(executable) = ops.resolve_executable(&candidate).await else {
            diagnostics.push(format!(
                "skipped shared signed helper ({expected_bundle_id}): missing executable"
            ));
            continue;
        };
        // Step (c): bundled cua-driver version must match GOAT 2's pinned version (cua/pin.rs).
        if let Err(why) = ops.verify_driver_version(&candidate).await {
            diagnostics.push(format!(
                "skipped shared signed helper ({expected_bundle_id}): {why}"
            ));
            continue;
        }
        // Step (b): protocol 1 greeting must succeed and speak GOAT 2's helper features.
        match ops.probe_protocol1(&executable, expected_bundle_id).await {
            Ok(hello) => {
                if let Err(why) = require_goat2_helper_features(&hello) {
                    diagnostics.push(format!("skipped shared signed helper: {why}"));
                    continue;
                }
                return (
                    Some(HelperApp {
                        app: candidate,
                        executable,
                        bundle_id: expected_bundle_id.to_owned(),
                        source,
                    }),
                    None,
                );
            }
            Err(err) => {
                diagnostics.push(format!(
                    "skipped shared signed helper ({expected_bundle_id}): {err}"
                ));
            }
        }
    }
    let note = (!diagnostics.is_empty()).then(|| diagnostics.join("; "));
    (None, note)
}

/// Operations for GOAT 2's atomic update-and-rollback helper installer. Abstracted for full
/// deterministic unit testing.
#[async_trait]
pub trait InstallerOps: Send + Sync {
    async fn assess_gatekeeper(
        &self,
        _bundle: &Path,
        _info: &CodeSignatureInfo,
        _mode: BundleTrustMode,
    ) -> GatekeeperAssessment {
        GatekeeperAssessment::Unavailable {
            reason: "not checked".into(),
        }
    }
    fn gatekeeper_policy(&self) -> GatekeeperPolicy {
        GatekeeperPolicy::from_env()
    }
    async fn bundle_version(&self, _bundle: &Path) -> Option<String> {
        None
    }
    fn allow_downgrade(&self) -> bool {
        std::env::var(ALLOW_HELPER_DOWNGRADE_ENV)
            .ok()
            .is_some_and(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
    }

    async fn signature(&self, bundle: &Path) -> Option<CodeSignatureInfo>;
    async fn satisfies(&self, bundle: &Path, requirement: &str) -> bool;
    async fn copy_bundle(&self, from: &Path, to: &Path) -> Result<(), String>;
    async fn driver_version_ok(&self, bundle: &Path) -> bool;
    async fn same_driver(&self, a: &Path, b: &Path) -> bool;
    async fn probe(&self, bundle: &Path, bundle_id: &str) -> Result<(), String>;
    async fn grants(&self, bundle: &Path, bundle_id: &str) -> Option<HelperGrants>;
    async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf>;
    /// Live busy check sampled both at entry and immediately before swapping `active`.
    fn is_busy(&self) -> bool;
}

/// Real macOS installer operations (`codesign`, `ditto --noextattr --noqtn`, SHA-256, protocol 1).
pub struct MacInstallerOps;

#[async_trait]
impl InstallerOps for MacInstallerOps {
    async fn assess_gatekeeper(
        &self,
        bundle: &Path,
        info: &CodeSignatureInfo,
        mode: BundleTrustMode,
    ) -> GatekeeperAssessment {
        let bundle = bundle.to_path_buf();
        let info = info.clone();
        tokio::task::spawn_blocking(move || {
            super::permissions::assess_gatekeeper(&bundle, &info, mode)
        })
        .await
        .unwrap_or_else(|e| GatekeeperAssessment::Unavailable {
            reason: format!("assessment failed: {e}"),
        })
    }
    async fn bundle_version(&self, bundle: &Path) -> Option<String> {
        let bundle = bundle.to_path_buf();
        tokio::task::spawn_blocking(move || super::permissions::read_bundle_short_version(&bundle))
            .await
            .ok()
            .flatten()
    }

    async fn signature(&self, bundle: &Path) -> Option<CodeSignatureInfo> {
        #[cfg(target_os = "macos")]
        {
            let bundle = bundle.to_path_buf();
            tokio::task::spawn_blocking(move || super::permissions::read_code_signature(&bundle))
                .await
                .ok()
                .flatten()
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = bundle;
            None
        }
    }

    async fn satisfies(&self, bundle: &Path, requirement: &str) -> bool {
        #[cfg(target_os = "macos")]
        {
            let bundle = bundle.to_path_buf();
            let req = requirement.to_owned();
            tokio::task::spawn_blocking(move || {
                super::permissions::verify_bundle_signature_strict_deep(&bundle, Some(&req))
            })
            .await
            .unwrap_or(false)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (bundle, requirement);
            false
        }
    }

    async fn copy_bundle(&self, from: &Path, to: &Path) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            let from = from.to_path_buf();
            let to = to.to_path_buf();
            tokio::task::spawn_blocking(move || {
                let out = super::permissions::run_bounded(
                    std::process::Command::new("/usr/bin/ditto")
                        .args(["--noextattr", "--noqtn"])
                        .arg(&from)
                        .arg(&to),
                    COPY_TIMEOUT,
                )
                .ok_or_else(|| "ditto timed out or could not start".to_owned())?;
                if out.status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "ditto failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ))
                }
            })
            .await
            .map_err(|e| format!("copy failed: {e}"))?
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (from, to);
            Err("bundle copy is macOS only".into())
        }
    }

    async fn driver_version_ok(&self, bundle: &Path) -> bool {
        let bundle = bundle.to_path_buf();
        tokio::task::spawn_blocking(move || verify_bundled_driver_version_sync(&bundle).is_ok())
            .await
            .unwrap_or(false)
    }

    async fn same_driver(&self, a: &Path, b: &Path) -> bool {
        let a = helper_driver_path(a);
        let b = helper_driver_path(b);
        tokio::task::spawn_blocking(move || {
            let hash_file = |path: &Path| -> Option<[u8; 32]> {
                if !is_regular_non_symlink_file(path) {
                    return None;
                }
                let bytes = std::fs::read(path).ok()?;
                Some(Sha256::digest(&bytes).into())
            };
            match (hash_file(&a), hash_file(&b)) {
                (Some(ha), Some(hb)) => ha == hb,
                _ => false,
            }
        })
        .await
        .unwrap_or(false)
    }

    async fn probe(&self, bundle: &Path, bundle_id: &str) -> Result<(), String> {
        let exe = self
            .resolve_executable(bundle)
            .await
            .ok_or_else(|| "helper executable missing".to_owned())?;
        let deadline = tokio::time::Instant::now() + PROBE_DEADLINE;
        let hello = probe_hello(&exe, bundle_id, deadline)
            .await
            .map_err(|e| e.to_string())?;
        require_goat2_helper_features(&hello)
    }

    async fn grants(&self, bundle: &Path, bundle_id: &str) -> Option<HelperGrants> {
        let exe = self.resolve_executable(bundle).await?;
        let app = HelperApp {
            app: bundle.to_path_buf(),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::Installed,
        };
        let deadline = tokio::time::Instant::now() + PROBE_DEADLINE;
        grants(&app, false, deadline).await
    }

    async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf> {
        MacSharedHelperOps.resolve_executable(bundle).await
    }

    fn is_busy(&self) -> bool {
        super::driver::is_helper_busy()
    }
}

/// Input to [install_managed_helper].
#[derive(Debug, Clone)]
pub struct HelperInstallInput {
    /// Enclosing GOAT 2 `.app` bundle; its Developer ID team anchors the requirement.
    pub app: PathBuf,
    /// Bundled helper `.app` inside `Contents/Helpers/`.
    pub source: PathBuf,
    /// Expected bundle id of the bundled helper.
    pub bundle_id: String,
    /// Fixed user-data root (`<dataDir>/computer-use-helper`).
    pub root: PathBuf,
    /// True when a helper is currently running; a swap waits until it stops.
    pub busy: bool,
}

/// Result of [install_managed_helper].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperInstallResult {
    Found {
        path: PathBuf,
        source: HelperSource,
        note: Option<String>,
    },
    Unusable {
        message: String,
    },
}

fn lost_grant(before: HelperGrants, after: Option<HelperGrants>) -> bool {
    let Some(after) = after else {
        return before.accessibility || before.screen_recording;
    };
    (before.accessibility && !after.accessibility)
        || (before.screen_recording && !after.screen_recording)
}

/// Ensures `dir` exists as a real (non-symlink) directory owned by the current user with 0700 perms.
fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        builder.mode(0o700);
        builder
            .create(dir)
            .map_err(|e| format!("create {}: {e}", dir.display()))?;
        let meta =
            std::fs::symlink_metadata(dir).map_err(|e| format!("stat {}: {e}", dir.display()))?;
        // SAFETY: geteuid has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        if !meta.file_type().is_dir() || meta.uid() != me {
            return Err(format!(
                "{} is not a directory owned by this user",
                dir.display()
            ));
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("chmod {}: {e}", dir.display()))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        builder
            .create(dir)
            .map_err(|e| format!("create {}: {e}", dir.display()))
    }
}

/// Reads a generation symlink (`previous` / `rejected`) written by this installer; anything else
/// (missing, non-symlink, traversal, or missing target directory) reads as None.
fn read_generation_link(root: &Path, name: &str) -> Option<String> {
    let target = std::fs::read_link(root.join(name)).ok()?;
    let target_str = target.to_str()?;
    let generation = target_str.strip_prefix("generations/")?;
    if !is_valid_cdhash(generation) {
        return None;
    }
    let gen_dir = root.join("generations").join(generation);
    is_real_directory(&gen_dir).then(|| generation.to_owned())
}

/// Atomically updates (or removes) a generation symlink (`previous` / `rejected`).
fn write_generation_link(root: &Path, name: &str, generation: Option<&str>) -> Result<(), String> {
    let link = root.join(name);
    let Some(generation) = generation else {
        if std::fs::symlink_metadata(&link).is_ok() {
            std::fs::remove_file(&link).map_err(|e| format!("remove {name}: {e}"))?;
        }
        return Ok(());
    };
    if !is_valid_cdhash(generation) {
        return Err(format!("invalid generation name: {generation}"));
    }
    #[cfg(unix)]
    {
        let fresh = root.join(format!(".{name}-{}", uuid::Uuid::new_v4().simple()));
        std::os::unix::fs::symlink(Path::new("generations").join(generation), &fresh)
            .map_err(|e| format!("symlink {name}: {e}"))?;
        if let Err(err) = std::fs::rename(&fresh, &link) {
            let _ = std::fs::remove_file(&fresh);
            return Err(format!("rename {name}: {err}"));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (link, generation);
        Ok(())
    }
}

/// Moves a bundle directory by renaming it, replacing any existing entry at `to`.
fn move_bundle(from: &Path, to: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(to).is_ok() {
        let meta = std::fs::symlink_metadata(to).map_err(|e| format!("stat dest: {e}"))?;
        if meta.file_type().is_dir() {
            std::fs::remove_dir_all(to).map_err(|e| format!("remove old {}: {e}", to.display()))?;
        } else {
            std::fs::remove_file(to).map_err(|e| format!("remove old {}: {e}", to.display()))?;
        }
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    std::fs::rename(from, to)
        .map_err(|e| format!("rename {} -> {}: {e}", from.display(), to.display()))
}

/// Removes a staging directory unconditionally on drop.
struct StagingGuard(PathBuf);

impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Whether an installed generation speaks GOAT 2's helper features (the installer's probe gates
/// them: [MacInstallerOps::probe]).
async fn active_is_current(
    ops: &dyn InstallerOps,
    active: &Path,
    bundle_id: &str,
) -> Result<(), String> {
    ops.probe(active, bundle_id).await
}

/// Keeps the installed generation where the installer would (busy, rejected update, failed swap)
/// only while it is current; an older generation is never kept in place of GOAT 2's own helper
/// (owner 2026-12-05), so GOAT 2's bundled helper runs in place instead, without touching the
/// installed one.
async fn keep_active_if_current(
    ops: &dyn InstallerOps,
    input: &HelperInstallInput,
    active: PathBuf,
    note: Option<String>,
) -> HelperInstallResult {
    match active_is_current(ops, &active, &input.bundle_id).await {
        Ok(()) => HelperInstallResult::Found {
            path: active,
            source: HelperSource::Installed,
            note,
        },
        // The probe's own reason says whether the installed copy is older than GOAT 2 needs or
        // did not answer (review r1 P2: never call a transient failure an old generation).
        Err(why) => HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using GOAT 2's bundled {MANAGED_HELPER_APP_NAME}; the installed one failed its check ({why})."
            )),
        },
    }
}

/// Installs/updates GOAT 2's managed `GOAT Computer Use.app` at `<root>/GOAT Computer Use.app`
/// using atomic staging and rollback.
///
/// - Ad-hoc host apps (no Developer ID team) run the bundled helper in place (`HelperSource::Bundled`).
/// - Developer ID host apps stage, verify (`cdhash`, deep `-R=` requirement, driver version, protocol 1
///   greeting), atomically swap to the fixed path, keep the previous generation in `generations/<cdhash>/`,
///   and roll back automatically if an upgrade loses Accessibility or Screen Recording grants!
pub async fn install_managed_helper(
    input: &HelperInstallInput,
    ops: &dyn InstallerOps,
) -> HelperInstallResult {
    // 1. Verify host app's signature under GOAT's Team-ID policy:
    //    - Release/nightly apps ALWAYS require Developer ID team U9ATA49N28.
    //    - Dev apps signed with a Team ID MUST be U9ATA49N28 (arbitrary third-party teams refused).
    //    - Unsigned/unreadable host apps fail closed.
    let Some(app_sig) = ops.signature(&input.app).await else {
        return HelperInstallResult::Unusable {
            message: format!(
                "Could not verify GOAT 2 code signature for {MANAGED_HELPER_APP_NAME}."
            ),
        };
    };
    if !super::permissions::GOAT_APP_BUNDLE_IDS.contains(&app_sig.bundle_id.as_str()) {
        return HelperInstallResult::Unusable {
            message: format!(
                "GOAT 2 host bundle '{}' is not an allowed GOAT app bundle for {MANAGED_HELPER_APP_NAME}.",
                app_sig.bundle_id
            ),
        };
    }
    if let Err(refusal) =
        evaluate_goat_signature(&app_sig, None, BundleTrustMode::AllowAdHocDevOnly)
    {
        return HelperInstallResult::Unusable {
            message: format!(
                "GOAT 2 host bundle failed signature verification for {MANAGED_HELPER_APP_NAME}: {refusal}."
            ),
        };
    }

    // 2. Verify the bundled source helper against the policy derived from the enclosing app:
    //    - Helper bundle ID must match the enclosing app's channel (a release/nightly app never
    //      accepts a `.dev` helper even if Developer ID signed).
    //    - Non-dev helpers ALWAYS require Developer ID team U9ATA49N28.
    //    - Dev signed mode (enclosing app signed with U9ATA49N28) ALWAYS refuses ad-hoc helpers.
    //    - Any helper carrying a Team ID MUST be U9ATA49N28 (arbitrary third-party teams refused).
    let trust_mode = mode_for_enclosing_app(Some(&app_sig));
    let Some(source_sig) = ops.signature(&input.source).await else {
        return HelperInstallResult::Unusable {
            message: format!(
                "{MANAGED_HELPER_APP_NAME} in GOAT 2 has no readable code signature for {}.",
                input.bundle_id
            ),
        };
    };
    if !super::permissions::helper_matches_app_channel(&app_sig.bundle_id, &source_sig.bundle_id) {
        return HelperInstallResult::Unusable {
            message: format!(
                "{MANAGED_HELPER_APP_NAME} bundle '{}' does not match host app channel '{}'.",
                source_sig.bundle_id, app_sig.bundle_id
            ),
        };
    }
    let required_req = match required_goat_requirement(
        &source_sig,
        Some(&input.bundle_id),
        trust_mode,
    ) {
        Ok(req) => req,
        Err(refusal) => {
            return HelperInstallResult::Unusable {
                message: format!(
                    "{MANAGED_HELPER_APP_NAME} in GOAT 2 failed signature policy for {}: {refusal}.",
                    input.bundle_id
                ),
            };
        }
    };

    if let Some(ref req) = required_req
        && !ops.satisfies(&input.source, req).await
    {
        return HelperInstallResult::Unusable {
            message: format!(
                "{MANAGED_HELPER_APP_NAME} in GOAT 2 failed designated requirement check for team {GOAT_DEVELOPER_ID_TEAM}."
            ),
        };
    }

    let assessment = ops
        .assess_gatekeeper(&input.source, &source_sig, trust_mode)
        .await;
    let gatekeeper_note = assessment.diagnostic_note(&input.bundle_id);
    if assessment.is_blocking(&input.bundle_id, ops.gatekeeper_policy()) {
        return HelperInstallResult::Unusable {
            message: gatekeeper_note.unwrap_or_else(|| "Gatekeeper rejected the helper".into()),
        };
    }
    if let Some(note) = &gatekeeper_note {
        tracing::warn!("{note}");
    }
    // Ad-hoc `.dev` host apps run their verified bundled `.dev` helper in place.
    if app_sig.team_id.is_none() {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: gatekeeper_note,
        };
    }

    let team = GOAT_DEVELOPER_ID_TEAM;
    let Some(requirement) = required_req else {
        return HelperInstallResult::Unusable {
            message: format!(
                "Invalid signing team or bundle id for {} ({}).",
                MANAGED_HELPER_APP_NAME, input.bundle_id
            ),
        };
    };

    // 3. Verify the bundled source helper satisfies the pinned `-R=` requirement and pinned driver.
    let wanted = Some(source_sig.cdhash);
    let source_ok = match wanted.as_deref() {
        Some(cdhash) if is_valid_cdhash(cdhash) => ops.driver_version_ok(&input.source).await,
        _ => false,
    };
    let Some(wanted) = wanted.filter(|_| source_ok) else {
        return HelperInstallResult::Unusable {
            message: format!(
                "{MANAGED_HELPER_APP_NAME} in GOAT 2 is not signed by team {team} as {} with the pinned driver.",
                input.bundle_id
            ),
        };
    };

    let active = input.root.join(MANAGED_HELPER_APP_NAME);
    let generations = input.root.join("generations");
    let bundle_of = |generation: &str| generations.join(generation).join(MANAGED_HELPER_APP_NAME);

    let check_valid_active = || async {
        if !is_real_directory(&active) {
            return None;
        }
        let cdhash = ops.signature(&active).await?.cdhash;
        if !is_valid_cdhash(&cdhash) {
            return None;
        }
        if !ops.satisfies(&active, &requirement).await {
            return None;
        }
        if !ops.driver_version_ok(&active).await {
            return None;
        }
        Some(cdhash)
    };

    let busy_now = || input.busy || ops.is_busy();
    let running = check_valid_active().await;
    let existing_floor = read_version_floor(&input.root);
    let active_version = if running.is_some() {
        ops.bundle_version(&active)
            .await
            .filter(|v| version_parts(v).is_some())
    } else {
        None
    };
    let effective_floor = match (existing_floor.clone(), active_version) {
        (Some(a), Some(b)) => Some(
            if compare_helper_versions(&a, &b) == Some(std::cmp::Ordering::Less) {
                b
            } else {
                a
            },
        ),
        (a, b) => a.or(b),
    };
    let source_version = ops
        .bundle_version(&input.source)
        .await
        .filter(|v| version_parts(v).is_some());
    if !ops.allow_downgrade()
        && let (Some(source_version), Some(floor)) = (&source_version, &effective_floor)
        && compare_helper_versions(source_version, floor) == Some(std::cmp::Ordering::Less)
    {
        if running.is_some() {
            if let Err(why) = active_is_current(ops, &active, &input.bundle_id).await {
                return HelperInstallResult::Unusable {
                    message: format!(
                        "Refused helper downgrade from {floor} to {source_version}, and the installed {MANAGED_HELPER_APP_NAME} failed its check ({why})."
                    ),
                };
            }
            return HelperInstallResult::Found {
                path: active,
                source: HelperSource::Installed,
                note: Some(format!(
                    "Refused helper downgrade from {floor} to {source_version}; kept existing installed helper."
                )),
            };
        }
        return HelperInstallResult::Unusable {
            message: format!(
                "Refused helper downgrade from {floor} to {source_version} for {MANAGED_HELPER_APP_NAME}."
            ),
        };
    }

    // 3. Fast paths: already up to date, busy, or wanted build was previously rejected for grant loss.
    if let Some(ref current_gen) = running {
        if current_gen == &wanted {
            return HelperInstallResult::Found {
                path: active,
                source: HelperSource::Installed,
                note: gatekeeper_note.clone(),
            };
        }
        if busy_now() || read_generation_link(&input.root, "rejected").as_deref() == Some(&wanted) {
            return keep_active_if_current(ops, input, active, gatekeeper_note.clone()).await;
        }
    } else if busy_now() {
        // Busy while active copy is missing/invalid: fall back safely to the sealed bundled copy.
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(
                "Using bundled computer use helper while an active helper session is running."
                    .into(),
            ),
        };
    }

    // 4. Atomic stage -> verify -> probe -> swap -> grant-loss rollback.
    if let Err(err) =
        ensure_private_dir(&input.root).and_then(|()| ensure_private_dir(&generations))
    {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; could not prepare install directory ({err})."
            )),
        };
    }

    let staging_dir = generations.join(format!(".staging-{}", uuid::Uuid::new_v4().simple()));
    if let Err(err) = ensure_private_dir(&staging_dir) {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; could not create staging directory ({err})."
            )),
        };
    }
    let _staging_guard = StagingGuard(staging_dir.clone());

    let staged = staging_dir.join(MANAGED_HELPER_APP_NAME);
    if let Err(err) = ops.copy_bundle(&input.source, &staged).await {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; staging copy failed ({err})."
            )),
        };
    }

    let staged_cdhash = ops.signature(&staged).await.map(|s| s.cdhash);
    if staged_cdhash.as_deref() != Some(wanted.as_str())
        || !ops.satisfies(&staged, &requirement).await
        || !ops.driver_version_ok(&staged).await
    {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(
                "Using bundled computer use helper; staged copy failed signature or driver check."
                    .into(),
            ),
        };
    }

    if let Err(err) = ops.probe(&staged, &input.bundle_id).await {
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; staged helper probe failed ({err})."
            )),
        };
    }

    // Re-check busy right before swapping `active`: a helper session may have started during slow
    // ditto/codesign/probe staging, so never replace `active` underneath a live helper.
    if busy_now() {
        return if running.is_some() {
            keep_active_if_current(ops, input, active, None).await
        } else {
            HelperInstallResult::Found {
                path: input.source.clone(),
                source: HelperSource::Bundled,
                note: Some(
                    "Using bundled computer use helper because a helper session started during installation."
                        .into(),
                ),
            }
        };
    }

    // Move previous active generation aside for rollback, then swap staged into fixed active path.
    let mut kept: Option<String> = None;
    let mut moved_active_to_gen = false;
    if let Some(ref prev) = running {
        if let Err(err) = move_bundle(&active, &bundle_of(prev)) {
            return keep_active_if_current(
                ops,
                input,
                active,
                Some(format!(
                    "Kept existing installed helper; could not archive previous generation ({err})."
                )),
            )
            .await;
        }
        kept = Some(prev.clone());
        moved_active_to_gen = true;
    } else if let Some(prev) = read_generation_link(&input.root, "previous")
        && prev != wanted
        && ops.satisfies(&bundle_of(&prev), &requirement).await
    {
        kept = Some(prev);
    }

    if let Err(err) = write_generation_link(&input.root, "previous", kept.as_deref()) {
        if moved_active_to_gen && let Some(ref prev) = kept {
            let _ = move_bundle(&bundle_of(prev), &active);
        }
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; could not update previous link ({err})."
            )),
        };
    }

    if let Err(err) = move_bundle(&staged, &active) {
        // Restore previous active generation so we never leave the fixed path empty.
        if moved_active_to_gen && let Some(ref prev) = kept {
            let _ = move_bundle(&bundle_of(prev), &active);
            return keep_active_if_current(
                ops,
                input,
                active,
                Some(format!(
                    "Kept existing installed helper; atomic swap failed ({err})."
                )),
            )
            .await;
        }
        return HelperInstallResult::Found {
            path: input.source.clone(),
            source: HelperSource::Bundled,
            note: Some(format!(
                "Using bundled computer use helper; atomic swap failed ({err})."
            )),
        };
    }

    // Drop staging dir now and prune any obsolete generation directories other than `kept`.
    drop(_staging_guard);
    if let Ok(entries) = std::fs::read_dir(&generations) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let keep = kept
                .as_deref()
                .is_some_and(|k| OsStr::new(k) == name.as_os_str());
            if !keep {
                let path = entry.path();
                if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir()) {
                    let _ = std::fs::remove_dir_all(&path);
                } else {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }

    // 5. Grant-loss rollback: if the new generation lost a grant that `kept` still holds (and
    // `kept` carries the same driver and answers hello), roll back and mark `wanted` rejected.
    if let Some(ref prev) = kept {
        let after = ops.grants(&active, &input.bundle_id).await;
        let needs_prev_check = !after.as_ref().is_some_and(|g| g.complete());
        let before = if needs_prev_check {
            ops.grants(&bundle_of(prev), &input.bundle_id).await
        } else {
            None
        };
        if let Some(before) = before
            && lost_grant(before, after)
            && ops.same_driver(&input.source, &bundle_of(prev)).await
            && ops.probe(&bundle_of(prev), &input.bundle_id).await.is_ok()
        {
            match move_bundle(&active, &bundle_of(&wanted)) {
                Ok(()) => match move_bundle(&bundle_of(prev), &active) {
                    Ok(()) => {
                        let _ = std::fs::remove_dir_all(generations.join(prev));
                        let _ = write_generation_link(&input.root, "previous", Some(&wanted));
                        let _ = write_generation_link(&input.root, "rejected", Some(&wanted));
                        return HelperInstallResult::Found {
                            path: active,
                            source: HelperSource::Installed,
                            note: Some(
                                "The updated GOAT Computer Use helper lost an Accessibility or Screen Recording grant the previous one holds, so GOAT rolled back to the previous helper."
                                    .into(),
                            ),
                        };
                    }
                    Err(err) => {
                        // Restore the newly staged helper back to `active` so `active` is never
                        // left missing after a partial rollback failure.
                        if move_bundle(&bundle_of(&wanted), &active).is_ok() {
                            return HelperInstallResult::Found {
                                path: active,
                                source: HelperSource::Installed,
                                note: Some(format!(
                                    "Could not restore previous GOAT Computer Use helper ({err}); kept the updated helper active."
                                )),
                            };
                        }
                        return HelperInstallResult::Found {
                            path: input.source.clone(),
                            source: HelperSource::Bundled,
                            note: Some(format!(
                                "Rollback failed ({err}) and the active helper could not be restored; fell back to the bundled helper."
                            )),
                        };
                    }
                },
                Err(err) => {
                    return HelperInstallResult::Found {
                        path: active,
                        source: HelperSource::Installed,
                        note: Some(format!(
                            "Could not move updated GOAT Computer Use helper aside for rollback ({err}); kept the updated helper active."
                        )),
                    };
                }
            }
        }
    }

    let _ = write_generation_link(&input.root, "rejected", None);
    let mut final_note = gatekeeper_note;
    if let Some(version) = source_version
        && let Err(err) = write_version_floor(&input.root, &version)
    {
        let note = format!("Could not update helper version floor: {err}");
        final_note = Some(match final_note {
            Some(existing) => format!("{existing}; {note}"),
            None => note,
        });
    }
    HelperInstallResult::Found {
        path: active,
        source: HelperSource::Installed,
        note: final_note,
    }
}

/// Result of resolving which computer use helper the host should run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperResolution {
    pub helper: Option<HelperApp>,
    pub diagnostic_reason: Option<String>,
}

/// Resolves the active computer use helper for a host (owner 2026-12-05: GOAT 2's own helper first,
/// an older helper generation is refused and never used as a fallback):
/// 1. Packaged host:
///    - GOAT 2's bundled helper (`<app>/Contents/Helpers/*.app`) installed atomically at
///      `<dataDir>/computer-use-helper/GOAT Computer Use.app` (for Developer ID builds), or run in
///      place (`Bundled`) for ad-hoc builds / busy-or-error fallback.
///    - Only when GOAT 2 has no usable helper of its own: a read-only shared GOAT 1 helper
///      (Nightly, then Stable) that speaks GOAT 2's helper features ([GOAT2_HELPER_FEATURES]).
///      GOAT 1's current helper does not, so macOS asks once for GOAT 2's own helper's grants
///      (Settings shows "Waiting for macOS permission grants" with that helper's name and path).
/// 2. Unpackaged host: `GOAT2_CUA_HELPER` if set and valid.
///
/// Serialized per process so concurrent status checks and engine starts never race installer directories.
pub async fn resolve_helper(
    data_dir: &Path,
    host_exe: Option<&Path>,
    home_dir: Option<&Path>,
    helper_env: Option<&OsStr>,
    busy: bool,
) -> HelperResolution {
    static RESOLVE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = RESOLVE_LOCK.lock().await;

    let Some(host_exe) = host_exe else {
        return HelperResolution {
            helper: None,
            diagnostic_reason: None,
        };
    };

    let Some(app_bundle) = super::driver::enclosing_bundle(host_exe) else {
        // Unpackaged host: honor GOAT2_CUA_HELPER when explicitly set.
        let helper = helper_env
            .filter(|v| !v.is_empty())
            .and_then(|p| HelperApp::at(Path::new(p)));
        return HelperResolution {
            helper,
            diagnostic_reason: None,
        };
    };

    let bundled = super::driver::find_bundled_helper(&app_bundle);
    resolve_packaged_helper(
        PackagedHelperInput {
            app_bundle,
            bundled,
            data_dir,
            home_dir,
            busy,
        },
        &MacSharedHelperOps,
        &MacInstallerOps,
    )
    .await
}

/// What [resolve_packaged_helper] needs about a packaged host.
pub struct PackagedHelperInput<'a> {
    /// The enclosing GOAT 2 `.app`.
    pub app_bundle: PathBuf,
    /// GOAT 2's own helper in `Contents/Helpers/`, if the bundle has one.
    pub bundled: Option<HelperApp>,
    pub data_dir: &'a Path,
    pub home_dir: Option<&'a Path>,
    pub busy: bool,
}

/// Packaged-host resolution order: GOAT 2's own helper (managed install or bundled in place), then,
/// only when GOAT 2 has none that is usable, a shared GOAT 1 helper that passes every adoption check
/// including GOAT 2's helper features. A shared helper is never started while GOAT 2's own is usable.
pub async fn resolve_packaged_helper(
    input: PackagedHelperInput<'_>,
    shared_ops: &dyn SharedHelperOps,
    installer_ops: &dyn InstallerOps,
) -> HelperResolution {
    let mut notes = Vec::new();

    // 1. GOAT 2's own helper: install/manage at the fixed user-data path (or run bundled in place
    //    for ad-hoc / fallback).
    if let Some(bundled) = input.bundled {
        let install_input = HelperInstallInput {
            app: input.app_bundle,
            source: bundled.app.clone(),
            bundle_id: bundled.bundle_id.clone(),
            root: input.data_dir.join(MANAGED_HELPER_DIR),
            busy: input.busy,
        };
        match install_managed_helper(&install_input, installer_ops).await {
            HelperInstallResult::Found { path, source, note } => {
                if let Some(note) = note {
                    notes.push(note);
                }
                let diagnostic_reason = (!notes.is_empty()).then(|| notes.join("; "));
                if path == bundled.app {
                    return HelperResolution {
                        helper: Some(HelperApp { source, ..bundled }),
                        diagnostic_reason,
                    };
                }
                if let Some(executable) = installer_ops.resolve_executable(&path).await {
                    return HelperResolution {
                        helper: Some(HelperApp {
                            app: path,
                            executable,
                            bundle_id: bundled.bundle_id,
                            source,
                        }),
                        diagnostic_reason,
                    };
                }
                // Unexpected missing executable after install: fall back to bundled helper.
                notes.push(
                    "installed helper executable was missing; fell back to bundled helper".into(),
                );
                return HelperResolution {
                    helper: Some(HelperApp {
                        source: HelperSource::Bundled,
                        ..bundled
                    }),
                    diagnostic_reason: Some(notes.join("; ")),
                };
            }
            HelperInstallResult::Unusable { message } => notes.push(message),
        }
    }

    // 2. GOAT 2 has no usable helper of its own: a shared GOAT 1 helper, only if it speaks GOAT 2's
    //    helper features (an older generation is refused).
    if let Some(home) = input.home_dir {
        let (adopted, note) = adopt_shared_helper(home, shared_ops).await;
        if let Some(note) = note {
            notes.push(note);
        }
        if let Some(helper) = adopted {
            return HelperResolution {
                helper: Some(helper),
                diagnostic_reason: (!notes.is_empty()).then(|| notes.join("; ")),
            };
        }
    }
    HelperResolution {
        helper: None,
        diagnostic_reason: (!notes.is_empty()).then(|| notes.join("; ")),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// G36 live: a real helper answers its own grants without prompting.
    #[tokio::test]
    #[ignore = "real macOS: needs GOAT2_CUA_HELPER (a built GOAT 2 Computer Use .app)"]
    async fn a_helper_answers_its_own_grants() {
        let app = std::env::var_os(super::super::driver::HELPER_ENV).expect("GOAT2_CUA_HELPER");
        let app = HelperApp::at(Path::new(&app)).expect("a signed GOAT 2 helper");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let grants = grants(&app, false, deadline).await.expect("grants");
        eprintln!("grants: {grants:?}");
    }

    #[test]
    fn greeting_parser_requires_protocol_1_and_matching_bundle_id() {
        let ok = parse_greeting_line(
            r#"{"type":"hello","protocol":1,"pid":123,"bundleId":"si.goat.desktop.nightly.computer-use"}"#,
            "si.goat.desktop.nightly.computer-use",
        )
        .unwrap();
        assert_eq!(ok.pid, 123);
        assert_eq!(ok.bundle_id, "si.goat.desktop.nightly.computer-use");

        // Wrong protocol version rejected.
        assert!(matches!(
            parse_greeting_line(
                r#"{"type":"hello","protocol":2,"pid":123,"bundleId":"si.goat.desktop.nightly.computer-use"}"#,
                "si.goat.desktop.nightly.computer-use",
            ),
            Err(HelperProbeError::InvalidHello(_))
        ));
        // Missing protocol rejected.
        assert!(matches!(
            parse_greeting_line(
                r#"{"type":"hello","pid":123,"bundleId":"si.goat.desktop.nightly.computer-use"}"#,
                "si.goat.desktop.nightly.computer-use",
            ),
            Err(HelperProbeError::InvalidHello(_))
        ));
        // Bundle ID mismatch rejected.
        assert!(matches!(
            parse_greeting_line(
                r#"{"type":"hello","protocol":1,"pid":123,"bundleId":"com.evil.helper"}"#,
                "si.goat.desktop.nightly.computer-use",
            ),
            Err(HelperProbeError::InvalidHello(_))
        ));
        // Explicit refusal parsed cleanly.
        assert!(matches!(
            parse_greeting_line(
                r#"{"type":"refused","reason":"untrusted_parent","message":"not team U9ATA49N28"}"#,
                "si.goat.desktop.nightly.computer-use",
            ),
            Err(HelperProbeError::Refused { ref reason, .. }) if reason == "untrusted_parent"
        ));
    }

    struct FakeSharedOps {
        gatekeeper_rejected: std::sync::atomic::AtomicBool,
        enforce_gatekeeper: std::sync::atomic::AtomicBool,
        signed: Mutex<HashMap<PathBuf, CodeSignatureInfo>>,
        driver_ok: Mutex<HashMap<PathBuf, Result<(), String>>>,
        probe_ok: Mutex<HashMap<PathBuf, Result<HelperHello, HelperProbeError>>>,
        driver_calls: AtomicUsize,
        probe_calls: AtomicUsize,
    }

    impl FakeSharedOps {
        fn new() -> Self {
            Self {
                gatekeeper_rejected: std::sync::atomic::AtomicBool::new(false),
                enforce_gatekeeper: std::sync::atomic::AtomicBool::new(false),
                signed: Mutex::new(HashMap::new()),
                driver_ok: Mutex::new(HashMap::new()),
                probe_ok: Mutex::new(HashMap::new()),
                driver_calls: AtomicUsize::new(0),
                probe_calls: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl SharedHelperOps for FakeSharedOps {
        async fn assess_gatekeeper(
            &self,
            _bundle: &Path,
            _info: &CodeSignatureInfo,
            _mode: BundleTrustMode,
        ) -> GatekeeperAssessment {
            if self.gatekeeper_rejected.load(Ordering::SeqCst) {
                GatekeeperAssessment::Rejected {
                    reason: "rejected".into(),
                }
            } else {
                GatekeeperAssessment::Accepted { source: None }
            }
        }
        fn gatekeeper_policy(&self) -> GatekeeperPolicy {
            if self.enforce_gatekeeper.load(Ordering::SeqCst) {
                GatekeeperPolicy::EnforceRelease
            } else {
                GatekeeperPolicy::Advisory
            }
        }

        async fn verify_signed(
            &self,
            bundle: &Path,
            required_team: &str,
            expected_bundle_id: &str,
        ) -> Option<CodeSignatureInfo> {
            let info = self.signed.lock().unwrap().get(bundle)?.clone();
            if info.team_id.as_deref() == Some(required_team)
                && info.bundle_id == expected_bundle_id
            {
                Some(info)
            } else {
                None
            }
        }

        async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf> {
            Some(bundle.join("Contents/MacOS/GOAT Computer Use"))
        }

        async fn verify_driver_version(&self, bundle: &Path) -> Result<(), String> {
            self.driver_calls.fetch_add(1, Ordering::SeqCst);
            self.driver_ok
                .lock()
                .unwrap()
                .get(bundle)
                .cloned()
                .unwrap_or_else(|| Err("version mismatch".into()))
        }

        async fn probe_protocol1(
            &self,
            executable: &Path,
            _expected_bundle_id: &str,
        ) -> Result<HelperHello, HelperProbeError> {
            self.probe_calls.fetch_add(1, Ordering::SeqCst);
            let bundle = executable
                .parent()
                .and_then(Path::parent)
                .and_then(Path::parent)
                .unwrap()
                .to_path_buf();
            self.probe_ok
                .lock()
                .unwrap()
                .get(&bundle)
                .cloned()
                .unwrap_or(Err(HelperProbeError::Closed { stderr: None }))
        }
    }

    #[tokio::test]
    async fn shared_gatekeeper_enforcement_stops_before_executing_helper() {
        let home = tempfile::tempdir().unwrap();
        let nightly = home.path().join(SHARED_HELPER_CANDIDATES[0].0);
        std::fs::create_dir_all(&nightly).unwrap();
        let ops = FakeSharedOps::new();
        ops.signed.lock().unwrap().insert(
            nightly.clone(),
            CodeSignatureInfo {
                bundle_id: SHARED_HELPER_CANDIDATES[0].1.into(),
                cdhash: "abc123".into(),
                team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            },
        );
        ops.driver_ok
            .lock()
            .unwrap()
            .insert(nightly.clone(), Ok(()));
        ops.probe_ok.lock().unwrap().insert(
            nightly,
            Ok(HelperHello {
                pid: 1,
                bundle_id: SHARED_HELPER_CANDIDATES[0].1.into(),
                features: goat2_features(),
            }),
        );
        ops.gatekeeper_rejected.store(true, Ordering::SeqCst);
        ops.enforce_gatekeeper.store(true, Ordering::SeqCst);
        let (helper, note) = adopt_shared_helper(home.path(), &ops).await;
        assert!(helper.is_none() && note.unwrap().contains("Gatekeeper"));
        assert_eq!(ops.driver_calls.load(Ordering::SeqCst), 0);
        ops.enforce_gatekeeper.store(false, Ordering::SeqCst);
        assert!(adopt_shared_helper(home.path(), &ops).await.0.is_some());
    }

    #[tokio::test]
    async fn shared_helper_adoption_never_executes_untrusted_or_wrong_team_binary() {
        let home = tempfile::tempdir().unwrap();
        let nightly = home.path().join(SHARED_HELPER_CANDIDATES[0].0);
        std::fs::create_dir_all(&nightly).unwrap();

        let ops = FakeSharedOps::new();
        // Wrong team ID (e.g. attacker or ad-hoc).
        ops.signed.lock().unwrap().insert(
            nightly.clone(),
            CodeSignatureInfo {
                bundle_id: "si.goat.desktop.nightly.computer-use".into(),
                cdhash: "abc123".into(),
                team_id: Some("EVILTEAM99".into()),
            },
        );
        ops.driver_ok
            .lock()
            .unwrap()
            .insert(nightly.clone(), Ok(()));
        ops.probe_ok.lock().unwrap().insert(
            nightly.clone(),
            Ok(HelperHello {
                pid: 100,
                bundle_id: "si.goat.desktop.nightly.computer-use".into(),
                features: goat2_features(),
            }),
        );

        let (adopted, note) = adopt_shared_helper(home.path(), &ops).await;
        assert!(adopted.is_none());
        assert!(note.unwrap().contains("U9ATA49N28"));
        // CRITICAL SECURITY INVARIANT: neither cua-driver nor helper was executed!
        assert_eq!(ops.driver_calls.load(Ordering::SeqCst), 0);
        assert_eq!(ops.probe_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn shared_helper_adoption_rejects_symlink_and_mismatched_driver_without_probing_helper() {
        let home = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let nightly = home.path().join(SHARED_HELPER_CANDIDATES[0].0);
        let stable = home.path().join(SHARED_HELPER_CANDIDATES[1].0);

        // Nightly is a symlink -> refused before any codesign/exec.
        #[cfg(unix)]
        {
            let target = home.path().join("outside");
            std::fs::create_dir_all(&target).unwrap();
            std::fs::create_dir_all(nightly.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&target, &nightly).unwrap();
        }
        // Stable is signed by U9ATA49N28, but carries an older driver version (e.g. 0.40.1-goat.1).
        std::fs::create_dir_all(&stable).unwrap();

        let ops = FakeSharedOps::new();
        ops.signed.lock().unwrap().insert(
            stable.clone(),
            CodeSignatureInfo {
                bundle_id: "si.goat.desktop.computer-use".into(),
                cdhash: "def456".into(),
                team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            },
        );
        ops.driver_ok
            .lock()
            .unwrap()
            .insert(stable.clone(), Err("cua-driver version mismatch".into()));

        let (adopted, note) = adopt_shared_helper(home.path(), &ops).await;
        assert!(adopted.is_none());
        let note = note.unwrap();
        assert!(note.contains("cua-driver version mismatch"), "{note}");
        assert_eq!(ops.driver_calls.load(Ordering::SeqCst), 1);
        assert_eq!(ops.probe_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn shared_helper_adoption_prefers_nightly_and_is_strictly_read_only() {
        let home = tempfile::tempdir().unwrap();
        let nightly = home.path().join(SHARED_HELPER_CANDIDATES[0].0);
        let stable = home.path().join(SHARED_HELPER_CANDIDATES[1].0);
        std::fs::create_dir_all(&nightly).unwrap();
        std::fs::create_dir_all(&stable).unwrap();

        // Make shared helper folder read-only (0500) to prove adoption never writes to it.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let parent = nightly.parent().unwrap();
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o500)).unwrap();
        }

        let ops = FakeSharedOps::new();
        ops.signed.lock().unwrap().insert(
            nightly.clone(),
            CodeSignatureInfo {
                bundle_id: "si.goat.desktop.nightly.computer-use".into(),
                cdhash: "nightly01".into(),
                team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            },
        );
        ops.driver_ok
            .lock()
            .unwrap()
            .insert(nightly.clone(), Ok(()));
        ops.probe_ok.lock().unwrap().insert(
            nightly.clone(),
            Ok(HelperHello {
                pid: 200,
                bundle_id: "si.goat.desktop.nightly.computer-use".into(),
                features: goat2_features(),
            }),
        );

        let (adopted, note) = adopt_shared_helper(home.path(), &ops).await;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let parent = nightly.parent().unwrap();
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        }

        let helper = adopted.expect("nightly helper adopted");
        assert!(note.is_none());
        assert_eq!(helper.source, HelperSource::SharedNightly);
        assert_eq!(helper.bundle_id, "si.goat.desktop.nightly.computer-use");
        assert_eq!(helper.app, nightly);
    }

    #[tokio::test]
    async fn shared_helper_adoption_falls_back_from_refused_nightly_to_valid_stable() {
        let home = tempfile::tempdir().unwrap();
        let nightly = home.path().join(SHARED_HELPER_CANDIDATES[0].0);
        let stable = home.path().join(SHARED_HELPER_CANDIDATES[1].0);
        std::fs::create_dir_all(&nightly).unwrap();
        std::fs::create_dir_all(&stable).unwrap();

        let ops = FakeSharedOps::new();
        for (path, id, cdhash) in [
            (&nightly, "si.goat.desktop.nightly.computer-use", "n1"),
            (&stable, "si.goat.desktop.computer-use", "s1"),
        ] {
            ops.signed.lock().unwrap().insert(
                path.clone(),
                CodeSignatureInfo {
                    bundle_id: id.into(),
                    cdhash: cdhash.into(),
                    team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                },
            );
            ops.driver_ok.lock().unwrap().insert(path.clone(), Ok(()));
        }
        ops.probe_ok.lock().unwrap().insert(
            nightly.clone(),
            Err(HelperProbeError::Refused {
                reason: "untrusted_parent".into(),
                message: "parent not signed by team".into(),
            }),
        );
        ops.probe_ok.lock().unwrap().insert(
            stable.clone(),
            Ok(HelperHello {
                pid: 300,
                bundle_id: "si.goat.desktop.computer-use".into(),
                features: goat2_features(),
            }),
        );

        let (adopted, note) = adopt_shared_helper(home.path(), &ops).await;
        let helper = adopted.expect("stable helper adopted");
        assert!(note.is_none());
        assert_eq!(helper.source, HelperSource::SharedStable);
        assert_eq!(helper.app, stable);
    }

    // ---- Atomic installer & rollback tests ----

    /// GOAT 2's helper hello features (`main.swift` runService with frame capture available).
    fn goat2_features() -> Vec<String> {
        [
            "watch",
            "frames",
            "framesPrivacy",
            "captureCheck",
            "sessions",
            "overlayAck",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    fn signed_shared_candidate(
        ops: &FakeSharedOps,
        home: &Path,
        index: usize,
        features: Vec<String>,
    ) -> PathBuf {
        let (rel, id, _) = SHARED_HELPER_CANDIDATES[index];
        let bundle = home.join(rel);
        std::fs::create_dir_all(&bundle).unwrap();
        ops.signed.lock().unwrap().insert(
            bundle.clone(),
            CodeSignatureInfo {
                bundle_id: id.into(),
                cdhash: format!("shared{index}"),
                team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            },
        );
        ops.driver_ok.lock().unwrap().insert(bundle.clone(), Ok(()));
        ops.probe_ok.lock().unwrap().insert(
            bundle.clone(),
            Ok(HelperHello {
                pid: 700 + index as u32,
                bundle_id: id.into(),
                features,
            }),
        );
        bundle
    }

    #[test]
    fn goat2_helper_features_name_what_an_older_generation_lacks() {
        assert!(missing_goat2_helper_features(&goat2_features()).is_empty());
        // GOAT 2's helper without frame capture: no frames, so framesPrivacy is not required.
        let no_frames = ["watch", "sessions", "overlayAck"]
            .map(str::to_owned)
            .to_vec();
        assert!(missing_goat2_helper_features(&no_frames).is_empty());
        // GOAT 1's helper (v1 main.swift:888-889): bare fd-3 acks and frames without privacy.
        let goat1 = ["watch", "frames", "captureCheck", "sessions"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(
            missing_goat2_helper_features(&goat1),
            vec!["overlayAck", "framesPrivacy"]
        );
        assert_eq!(
            missing_goat2_helper_features(&[]),
            vec!["sessions", "overlayAck"]
        );
        assert_eq!(
            hello_features(&json!({"features": ["watch", 3, null, "sessions"]})),
            vec!["watch".to_owned(), "sessions".to_owned()]
        );
        assert!(hello_features(&json!({"features": "watch"})).is_empty());
    }

    #[test]
    fn greeting_parser_keeps_the_hello_features() {
        let hello = parse_greeting_line(
            r#"{"type":"hello","protocol":1,"pid":5,"bundleId":"si.goat.goat2.computer-use","features":["watch","sessions","overlayAck"]}"#,
            "si.goat.goat2.computer-use",
        )
        .unwrap();
        assert_eq!(hello.features, ["watch", "sessions", "overlayAck"]);
        assert!(require_goat2_helper_features(&hello).is_ok());
    }

    /// Antigravity run on Nightly 3e6d0dcfa68e: GOAT 1's Nightly helper (signed, pinned driver,
    /// protocol 1) was adopted, and every screenshot failed `cursor_hide_unconfirmed` while live
    /// frames stayed unsupported. Its hello lacks GOAT 2's features, so it is refused.
    #[tokio::test]
    async fn shared_adoption_refuses_the_goat1_helper_generation() {
        let home = tempfile::tempdir().unwrap();
        let ops = FakeSharedOps::new();
        let goat1 = ["watch", "frames", "captureCheck", "sessions"]
            .map(str::to_owned)
            .to_vec();
        signed_shared_candidate(&ops, home.path(), 0, goat1.clone());
        signed_shared_candidate(&ops, home.path(), 1, goat1);
        let (adopted, note) = adopt_shared_helper(home.path(), &ops).await;
        assert!(adopted.is_none(), "{adopted:?}");
        let note = note.unwrap();
        assert!(note.contains("older than GOAT 2 needs"), "{note}");
        assert!(
            note.contains("missing: overlayAck, framesPrivacy"),
            "{note}"
        );
    }

    /// Owner 2026-12-05: GOAT 2's own helper first. A valid shared helper is never even started
    /// while GOAT 2's own helper is usable.
    #[tokio::test]
    async fn goat2_own_helper_wins_and_the_shared_helper_is_never_started() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen1".into(),
                team: None,
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let shared = FakeSharedOps::new();
        signed_shared_candidate(&shared, dir.path(), 0, goat2_features());
        let bundled = HelperApp {
            app: source.clone(),
            executable: source.join("Contents/MacOS/GOAT Computer Use"),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            source: HelperSource::Bundled,
        };
        let data = dir.path().join("data");
        let resolution = resolve_packaged_helper(
            PackagedHelperInput {
                app_bundle: app,
                bundled: Some(bundled),
                data_dir: &data,
                home_dir: Some(dir.path()),
                busy: false,
            },
            &shared,
            &FakeInstallerOps::new(None),
        )
        .await;
        let helper = resolution.helper.expect("GOAT 2 helper");
        assert_eq!(helper.source, HelperSource::Bundled);
        assert_eq!(helper.app, source);
        assert_eq!(resolution.diagnostic_reason, None);
        assert_eq!(shared.probe_calls.load(Ordering::SeqCst), 0);
        assert_eq!(shared.driver_calls.load(Ordering::SeqCst), 0);
    }

    /// Without a usable GOAT 2 helper there is no fallback to an older generation: an old shared
    /// helper is refused and nothing runs; only a shared helper with GOAT 2's features is adopted.
    #[tokio::test]
    async fn without_goat2_helper_only_a_goat2_generation_shared_helper_is_adopted() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let data = dir.path().join("data");
        let shared = FakeSharedOps::new();
        signed_shared_candidate(
            &shared,
            dir.path(),
            0,
            ["watch", "frames", "captureCheck", "sessions"]
                .map(str::to_owned)
                .to_vec(),
        );
        let input = || PackagedHelperInput {
            app_bundle: app.clone(),
            bundled: None,
            data_dir: &data,
            home_dir: Some(dir.path()),
            busy: false,
        };
        let refused = resolve_packaged_helper(input(), &shared, &FakeInstallerOps::new(None)).await;
        assert_eq!(refused.helper, None);
        assert!(
            refused
                .diagnostic_reason
                .as_deref()
                .is_some_and(|n| n.contains("older than GOAT 2 needs")),
            "{refused:?}"
        );

        let nightly = signed_shared_candidate(&shared, dir.path(), 0, goat2_features());
        let adopted = resolve_packaged_helper(input(), &shared, &FakeInstallerOps::new(None)).await;
        let helper = adopted.helper.expect("GOAT 2 generation shared helper");
        assert_eq!(helper.source, HelperSource::SharedNightly);
        assert_eq!(helper.app, nightly);
    }

    struct FakeBundleMeta {
        cdhash: String,
        team: Option<String>,
        bundle_id: String,
        driver: String,
        valid_seal: bool,
    }

    struct FakeInstallerOps {
        app_team: Option<String>,
        versions: Mutex<HashMap<String, String>>,
        downgrade_override: std::sync::atomic::AtomicBool,
        grants_by_cdhash: Mutex<HashMap<String, HelperGrants>>,
        fail_probe_cdhash: Mutex<Option<String>>,
        copy_tamper: Mutex<bool>,
        busy: std::sync::atomic::AtomicBool,
        become_busy_on_probe: std::sync::atomic::AtomicBool,
    }

    impl FakeInstallerOps {
        fn new(app_team: Option<&str>) -> Self {
            Self {
                app_team: app_team.map(str::to_owned),
                versions: Mutex::new(HashMap::new()),
                downgrade_override: std::sync::atomic::AtomicBool::new(false),
                grants_by_cdhash: Mutex::new(HashMap::new()),
                fail_probe_cdhash: Mutex::new(None),
                copy_tamper: Mutex::new(false),
                busy: std::sync::atomic::AtomicBool::new(false),
                become_busy_on_probe: std::sync::atomic::AtomicBool::new(false),
            }
        }

        fn write_fake_bundle(path: &Path, meta: &FakeBundleMeta) {
            std::fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
            std::fs::write(path.join("Contents/MacOS/GOAT Computer Use"), b"bin").unwrap();
            let text = format!(
                "{}|{}|{}|{}|{}\n",
                meta.cdhash,
                meta.team.as_deref().unwrap_or(""),
                meta.bundle_id,
                meta.driver,
                meta.valid_seal
            );
            std::fs::write(path.join("meta.txt"), text).unwrap();
        }

        fn read_meta(path: &Path) -> Option<FakeBundleMeta> {
            let text = std::fs::read_to_string(path.join("meta.txt")).ok()?;
            let parts: Vec<&str> = text.trim().split('|').collect();
            if parts.len() != 5 {
                return None;
            }
            Some(FakeBundleMeta {
                cdhash: parts[0].to_owned(),
                team: (!parts[1].is_empty()).then(|| parts[1].to_owned()),
                bundle_id: parts[2].to_owned(),
                driver: parts[3].to_owned(),
                valid_seal: parts[4] == "true",
            })
        }
    }

    #[async_trait]
    impl InstallerOps for FakeInstallerOps {
        async fn bundle_version(&self, bundle: &Path) -> Option<String> {
            self.versions
                .lock()
                .unwrap()
                .get(&Self::read_meta(bundle)?.cdhash)
                .cloned()
        }
        fn allow_downgrade(&self) -> bool {
            self.downgrade_override.load(Ordering::SeqCst)
        }

        async fn signature(&self, bundle: &Path) -> Option<CodeSignatureInfo> {
            if bundle.file_name().is_some_and(|n| n == "GOAT 2 (Dev).app") {
                return Some(CodeSignatureInfo {
                    bundle_id: "si.goat.goat2.dev".into(),
                    cdhash: "app001".into(),
                    team_id: self.app_team.clone(),
                });
            }
            let meta = Self::read_meta(bundle)?;
            Some(CodeSignatureInfo {
                bundle_id: meta.bundle_id,
                cdhash: meta.cdhash,
                team_id: meta.team,
            })
        }

        async fn satisfies(&self, bundle: &Path, requirement: &str) -> bool {
            let Some(meta) = Self::read_meta(bundle) else {
                return false;
            };
            let Some(team) = meta.team else {
                return false;
            };
            meta.valid_seal
                && requirement.contains(&format!("\"{team}\""))
                && requirement.contains(&format!("\"{}\"", meta.bundle_id))
        }

        async fn copy_bundle(&self, from: &Path, to: &Path) -> Result<(), String> {
            let Some(mut meta) = Self::read_meta(from) else {
                return Err("source missing".into());
            };
            if *self.copy_tamper.lock().unwrap() {
                meta.valid_seal = false;
            }
            Self::write_fake_bundle(to, &meta);
            Ok(())
        }

        async fn driver_version_ok(&self, bundle: &Path) -> bool {
            Self::read_meta(bundle).is_some_and(|m| m.driver == pin::DRIVER_VERSION)
        }

        async fn same_driver(&self, a: &Path, b: &Path) -> bool {
            match (Self::read_meta(a), Self::read_meta(b)) {
                (Some(ma), Some(mb)) => ma.driver == mb.driver,
                _ => false,
            }
        }

        async fn probe(&self, bundle: &Path, bundle_id: &str) -> Result<(), String> {
            let meta = Self::read_meta(bundle).ok_or_else(|| "missing".to_owned())?;
            if self.become_busy_on_probe.load(Ordering::SeqCst) {
                self.busy.store(true, Ordering::SeqCst);
            }
            if self.fail_probe_cdhash.lock().unwrap().as_deref() == Some(meta.cdhash.as_str()) {
                return Err("probe refused".into());
            }
            if meta.bundle_id != bundle_id {
                return Err("bundle mismatch".into());
            }
            Ok(())
        }

        async fn grants(&self, bundle: &Path, _bundle_id: &str) -> Option<HelperGrants> {
            let meta = Self::read_meta(bundle)?;
            self.grants_by_cdhash
                .lock()
                .unwrap()
                .get(&meta.cdhash)
                .cloned()
        }

        async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf> {
            Some(bundle.join("Contents/MacOS/GOAT Computer Use"))
        }

        fn is_busy(&self) -> bool {
            self.busy.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn version_order_and_floor_are_monotonic_and_symlink_safe() {
        let versions = [
            "0.69.0-goat.1",
            "0.69.0-goat.2",
            "0.69.0-goat.10",
            "0.69.0",
            "0.70.0-goat.1",
        ];
        for pair in versions.windows(2) {
            assert_eq!(
                compare_helper_versions(pair[0], pair[1]),
                Some(std::cmp::Ordering::Less)
            );
        }
        assert_eq!(compare_helper_versions("1.0", "1.0.0"), None);
        let dir = tempfile::tempdir().unwrap();
        write_version_floor(dir.path(), "0.69.0").unwrap();
        write_version_floor(dir.path(), "0.68.0").unwrap();
        assert_eq!(read_version_floor(dir.path()).as_deref(), Some("0.69.0"));
        write_version_floor(dir.path(), "0.70.0").unwrap();
        assert_eq!(read_version_floor(dir.path()).as_deref(), Some("0.70.0"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            let floor = dir.path().join(HELPER_VERSION_FLOOR_FILE);
            assert_eq!(
                std::fs::metadata(&floor).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let target = dir.path().join("target");
            std::fs::write(&target, "untouched").unwrap();
            std::fs::remove_file(&floor).unwrap();
            symlink(&target, &floor).unwrap();
            assert_eq!(read_version_floor(dir.path()), None);
            assert!(write_version_floor(dir.path(), "1.0.0").is_err());
            assert_eq!(std::fs::read_to_string(target).unwrap(), "untouched");
        }
    }

    #[tokio::test]
    async fn floor_refuses_downgrade_with_or_without_active_and_override_preserves_floor() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/helper.app");
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        let make = |hash: &str| FakeBundleMeta {
            cdhash: hash.into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        };
        FakeInstallerOps::write_fake_bundle(&source, &make("gen1aaa"));
        ops.versions
            .lock()
            .unwrap()
            .insert("gen1aaa".into(), "1.0.0".into());
        write_version_floor(&root, "2.0.0").unwrap();
        let input = HelperInstallInput {
            app,
            source: source.clone(),
            root: root.clone(),
            bundle_id: bundle_id.into(),
            busy: false,
        };
        assert!(
            matches!(install_managed_helper(&input, &ops).await, HelperInstallResult::Unusable { message } if message.contains("Refused helper downgrade"))
        );
        let active = root.join(MANAGED_HELPER_APP_NAME);
        FakeInstallerOps::write_fake_bundle(&active, &make("gen2aaa"));
        ops.versions
            .lock()
            .unwrap()
            .insert("gen2aaa".into(), "2.0.0".into());
        assert!(
            matches!(install_managed_helper(&input, &ops).await, HelperInstallResult::Found { path, note: Some(note), .. } if path == active && note.contains("kept existing"))
        );
        ops.downgrade_override.store(true, Ordering::SeqCst);
        assert!(
            matches!(install_managed_helper(&input, &ops).await, HelperInstallResult::Found { path, .. } if path == active)
        );
        assert_eq!(read_version_floor(&root).as_deref(), Some("2.0.0"));
    }

    #[tokio::test]
    async fn ad_hoc_host_uses_bundled_helper_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        let root = dir.path().join("userdata/computer-use-helper");
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen1".into(),
                team: None,
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let ops = FakeInstallerOps::new(None);
        let result = install_managed_helper(
            &HelperInstallInput {
                app,
                source: source.clone(),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                root: root.clone(),
                busy: false,
            },
            &ops,
        )
        .await;
        assert_eq!(
            result,
            HelperInstallResult::Found {
                path: source,
                source: HelperSource::Bundled,
                note: None,
            }
        );
        assert!(!root.exists(), "ad-hoc host creates no managed install dir");
    }

    /// Review r1 P2: where the installer keeps the installed generation (busy, rejected update),
    /// an older generation that lacks GOAT 2's features (its probe fails) gives way to GOAT 2's
    /// bundled helper in place; the installed copy is left untouched.
    // Generation links (`previous` / `rejected`) are symlinks, written only on Unix.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_older_installed_generation_is_never_kept_in_place_of_the_bundled_helper() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        let root = dir.path().join("userdata/computer-use-helper");
        let active = root.join(MANAGED_HELPER_APP_NAME);
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let meta = |cdhash: &str| FakeBundleMeta {
            cdhash: cdhash.into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        };
        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        for (hash, version) in [("old1aaa", "1.0.0"), ("new2bbb", "2.0.0")] {
            ops.versions
                .lock()
                .unwrap()
                .insert(hash.into(), version.into());
        }
        let input = |busy| HelperInstallInput {
            app: app.clone(),
            source: source.clone(),
            bundle_id: bundle_id.into(),
            root: root.clone(),
            busy,
        };
        FakeInstallerOps::write_fake_bundle(&source, &meta("old1aaa"));
        assert_eq!(
            install_managed_helper(&input(false), &ops).await,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );
        // The installed generation is now older than GOAT 2 needs; GOAT 2 ships new2bbb.
        *ops.fail_probe_cdhash.lock().unwrap() = Some("old1aaa".into());
        FakeInstallerOps::write_fake_bundle(&source, &meta("new2bbb"));
        let bundled = |result: HelperInstallResult| match result {
            HelperInstallResult::Found {
                path,
                source: HelperSource::Bundled,
                note: Some(note),
            } => {
                assert_eq!(path, source);
                assert!(note.contains("failed its check (probe refused)"), "{note}");
            }
            other => panic!("expected the bundled helper, got {other:?}"),
        };
        bundled(install_managed_helper(&input(true), &ops).await);
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "old1aaa"
        );
        // A grant-loss rollback leaves the rejected build in generations/ and links it.
        FakeInstallerOps::write_fake_bundle(
            &root
                .join("generations/new2bbb")
                .join(MANAGED_HELPER_APP_NAME),
            &meta("new2bbb"),
        );
        write_generation_link(&root, "rejected", Some("new2bbb")).unwrap();
        assert_eq!(
            read_generation_link(&root, "rejected").as_deref(),
            Some("new2bbb")
        );
        bundled(install_managed_helper(&input(false), &ops).await);
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "old1aaa"
        );
    }

    // Generation links (`previous` / `rejected`) are symlinks, written only on Unix.
    #[cfg(unix)]
    #[tokio::test]
    async fn developer_id_installer_stages_installs_upgrades_and_rolls_back_on_grant_loss() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        let root = dir.path().join("userdata/computer-use-helper");
        let active = root.join(MANAGED_HELPER_APP_NAME);
        let bundle_id = "si.goat.goat2.dev.computer-use";

        // Gen 1: signed by U9ATA49N28, holds both grants.
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen1aaa".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        for (hash, version) in [
            ("gen1aaa", "1.0.0"),
            ("gen2bbb", "2.0.0"),
            ("gen3ccc", "3.0.0"),
        ] {
            ops.versions
                .lock()
                .unwrap()
                .insert(hash.into(), version.into());
        }
        ops.grants_by_cdhash.lock().unwrap().insert(
            "gen1aaa".into(),
            HelperGrants {
                accessibility: true,
                screen_recording: true,
                ..Default::default()
            },
        );

        let input = HelperInstallInput {
            app: app.clone(),
            source: source.clone(),
            bundle_id: bundle_id.into(),
            root: root.clone(),
            busy: false,
        };

        // 1. Fresh install into fixed user-data path.
        let r1 = install_managed_helper(&input, &ops).await;
        assert_eq!(
            r1,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "gen1aaa"
        );

        assert_eq!(read_version_floor(&root).as_deref(), Some("1.0.0"));

        // 2. Gen 2 arrives while busy -> keeps running gen1 without swapping!
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen2bbb".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let r_busy = install_managed_helper(
            &HelperInstallInput {
                busy: true,
                ..input.clone()
            },
            &ops,
        )
        .await;
        assert_eq!(
            r_busy,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "gen1aaa"
        );

        // 3. Gen 2 loses Screen Recording -> automatic rollback to gen1 + marked rejected!
        ops.grants_by_cdhash.lock().unwrap().insert(
            "gen2bbb".into(),
            HelperGrants {
                accessibility: true,
                screen_recording: false,
                ..Default::default()
            },
        );
        let r2 = install_managed_helper(&input, &ops).await;
        match r2 {
            HelperInstallResult::Found {
                path,
                source: src,
                note,
            } => {
                assert_eq!(path, active);
                assert_eq!(src, HelperSource::Installed);
                assert!(note.unwrap().contains("rolled back"));
            }
            other => panic!("expected rollback install, got {other:?}"),
        }
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "gen1aaa"
        );
        assert_eq!(
            read_generation_link(&root, "rejected").as_deref(),
            Some("gen2bbb")
        );

        assert_eq!(read_version_floor(&root).as_deref(), Some("1.0.0"));

        // 4. Subsequent run sees gen2bbb is rejected -> keeps gen1aaa with no re-copy.
        let r3 = install_managed_helper(&input, &ops).await;
        assert_eq!(
            r3,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "gen1aaa"
        );

        // 5. Gen 3 preserves both grants -> upgrades cleanly and clears rejected link!
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen3ccc".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        ops.grants_by_cdhash.lock().unwrap().insert(
            "gen3ccc".into(),
            HelperGrants {
                accessibility: true,
                screen_recording: true,
                ..Default::default()
            },
        );
        let r4 = install_managed_helper(&input, &ops).await;
        assert_eq!(
            r4,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "gen3ccc"
        );
        assert_eq!(read_version_floor(&root).as_deref(), Some("3.0.0"));
        assert_eq!(read_generation_link(&root, "rejected"), None);
        assert_eq!(
            read_generation_link(&root, "previous").as_deref(),
            Some("gen1aaa")
        );
    }

    #[tokio::test]
    async fn installer_cleans_staging_and_falls_back_on_tampered_copy_or_probe_failure() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        let root = dir.path().join("userdata/computer-use-helper");
        let bundle_id = "si.goat.goat2.dev.computer-use";

        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen1aaa".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        *ops.copy_tamper.lock().unwrap() = true;

        let input = HelperInstallInput {
            app,
            source: source.clone(),
            bundle_id: bundle_id.into(),
            root: root.clone(),
            busy: false,
        };
        let r = install_managed_helper(&input, &ops).await;
        match r {
            HelperInstallResult::Found {
                path,
                source: src,
                note,
            } => {
                assert_eq!(path, source);
                assert_eq!(src, HelperSource::Bundled);
                assert!(note.unwrap().contains("signature or driver check"));
            }
            other => panic!("expected bundled fallback, got {other:?}"),
        }
        // No leftover .staging-* directories!
        let leftover: Vec<_> = std::fs::read_dir(root.join("generations"))
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert!(leftover.is_empty(), "leftover staging dirs: {leftover:?}");
    }

    #[tokio::test]
    async fn installer_aborts_swap_if_helper_becomes_busy_during_staging() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        let root = dir.path().join("userdata/computer-use-helper");
        let active = root.join(MANAGED_HELPER_APP_NAME);
        let bundle_id = "si.goat.goat2.dev.computer-use";

        // Install gen1 first.
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen1aaa".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        let input = HelperInstallInput {
            app,
            source: source.clone(),
            bundle_id: bundle_id.into(),
            root: root.clone(),
            busy: false,
        };
        assert_eq!(
            install_managed_helper(&input, &ops).await,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );

        // Gen2 arrives; helper starts mid-staging (during probe) -> swap must abort cleanly!
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "gen2bbb".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: bundle_id.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        ops.become_busy_on_probe.store(true, Ordering::SeqCst);
        let r = install_managed_helper(&input, &ops).await;
        assert_eq!(
            r,
            HelperInstallResult::Found {
                path: active.clone(),
                source: HelperSource::Installed,
                note: None,
            }
        );
        // Active is still gen1aaa and no leftover staging directories remain.
        assert_eq!(
            FakeInstallerOps::read_meta(&active).unwrap().cdhash,
            "gen1aaa"
        );
        let leftover: Vec<_> = std::fs::read_dir(root.join("generations"))
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert!(leftover.is_empty(), "leftover staging dirs: {leftover:?}");
    }

    #[tokio::test]
    async fn installer_refuses_arbitrary_third_party_team_and_ad_hoc_in_strict_or_release_modes() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 (Dev).app");
        let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
        let root = dir.path().join("userdata/computer-use-helper");

        // 1. Arbitrary third-party team on host app is refused even if helper matches that evil team.
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "evil1".into(),
                team: Some("EVIL123456".into()),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let evil_ops = FakeInstallerOps::new(Some("EVIL123456"));
        let res = install_managed_helper(
            &HelperInstallInput {
                app: app.clone(),
                source: source.clone(),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                root: root.clone(),
                busy: false,
            },
            &evil_ops,
        )
        .await;
        assert!(
            matches!(res, HelperInstallResult::Unusable { .. }),
            "{res:?}"
        );

        // 2. Ad-hoc dev host app with a bundled source helper carrying an arbitrary third-party team is refused.
        let adhoc_ops = FakeInstallerOps::new(None);
        let res = install_managed_helper(
            &HelperInstallInput {
                app: app.clone(),
                source: source.clone(),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                root: root.clone(),
                busy: false,
            },
            &adhoc_ops,
        )
        .await;
        assert!(
            matches!(res, HelperInstallResult::Unusable { .. }),
            "{res:?}"
        );

        // 3. Non-dev (release/nightly) ad-hoc helper is ALWAYS refused, even under an ad-hoc host.
        for non_dev_helper in [
            "si.goat.goat2.computer-use",
            "si.goat.goat2.nightly.computer-use",
        ] {
            FakeInstallerOps::write_fake_bundle(
                &source,
                &FakeBundleMeta {
                    cdhash: "adhocrel".into(),
                    team: None,
                    bundle_id: non_dev_helper.into(),
                    driver: pin::DRIVER_VERSION.into(),
                    valid_seal: true,
                },
            );
            let res = install_managed_helper(
                &HelperInstallInput {
                    app: app.clone(),
                    source: source.clone(),
                    bundle_id: non_dev_helper.into(),
                    root: root.clone(),
                    busy: false,
                },
                &adhoc_ops,
            )
            .await;
            assert!(
                matches!(res, HelperInstallResult::Unusable { .. }),
                "{non_dev_helper}: {res:?}"
            );
        }

        // 4. Dev signed mode (host signed with U9ATA49N28) REFUSES an ad-hoc bundled dev helper!
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "adhocdev".into(),
                team: None,
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let signed_dev_ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
        let res = install_managed_helper(
            &HelperInstallInput {
                app: app.clone(),
                source: source.clone(),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                root: root.clone(),
                busy: false,
            },
            &signed_dev_ops,
        )
        .await;
        assert!(
            matches!(res, HelperInstallResult::Unusable { .. }),
            "{res:?}"
        );

        // 5. Release app signed with U9ATA49N28 REFUSES a `.dev` helper even if U9ATA49N28-signed!
        let release_app = dir.path().join("GOAT 2.app");
        FakeInstallerOps::write_fake_bundle(
            &release_app,
            &FakeBundleMeta {
                cdhash: "relapp01".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: "si.goat.goat2".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "signeddev".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let res = install_managed_helper(
            &HelperInstallInput {
                app: release_app,
                source: source.clone(),
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                root: root.clone(),
                busy: false,
            },
            &signed_dev_ops,
        )
        .await;
        assert!(
            matches!(res, HelperInstallResult::Unusable { .. }),
            "{res:?}"
        );

        // 6. A helper bundle ID masquerading as the host app is REFUSED.
        let fake_host = dir.path().join("FakeHost.app");
        FakeInstallerOps::write_fake_bundle(
            &fake_host,
            &FakeBundleMeta {
                cdhash: "fakehost01".into(),
                team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
                bundle_id: "si.goat.goat2.computer-use".into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let res = install_managed_helper(
            &HelperInstallInput {
                app: fake_host,
                source,
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                root,
                busy: false,
            },
            &signed_dev_ops,
        )
        .await;
        assert!(
            matches!(res, HelperInstallResult::Unusable { .. }),
            "{res:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_grants_captures_full_fields_and_bounded_stderr_diagnostics() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("fake-grants-helper");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        super::super::test_script::write_fake_executable(
            &exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, sys
sys.stderr.write("grant-probe: accessibility settled after 2 reads\n")
sys.stderr.write("grant-probe: inputMonitoring=false\n")
sys.stderr.flush()
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
line = sys.stdin.readline()
req = json.loads(line)
sys.stdout.write(json.dumps({{
    "id": req["id"],
    "result": {{
        "accessibility": True,
        "screenRecording": True,
        "inputMonitoring": False,
        "settled": True,
        "waitedMs": 45,
        "accessibilityReads": 2,
        "screenRecordingReads": 1,
    }}
}}) + "\n")
sys.stdout.flush()
"#,
                bundle_id = bundle_id,
            ),
        );
        let app = HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::Bundled,
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let grants = probe_grants(&app, false, deadline)
            .await
            .expect("probe_grants succeeds");
        assert!(grants.accessibility);
        assert!(grants.screen_recording);
        assert_eq!(grants.input_monitoring, Some(false));
        assert_eq!(grants.settled, Some(true));
        assert_eq!(grants.waited_ms, Some(45));
        assert_eq!(grants.accessibility_reads, Some(2));
        assert_eq!(grants.screen_recording_reads, Some(1));
        let stderr = grants
            .stderr_diagnostics
            .as_deref()
            .expect("stderr diagnostics captured");
        assert!(
            stderr.contains("accessibility settled after 2 reads"),
            "{stderr}"
        );
        assert!(stderr.contains("inputMonitoring=false"), "{stderr}");
    }

    /// Review r1 P2: a helper older than GOAT 2 needs gets no permissions request at all, so
    /// `prompt` never puts up macOS prompts for a helper GOAT 2 refuses to run.
    #[cfg(unix)]
    #[tokio::test]
    async fn probe_grants_sends_nothing_to_an_older_helper_generation() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("fake-goat1-grants-helper");
        let log = dir.path().join("requests.log");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        super::super::test_script::write_fake_executable(
            &exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, sys
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "frames", "captureCheck", "sessions"]}}) + "\n")
sys.stdout.flush()
for line in sys.stdin:
    with open({log:?}, "a") as f:
        f.write(line)
"#,
                log = log.display().to_string(),
            ),
        );
        let app = HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::SharedNightly,
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let err = probe_grants(&app, true, deadline)
            .await
            .expect_err("an older helper generation is refused");
        assert!(
            matches!(&err, HelperProbeError::InvalidHello(why) if why.contains("older than GOAT 2 needs")),
            "{err:?}"
        );
        let logged = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(logged.is_empty(), "no request may reach it: {logged}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_hello_and_grants_include_stderr_diagnostics_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("failing-helper");
        super::super::test_script::write_fake_executable(
            &exe,
            "#!/bin/sh\necho 'tcc-read-error: dyld missing symbol' >&2\nexit 1\n",
        );

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let err_hello = probe_hello(&exe, "si.goat.goat2.dev.computer-use", deadline)
            .await
            .expect_err("failing helper must error");
        assert!(
            matches!(err_hello, HelperProbeError::Closed { stderr: Some(_) }),
            "{err_hello:?}"
        );
        assert!(
            err_hello
                .to_string()
                .contains("tcc-read-error: dyld missing symbol"),
            "{err_hello}"
        );

        let app = HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: "si.goat.goat2.dev.computer-use".to_owned(),
            source: HelperSource::Bundled,
        };
        let err_grants = probe_grants(&app, false, deadline)
            .await
            .expect_err("failing helper must error on grants");
        assert!(
            matches!(err_grants, HelperProbeError::Closed { stderr: Some(_) }),
            "{err_grants:?}"
        );
        assert!(
            err_grants
                .to_string()
                .contains("tcc-read-error: dyld missing symbol"),
            "{err_grants}"
        );
    }
}
