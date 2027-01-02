//! Serialized SSH ControlMaster opening and `~/.ssh/config` `ConnectTimeout` resolution.
//!
//! Concurrent callers racing on the same `ControlPath` serialize through an in-process per-path
//! lock and (on Unix) an advisory `flock` lockfile beside the socket so only one caller spawns
//! `ssh -M -N -f`, while waiting callers reuse the live master instead of leaking un-multiplexed
//! `-N` sshd sessions.

use std::collections::{BTreeMap, HashSet};
use std::fs;
#[cfg(unix)]
use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use goat2_engine_api::process::scrub_inherited_env_for_child_tool;
use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};

/// Fallback `ConnectTimeout` when `~/.ssh/config` and `ssh -G` specify none.
pub const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 10;
/// Smallest accepted `ConnectTimeout` in seconds.
pub const MIN_CONNECT_TIMEOUT_SECS: u64 = 1;
/// Largest accepted `ConnectTimeout` in seconds.
pub const MAX_CONNECT_TIMEOUT_SECS: u64 = 300;
/// macOS `sun_path` including NUL; smaller than Linux (108), safe on both.
pub const CONTROL_PATH_SUN_BUDGET: usize = 104;
/// OpenSSH binds `ControlPath` plus `.` and 16 random bytes before rename.
pub const OPENSSH_TEMP_RESERVE: usize = 17;
/// OpenSSH `readconf.c` Include recursion ceiling.
const MAX_INCLUDE_DEPTH: usize = 16;
/// Config file size ceiling (4 MiB).
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
/// Default `ControlPersist` value for fleet master connections.
pub const DEFAULT_CONTROL_PERSIST: &str = "60s";

/// Why a ControlMaster open or argv construction was refused or failed.
#[derive(Debug)]
pub enum SshControlError {
    InvalidTarget,
    InvalidControlPath,
    ControlPathTooLong,
    SymlinkRefused,
    InsecureControlDir,
    EndpointMismatch(String),
    MasterNotReady,
    OpenFailed(String),
    Io(io::Error),
}

impl std::fmt::Display for SshControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidTarget => f.write_str("invalid ssh control target"),
            Self::InvalidControlPath => f.write_str("invalid ssh control path"),
            Self::ControlPathTooLong => f.write_str("ssh control path invalid or too long"),
            Self::SymlinkRefused => f.write_str("symlink refused for ssh control socket"),
            Self::InsecureControlDir => f.write_str("insecure ssh control socket directory"),
            Self::EndpointMismatch(msg) => write!(f, "ssh control endpoint mismatch: {msg}"),
            Self::MasterNotReady => f.write_str("ssh control master socket not ready"),
            Self::OpenFailed(msg) => write!(f, "ssh control master open failed: {msg}"),
            Self::Io(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for SshControlError {}

impl From<io::Error> for SshControlError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Outcome of [`ControlMasterCoordinator::ensure_master`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MasterOpenOutcome {
    /// A live master already answered on this `ControlPath` (possibly opened by a racing caller).
    Reused,
    /// This caller serialized ahead of peers and opened the ControlMaster.
    Opened,
}

/// Whether `path` is a concrete absolute UTF-8 path that fits inside `sockaddr_un::sun_path`
/// with OpenSSH's 17-byte rename reserve and contains no control chars or OpenSSH expansion
/// tokens (`%`, `$`, `~`, `{`, `}`).
pub fn control_path_fits(path: &Path) -> bool {
    let Some(raw) = path.to_str() else {
        return false;
    };
    !raw.is_empty()
        && path.is_absolute()
        && !raw
            .chars()
            .any(|c| c.is_control() || matches!(c, '%' | '$' | '~' | '{' | '}'))
        && raw.len() + OPENSSH_TEMP_RESERVE < CONTROL_PATH_SUN_BUDGET
}

fn is_safe_ssh_token(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 255
        && bytes[0].is_ascii_alphanumeric()
        && !matches!(bytes[bytes.len() - 1], b'.' | b'-' | b':' | b'@')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':' | b'@'))
}

