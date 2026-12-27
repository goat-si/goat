//! Host keys for Add a machine: check a host against the person's known_hosts, collect an unknown key without
//! signing in, fingerprint it, and check key sign-in.
//!
//! Adapted from GOAT 1 `packages/ssh/src/probeOptions.ts:8-24` (read-only option floor), `packages/ssh/src/preflight.ts:
//! 214-247` (StrictHostKeyChecking=yes with no auth, changed vs unknown key) and `packages/ssh/src/hostKey.ts:74-134`
//! (disposable known_hosts, accept-new, no auth, exactly one line for the expected name) @ 916b5ccc1b2. Jump hosts keep
//! the person's own trust: these options reach only the final hop's ssh.

use std::path::{Path, PathBuf};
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

/// Where GOAT looks for the OpenSSH client.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum OpenSshClient {
    /// This computer ([openssh_program]).
    #[default]
    System,
    /// The Windows rule against the given Windows system folder, on any platform (tests).
    WindowsSystemDir(PathBuf),
}

impl OpenSshClient {
    /// The program to start for `name` (`ssh`, `scp`).
    pub fn program(&self, name: &str) -> Result<PathBuf, SshTransportError> {
        match self {
            Self::System => openssh_program(name),
            Self::WindowsSystemDir(dir) => windows_openssh_program(Some(dir), name),
        }
    }
}

/// What a person must do when Windows OpenSSH is missing.
const OPENSSH_CLIENT_MISSING: &str = "GOAT reaches machines over SSH with Windows' own OpenSSH Client, and it is not installed. Add it in Settings > System > Optional features (OpenSSH Client), or run as administrator: Add-WindowsCapability -Online -Name OpenSSH.Client~~~~0.0.1.0";

/// The OpenSSH client program GOAT starts (`ssh`, `scp`).
///
/// On Windows only Windows OpenSSH, `<system folder>\OpenSSH\<name>.exe`, where the system folder comes from the OS
/// (`GetSystemDirectoryW`), never from `SystemRoot`, `windir` or PATH, which whoever starts GOAT controls; a fake
/// ssh there could answer `ssh -G` and skip the pin. GOAT's pin settings are Windows paths and `NUL`, and Git for
/// Windows' MSYS ssh (first on PATH in Git Bash) refuses the quoted paths ("invalid quotes") and reads absolute `C:\`
/// Include paths as relative to ~/.ssh, so there is no fallback: without Windows OpenSSH this fails closed with
/// [SshTransportError::ClientMissing]. Elsewhere `name` is looked up on PATH.
pub fn openssh_program(name: &str) -> Result<PathBuf, SshTransportError> {
    #[cfg(windows)]
    {
        windows_openssh_program(windows_system_dir().as_deref(), name)
    }
    #[cfg(not(windows))]
    goat2_engine_api::vault_fence::program::system(name)
        .map_err(|error| SshTransportError::Io(error.to_string()))
}

/// The Windows rule: `<system folder>\OpenSSH\<name>.exe` when it is a file, otherwise
/// [SshTransportError::ClientMissing].
pub fn windows_openssh_program(
    system_dir: Option<&Path>,
    name: &str,
) -> Result<PathBuf, SshTransportError> {
    system_dir
        .map(|d| d.join("OpenSSH").join(format!("{name}.exe")))
        .filter(|p| p.is_file())
        .ok_or_else(|| SshTransportError::ClientMissing(OPENSSH_CLIENT_MISSING.to_owned()))
}

/// The Windows system folder (`C:\Windows\System32`) as the OS reports it.
#[cfg(windows)]
fn windows_system_dir() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt as _;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = vec![0u16; 260];
    loop {
        let size = u32::try_from(buf.len()).ok()?;
        // SAFETY: the buffer is valid for `size` u16s; the call writes at most that many.
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), size) } as usize;
        if n == 0 {
            return None;
        }
        if n < buf.len() {
            buf.truncate(n);
            return Some(PathBuf::from(std::ffi::OsString::from_wide(&buf)));
        }
        // Too small: n is the size needed, terminator included.
        buf.resize(n, 0);
    }
}

