//! Stage 2 password-manager reads: the 1Password CLI reader and the one admitted read seam.
//!
//! Port of GOAT v1 `apps/server/src/secrets/onePassword.ts` (`readOnePassword`, `runBounded`) and
//! `packages/contracts/src/secretReference.ts:31-37` (`isOnePasswordReference`) @ 916b5ccc1b2. Every read
//! goes through [super::read_reference] (v1 `withSecretReadAdmission`): eight at a time process-wide,
//! up to 128 waiting. A value is read when it is needed and handed back as a [SecretValue] (redacted
//! `Debug`); nothing here logs, and every failure is a value-free `Err(())`.
//!
//! P15-PR5 adds [ReadOptions] reads (`read_with`): a process start (a project script, terminal or
//! agent) gets [PROCESS_START_BUDGET] instead of [READ_TIMEOUT], a per-project `--account` and default
//! vault, and a 60 s in-memory cache of zeroizing values ([VALUE_CACHE_TTL]) that only process starts
//! use; a check clears it ([ReferenceReader::forget_cached_values]). Explicit fills keep v1's 45 s and
//! never touch the cache.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::SecretReference;
use regex::Regex;
use tokio::io::AsyncReadExt;

use super::read_options::{
    GatedReader, PROCESS_START_BUDGET, ReadBudget, ReadFailure, ReadFailureCode, ReadOptions,
    sealed,
};
use super::requests::{ReadAdmission, ReferenceReader, SecretValue, shared_admission};
pub use super::value_cache::VALUE_CACHE_TTL;
use super::value_cache::ValueCache;

/// v1 `TIMEOUT_MS`: the process is killed after this.
pub const READ_TIMEOUT: Duration = Duration::from_secs(45);
/// v1 `MAX_OUTPUT_BYTES`: more output than this is refused.
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
/// How the CLI is named in a failure.
const TOOL: &str = "The 1Password CLI (op)";
/// Standard error kept for a failure: its last few KiB.
const STDERR_TAIL_BYTES: usize = 4 * 1024;
/// Output buffer reserved up front, so a usual secret never reallocates (a reallocation would leave
/// an unzeroed copy behind).
const OUTPUT_RESERVE: usize = 64 * 1024;
/// How long standard error may still flow after the process group is gone.
const STDERR_DRAIN: Duration = Duration::from_millis(250);

/// v1 `ACCOUNT` (and `OnePasswordAccount`, settings.ts:818-821: at most 253).
static ACCOUNT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").expect("account pattern"));
/// v1 `ONE_PASSWORD_REFERENCE` (secretReference.ts:31-35).
static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    let name = r"[A-Za-z0-9._-](?:[A-Za-z0-9 ._-]*[A-Za-z0-9._-])?";
    Regex::new(&format!(
        r"^op://{name}(?:/{name}){{2,3}}(?:\?[a-z-]+=[A-Za-z0-9_-]+)?$"
    ))
    .expect("reference pattern")
});

/// v1 `isOnePasswordReference`: an `op://` path of at most 1024 characters (ASCII only, so bytes
/// and UTF-16 units agree).
pub fn is_one_password_reference(value: &str) -> bool {
    value.len() <= 1024 && REFERENCE.is_match(value)
}

/// A 1Password account (sign-in address or id) that can only ever be the value of `--account`.
pub fn is_account(value: &str) -> bool {
    value.len() <= 253 && ACCOUNT.is_match(value)
}

/// A vault name an `op://` path may carry (the reference pattern's name part, at most 128).
pub fn is_vault_name(value: &str) -> bool {
    let edge = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
    let bytes = value.as_bytes();
    match (bytes.first(), bytes.last()) {
        (Some(&first), Some(&last)) => {
            bytes.len() <= 128
                && edge(first)
                && edge(last)
                && bytes.iter().all(|&b| edge(b) || b == b' ')
        }
        _ => false,
    }
}