fn is_safe_persist_token(value: &str) -> bool {
    !value.is_empty() && value.len() <= 16 && value.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn clamp_connect_timeout(secs: u64) -> u64 {
    secs.clamp(MIN_CONNECT_TIMEOUT_SECS, MAX_CONNECT_TIMEOUT_SECS)
}

fn parse_timeout_value(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    trimmed
        .parse::<u64>()
        .ok()
        .filter(|v| *v > 0)
        .map(clamp_connect_timeout)
}

/// Resolved endpoint binding fields from `ssh -G <target>` used to verify ControlPath reuse.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedSshTarget {
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub control_path: Option<String>,
    pub connect_timeout: Option<u64>,
}

/// Parse `hostname`, `user`, `port`, `controlpath`, and `connecttimeout` from `ssh -G` stdout.
pub fn parse_ssh_g_config(stdout: &str) -> ResolvedSshTarget {
    let mut cfg = ResolvedSshTarget::default();
    for (key, value) in stdout.lines().filter_map(|l| l.split_once(' ')) {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.to_ascii_lowercase().as_str() {
            "hostname" => cfg.hostname = Some(value.to_owned()),
            "user" => cfg.user = Some(value.to_owned()),
            "port" => cfg.port = value.parse::<u16>().ok().filter(|p| *p > 0),
            "controlpath" if !value.eq_ignore_ascii_case("none") => {
                cfg.control_path = Some(value.to_owned())
            }
            "connecttimeout" => cfg.connect_timeout = parse_timeout_value(value),
            _ => {}
        }
    }
    cfg
}

fn check_field<T: std::fmt::Display>(
    label: &str,
    expected: Option<&T>,
    actual: Option<&T>,
    eq: fn(&T, &T) -> bool,
) -> Result<(), SshControlError> {
    let Some(want) = expected else {
        return Ok(());
    };
    let Some(got) = actual else {
        return Err(SshControlError::EndpointMismatch(format!(
            "missing {label}"
        )));
    };
    if !eq(want, got) {
        return Err(SshControlError::EndpointMismatch(format!(
            "{label} {got} != {want}"
        )));
    }
    Ok(())
}

/// Verify that a resolved SSH target matches every expected endpoint binding field (fail closed
/// when any expected field is absent or differs).
pub fn validate_master_binding(
    expected: &ResolvedSshTarget,
    actual: &ResolvedSshTarget,
) -> Result<(), SshControlError> {
    check_field(
        "hostname",
        expected.hostname.as_ref(),
        actual.hostname.as_ref(),
        |a, b| a.eq_ignore_ascii_case(b),
    )?;
    check_field(
        "user",
        expected.user.as_ref(),
        actual.user.as_ref(),
        PartialEq::eq,
    )?;
    check_field(
        "port",
        expected.port.as_ref(),
        actual.port.as_ref(),
        PartialEq::eq,
    )?;
    check_field(
        "controlpath",
        expected.control_path.as_ref(),
        actual.control_path.as_ref(),
        PartialEq::eq,
    )
}

/// Parse `connecttimeout <secs>` from `ssh -G <target>` stdout (`None` when absent or `none`).
pub fn parse_ssh_g_connect_timeout(stdout: &str) -> Option<u64> {
    parse_ssh_g_config(stdout).connect_timeout
}

/// Choose the effective `ConnectTimeout` honoring `ssh -G`, `~/.ssh/config`, then fallback.
pub fn effective_connect_timeout(
    ssh_g_timeout: Option<u64>,
    config_timeout: Option<u64>,
    fallback_secs: u64,
) -> u64 {
    ssh_g_timeout
        .or(config_timeout)
        .map(clamp_connect_timeout)
        .unwrap_or_else(|| clamp_connect_timeout(fallback_secs))
}