/// Validated `SSH_ASKPASS` (and optional FIDO2/U2F `-sk` `SecurityKeyProvider`) configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshAskpassConfig {
    program: PathBuf,
    security_key_provider: Option<PathBuf>,
}

impl SshAskpassConfig {
    /// Validates an `SSH_ASKPASS` program path/command.
    ///
    /// Rejects empty/whitespace-only strings, control characters (NUL/CR/LF/tabs), and leading
    /// dashes while allowing internal spaces (e.g. `C:\Program Files\...`).
    pub fn new(program: impl AsRef<str>) -> Result<Self, String> {
        let program = validate_askpass_program(program.as_ref())?;
        Ok(Self {
            program,
            security_key_provider: None,
        })
    }

    /// Attaches a validated OpenSSH `SecurityKeyProvider` path for hardware FIDO2/U2F (`-sk`) keys.
    pub fn with_security_key_provider(mut self, provider: impl AsRef<str>) -> Result<Self, String> {
        self.security_key_provider = Some(validate_security_key_provider(provider.as_ref())?);
        Ok(self)
    }

    /// The validated `SSH_ASKPASS` program path.
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Optional validated `SecurityKeyProvider` path for `-sk` hardware keys.
    pub fn security_key_provider(&self) -> Option<&Path> {
        self.security_key_provider.as_deref()
    }

    /// The quoted OpenSSH `-o` option value for `SecurityKeyProvider`, when configured.
    pub(crate) fn security_key_provider_option(&self) -> Option<String> {
        self.security_key_provider
            .as_ref()
            .map(|p| format!("SecurityKeyProvider=\"{}\"", p.display()))
    }
}

/// How OpenSSH handles key-passphrase and hardware FIDO2/U2F (`-sk`) confirmation prompts.
///
/// Defaults to [`Self::BatchOnly`] (`BatchMode=yes`) so background probes and unattended transports
/// remain strictly fail-closed and never prompt or hang on stdin.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SshAuthMode {
    /// Strict non-interactive mode (`BatchMode=yes`, `SSH_ASKPASS_REQUIRE=never`).
    #[default]
    BatchOnly,
    /// Opt-in hardware-key (`-sk`) and passphrase authentication delegated strictly to a validated
    /// `SSH_ASKPASS` helper (`BatchMode=no`, `PasswordAuthentication=no`,
    /// `KbdInteractiveAuthentication=no`, `NumberOfPasswordPrompts=0`, `SSH_ASKPASS_REQUIRE=force`).
    /// Never reads from stdin or `/dev/tty`.
    Askpass(SshAskpassConfig),
}

impl SshAuthMode {
    /// Explicit validated opt-in to an `SSH_ASKPASS` helper.
    pub fn askpass(program: impl AsRef<str>) -> Result<Self, String> {
        Ok(Self::Askpass(SshAskpassConfig::new(program)?))
    }

    /// Explicit validated opt-in to an `SSH_ASKPASS` helper with an explicit `-sk`
    /// `SecurityKeyProvider` middleware path.
    pub fn askpass_with_sk_provider(
        program: impl AsRef<str>,
        provider: impl AsRef<str>,
    ) -> Result<Self, String> {
        Ok(Self::Askpass(
            SshAskpassConfig::new(program)?.with_security_key_provider(provider)?,
        ))
    }

    /// Detects askpass configuration from the process environment (`SSH_ASKPASS`,
    /// `SSH_ASKPASS_REQUIRE`, and optional `SSH_SK_PROVIDER`), failing closed to
    /// [`Self::BatchOnly`] whenever askpass is absent, disabled (`SSH_ASKPASS_REQUIRE=never`), or
    /// invalid.
    pub fn from_env() -> Self {
        Self::from_env_lookup(|key| std::env::var(key).ok())
    }