/// An `op://<item>/<field>` reference (vault left out) read from `vault`; any other reference as
/// written. Three segments always mean vault, item and field, so only two take the default.
pub fn with_default_vault(reference: &str, vault: Option<&str>) -> Result<String, ReadFailure> {
    let Some(vault) = vault else {
        return Ok(reference.to_owned());
    };
    if !is_vault_name(vault) {
        return Err(ReadFailure::invalid_reference(
            "The default 1Password vault name is not valid.",
        ));
    }
    let Some(rest) = reference.strip_prefix("op://") else {
        return Ok(reference.to_owned());
    };
    let path = rest.split('?').next().unwrap_or(rest);
    if path.split('/').count() == 2 {
        Ok(format!("op://{vault}/{rest}"))
    } else {
        Ok(reference.to_owned())
    }
}

/// Runs a program and returns its standard output (v1 `Run`). A seam for tests.
#[async_trait]
pub trait Run: Send + Sync {
    async fn run(&self, program: &str, args: &[String]) -> Result<Vec<u8>, ()>;

    /// [Self::run] killed after `timeout`, keeping the end of standard error for the failure. Test
    /// runners may keep this default (the caller bounds it with `timeout` as well).
    async fn run_within(
        &self,
        program: &str,
        args: &[String],
        timeout: Duration,
    ) -> Result<Vec<u8>, RunFailure> {
        let _ = timeout;
        self.run(program, args)
            .await
            .map_err(|()| RunFailure::Failed {
                stderr: String::new(),
            })
    }
}

/// Why a bounded run failed. `stderr` is the end of the program's standard error (never its output).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunFailure {
    /// The program is not installed (not found).
    Missing,
    TimedOut,
    TooLarge,
    /// It started and failed: a non-zero exit, or its output could not be read.
    Failed {
        stderr: String,
    },
}

impl RunFailure {
    /// The value-free [ReadFailure] for a read that ran `tool` under `timeout`.
    pub fn into_read_failure(self, tool: &str, timeout: Duration) -> ReadFailure {
        match self {
            Self::Missing => ReadFailure::new(
                ReadFailureCode::CliMissing,
                format!("{tool} is not installed on this machine."),
            ),
            Self::TimedOut => ReadFailure::timed_out(tool, timeout),
            Self::TooLarge => ReadFailure::new(
                ReadFailureCode::TooLarge,
                format!("{tool} answered with more than 1 MiB."),
            ),
            Self::Failed { stderr } => ReadFailure::cli_failed(tool, &stderr),
        }
    }
}

/// v1 `runBounded`: no shell, stdin and stderr closed, stdout only, at most [MAX_OUTPUT_BYTES], killed
/// after [READ_TIMEOUT] (or when the read is dropped); a non-zero exit is a failure.
#[derive(Debug, Clone)]
pub struct BoundedRun {
    pub timeout: Duration,
    pub max_output: usize,
}

impl Default for BoundedRun {
    fn default() -> Self {
        Self {
            timeout: READ_TIMEOUT,
            max_output: MAX_OUTPUT_BYTES,
        }
    }
}

#[async_trait]
impl Run for BoundedRun {
    async fn run(&self, program: &str, args: &[String]) -> Result<Vec<u8>, ()> {
        let child = Contained::spawn(program, args)?;
        child.finish(self.timeout, self.max_output).await
    }

    async fn run_within(
        &self,
        program: &str,
        args: &[String],
        timeout: Duration,
    ) -> Result<Vec<u8>, RunFailure> {
        let child = Contained::spawn_with(program, args, &[], true)?;
        child.finish_capturing(timeout, self.max_output).await
    }
}