/// Resolve `ConnectTimeout` for `host` from `<home>/.ssh/config` (and bounded `Include`s) using
/// OpenSSH first-match-wins `Host` semantics. Returns `fallback_secs` when unconfigured.
pub fn resolve_connect_timeout_for_host(home: &Path, host: &str, fallback_secs: u64) -> u64 {
    parse_ssh_config_connect_timeout(home, host)
        .unwrap_or_else(|| clamp_connect_timeout(fallback_secs))
}

/// Parse `<home>/.ssh/config` (and recursive `Include`s) for the first matching `ConnectTimeout`.
pub fn parse_ssh_config_connect_timeout(home: &Path, host: &str) -> Option<u64> {
    let ssh_dir = home.join(".ssh");
    let config_path = ssh_dir.join("config");
    let mut seen = HashSet::new();
    let mut state = ConfigWalk {
        home,
        ssh_dir: &ssh_dir,
        target: host,
        active: true,
        found: None,
        seen: &mut seen,
    };
    state.visit_file(&config_path, 0);
    state.found
}

/// Parse raw SSH config text for `host` using OpenSSH first-match-wins `Host` rules (no includes).
pub fn parse_ssh_config_str_connect_timeout(text: &str, host: &str) -> Option<u64> {
    let mut active = true;
    for line in text.lines() {
        let Some((keyword, args)) = split_config_line(line) else {
            continue;
        };
        let Some(args) = args else {
            continue;
        };
        match keyword.as_str() {
            "host" => {
                active = host_patterns_match(&args, host);
            }
            "match" => {
                active = false;
            }
            "connecttimeout" if active => {
                if let Some(secs) = args.first().and_then(|v| parse_timeout_value(v)) {
                    return Some(secs);
                }
            }
            _ => {}
        }
    }
    None
}

struct ConfigWalk<'a> {
    home: &'a Path,
    ssh_dir: &'a Path,
    target: &'a str,
    active: bool,
    found: Option<u64>,
    seen: &'a mut HashSet<PathBuf>,
}

impl ConfigWalk<'_> {
    fn visit_file(&mut self, path: &Path, depth: usize) {
        if self.found.is_some() || depth > MAX_INCLUDE_DEPTH {
            return;
        }
        let Ok(meta) = fs::metadata(path) else {
            return;
        };
        if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
            return;
        }
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if !self.seen.insert(canonical.clone()) {
            return;
        }
        let Ok(text) = fs::read_to_string(path) else {
            return;
        };
        for line in text.lines() {
            if self.found.is_some() {
                break;
            }
            let Some((keyword, args)) = split_config_line(line) else {
                continue;
            };
            let Some(args) = args else {
                continue;
            };
            match keyword.as_str() {
                "host" => {
                    self.active = host_patterns_match(&args, self.target);
                }
                "match" => {
                    self.active = false;
                }
                "include" if self.active => {
                    for pattern in args {
                        for inc in expand_include_paths(&pattern, self.home, self.ssh_dir) {
                            let saved_active = self.active;
                            self.active = true;
                            self.visit_file(&inc, depth + 1);
                            self.active = saved_active;
                            if self.found.is_some() {
                                break;
                            }
                        }
                    }
                }
                "connecttimeout" if self.active => {
                    if let Some(secs) = args.first().and_then(|v| parse_timeout_value(v)) {
                        self.found = Some(secs);
                        break;
                    }
                }
                _ => {}
            }
        }
        self.seen.remove(&canonical);
    }
}