    /// Pure testable variant of [`Self::from_env`] using a caller-provided env lookup.
    pub fn from_env_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        if lookup("SSH_ASKPASS_REQUIRE")
            .as_deref()
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("never"))
        {
            return Self::BatchOnly;
        }
        let Some(raw_program) = lookup("SSH_ASKPASS") else {
            return Self::BatchOnly;
        };
        let Ok(mut cfg) = SshAskpassConfig::new(&raw_program) else {
            return Self::BatchOnly;
        };
        if let Some(raw_provider) = lookup("SSH_SK_PROVIDER")
            && !raw_provider.trim().is_empty()
        {
            match cfg.with_security_key_provider(&raw_provider) {
                Ok(updated) => cfg = updated,
                // Fail closed if an explicitly configured provider path is malformed/unsafe.
                Err(_) => return Self::BatchOnly,
            }
        }
        Self::Askpass(cfg)
    }
}

fn validate_askpass_program(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("SSH_ASKPASS helper path must not be empty.".into());
    }
    if raw.chars().any(char::is_control) {
        return Err("SSH_ASKPASS helper path must not contain control characters.".into());
    }
    if trimmed.starts_with('-') {
        return Err("SSH_ASKPASS helper path must not start with '-'.".into());
    }
    Ok(PathBuf::from(trimmed))
}

fn validate_security_key_provider(raw: &str) -> Result<PathBuf, String> {
    let path = validate_askpass_program(raw)?;
    let text = path.to_string_lossy();
    if text.contains('"') || text.contains('%') || text.ends_with('\\') {
        return Err(
            "SSH SecurityKeyProvider path contains characters forbidden in OpenSSH options.".into(),
        );
    }
    Ok(path)
}

/// Iterates over OpenSSH `-o <option>` values appearing strictly before the `--` separator.
fn ssh_dash_o_options(args: &[String]) -> impl Iterator<Item = &str> {
    let option_slice = match args.iter().position(|a| a == "--") {
        Some(idx) => &args[..idx],
        None => args,
    };
    let mut i = 0usize;
    std::iter::from_fn(move || {
        while i < option_slice.len() {
            let arg = option_slice[i].as_str();
            if arg == "-o" {
                i += 1;
                if i < option_slice.len() {
                    let val = option_slice[i].as_str();
                    i += 1;
                    return Some(val);
                }
                return None;
            }
            if let Some(inline) = arg.strip_prefix("-o")
                && !inline.is_empty()
            {
                i += 1;
                return Some(inline);
            }
            i += 1;
        }
        None
    })
}

/// Whether `args` invokes an active `ProxyCommand` jump hop (as opposed to `none` or absent)
/// before the `--` separator.
fn has_active_proxy_command(args: &[String]) -> bool {
    ssh_dash_o_options(args)
        .any(|opt| opt.starts_with("ProxyCommand=") && opt != "ProxyCommand=none")
}

/// Decides whether the spawned OpenSSH process should receive the configured `SSH_ASKPASS`
/// environment (`SSH_ASKPASS` + `SSH_ASKPASS_REQUIRE=force`) or have askpass scrubbed
/// (`SSH_ASKPASS=""` + `SSH_ASKPASS_REQUIRE=never`).
///
/// Rules:
/// - [`SshAuthMode::BatchOnly`] always scrubs askpass.
/// - Config-only `ssh -G` runs always scrub askpass.
/// - Non-auth final-hop probes (`BatchMode=yes` / `PreferredAuthentications=none` before `--`)
///   scrub askpass unless an active `ProxyCommand=` jump hop is present, in which case the jump
///   hop needs `SSH_ASKPASS` to authenticate while the final hop stays non-interactive.
pub fn should_use_askpass_env(auth_mode: &SshAuthMode, args: &[String]) -> bool {
    let SshAuthMode::Askpass(_) = auth_mode else {
        return false;
    };
    if args.first().map(String::as_str) == Some("-G") {
        return false;
    }
    let non_interactive_final_hop = ssh_dash_o_options(args)
        .any(|opt| opt == "BatchMode=yes" || opt == "PreferredAuthentications=none");
    if non_interactive_final_hop && !has_active_proxy_command(args) {
        return false;
    }
    true
}