/// A child in its own process group (Unix), so a wrapper's or `op`'s own descendants go with it:
/// unless it exited successfully, dropping this kills the whole group (review P2; v1 killed only
/// the direct child).
pub struct Contained {
    child: tokio::process::Child,
    #[cfg(unix)]
    group: Option<i32>,
    /// Set once the group needs no more signals from Drop: it was signalled while its leader
    /// was still unreaped, right before the leader is reaped.
    released: bool,
}

impl Contained {
    pub fn spawn(program: &str, args: &[String]) -> Result<Self, ()> {
        Self::spawn_with(program, args, &[], false).map_err(|_| ())
    }

    /// [Self::spawn] with `env` set on top of the host's (scrubbed of the host's own runtime
    /// variables) and, when `capture_stderr`, standard error piped for [Self::finish_capturing].
    pub fn spawn_with(
        program: &str,
        args: &[String],
        env: &[(&str, &str)],
        capture_stderr: bool,
    ) -> Result<Self, RunFailure> {
        // op and aws need the person's sign-in, so they run without the Vault fence, and only when agents cannot change them.
        let start = goat2_engine_api::vault_fence::unfenced_start(program.as_ref(), &[]);
        let start = start.map_err(|refusal| RunFailure::Failed {
            stderr: refusal.to_string(),
        })?;
        let (program, first) = match start {
            Some(start) => (start.program, start.args),
            None => (program.into(), Vec::new()),
        };
        let mut command = tokio::process::Command::new(program);
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        command.no_console_window();
        command
            .args(first)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(if capture_stderr {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .kill_on_drop(true);
        // A helper never inherits the host's identity (AGENTS.md, self-hosting isolation).
        goat2_engine_api::process::scrub_host_runtime_env(command.as_std_mut());
        for (key, value) in env {
            command.env(key, value);
        }
        #[cfg(unix)]
        command.process_group(0);
        // No Node inspector from the host's environment (goat2_engine_api::node_inspector).
        goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), true);
        // Spawned under the host's spawn lock (goat2_engine_api::spawn_guard): its stdout pipe is made
        // there, so no guarded spawn on another thread inherits it. Reading runs outside the lock.
        let child =
            goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()).map_err(|error| {
                match error.kind() {
                    std::io::ErrorKind::NotFound => RunFailure::Missing,
                    _ => RunFailure::Failed {
                        stderr: String::new(),
                    },
                }
            })?;
        Ok(Self {
            #[cfg(unix)]
            group: child.id().and_then(|pid| i32::try_from(pid).ok()),
            child,
            released: false,
        })
    }

    /// Reads stdout to the end (at most `limit` bytes) and waits for a successful exit, all
    /// within `timeout`. The group is only ever signalled while its leader is unreaped (a running
    /// leader, or its zombie), so the group id cannot have been reused by then (review P1): after
    /// stdout ends, the leader's exit is awaited without reaping it, every process left in the
    /// group is killed (also after a successful exit, so no descendant outlives the read), and
    /// only then is the leader reaped. On a timeout, oversize or a dropped read the leader was
    /// never reaped, and Drop kills the group.
    pub async fn finish(self, timeout: Duration, limit: usize) -> Result<Vec<u8>, ()> {
        self.finish_capturing(timeout, limit).await.map_err(|_| ())
    }

    /// [Self::finish] saying why it failed; standard error (when piped by [Self::spawn_with]) is
    /// read alongside stdout and its last few KiB kept for [RunFailure::Failed]. Output of a failed
    /// read is zeroed before it is dropped.
    pub async fn finish_capturing(
        mut self,
        timeout: Duration,
        limit: usize,
    ) -> Result<Vec<u8>, RunFailure> {
        let failed = |stderr: &StderrTail| RunFailure::Failed {
            stderr: stderr.text(),
        };
        let mut stderr = StderrTail {
            pipe: self.child.stderr.take(),
            tail: Vec::new(),
        };
        let mut stdout = self.child.stdout.take().ok_or_else(|| failed(&stderr))?;
        #[cfg(unix)]
        let (group, pid) = (self.group, self.child.id());
        let Self {
            child, released, ..
        } = &mut self;
        let finished = tokio::time::timeout(timeout, async {
            let mut output = ZeroOnDrop(Vec::with_capacity(limit.min(OUTPUT_RESERVE) + 1));
            let read = {
                let mut limited = (&mut stdout).take(limit as u64 + 1);
                let read = limited.read_to_end(&mut output.0);
                tokio::pin!(read);
                loop {
                    tokio::select! {
                        read = &mut read => break read,
                        () = stderr.fill(), if !stderr.done() => {}
                    }
                }
            };
            if read.is_err() {
                return Err(failed(&stderr));
            }
            if output.0.len() > limit {
                return Err(RunFailure::TooLarge);
            }
            #[cfg(unix)]
            {
                let pid = pid.ok_or_else(|| failed(&stderr))?;
                exited_unreaped(pid).await.map_err(|()| failed(&stderr))?;
                if let Some(group) = group {
                    kill_group(group);
                }
            }
            *released = true;
            let status = child.wait().await.map_err(|_| failed(&stderr))?;
            // The group is gone, so standard error ends; a holder that left the group is not
            // waited for.
            let _ = tokio::time::timeout(STDERR_DRAIN, stderr.drain()).await;
            if status.success() {
                Ok(std::mem::take(&mut output.0))
            } else {
                Err(failed(&stderr))
            }
        })
        .await;
        finished.map_err(|_| RunFailure::TimedOut)?
    }
}