fn expand_include_paths(raw: &str, home: &Path, ssh_dir: &Path) -> Vec<PathBuf> {
    let expanded = if raw == "~" {
        home.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        let p = PathBuf::from(raw);
        if p.is_absolute() { p } else { ssh_dir.join(p) }
    };
    let raw_str = expanded.to_string_lossy();
    if !raw_str.contains('*') && !raw_str.contains('?') {
        return vec![expanded];
    }
    let Some(parent) = expanded.parent() else {
        return Vec::new();
    };
    let Some(pat) = expanded.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut matches: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name_str = name.to_str()?;
            glob_match(pat.as_bytes(), name_str.as_bytes()).then(|| entry.path())
        })
        .collect();
    matches.sort();
    matches
}

fn host_patterns_match(patterns: &[String], target: &str) -> bool {
    let target_lower = target.to_ascii_lowercase();
    let mut matched_positive = false;
    for pat in patterns {
        if let Some(neg) = pat.strip_prefix('!') {
            if !neg.is_empty()
                && glob_match(neg.to_ascii_lowercase().as_bytes(), target_lower.as_bytes())
            {
                return false;
            }
        } else if glob_match(pat.to_ascii_lowercase().as_bytes(), target_lower.as_bytes()) {
            matched_positive = true;
        }
    }
    matched_positive
}

fn glob_match(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == b'?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star = Some(p);
            mark = t;
            p += 1;
        } else if let Some(s) = star {
            p = s + 1;
            mark += 1;
            t = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

fn split_config_line(line: &str) -> Option<(String, Option<Vec<String>>)> {
    let line = line.trim_end_matches([' ', '\t', '\r', '\x0c']);
    let rest = line.trim_start_matches([' ', '\t', '\r']);
    let end = rest.find([' ', '\t', '\r', '=']).unwrap_or(rest.len());
    let keyword = &rest[..end];
    if keyword.is_empty() || keyword.starts_with('#') {
        return None;
    }
    let mut after = rest[end..].trim_start_matches([' ', '\t', '\r']);
    if let Some(stripped) = after.strip_prefix('=') {
        after = stripped.trim_start_matches([' ', '\t', '\r']);
    }
    let mut args = Vec::new();
    let mut token: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = after.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        if c == '\\' && matches!(next, Some('"' | '\'' | '\\'))
            || (c == '\\' && quote.is_none() && next == Some(' '))
        {
            token
                .get_or_insert_with(String::new)
                .push(next.unwrap_or_default());
            chars.next();
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                token.get_or_insert_with(String::new).push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
            token.get_or_insert_with(String::new);
        } else if c == ' ' || c == '\t' {
            if let Some(t) = token.take() {
                args.push(t);
            }
        } else if c == '#' && token.is_none() {
            break;
        } else {
            token.get_or_insert_with(String::new).push(c);
        }
    }
    if quote.is_some() {
        return Some((keyword.to_ascii_lowercase(), None));
    }
    if let Some(t) = token {
        args.push(t);
    }
    Some((keyword.to_ascii_lowercase(), Some(args)))
}

/// Fixed non-shell argv for opening a multiplexed SSH ControlMaster (`ssh -M -N -f`).
pub fn control_master_open_args(
    control_path: &Path,
    target: &str,
    connect_timeout_secs: u64,
    control_persist: Option<&str>,
) -> Result<Vec<String>, SshControlError> {
    if !is_safe_ssh_token(target) {
        return Err(SshControlError::InvalidTarget);
    }
    if !control_path_fits(control_path) {
        return Err(SshControlError::ControlPathTooLong);
    }
    let persist = control_persist.unwrap_or(DEFAULT_CONTROL_PERSIST);
    if !is_safe_persist_token(persist) {
        return Err(SshControlError::InvalidTarget);
    }
    let timeout = clamp_connect_timeout(connect_timeout_secs);
    let sock = control_path
        .to_str()
        .ok_or(SshControlError::InvalidControlPath)?;
    let mut args = vec!["-M".to_owned(), "-N".to_owned(), "-f".to_owned()];
    let persist_opt = format!("ControlPersist={persist}");
    let timeout_opt = format!("ConnectTimeout={timeout}");
    for opt in [
        "BatchMode=yes",
        "ControlMaster=auto",
        persist_opt.as_str(),
        timeout_opt.as_str(),
        "ForwardAgent=no",
        "ForwardX11=no",
        "ClearAllForwardings=yes",
        "PermitLocalCommand=no",
    ] {
        args.push("-o".to_owned());
        args.push(opt.to_owned());
    }
    args.extend(["-S", sock, "--", target].into_iter().map(str::to_owned));
    Ok(args)
}