/// Applies the fail-closed or askpass environment policy to a spawned OpenSSH `Command`.
pub(crate) fn apply_auth_env(cmd: &mut Command, auth_mode: &SshAuthMode, args: &[String]) {
    if should_use_askpass_env(auth_mode, args)
        && let SshAuthMode::Askpass(cfg) = auth_mode
    {
        cmd.env("SSH_ASKPASS", cfg.program())
            .env("SSH_ASKPASS_REQUIRE", "force");
    } else {
        cmd.env("SSH_ASKPASS", "")
            .env("SSH_ASKPASS_REQUIRE", "never");
    }
}

/// Start ssh or scp, already set up. Files that ~/.ssh/config includes can name commands, and agents can write some of them, so
/// with a Vault fence it runs behind it. It then sees `private_folder`, which other agents do not. GOAT's password prompt does not work there, because it comes from the host.
pub(crate) async fn start_ssh(
    cmd: &mut Command,
    auth_mode: &SshAuthMode,
    args: &[String],
    private_folder: Option<&std::path::Path>,
) -> std::io::Result<tokio::process::Child> {
    let is_on = goat2_engine_api::vault_fence::installed().is_some();
    if is_on && should_use_askpass_env(auth_mode, args) {
        return Err(std::io::Error::other(
            "GOAT cannot ask for an SSH password while the Vault fence is on. Use a key, or turn the fence off for this step",
        ));
    }
    match private_folder {
        Some(folder) => goat2_host_kit::fenced_start::spawn_behind_fence_with(cmd, folder).await,
        None => goat2_host_kit::fenced_start::spawn_behind_fence(cmd).await,
    }
}

/// Runs `ssh` with arguments, stdin closed, output captured. Injectable for tests.
#[async_trait]
pub trait SshRunner: Send + Sync + 'static {
    async fn ssh(
        &self,
        args: Vec<String>,
        timeout: Duration,
    ) -> Result<SshExecOutput, SshTransportError>;

    /// The ssh program a flattened jump route starts for each hop ([jump_options]).
    fn ssh_program(&self) -> Result<PathBuf, SshTransportError> {
        openssh_program("ssh")
    }

    /// Authentication prompt policy for sign-in and jump hops (defaults to strict `BatchOnly`).
    fn auth_mode(&self) -> SshAuthMode {
        SshAuthMode::BatchOnly
    }
}

/// The system `ssh` (OpenSSH), spawned under the spawn lock.
#[derive(Debug, Clone, Default)]
pub struct ProcessSshRunner {
    /// Where the ssh program is found.
    pub client: OpenSshClient,
    /// The home whose GOAT files are secured before each start ([crate::ssh::pin::secure_all]); None: the person's.
    pub home: Option<PathBuf>,
    /// Authentication prompt policy (defaults to strict [`SshAuthMode::BatchOnly`]).
    pub auth_mode: SshAuthMode,
}