/// Bytes zeroed when dropped (a failed or abandoned read's partial output).
struct ZeroOnDrop(Vec<u8>);

impl Drop for ZeroOnDrop {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&mut self.0);
    }
}

/// The end of a child's standard error, read a chunk at a time (each read is cancel safe).
struct StderrTail {
    pipe: Option<tokio::process::ChildStderr>,
    tail: Vec<u8>,
}

impl StderrTail {
    fn done(&self) -> bool {
        self.pipe.is_none()
    }

    async fn fill(&mut self) {
        let Some(pipe) = self.pipe.as_mut() else {
            return;
        };
        let mut chunk = [0u8; 1024];
        match pipe.read(&mut chunk).await {
            Ok(0) | Err(_) => self.pipe = None,
            Ok(n) => {
                self.tail.extend_from_slice(&chunk[..n]);
                if self.tail.len() > STDERR_TAIL_BYTES {
                    let cut = self.tail.len() - STDERR_TAIL_BYTES;
                    self.tail.drain(..cut);
                }
            }
        }
    }

    async fn drain(&mut self) {
        while !self.done() {
            self.fill().await;
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.tail).into_owned()
    }
}

/// Waits until the process exits, leaving it unreaped (waitid with WNOWAIT): the caller's Child
/// reaps it afterwards. A non-blocking poll inside the read, so dropping the read stops it at
/// once, and it only runs while the Child (and so the pid) is still unreaped: it can never wait on
/// a pid reused by another process (review: no blocking-pool job keyed by a bare pid).
#[cfg(unix)]
async fn exited_unreaped(pid: u32) -> Result<(), ()> {
    let pid = libc::id_t::try_from(pid).map_err(|_| ())?;
    let mut pause = Duration::from_millis(1);
    while !has_exited(pid)? {
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(Duration::from_millis(25));
    }
    Ok(())
}

/// One non-blocking, non-reaping look: has the process exited?
#[cfg(unix)]
fn has_exited(pid: libc::id_t) -> Result<bool, ()> {
    loop {
        // SAFETY: a zeroed siginfo_t is a valid out-parameter; nothing else is touched.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                pid,
                &mut info,
                libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
            )
        };
        if rc == 0 {
            // With WNOHANG and no change yet, si_pid stays 0.
            return Ok(siginfo_pid(&info) != 0);
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return Err(());
        }
    }
}