/// Fixed non-shell argv for probing whether a ControlMaster already serves `control_path`.
pub fn control_master_check_args(
    control_path: &Path,
    target: &str,
) -> Result<Vec<String>, SshControlError> {
    if !is_safe_ssh_token(target) {
        return Err(SshControlError::InvalidTarget);
    }
    if !control_path_fits(control_path) {
        return Err(SshControlError::ControlPathTooLong);
    }
    let sock = control_path
        .to_str()
        .ok_or(SshControlError::InvalidControlPath)?;
    Ok([
        "-O",
        "check",
        "-o",
        "BatchMode=yes",
        "-S",
        sock,
        "--",
        target,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect())
}

/// Spawn `ssh` with scrubbed host runtime env under the workspace spawn lock.
pub fn spawn_master_locked(program: &Path, args: &[String]) -> io::Result<Child> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    NoConsoleWindow::no_console_window(&mut cmd);
    scrub_inherited_env_for_child_tool(&mut cmd);
    spawn_locked(|| cmd.spawn())
}

fn is_symlink(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.file_type().is_symlink()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

fn normalize_control_key(path: &Path) -> PathBuf {
    let Some(parent) = path.parent() else {
        return path.to_path_buf();
    };
    let Some(name) = path.file_name() else {
        return path.to_path_buf();
    };
    match fs::canonicalize(parent) {
        Ok(real_parent) => real_parent.join(name),
        Err(_) => path.to_path_buf(),
    }
}

struct FileLockGuard {
    #[cfg(unix)]
    _file: fs::File,
}

fn acquire_advisory_file_lock(
    control_path: &Path,
) -> Result<Option<FileLockGuard>, SshControlError> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};

        let parent = control_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or(SshControlError::InvalidControlPath)?;
        if is_symlink(parent)? {
            return Err(SshControlError::SymlinkRefused);
        }
        if !parent.exists() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
        }
        let meta = fs::symlink_metadata(parent)?;
        if meta.file_type().is_symlink() {
            return Err(SshControlError::SymlinkRefused);
        }
        if !meta.is_dir() {
            return Err(SshControlError::InvalidControlPath);
        }
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        let uid = unsafe { libc::geteuid() };
        if meta.uid() != uid || (meta.mode() & 0o077) != 0 {
            return Err(SshControlError::InsecureControlDir);
        }
        let mut lock_os = control_path.as_os_str().to_os_string();
        lock_os.push(".open.lock");
        let lock_path = PathBuf::from(lock_os);
        if is_symlink(&lock_path)? {
            return Err(SshControlError::SymlinkRefused);
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&lock_path)?;
        // SAFETY: `file.as_raw_fd()` is a live open file descriptor owned by `file`.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        if rc != 0 {
            return Err(SshControlError::Io(io::Error::last_os_error()));
        }
        Ok(Some(FileLockGuard { _file: file }))
    }
    #[cfg(not(unix))]
    {
        let _ = control_path;
        Ok(None)
    }
}

/// Serializes concurrent `ssh -M -N -f` master opens per `ControlPath`.
#[derive(Default)]
pub struct ControlMasterCoordinator {
    locks: Mutex<BTreeMap<PathBuf, Arc<Mutex<()>>>>,
}

