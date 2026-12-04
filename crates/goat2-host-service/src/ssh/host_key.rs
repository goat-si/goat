//! Host keys for Add a machine: check a host against the person's known_hosts, collect an unknown key without
//! signing in, fingerprint it, and check key sign-in.
//!
//! Adapted from GOAT 1 `packages/ssh/src/probeOptions.ts:8-24` (read-only option floor), `packages/ssh/src/preflight.ts:
//! 214-247` (StrictHostKeyChecking=yes with no auth, changed vs unknown key) and `packages/ssh/src/hostKey.ts:74-134`
//! (disposable known_hosts, accept-new, no auth, exactly one line for the expected name) @ 916b5ccc1b2. Jump hosts keep
//! the person's own trust: these options reach only the final hop's ssh.

use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use sha2::{Digest as _, Sha256};
use tokio::process::Command;

use super::config_hosts::{ResolvedSsh, parse_ssh_g};
use super::destination::SshDestination;
use super::host_prepare::{SshExecOutput, SshTransportError, redact_sensitive};

/// Bounded wait for one probe (connect timeout is 10 s inside ssh).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// Runs `ssh` with arguments, stdin closed, output captured. Injectable for tests.
#[async_trait]
pub trait SshRunner: Send + Sync + 'static {
    async fn ssh(
        &self,
        args: Vec<String>,
        timeout: Duration,
    ) -> Result<SshExecOutput, SshTransportError>;
}

/// The system `ssh` (OpenSSH), spawned under the spawn lock.
#[derive(Debug, Clone, Default)]
pub struct ProcessSshRunner;

#[async_trait]
impl SshRunner for ProcessSshRunner {
    async fn ssh(
        &self,
        args: Vec<String>,
        timeout: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        let mut cmd = Command::new("ssh");
        cmd.args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            .map_err(|e| SshTransportError::Io(format!("failed to start ssh: {e}")))?;
        let out = tokio::time::timeout(timeout, child.wait_with_output())
            .await
            .map_err(|_| {
                SshTransportError::TimedOut(format!("ssh did not answer in {}s", timeout.as_secs()))
            })?
            .map_err(|e| SshTransportError::Io(format!("ssh wait failed: {e}")))?;
        Ok(SshExecOutput {
            exit_code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

/// The read-only floor for every probe: no TTY, no prompts, no forwarding, no shared master, no remote or local
/// command from the config, a short connect timeout.
pub const PROBE_FLOOR: [&str; 21] = [
    "-T",
    "-o",
    "BatchMode=yes",
    "-o",
    "UpdateHostKeys=no",
    "-o",
    "ControlMaster=no",
    "-o",
    "ControlPath=none",
    "-o",
    "PermitLocalCommand=no",
    "-o",
    "RemoteCommand=none",
    "-o",
    "ClearAllForwardings=yes",
    "-o",
    "ForwardAgent=no",
    "-o",
    "ForwardX11=no",
    "-o",
    "ConnectTimeout=10",
];

#[cfg(windows)]
const NULL_FILE: &str = "NUL";
#[cfg(not(windows))]
const NULL_FILE: &str = "/dev/null";

/// `[-p port] -- <ssh argument>`.
pub fn destination_args(dest: &SshDestination) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(port) = dest.port {
        args.push("-p".into());
        args.push(port.to_string());
    }
    args.push("--".into());
    args.push(dest.ssh_argument());
    args
}

fn with_floor(options: &[&str], dest_args: Vec<String>) -> Vec<String> {
    let mut args: Vec<String> = PROBE_FLOOR.iter().map(|s| (*s).to_owned()).collect();
    for o in options {
        args.push("-o".into());
        args.push((*o).to_owned());
    }
    args.extend(dest_args);
    args.push("true".into());
    args
}

/// What `ssh -G` resolves for a destination (held in memory, never printed).
pub async fn resolve(
    runner: &dyn SshRunner,
    dest_args: Vec<String>,
) -> Result<ResolvedSsh, String> {
    let mut args = vec!["-G".to_owned()];
    args.extend(dest_args);
    let out = runner
        .ssh(args, PROBE_TIMEOUT)
        .await
        .map_err(|e| e.to_string())?;
    if out.exit_code != 0 {
        return Err("ssh could not read this host's settings from ~/.ssh/config.".into());
    }
    let resolved = parse_ssh_g(&out.stdout);
    if resolved.hostname.is_empty() {
        return Err("ssh could not read this host's settings from ~/.ssh/config.".into());
    }
    Ok(resolved)
}

/// The host-key state against the person's own known_hosts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyState {
    /// ssh accepted the key (sign-in is checked separately).
    Trusted,
    /// No key for this host in known_hosts.
    Unknown,
    /// known_hosts holds a different key.
    Changed,
    /// No SSH answer; the sentence says why.
    Unreachable(String),
}

fn first_line(stderr: &str) -> String {
    let line = stderr
        .lines()
        .map(str::trim)
        .find(|l| {
            !l.is_empty() && !l.starts_with("Warning: Permanently added") && !l.starts_with("**")
        })
        .unwrap_or("ssh gave no reason");
    let line = redact_sensitive(line, None);
    line.chars().take(300).collect()
}

/// Classifies an ssh run made with StrictHostKeyChecking=yes and no authentication.
pub fn classify_probe(out: &SshExecOutput) -> HostKeyState {
    let e = &out.stderr;
    if e.contains("IDENTIFICATION HAS CHANGED")
        || e.contains("Offending ")
        || e.contains("has changed and you have requested strict")
    {
        return HostKeyState::Changed;
    }
    if e.contains("host key is known for") || e.contains("Host key verification failed") {
        return HostKeyState::Unknown;
    }
    if out.exit_code == 0
        || e.contains("Permission denied")
        || e.contains("Too many authentication failures")
        || e.contains("No more authentication methods")
    {
        return HostKeyState::Trusted;
    }
    HostKeyState::Unreachable(first_line(e))
}

/// Checks the host key without signing in.
pub async fn probe_host_key(runner: &dyn SshRunner, dest_args: Vec<String>) -> HostKeyState {
    let args = with_floor(
        &["StrictHostKeyChecking=yes", "PreferredAuthentications=none"],
        dest_args,
    );
    match runner.ssh(args, PROBE_TIMEOUT).await {
        Ok(out) => classify_probe(&out),
        Err(e) => HostKeyState::Unreachable(e.to_string()),
    }
}

/// A key collected for review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedKey {
    pub algorithm: String,
    pub key_base64: String,
}

impl CollectedKey {
    /// `SHA256:<unpadded base64>`, as `ssh-keygen -l -E sha256` prints it.
    pub fn fingerprint(&self) -> Option<String> {
        fingerprint(&self.key_base64)
    }
}

/// `SHA256:<unpadded base64 of sha256(key blob)>`, or None for a blob that is not base64.
pub fn fingerprint(key_base64: &str) -> Option<String> {
    let blob = base64::engine::general_purpose::STANDARD
        .decode(key_base64)
        .ok()?;
    let digest = Sha256::digest(&blob);
    Some(format!(
        "SHA256:{}",
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(digest)
    ))
}

const KEY_TYPES: [&str; 7] = [
    "ssh-ed25519",
    "ssh-rsa",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "sk-ssh-ed25519@openssh.com",
    "sk-ecdsa-sha2-nistp256@openssh.com",
];

/// The one key line for `expected_name` in a disposable known_hosts, or an error when there is none or more than one
/// (a second name means ssh also wrote a jump host or an address it should not have).
pub fn read_collected(text: &str, expected_name: &str) -> Result<CollectedKey, String> {
    let mut found = Vec::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let mut parts = line.split_whitespace();
        let (Some(names), Some(algorithm), Some(key)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err("ssh wrote a host key GOAT cannot read.".into());
        };
        if !names.split(',').any(|n| n == expected_name) {
            return Err(
                "ssh offered a key for another host name; check this host's ~/.ssh/config.".into(),
            );
        }
        if !KEY_TYPES.contains(&algorithm) || fingerprint(key).is_none() {
            return Err("ssh wrote a host key GOAT cannot read.".into());
        }
        found.push(CollectedKey {
            algorithm: algorithm.to_owned(),
            key_base64: key.to_owned(),
        });
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err("The host did not show a host key.".into()),
        _ => Err("The host showed more than one host key; GOAT pins exactly one.".into()),
    }
}