#[cfg(target_os = "linux")]
fn siginfo_pid(info: &libc::siginfo_t) -> libc::pid_t {
    // SAFETY: waitid filled a child-state siginfo_t (or left it zeroed).
    unsafe { info.si_pid() }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn siginfo_pid(info: &libc::siginfo_t) -> libc::pid_t {
    info.si_pid
}

#[cfg(unix)]
fn kill_group(group: i32) {
    // SAFETY: signals a process group this value created, while its leader is unreaped; no
    // memory is touched.
    unsafe {
        libc::kill(-group, libc::SIGKILL);
    }
}

impl Drop for Contained {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        #[cfg(unix)]
        if let Some(group) = self.group {
            kill_group(group);
        }
        let _ = self.child.start_kill();
    }
}

/// Reads `op://` references with the 1Password CLI (v1 `readOnePassword`). Each provider name (the
/// reference's `provider`) maps to the 1Password account it reads from.
pub struct OnePasswordReader {
    accounts: Accounts,
    program: String,
    run: Arc<dyn Run>,
    /// The process-wide read gate (its own in tests); every read takes it, so calling this
    /// reader directly cannot bypass it (review P2).
    admission: Arc<ReadAdmission>,
    /// Values process starts read in the last [VALUE_CACHE_TTL]; zeroized when dropped.
    cache: ValueCache,
}

impl std::fmt::Debug for OnePasswordReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OnePasswordReader").finish_non_exhaustive()
    }
}

/// Maximum size of `<data_dir>/secret-providers.json` read when configuring 1Password accounts.
pub(crate) const MAX_PROVIDERS_FILE_BYTES: u64 = 64 * 1024;
pub(crate) const PROVIDERS_FILE: &str = "secret-providers.json";
pub(crate) const ONE_PASSWORD_KIND: &str = "one_password";
/// The provider name that clients sent before accounts could be chosen. It never named an entry.
pub const UNNAMED_PROVIDER: &str = "1password";

#[derive(serde::Deserialize)]
pub(crate) struct SecretProviderEntry {
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) config: Option<serde_json::Value>,
}

#[derive(serde::Deserialize)]
struct OnePasswordEntryConfig {
    account: String,
    #[serde(default)]
    vault: Option<String>,
}

/// An account to read from, and the vault for references that name none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredAccount {
    pub account: String,
    pub vault: Option<String>,
}

enum Accounts {
    Fixed(HashMap<String, ConfiguredAccount>),
    /// Read for each secret, so an edit in Settings counts at once.
    DataDir(PathBuf),
}

impl Accounts {
    fn get(&self, provider: &str) -> Option<ConfiguredAccount> {
        let read;
        let accounts = match self {
            Self::Fixed(accounts) => accounts,
            Self::DataDir(dir) => {
                read = load_accounts_from_data_dir(dir);
                &read
            }
        };
        if let Some(account) = accounts.get(provider) {
            return Some(account.clone());
        }
        // With several accounts it would be a guess.
        let mut all = accounts.values();
        match (all.next(), all.next()) {
            (Some(only), None) if provider == UNNAMED_PROVIDER => Some(only.clone()),
            _ => None,
        }
    }
}

pub(crate) fn is_provider_slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Reads `<data_dir>/secret-providers.json` (v1 `ServerSettings.secretProviders` shape: `{ "<slug>": {
/// "kind": "...", "config": {...} } }`). A missing file is an empty map; a malformed or unreadable one
/// logs a value-free warning and is an empty map.
pub(crate) fn read_provider_entries(data_dir: &Path) -> HashMap<String, SecretProviderEntry> {
    let path = data_dir.join(PROVIDERS_FILE);
    let metadata = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return HashMap::new(),
        Err(_) => {
            tracing::warn!("could not stat secret-providers.json; provider references unavailable");
            return HashMap::new();
        }
    };
    if !metadata.is_file() || metadata.len() > MAX_PROVIDERS_FILE_BYTES {
        tracing::warn!(
            "secret-providers.json is not a valid file; provider references unavailable"
        );
        return HashMap::new();
    }
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(_) => {
            tracing::warn!("could not read secret-providers.json; provider references unavailable");
            return HashMap::new();
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(map) => map,
        Err(_) => {
            tracing::warn!(
                "could not parse secret-providers.json; provider references unavailable"
            );
            HashMap::new()
        }
    }
}