impl ControlMasterCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    fn path_lock(&self, key: &Path) -> Arc<Mutex<()>> {
        let mut map = self.locks.lock().unwrap_or_else(|p| p.into_inner());
        if map.len() > 128 {
            map.retain(|_, lock| Arc::strong_count(lock) > 1);
        }
        map.entry(key.to_path_buf())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    /// Ensure a live ControlMaster serves `control_path`. Concurrent callers for the same
    /// `ControlPath` serialize; only one invokes `open_master` while others observe `is_alive`
    /// and return [`MasterOpenOutcome::Reused`].
    pub fn ensure_master<FCheck, FOpen>(
        &self,
        control_path: &Path,
        mut is_alive: FCheck,
        open_master: FOpen,
    ) -> Result<MasterOpenOutcome, SshControlError>
    where
        FCheck: FnMut(&Path) -> bool,
        FOpen: FnOnce(&Path) -> Result<(), String>,
    {
        if control_path.as_os_str().is_empty() {
            return Err(SshControlError::InvalidControlPath);
        }
        if !control_path_fits(control_path) {
            return Err(SshControlError::ControlPathTooLong);
        }
        if is_symlink(control_path)? {
            return Err(SshControlError::SymlinkRefused);
        }
        let key = normalize_control_key(control_path);
        let path_lock = self.path_lock(&key);
        let _in_proc_guard = path_lock.lock().unwrap_or_else(|p| p.into_inner());
        let _file_guard = acquire_advisory_file_lock(control_path)?;
        if is_symlink(control_path)? {
            return Err(SshControlError::SymlinkRefused);
        }
        if is_alive(control_path) {
            return Ok(MasterOpenOutcome::Reused);
        }
        open_master(control_path).map_err(SshControlError::OpenFailed)?;
        if !is_alive(control_path) {
            return Err(SshControlError::MasterNotReady);
        }
        Ok(MasterOpenOutcome::Opened)
    }

    /// Resolve effective SSH config (`ssh -G` + `<home>/.ssh/config`), verify optional endpoint
    /// binding, and serialize `ssh -O check` / `ssh -M -N -f` under the per-`ControlPath` lock
    /// until the control socket answers ready.
    pub fn open_or_reuse_master(
        &self,
        ssh_program: &Path,
        home: &Path,
        target: &str,
        control_path: &Path,
        control_persist: Option<&str>,
        expected_binding: Option<&ResolvedSshTarget>,
    ) -> Result<MasterOpenOutcome, SshControlError> {
        if !is_safe_ssh_token(target) {
            return Err(SshControlError::InvalidTarget);
        }
        let mut probe_cmd = Command::new(ssh_program);
        probe_cmd
            .args(["-G", "--", target])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        NoConsoleWindow::no_console_window(&mut probe_cmd);
        scrub_inherited_env_for_child_tool(&mut probe_cmd);
        let probe_child = spawn_locked(|| probe_cmd.spawn());
        let resolved = probe_child
            .and_then(Child::wait_with_output)
            .ok()
            .filter(|out| out.status.success())
            .map(|out| parse_ssh_g_config(&String::from_utf8_lossy(&out.stdout)))
            .unwrap_or_default();
        if let Some(expected) = expected_binding {
            validate_master_binding(expected, &resolved)?;
            if let Some(want_cp) = &expected.control_path {
                let Some(requested) = control_path.to_str() else {
                    return Err(SshControlError::InvalidControlPath);
                };
                if requested != want_cp {
                    return Err(SshControlError::EndpointMismatch(format!(
                        "requested controlpath {requested} != {want_cp}"
                    )));
                }
            }
        }
        let timeout = effective_connect_timeout(
            resolved.connect_timeout,
            parse_ssh_config_connect_timeout(home, target),
            DEFAULT_CONNECT_TIMEOUT_SECS,
        );
        let check_args = control_master_check_args(control_path, target)?;
        let open_args = control_master_open_args(control_path, target, timeout, control_persist)?;
        self.ensure_master(
            control_path,
            |_| {
                spawn_master_locked(ssh_program, &check_args)
                    .and_then(|mut child| child.wait())
                    .is_ok_and(|status| status.success())
            },
            |_| {
                let status = spawn_master_locked(ssh_program, &open_args)
                    .and_then(|mut child| child.wait())
                    .map_err(|e| e.to_string())?;
                if status.success() {
                    Ok(())
                } else {
                    Err(format!("ssh exited with {status}"))
                }
            },
        )
    }