/// Collects the key the host presents into `scratch_dir/known_hosts` (a fresh, private folder the caller owns)
/// without signing in, and returns the one line for `expected_name`.
pub async fn collect_host_key(
    runner: &dyn SshRunner,
    dest_args: Vec<String>,
    scratch_dir: &Path,
    expected_name: &str,
) -> Result<CollectedKey, String> {
    let file = scratch_dir.join("known_hosts");
    write_private(&file, "")?;
    let path = file.to_string_lossy();
    if path.contains('"') || path.contains('%') {
        return Err("GOAT's data folder path cannot be passed to ssh.".into());
    }
    let user_known = format!("UserKnownHostsFile=\"{path}\"");
    let global = format!("GlobalKnownHostsFile={NULL_FILE}");
    let args = with_floor(
        &[
            "StrictHostKeyChecking=accept-new",
            &user_known,
            &global,
            "HashKnownHosts=no",
            "CheckHostIP=no",
            "PreferredAuthentications=none",
        ],
        dest_args,
    );
    let out = runner
        .ssh(args, PROBE_TIMEOUT)
        .await
        .map_err(|e| e.to_string())?;
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    if text.trim().is_empty() {
        return Err(match classify_probe(&out) {
            HostKeyState::Unreachable(why) => why,
            _ => "The host did not show a host key.".into(),
        });
    }
    read_collected(&text, expected_name)
}

/// Whether ssh can sign in with this computer's keys or ssh-agent (BatchMode: never a password prompt).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignIn {
    Ok,
    Refused,
    HostKey(HostKeyState),
    Unreachable(String),
}

pub async fn check_sign_in(runner: &dyn SshRunner, alias: &str) -> SignIn {
    let args = with_floor(
        &["StrictHostKeyChecking=yes"],
        vec!["--".into(), alias.to_owned()],
    );
    let out = match runner.ssh(args, PROBE_TIMEOUT).await {
        Ok(out) => out,
        Err(e) => return SignIn::Unreachable(e.to_string()),
    };
    if out.exit_code == 0 {
        return SignIn::Ok;
    }
    match classify_probe(&out) {
        HostKeyState::Trusted => SignIn::Refused,
        HostKeyState::Unreachable(why) => SignIn::Unreachable(why),
        other => SignIn::HostKey(other),
    }
}

/// Writes a file only its owner can read, replacing it atomically.
pub fn write_private(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| format!("could not write {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("could not protect {}: {e}", path.display()))?;
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("could not write {}: {e}", path.display()))
}

#[cfg(test)]
#[path = "host_key_tests.rs"]
mod tests;