#[async_trait]
impl SshRunner for ProcessSshRunner {
    async fn ssh(
        &self,
        args: Vec<String>,
        timeout: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        crate::ssh::pin::secure_all_in(self.home.as_deref()).map_err(SshTransportError::Io)?;
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut cmd = Command::new(self.client.program("ssh")?);
        cmd.no_console_window();
        apply_auth_env(&mut cmd, &self.auth_mode, &args);
        cmd.args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let child = start_ssh(&mut cmd, &self.auth_mode, &args, None)
            .await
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

    fn ssh_program(&self) -> Result<PathBuf, SshTransportError> {
        self.client.program("ssh")
    }

    fn auth_mode(&self) -> SshAuthMode {
        self.auth_mode.clone()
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

/// Builds the hardened OpenSSH probe/auth floor for `auth_mode`.
///
/// - [`SshAuthMode::BatchOnly`] emits the exact [`PROBE_FLOOR`] (`BatchMode=yes`).
/// - [`SshAuthMode::Askpass`] emits `BatchMode=no` paired with `PasswordAuthentication=no`,
///   `KbdInteractiveAuthentication=no`, and `NumberOfPasswordPrompts=0` (plus an optional quoted
///   `SecurityKeyProvider`), keeping every other hardening option from [`PROBE_FLOOR`] intact so
///   FIDO2/U2F (`-sk`) keys and `SSH_ASKPASS` helpers work without ever prompting for passwords or
///   reading stdin.
pub fn probe_floor_args(auth_mode: &SshAuthMode) -> Vec<String> {
    match auth_mode {
        SshAuthMode::BatchOnly => PROBE_FLOOR.iter().map(|s| (*s).to_owned()).collect(),
        SshAuthMode::Askpass(cfg) => {
            let mut args: Vec<String> = [
                "-T",
                "-o",
                "BatchMode=no",
                "-o",
                "PasswordAuthentication=no",
                "-o",
                "KbdInteractiveAuthentication=no",
                "-o",
                "NumberOfPasswordPrompts=0",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect();
            args.extend(PROBE_FLOOR[3..].iter().map(|s| (*s).to_owned()));
            if let Some(sk_opt) = cfg.security_key_provider_option() {
                args.push("-o".into());
                args.push(sk_opt);
            }
            args
        }
    }
}

/// The file ssh reads as "no known hosts" on this platform.
#[cfg(windows)]
pub const NULL_FILE: &str = "NUL";
/// The file ssh reads as "no known hosts" on this platform.
#[cfg(not(windows))]
pub const NULL_FILE: &str = "/dev/null";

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

/// What the host-key probe and the sign-in check run on the host: nothing, successfully. sh, cmd.exe and PowerShell (the
/// default shells of OpenSSH hosts) all know `exit 0`. `true` is no command in cmd.exe or PowerShell, so a Windows host
/// that accepted the key answered 1 and read as unreachable (goat2-releases#3).
const NOOP_COMMAND: &str = "exit 0";

fn with_floor(options: &[&str], extra: &[String], dest_args: Vec<String>) -> Vec<String> {
    with_floor_for(&SshAuthMode::BatchOnly, options, extra, dest_args)
}

fn with_floor_for(
    auth_mode: &SshAuthMode,
    options: &[&str],
    extra: &[String],
    dest_args: Vec<String>,
) -> Vec<String> {
    let mut args = probe_floor_args(auth_mode);
    for o in options {
        args.push("-o".into());
        args.push((*o).to_owned());
    }
    args.extend(extra.iter().cloned());
    args.extend(dest_args);
    args.push(NOOP_COMMAND.into());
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
            !l.is_empty() && !l.starts_with("**") && !super::host_prepare::is_ssh_client_notice(l)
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
pub async fn probe_host_key(
    runner: &dyn SshRunner,
    extra: &[String],
    dest_args: Vec<String>,
) -> HostKeyState {
    let args = with_floor(
        &["StrictHostKeyChecking=yes", "PreferredAuthentications=none"],
        extra,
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
    extra: &[String],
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
        extra,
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

pub async fn check_sign_in(runner: &dyn SshRunner, extra: &[String], alias: &str) -> SignIn {
    let auth_mode = runner.auth_mode();
    let args = with_floor_for(
        &auth_mode,
        &["StrictHostKeyChecking=yes"],
        extra,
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

/// Writes a file only its owner can read, replacing it atomically: the text goes to a fresh, randomly named file
/// created exclusively with mode 0600 (never through an existing file or link), then renamed over the path.
///
/// On Windows the fresh file is created with an owner-only protected DACL (goat2_host_kit::owner_acl: owner = this
/// user, one ACE allowing this user full control), the rename keeps it, and the result is read back as owner-only.
/// A file that inherited write access for other accounts from its folder is refused by OpenSSH for Windows ("Bad
/// permissions") when it is an Include'd config, and would let another account change a pinned key.
pub fn write_private(path: &Path, text: &str) -> Result<(), String> {
    let tmp = write_fresh(path, text)?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("could not write {}: {e}", path.display())
    })?;
    #[cfg(windows)]
    if !goat2_host_kit::owner_acl::is_owner_only(path)
        .map_err(|e| format!("could not check {}: {e}", path.display()))?
    {
        return Err(format!(
            "{} is not private to this Windows account after writing it",
            path.display()
        ));
    }
    Ok(())
}

/// Replaces a file that belongs to the person (`~/.ssh/config`) atomically. A new file is written like
/// [write_private]; an existing one keeps its own permissions on Windows (ReplaceFileW keeps the replaced file's
/// DACL), so GOAT never changes who may use a file it did not create.
pub fn write_user_file(path: &Path, text: &str) -> Result<(), String> {
    #[cfg(windows)]
    if std::fs::symlink_metadata(path).is_ok() {
        use std::os::windows::ffi::OsStrExt as _;
        let tmp = write_fresh(path, text)?;
        let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain(Some(0)).collect() };
        let (target, replacement) = (wide(path), wide(&tmp));
        // SAFETY: both paths are NUL-terminated; no backup file, no flags, no reserved pointers.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::ReplaceFileW(
                target.as_ptr(),
                replacement.as_ptr(),
                std::ptr::null(),
                0,
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if ok == 0 {
            let e = std::io::Error::last_os_error();
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("could not write {}: {e}", path.display()));
        }
        return Ok(());
    }
    write_private(path, text)
}

/// Writes `text` to a fresh, randomly named file beside `path` that only its owner can use, and returns its path.
fn write_fresh(path: &Path, text: &str) -> Result<std::path::PathBuf, String> {
    use std::io::Write as _;
    let mut random = [0u8; 8];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random)
        .map_err(|_| "no system random".to_owned())?;
    let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.goat2-{suffix}"));
    #[cfg(windows)]
    let pinned =
        goat2_host_kit::owner_acl::Pinned::create(&tmp, goat2_host_kit::owner_acl::Kind::File)
            .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    let mut options = std::fs::OpenOptions::new();
    #[cfg(windows)]
    options.write(true);
    #[cfg(not(windows))]
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let written = options.open(&tmp).and_then(|mut file| {
        file.write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
    });
    #[cfg(windows)]
    drop(pinned);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("could not write {}: {e}", path.display()));
    }
    Ok(tmp)
}

/// Longest jump route GOAT follows (v1 probeOptions.ts:37).
const MAX_HOPS: usize = 8;

/// Quotes one ProxyCommand word: POSIX ssh runs it through the shell; Windows OpenSSH starts it without one
/// (CommandLineToArgvW rules).
fn quote_proxy_arg(value: &str) -> String {
    if cfg!(windows) {
        let mut out = String::from("\"");
        let mut backslashes = 0usize;
        for c in value.chars() {
            match c {
                '\\' => backslashes += 1,
                '"' => {
                    out.push_str(&"\\".repeat(backslashes * 2 + 1));
                    out.push('"');
                    backslashes = 0;
                }
                _ => {
                    out.push_str(&"\\".repeat(backslashes));
                    out.push(c);
                    backslashes = 0;
                }
            }
        }
        out.push_str(&"\\".repeat(backslashes * 2));
        out.push('"');
        out
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// A jump route (ProxyJump a,b) flattened into one ProxyCommand whose every hop runs the read-only floor with
/// StrictHostKeyChecking=yes and no shared connection, so no hop can accept an unknown key on its own (OpenSSH
/// starts ProxyJump hops as their own ssh, which does not inherit options from the command line). Ported from
/// GOAT 1 packages/ssh/src/probeOptions.ts:26-101 @ 916b5ccc1b2. Empty when there is no route.
///
/// Every ssh gets only `-o ProxyCommand=...` (`none` for a hop with no route), never `ProxyJump=none`. `-o` options
/// are read before any config file, and every OpenSSH ignores a ProxyJump read after a ProxyCommand (readconf.c
/// parse_jump: `active &= o->proxy_command == NULL && o->jump_host == NULL`), so the ProxyCommand alone shuts out a
/// ProxyJump from ~/.ssh/config or a GOAT alias conf. GOAT 1 put `ProxyJump=none` first. OpenSSH for Windows 9.5p2
/// file version 9.5.5.1 (a real Windows 11 PC, 2026-12-05) keeps that "none" and drops the later ProxyCommand, so
/// the route was never used and ssh dialed the final host directly; Ubuntu 10.2p1, Debian 9.2p1-2+deb12u10 and the
/// windows-latest runner's 9.5p2 kept the ProxyCommand. With only a ProxyCommand every one of them uses the route.
pub async fn jump_options(
    runner: &dyn SshRunner,
    proxy_jump: Option<&str>,
) -> Result<Vec<String>, String> {
    let Some(jump) = proxy_jump.filter(|j| !j.is_empty() && *j != "none") else {
        return Ok(Vec::new());
    };
    let mut hops: std::collections::VecDeque<String> = jump.split(',').map(str::to_owned).collect();
    let mut seen = std::collections::HashSet::new();
    let first_proxy;
    loop {
        let first = hops.front().cloned().unwrap_or_default();
        if hops.len() > MAX_HOPS || !seen.insert(first.clone()) {
            return Err("The SSH jump route loops or has more than 8 hops.".into());
        }
        let hop = super::destination::parse_ssh_destination(
            first.trim_start_matches("ssh://"),
            None,
            None,
        )
        .map_err(|_| "A jump host in ~/.ssh/config is not a valid SSH destination.".to_owned())?;
        let mut args = vec!["-G".to_owned()];
        args.extend(destination_args(&hop));
        let out = runner
            .ssh(args, PROBE_TIMEOUT)
            .await
            .map_err(|e| e.to_string())?;
        if out.exit_code != 0 {
            return Err("ssh could not read the jump host's settings from ~/.ssh/config.".into());
        }
        let resolved = parse_ssh_g(&out.stdout);
        match resolved.proxy_jump {
            Some(nested) => {
                for h in nested.split(',').rev() {
                    hops.push_front(h.to_owned());
                }
            }
            None => {
                first_proxy = resolved.proxy_command;
                break;
            }
        }
    }
    let program = runner
        .ssh_program()
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .into_owned();
    let auth_mode = runner.auth_mode();
    let hop_floor = probe_floor_args(&auth_mode);
    let mut proxy: Option<String> = None;
    for hop in &hops {
        let dest =
            super::destination::parse_ssh_destination(hop.trim_start_matches("ssh://"), None, None)
                .map_err(|_| {
                    "A jump host in ~/.ssh/config is not a valid SSH destination.".to_owned()
                })?;
        let mut args: Vec<String> = vec![program.clone()];
        args.extend(hop_floor.iter().cloned());
        args.extend([
            "-o".to_owned(),
            "StrictHostKeyChecking=yes".to_owned(),
            "-o".to_owned(),
            format!(
                "ProxyCommand={}",
                proxy
                    .as_deref()
                    .or(first_proxy.as_deref())
                    .unwrap_or("none")
            ),
        ]);
        if let Some(user) = &dest.user {
            args.extend(["-l".to_owned(), user.clone()]);
        }
        if let Some(port) = dest.port {
            args.extend(["-p".to_owned(), port.to_string()]);
        }
        // Each ssh expands its own %h/%p; a nested command survives one expansion.
        let mut parts: Vec<String> = args
            .iter()
            .map(|a| quote_proxy_arg(&a.replace('%', "%%")))
            .collect();
        parts.extend([
            "-W".to_owned(),
            quote_proxy_arg("[%h]:%p"),
            "--".to_owned(),
            quote_proxy_arg(&dest.hostname.replace('%', "%%")),
        ]);
        proxy = Some(parts.join(" "));
    }
    Ok(vec![
        "-o".into(),
        format!("ProxyCommand={}", proxy.unwrap_or_default()),
    ])
}

/// Options that make every ssh to a GOAT alias check exactly its pin, whatever ~/.ssh/config says.
pub fn pin_options(alias: &str, pin_file: &Path, algorithm: &str) -> Vec<String> {
    let algorithms = if algorithm == "ssh-rsa" {
        "rsa-sha2-512,rsa-sha2-256".to_owned()
    } else {
        algorithm.to_owned()
    };
    [
        format!("HostKeyAlias={alias}"),
        format!("UserKnownHostsFile=\"{}\"", pin_file.display()),
        format!("GlobalKnownHostsFile={NULL_FILE}"),
        "StrictHostKeyChecking=yes".to_owned(),
        "UpdateHostKeys=no".to_owned(),
        format!("HostKeyAlgorithms={algorithms}"),
    ]
    .into_iter()
    .flat_map(|o| ["-o".to_owned(), o])
    .collect()
}

#[cfg(test)]
#[path = "host_key_tests.rs"]
mod tests;