    /// Number of tracked path locks currently retained.
    pub fn tracked_paths(&self) -> usize {
        self.locks.lock().unwrap_or_else(|p| p.into_inner()).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[test]
    fn concurrent_opens_for_same_control_path_serialize_to_single_master_open() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("cm").join("cm-host-a.sock");
        let coordinator = ControlMasterCoordinator::new();
        let alive = AtomicBool::new(false);
        let opens = AtomicUsize::new(0);
        let in_flight = AtomicUsize::new(0);
        let max_in_flight = AtomicUsize::new(0);
        let threads = 8;
        let barrier = Barrier::new(threads);

        let outcomes: Vec<_> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..threads)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        coordinator.ensure_master(
                            &sock,
                            |_| alive.load(Ordering::SeqCst),
                            |p| {
                                let cur = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                                max_in_flight.fetch_max(cur, Ordering::SeqCst);
                                opens.fetch_add(1, Ordering::SeqCst);
                                fs::write(p, b"master").map_err(|e| e.to_string())?;
                                alive.store(true, Ordering::SeqCst);
                                in_flight.fetch_sub(1, Ordering::SeqCst);
                                Ok(())
                            },
                        )
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap().unwrap())
                .collect()
        });
        assert_eq!(opens.load(Ordering::SeqCst), 1);
        assert_eq!(max_in_flight.load(Ordering::SeqCst), 1);
        let opened = outcomes
            .iter()
            .filter(|o| **o == MasterOpenOutcome::Opened)
            .count();
        let reused = outcomes
            .iter()
            .filter(|o| **o == MasterOpenOutcome::Reused)
            .count();
        assert_eq!((opened, reused), (1, threads - 1));
    }

    #[test]
    fn distinct_control_paths_open_in_parallel_without_blocking_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let cm = dir.path().join("cm");
        let socks = [cm.join("cm-a.sock"), cm.join("cm-b.sock")];
        let coordinator = ControlMasterCoordinator::new();
        let both_inside = Barrier::new(2);
        std::thread::scope(|s| {
            let hs: Vec<_> = socks
                .iter()
                .map(|sock| {
                    s.spawn(|| {
                        let ready = AtomicBool::new(false);
                        coordinator.ensure_master(
                            sock,
                            |_| ready.load(Ordering::SeqCst),
                            |_| {
                                both_inside.wait();
                                ready.store(true, Ordering::SeqCst);
                                Ok(())
                            },
                        )
                    })
                })
                .collect();
            for h in hs {
                assert_eq!(h.join().unwrap().unwrap(), MasterOpenOutcome::Opened);
            }
        });
        let sock_c = dir.path().join("nested").join("cm-c.sock");
        assert!(matches!(
            coordinator.ensure_master(&sock_c, |_| false, |_| Ok(())),
            Err(SshControlError::MasterNotReady)
        ));
        let want =
            parse_ssh_g_config("hostname 10.0.0.5\nuser goat\nport 22\ncontrolpath /tmp/cm\n");
        let bad =
            parse_ssh_g_config("hostname 10.0.0.6\nuser goat\nport 22\ncontrolpath /tmp/cm\n");
        assert!(validate_master_binding(&want, &want).is_ok());
        for other in [bad, ResolvedSshTarget::default()] {
            assert!(matches!(
                validate_master_binding(&want, &other),
                Err(SshControlError::EndpointMismatch(_))
            ));
        }
    }

    #[test]
    fn ssh_config_connect_timeout_follows_first_match_wins_with_includes_and_negation() {
        let home = tempfile::tempdir().unwrap();
        let ssh_dir = home.path().join(".ssh");
        fs::create_dir_all(ssh_dir.join("config.d")).unwrap();
        fs::write(
            ssh_dir.join("config.d/01-prod.conf"),
            "Host prod-* !prod-bastion\n  ConnectTimeout=25\n",
        )
        .unwrap();
        fs::write(
            ssh_dir.join("config"),
            "Include config.d/*.conf\nHost slow-box\n  ConnectTimeout 45\nHost prod-bastion\n  ConnectTimeout 7\nMatch exec \"true\"\n  ConnectTimeout 99\nHost *\n  ConnectTimeout 18\n",
        )
        .unwrap();

        for (host, want) in [
            ("prod-web", 25),
            ("prod-bastion", 7),
            ("slow-box", 45),
            ("other-box", 18),
        ] {
            assert_eq!(
                resolve_connect_timeout_for_host(home.path(), host, DEFAULT_CONNECT_TIMEOUT_SECS),
                want
            );
        }
        assert_eq!(
            parse_ssh_g_connect_timeout("hostname foo\nconnecttimeout 33\n"),
            Some(33)
        );
        assert_eq!(parse_ssh_g_connect_timeout("connecttimeout none\n"), None);
        assert_eq!(effective_connect_timeout(Some(33), Some(18), 10), 33);
        assert_eq!(effective_connect_timeout(None, Some(18), 10), 18);
        assert_eq!(effective_connect_timeout(None, None, 10), 10);
    }

    #[test]
    fn master_args_embed_resolved_connect_timeout_and_refuse_unsafe_targets() {
        #[cfg(windows)]
        let sock = Path::new(r"C:\cm-1234.sock");
        #[cfg(not(windows))]
        let sock = Path::new("/tmp/cm-1234.sock");
        let args =
            control_master_open_args(sock, "goat@fleet-1.example", 25, Some("120s")).unwrap();
        assert_eq!(&args[..3], ["-M", "-N", "-f"]);
        assert!(args.iter().any(|a| a == "ConnectTimeout=25"));
        assert!(args.iter().any(|a| a == "ControlMaster=auto"));
        assert!(args.iter().any(|a| a == "ControlPersist=120s"));
        assert_eq!(
            args.last().map(String::as_str),
            Some("goat@fleet-1.example")
        );

        assert!(matches!(
            control_master_open_args(sock, "-oProxyCommand=id", 10, None),
            Err(SshControlError::InvalidTarget)
        ));
        assert!(matches!(
            control_master_open_args(sock, "host;rm -rf /", 10, None),
            Err(SshControlError::InvalidTarget)
        ));
        let long_path = PathBuf::from(format!("/tmp/{}", "a".repeat(95)));
        assert!(matches!(
            control_master_open_args(&long_path, "fleet-1", 10, None),
            Err(SshControlError::ControlPathTooLong)
        ));
        for bad_path in [
            "/tmp/cm-%h.sock",
            "/tmp/cm-${USER}.sock",
            "~/cm.sock",
            "rel/cm.sock",
        ] {
            assert!(matches!(
                control_master_open_args(Path::new(bad_path), "fleet-1", 10, None),
                Err(SshControlError::ControlPathTooLong)
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlink_control_path_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("cm-link.sock");
        std::os::unix::fs::symlink("/etc/passwd", &sock).unwrap();
        let coordinator = ControlMasterCoordinator::new();
        assert!(matches!(
            coordinator.ensure_master(&sock, |_| false, |_| Ok(())),
            Err(SshControlError::SymlinkRefused)
        ));
        let shared = dir.path().join("shared");
        fs::create_dir(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            coordinator.ensure_master(&shared.join("cm.sock"), |_| false, |_| Ok(())),
            Err(SshControlError::InsecureControlDir)
        ));
        assert_eq!(
            fs::metadata(&shared).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }
}