/// Loads configured 1Password provider accounts from `<data_dir>/secret-providers.json` (entries of
/// kind `one_password` with `config.account`); see [read_provider_entries].
pub fn load_accounts_from_data_dir(data_dir: &Path) -> HashMap<String, ConfiguredAccount> {
    let mut accounts = HashMap::new();
    for (slug, entry) in read_provider_entries(data_dir) {
        if entry.kind == ONE_PASSWORD_KIND
            && is_provider_slug(&slug)
            && let Some(cfg) = entry
                .config
                .and_then(|config| serde_json::from_value::<OnePasswordEntryConfig>(config).ok())
            && is_account(&cfg.account)
        {
            let vault =
                (cfg.vault).filter(|vault| super::provider_accounts::is_default_vault(vault));
            let account = cfg.account;
            accounts.insert(slug, ConfiguredAccount { account, vault });
        }
    }
    accounts
}

impl OnePasswordReader {
    /// `accounts`: provider name -> 1Password account.
    pub fn new(accounts: HashMap<String, String>) -> Self {
        Self::with_run(accounts, "op", Arc::new(BoundedRun::default()))
    }

    /// Uses the accounts in `<data_dir>/secret-providers.json`. An unknown provider fails closed without starting `op`.
    pub fn from_data_dir(data_dir: &Path) -> Self {
        let mut reader = Self::new(HashMap::new());
        reader.accounts = Accounts::DataDir(data_dir.to_owned());
        reader
    }

    /// [Self::new] with another program and runner (tests).
    pub fn with_run(accounts: HashMap<String, String>, program: &str, run: Arc<dyn Run>) -> Self {
        let accounts = (accounts.into_iter())
            .map(|(id, account)| {
                let vault = None;
                (id, ConfiguredAccount { account, vault })
            })
            .collect();
        Self {
            accounts: Accounts::Fixed(accounts),
            program: program.to_owned(),
            run,
            admission: shared_admission(),
            cache: ValueCache::default(),
        }
    }

    /// With its own read gate (tests that fill the gate).
    #[cfg(test)]
    fn with_admission(mut self, admission: Arc<ReadAdmission>) -> Self {
        self.admission = admission;
        self
    }

    /// One read, without the gate: only through [Unadmitted] under the gate.
    async fn read_unadmitted(&self, reference: &SecretReference) -> Result<SecretValue, ()> {
        let ConfiguredAccount { account, vault } =
            self.accounts.get(&reference.provider).ok_or(())?;
        let path = with_default_vault(&reference.reference, vault.as_deref()).map_err(|_| ())?;
        // Checked before any process starts, so neither can become an option.
        if !is_account(&account) || !is_one_password_reference(&path) {
            return Err(());
        }
        let args = [
            "--cache=false".to_owned(),
            "read".to_owned(),
            format!("--account={account}"),
            "--no-newline".to_owned(),
            path,
        ];
        let output = self.run.run(&self.program, &args).await?;
        // Not UTF-8 is refused (v1 decoded lossily; a changed secret is never handed on).
        let value = String::from_utf8(output).map_err(|_| ())?;
        // An empty secret is refused rather than letting a caller fall back to another credential.
        if value.trim().is_empty() {
            return Err(());
        }
        Ok(SecretValue::new(value))
    }

    /// One read with options, without the gate: a per-project account (else the provider's), a
    /// default vault for `op://<item>/<field>`, and for a process start [PROCESS_START_BUDGET] and
    /// the cache.
    async fn read_with_unadmitted(
        &self,
        reference: &SecretReference,
        options: &ReadOptions,
    ) -> Result<SecretValue, ReadFailure> {
        let configured = match options.one_password_account {
            Some(_) => None,
            None => self.accounts.get(&reference.provider),
        };
        let configured = configured.as_ref();
        let vault = (options.one_password_vault.as_deref())
            .or_else(|| configured.and_then(|configured| configured.vault.as_deref()));
        let path = with_default_vault(&reference.reference, vault)?;
        let account = (options.one_password_account.as_deref())
            .or_else(|| configured.map(|configured| configured.account.as_str()));
        // Checked before any process starts, so neither can become an option.
        if account.is_some_and(|account| !is_account(account)) {
            return Err(ReadFailure::invalid_reference(
                "The 1Password account name is not valid.",
            ));
        }
        if !is_one_password_reference(&path) {
            return Err(ReadFailure::invalid_reference(
                "The reference is not a valid op:// path.",
            ));
        }
        let process_start = options.budget == ReadBudget::ProcessStart;
        let key = format!("{}\u{0}{path}", account.unwrap_or(""));
        if process_start && let Some(value) = self.cache.get(&key) {
            return Ok(value);
        }
        let timeout = if process_start {
            PROCESS_START_BUDGET
        } else {
            READ_TIMEOUT
        };
        let mut args = vec!["--cache=false".to_owned(), "read".to_owned()];
        if let Some(account) = account {
            args.push(format!("--account={account}"));
        }
        args.extend(["--no-newline".to_owned(), path]);
        let output =
            tokio::time::timeout(timeout, self.run.run_within(&self.program, &args, timeout))
                .await
                .map_err(|_| ReadFailure::timed_out(TOOL, timeout))?
                .map_err(|failure| failure.into_read_failure(TOOL, timeout))?;
        let output = ZeroOnDrop(output);
        // Not UTF-8 is refused (a changed secret is never handed on); so is an empty one.
        let value = std::str::from_utf8(&output.0)
            .map_err(|_| ReadFailure::new(ReadFailureCode::NotText, "The secret is not text."))?;
        if value.trim().is_empty() {
            return Err(ReadFailure::new(
                ReadFailureCode::EmptyValue,
                "The secret is empty.",
            ));
        }
        let value = SecretValue::new(value);
        if process_start {
            self.cache.put(key, value.clone());
        }
        Ok(value)
    }

    /// How many values the process-start cache holds (tests).
    #[cfg(test)]
    fn cached_values(&self) -> usize {
        self.cache.len()
    }
}

/// The ungated read, handed to the gate.
struct Unadmitted<'a>(&'a OnePasswordReader);

#[async_trait]
impl ReferenceReader for Unadmitted<'_> {
    async fn read(&self, reference: &SecretReference) -> Result<SecretValue, ()> {
        self.0.read_unadmitted(reference).await
    }
}

#[async_trait]
impl ReferenceReader for OnePasswordReader {
    async fn read(&self, reference: &SecretReference) -> Result<SecretValue, ()> {
        self.admission.read(&Unadmitted(self), reference).await
    }

    async fn read_with(
        &self,
        reference: &SecretReference,
        options: &ReadOptions,
    ) -> Result<SecretValue, ReadFailure> {
        let _permit = self
            .admission
            .enter()
            .await
            .map_err(|()| ReadFailure::busy())?;
        self.read_with_unadmitted(reference, options).await
    }

    fn admitted_reader(&self) -> Option<&dyn GatedReader> {
        Some(self)
    }

    fn forget_cached_values(&self) {
        self.cache.clear();
    }
}

impl sealed::Sealed for OnePasswordReader {}
impl GatedReader for OnePasswordReader {}

#[cfg(test)]
#[path = "one_password_tests.rs"]
mod tests;
