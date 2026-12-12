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
use std::path::Path;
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
    static NAME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[A-Za-z0-9._-](?:[A-Za-z0-9 ._-]*[A-Za-z0-9._-])?$").expect("vault pattern")
    });
    value.len() <= 128 && NAME.is_match(value)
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
        let mut command = tokio::process::Command::new(program);
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        command.no_console_window();
        command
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
    accounts: HashMap<String, String>,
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
const MAX_PROVIDERS_FILE_BYTES: u64 = 64 * 1024;
const PROVIDERS_FILE: &str = "secret-providers.json";

#[derive(serde::Deserialize)]
pub(crate) struct SecretProviderEntry {
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) config: Option<serde_json::Value>,
}

#[derive(serde::Deserialize)]
struct OnePasswordEntryConfig {
    account: String,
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
pub fn load_accounts_from_data_dir(data_dir: &Path) -> HashMap<String, String> {
    let mut accounts = HashMap::new();
    for (slug, entry) in read_provider_entries(data_dir) {
        if entry.kind == "one_password"
            && is_provider_slug(&slug)
            && let Some(cfg) = entry
                .config
                .and_then(|config| serde_json::from_value::<OnePasswordEntryConfig>(config).ok())
            && is_account(&cfg.account)
        {
            accounts.insert(slug, cfg.account);
        }
    }
    accounts
}

impl OnePasswordReader {
    /// `accounts`: provider name -> 1Password account.
    pub fn new(accounts: HashMap<String, String>) -> Self {
        Self::with_run(accounts, "op", Arc::new(BoundedRun::default()))
    }

    /// Loads configured 1Password accounts from `<data_dir>/secret-providers.json` (empty map when
    /// none are configured, so unknown providers fail closed without starting `op`).
    pub fn from_data_dir(data_dir: &Path) -> Self {
        Self::new(load_accounts_from_data_dir(data_dir))
    }

    /// [Self::new] with another program and runner (tests).
    pub fn with_run(accounts: HashMap<String, String>, program: &str, run: Arc<dyn Run>) -> Self {
        Self {
            accounts,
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
        let account = self.accounts.get(&reference.provider).ok_or(())?;
        // Checked before any process starts, so neither can become an option.
        if !is_account(account) || !is_one_password_reference(&reference.reference) {
            return Err(());
        }
        let args = [
            "--cache=false".to_owned(),
            "read".to_owned(),
            format!("--account={account}"),
            "--no-newline".to_owned(),
            reference.reference.clone(),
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
        let path = with_default_vault(&reference.reference, options.one_password_vault.as_deref())?;
        let account = (options.one_password_account.as_deref())
            .or_else(|| self.accounts.get(&reference.provider).map(String::as_str));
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
mod tests {
    use std::sync::Mutex;

    use super::*;

    const REF: &str = "op://vault/item/field";

    struct FakeRun {
        output: Result<Vec<u8>, ()>,
        calls: Mutex<Vec<(String, Vec<String>)>>,
    }

    impl FakeRun {
        fn new(output: Result<&str, ()>) -> Arc<Self> {
            Arc::new(Self {
                output: output.map(|o| o.as_bytes().to_vec()),
                calls: Mutex::new(Vec::new()),
            })
        }
    }

    #[async_trait]
    impl Run for FakeRun {
        async fn run(&self, program: &str, args: &[String]) -> Result<Vec<u8>, ()> {
            self.calls
                .lock()
                .unwrap()
                .push((program.to_owned(), args.to_vec()));
            self.output.clone()
        }
    }

    fn reader(account: &str, run: Arc<impl Run + 'static>) -> OnePasswordReader {
        OnePasswordReader::with_run(
            HashMap::from([("1password".to_owned(), account.to_owned())]),
            "op",
            run,
        )
    }

    fn reference(value: &str) -> SecretReference {
        serde_json::from_value(serde_json::json!({"provider": "1password", "reference": value}))
            .unwrap()
    }

    // v1 onePassword.test.ts:5 "returns the exact secret without revealing it in an error".
    #[tokio::test]
    async fn returns_the_exact_secret_and_runs_v1s_command() {
        let run = FakeRun::new(Ok("  secret\n"));
        let value = reader("account", run.clone())
            .read(&reference(REF))
            .await
            .unwrap();
        assert_eq!(value.expose(), "  secret\n");
        assert!(!format!("{value:?}").contains("secret\n"));
        assert_eq!(
            run.calls.lock().unwrap().as_slice(),
            [(
                "op".to_owned(),
                [
                    "--cache=false",
                    "read",
                    "--account=account",
                    "--no-newline",
                    REF
                ]
                .map(String::from)
                .to_vec()
            )]
        );
    }

    // v1 :19 "rejects invalid account and reference before starting a process".
    #[tokio::test]
    async fn rejects_an_invalid_account_or_reference_before_starting_a_process() {
        let run = FakeRun::new(Ok("secret"));
        assert!(
            reader("--help", run.clone())
                .read(&reference(REF))
                .await
                .is_err()
        );
        for bad in [
            "op://vault/item",
            "https://vault/item/field",
            "op://vault/item/field?X=1",
        ] {
            assert!(
                reader("account", run.clone())
                    .read(&reference(bad))
                    .await
                    .is_err()
            );
        }
        let unknown: SecretReference =
            serde_json::from_value(serde_json::json!({"provider": "other", "reference": REF}))
                .unwrap();
        assert!(reader("account", run.clone()).read(&unknown).await.is_err());
        assert!(run.calls.lock().unwrap().is_empty());
    }

    // v1 :28 and :40: a failed process or an empty value is a value-free failure, never a
    // fallback.
    #[tokio::test]
    async fn a_failed_process_or_an_empty_value_is_refused() {
        assert!(
            reader("account", FakeRun::new(Err(())))
                .read(&reference(REF))
                .await
                .is_err()
        );
        assert!(
            reader("account", FakeRun::new(Ok(" \n")))
                .read(&reference(REF))
                .await
                .is_err()
        );
    }

    #[test]
    fn accepts_v1s_reference_shapes() {
        for good in [
            REF,
            "op://Private Vault/My Item/section/field",
            "op://v/i/f?attribute=otp",
        ] {
            assert!(is_one_password_reference(good), "{good}");
        }
        for bad in [
            "op:// vault/item/field",
            "op://v/i/f/g/h",
            &format!("op://v/i/{}", "f".repeat(1020)),
        ] {
            assert!(!is_one_password_reference(bad), "{bad}");
        }
    }

    // v1 :48 "captures successful output but refuses oversized output".
    #[cfg(unix)]
    #[tokio::test]
    async fn the_bounded_run_returns_stdout_and_refuses_oversized_output() {
        let run = BoundedRun::default();
        let sh = |script: &str| vec!["-c".to_owned(), script.to_owned()];
        assert_eq!(
            run.run("sh", &sh("printf fixture")).await.unwrap(),
            b"fixture"
        );
        assert!(
            run.run("sh", &sh("head -c 1048577 /dev/zero"))
                .await
                .is_err()
        );
        assert!(run.run("sh", &sh("printf x; exit 3")).await.is_err());
    }

    /// A runner whose runs wait until released, counting how many are running.
    struct HeldRun {
        running: std::sync::atomic::AtomicUsize,
        release: tokio::sync::Semaphore,
    }

    #[async_trait]
    impl Run for HeldRun {
        async fn run(&self, _program: &str, _args: &[String]) -> Result<Vec<u8>, ()> {
            self.running
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.release.acquire().await.map_err(|_| ())?.forget();
            Ok(b"held-value".to_vec())
        }
    }

    // Review P2: calling the public reader directly goes through the gate: eight run, 128 wait,
    // the next is refused at once.
    #[tokio::test]
    async fn direct_reads_take_the_gate_eight_running_128_waiting_then_refused() {
        use std::sync::atomic::Ordering;
        let run = Arc::new(HeldRun {
            running: std::sync::atomic::AtomicUsize::new(0),
            release: tokio::sync::Semaphore::new(0),
        });
        let gate = Arc::new(ReadAdmission::new());
        let reader = Arc::new(
            OnePasswordReader::with_run(
                HashMap::from([("1password".to_owned(), "account".to_owned())]),
                "op",
                run.clone(),
            )
            .with_admission(gate),
        );
        let mut reads = Vec::new();
        for _ in 0..(8 + 128) {
            let reader = reader.clone();
            reads.push(tokio::spawn(
                async move { reader.read(&reference(REF)).await },
            ));
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            while run.running.load(Ordering::SeqCst) < 8 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        assert_eq!(run.running.load(Ordering::SeqCst), 8, "eight at a time");
        let refused = tokio::time::timeout(Duration::from_secs(1), reader.read(&reference(REF)))
            .await
            .expect("refused at once, not queued");
        assert!(refused.is_err());
        run.release.add_permits(8 + 128);
        for read in reads {
            assert_eq!(read.await.unwrap().unwrap().expose(), "held-value");
        }
        // Through read_reference too, without taking the gate twice.
        run.release.add_permits(1);
        assert_eq!(
            crate::secrets::read_reference(reader.as_ref(), &reference(REF))
                .await
                .unwrap()
                .expose(),
            "held-value"
        );
    }

    // v1 :19: a reference with a newline and an option never reaches a process.
    #[test]
    fn a_reference_carrying_a_newline_and_an_option_is_refused() {
        assert!(!is_one_password_reference("op://vault/item/field\n--help"));
        // A name may contain "--" (v1 too); it is still one op:// argument, never an option.
        assert!(is_one_password_reference("op://vault/item/--help"));
    }

    #[tokio::test]
    async fn output_that_is_not_utf8_is_refused() {
        let run = Arc::new(FakeRun {
            output: Ok(vec![0xff, 0xfe, b'a']),
            calls: Mutex::new(Vec::new()),
        });
        assert!(reader("account", run).read(&reference(REF)).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_output_limit_is_exact() {
        let run = BoundedRun {
            timeout: READ_TIMEOUT,
            max_output: 8,
        };
        let sh = |script: &str| vec!["-c".to_owned(), script.to_owned()];
        assert_eq!(
            run.run("sh", &sh("printf 12345678")).await.unwrap(),
            b"12345678"
        );
        assert!(run.run("sh", &sh("printf 123456789")).await.is_err());
    }

    // A real process: arguments arrive as given (no shell splitting), stdin is closed (EOF at
    // once) and stderr is not captured.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_real_process_gets_the_exact_arguments_and_closed_streams() {
        let run = BoundedRun::default();
        let args = [
            "-c",
            r#"read line || printf eof; printf ' %s' "$0" "$@"; printf leaked >&2"#,
            "argv0",
            "a b",
            "--c",
        ]
        .map(String::from);
        assert_eq!(
            String::from_utf8(run.run("sh", &args).await.unwrap()).unwrap(),
            "eof argv0 a b --c"
        );
    }

    /// A reader elsewhere that forwards a gated reader: its reads go to that reader, through
    /// the gate; its own read is never called (review 2: no transferable token).
    struct Forwarding {
        inner: OnePasswordReader,
        own_reads: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl ReferenceReader for Forwarding {
        async fn read(&self, _reference: &SecretReference) -> Result<SecretValue, ()> {
            self.own_reads
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(SecretValue::new("ungated"))
        }

        fn admitted_reader(&self) -> Option<&dyn GatedReader> {
            Some(&self.inner)
        }
    }

    #[tokio::test]
    async fn forwarding_a_gated_reader_only_delegates_to_it() {
        let forwarding = Forwarding {
            inner: reader("account", FakeRun::new(Ok("gated-value"))),
            own_reads: std::sync::atomic::AtomicUsize::new(0),
        };
        let value = crate::secrets::read_reference(&forwarding, &reference(REF))
            .await
            .unwrap();
        assert_eq!(value.expose(), "gated-value");
        assert_eq!(
            forwarding
                .own_reads
                .load(std::sync::atomic::Ordering::SeqCst),
            0
        );
    }

    /// Real child processes, following the owner's rule for tests with a fake child and a short
    /// deadline (AGENTS.md, 2026-11-30): the child proves it started (its pid file and a
    /// descendant's) before the deadline is armed or the read is dropped, and the end is polled
    /// for (bounded), never read after a fixed sleep.
    #[cfg(unix)]
    mod processes {
        use std::path::Path;
        use std::time::Instant;

        use super::*;

        async fn within_10s(mut done: impl FnMut() -> bool) -> bool {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(10) {
                if done() {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            done()
        }

        /// Running, not a zombie waiting to be reaped.
        fn alive(pid: &str) -> bool {
            let out = std::process::Command::new("ps")
                .args(["-o", "stat=", "-p", pid])
                .output()
                .unwrap();
            let stat = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            !stat.is_empty() && !stat.starts_with('Z')
        }

        /// A shell that starts a descendant, writes both pids, then runs `then`.
        fn script(dir: &Path, then: &str) -> Vec<String> {
            let d = dir.display();
            vec![
                "-c".to_owned(),
                format!("sleep 30 & echo $! > '{d}/kid'; echo $$ > '{d}/pid'; {then}"),
            ]
        }

        fn complete(path: &Path) -> Option<String> {
            let text = std::fs::read_to_string(path).ok()?;
            text.ends_with('\n').then(|| text.trim().to_owned())
        }

        /// Waits (bounded) until the shell and its descendant have written their pids.
        async fn started(dir: &Path) -> (String, String) {
            assert!(
                within_10s(
                    || complete(&dir.join("pid")).is_some() && complete(&dir.join("kid")).is_some()
                )
                .await,
                "the child started"
            );
            let pids = (
                complete(&dir.join("pid")).unwrap(),
                complete(&dir.join("kid")).unwrap(),
            );
            assert!(
                alive(&pids.0) && alive(&pids.1),
                "both are running before the end"
            );
            pids
        }

        async fn assert_gone((pid, kid): (String, String)) {
            assert!(
                within_10s(|| !alive(&pid) && !alive(&kid)).await,
                "the child {pid} and its descendant {kid} were ended"
            );
        }

        #[tokio::test]
        async fn a_timeout_ends_the_child_and_its_descendants() {
            let dir = tempfile::tempdir().unwrap();
            let child = Contained::spawn("sh", &script(dir.path(), "wait")).unwrap();
            let pids = started(dir.path()).await;
            assert!(
                child
                    .finish(Duration::from_millis(200), MAX_OUTPUT_BYTES)
                    .await
                    .is_err()
            );
            assert_gone(pids).await;
        }

        #[tokio::test]
        async fn oversized_output_ends_the_child_and_its_descendants() {
            let dir = tempfile::tempdir().unwrap();
            let child =
                Contained::spawn("sh", &script(dir.path(), "printf 123456789; wait")).unwrap();
            let pids = started(dir.path()).await;
            assert!(child.finish(READ_TIMEOUT, 4).await.is_err());
            assert_gone(pids).await;
        }

        /// The descendant's pid, once written.
        async fn descendant(dir: &Path) -> String {
            assert!(
                within_10s(|| complete(&dir.join("kid")).is_some()).await,
                "the descendant started"
            );
            complete(&dir.join("kid")).unwrap()
        }

        /// Runs a shell that starts a detached descendant, waits until the test lets it go, then
        /// runs `end`; returns the read's result and the descendant's pid. The descendant proves it
        /// runs before the leader may exit (owner fake-child rule).
        async fn run_leaving_a_descendant(end: &str) -> (Result<Vec<u8>, ()>, String) {
            let dir = tempfile::tempdir().unwrap();
            let d = dir.path().display();
            let script = vec![
                "-c".to_owned(),
                format!(
                    "sleep 30 >/dev/null & echo $! > '{d}/kid'; \\
                     while [ ! -f '{d}/go' ]; do sleep 0.05; done; {end}"
                ),
            ];
            let child = Contained::spawn("sh", &script).unwrap();
            let read = tokio::spawn(child.finish(READ_TIMEOUT, MAX_OUTPUT_BYTES));
            let kid = descendant(dir.path()).await;
            assert!(alive(&kid), "the descendant runs before the leader exits");
            std::fs::write(dir.path().join("go"), b"").unwrap();
            (read.await.unwrap(), kid)
        }

        // Review 2: a successful exit still ends what the child left running (its stdout
        // detached so the read can finish), and a failed exit does too.
        #[tokio::test]
        async fn a_successful_read_ends_what_the_child_left_running() {
            let (output, kid) = run_leaving_a_descendant("printf ok").await;
            assert_eq!(output.unwrap(), b"ok");
            assert!(
                within_10s(|| !alive(&kid)).await,
                "the leftover {kid} was ended"
            );
        }

        #[tokio::test]
        async fn a_failed_exit_ends_what_the_child_left_running() {
            let (output, kid) = run_leaving_a_descendant("exit 3").await;
            assert!(output.is_err());
            assert!(
                within_10s(|| !alive(&kid)).await,
                "the leftover {kid} was ended"
            );
        }

        // Review 3: a read dropped while it waits for the leader's exit ends the group and leaves
        // no wait behind (the leader closed stdout early, so the read is in that wait).
        #[tokio::test]
        async fn a_read_dropped_while_waiting_for_the_exit_ends_the_child() {
            let dir = tempfile::tempdir().unwrap();
            let d = dir.path().display();
            let script = vec![
                "-c".to_owned(),
                format!("exec 1>&-; echo $$ > '{d}/pid'; sleep 30"),
            ];
            let child = Contained::spawn("sh", &script).unwrap();
            let read = tokio::spawn(child.finish(READ_TIMEOUT, MAX_OUTPUT_BYTES));
            assert!(
                within_10s(|| complete(&dir.path().join("pid")).is_some()).await,
                "the child started"
            );
            let pid = complete(&dir.path().join("pid")).unwrap();
            assert!(alive(&pid));
            read.abort();
            assert!(read.await.unwrap_err().is_cancelled());
            assert!(
                within_10s(|| !alive(&pid)).await,
                "the child {pid} was ended"
            );
        }

        #[tokio::test]
        async fn a_dropped_read_ends_the_child_and_its_descendants() {
            let dir = tempfile::tempdir().unwrap();
            let child = Contained::spawn("sh", &script(dir.path(), "wait")).unwrap();
            let pids = started(dir.path()).await;
            let read = tokio::spawn(child.finish(READ_TIMEOUT, MAX_OUTPUT_BYTES));
            read.abort();
            assert!(read.await.unwrap_err().is_cancelled());
            assert_gone(pids).await;
        }
    }

    /// A runner that records the deadline it was given and answers after `delay` (tokio time).
    struct TimedRun {
        delay: Duration,
        calls: Mutex<Vec<(Vec<String>, Duration)>>,
    }

    impl TimedRun {
        fn new(delay: Duration) -> Arc<Self> {
            Arc::new(Self {
                delay,
                calls: Mutex::new(Vec::new()),
            })
        }

        fn calls(&self) -> usize {
            self.calls.lock().unwrap().len()
        }
    }

    #[async_trait]
    impl Run for TimedRun {
        async fn run(&self, _program: &str, _args: &[String]) -> Result<Vec<u8>, ()> {
            unreachable!("option reads use run_within")
        }

        async fn run_within(
            &self,
            _program: &str,
            args: &[String],
            timeout: Duration,
        ) -> Result<Vec<u8>, RunFailure> {
            self.calls.lock().unwrap().push((args.to_vec(), timeout));
            tokio::time::sleep(self.delay).await;
            Ok(b"timed-s3cret".to_vec())
        }
    }

    fn start_options() -> ReadOptions {
        ReadOptions {
            budget: ReadBudget::ProcessStart,
            ..ReadOptions::default()
        }
    }

    // A process start gets 3.5 s (the runner's deadline and the read's own); an explicit fill keeps
    // v1's 45 s. Per-project account and default vault reach op as one argument each.
    #[tokio::test]
    async fn a_process_start_gets_3_5_s_and_an_explicit_fill_45_s() {
        let run = TimedRun::new(Duration::ZERO);
        let reader = reader("provider-account", run.clone());
        let options = ReadOptions {
            one_password_account: Some("project-account".into()),
            one_password_vault: Some("Team Vault".into()),
            ..start_options()
        };
        reader
            .read_with(&reference("op://item/field"), &options)
            .await
            .unwrap();
        reader
            .read_with(&reference(REF), &ReadOptions::default())
            .await
            .unwrap();
        let calls = run.calls.lock().unwrap().clone();
        assert_eq!(calls[0].1, Duration::from_millis(3_500));
        assert_eq!(
            calls[0].0,
            [
                "--cache=false",
                "read",
                "--account=project-account",
                "--no-newline",
                "op://Team Vault/item/field"
            ]
        );
        assert_eq!(calls[1].1, READ_TIMEOUT);
        assert_eq!(calls[1].0[2], "--account=provider-account");
    }

    #[tokio::test(start_paused = true)]
    async fn a_process_start_read_slower_than_3_5_s_fails_and_a_fill_waits() {
        let slow = TimedRun::new(Duration::from_secs(10));
        let reader = reader("account", slow.clone());
        let started = tokio::time::Instant::now();
        let failure = reader
            .read_with(&reference(REF), &start_options())
            .await
            .unwrap_err();
        assert_eq!(started.elapsed(), PROCESS_START_BUDGET);
        assert_eq!(failure.code, ReadFailureCode::TimedOut);
        assert_eq!(
            failure.message,
            "The 1Password CLI (op) did not answer within 3.5 s."
        );
        // Through the shared entry point too, the gate wait included.
        let failure =
            crate::read_options::read_reference_with(&reader, &reference(REF), &start_options())
                .await
                .unwrap_err();
        assert_eq!(failure.code, ReadFailureCode::TimedOut);
        let value = reader
            .read_with(&reference(REF), &ReadOptions::default())
            .await
            .unwrap();
        assert_eq!(value.expose(), "timed-s3cret");
    }

    // Process starts share one read for 60 s; explicit fills never use the cache; a check (forget)
    // empties it, and so does expiry.
    #[tokio::test(start_paused = true)]
    async fn process_start_values_are_cached_for_60_s_and_forgotten_on_check() {
        let run = TimedRun::new(Duration::ZERO);
        let reader = reader("account", run.clone());
        let read = |options: ReadOptions| {
            let reader = &reader;
            async move { reader.read_with(&reference(REF), &options).await.unwrap() }
        };
        assert_eq!(read(start_options()).await.expose(), "timed-s3cret");
        assert_eq!(read(start_options()).await.expose(), "timed-s3cret");
        assert_eq!(run.calls(), 1, "the second start read the cache");
        assert_eq!(reader.cached_values(), 1);
        read(ReadOptions::default()).await;
        assert_eq!(run.calls(), 2, "an explicit fill reads op");

        tokio::time::advance(VALUE_CACHE_TTL).await;
        read(start_options()).await;
        assert_eq!(run.calls(), 3, "an expired value is read again");

        reader.forget_cached_values();
        assert_eq!(reader.cached_values(), 0);
        read(start_options()).await;
        assert_eq!(run.calls(), 4, "a check empties the cache");
        // Another account is another entry.
        reader
            .read_with(
                &reference(REF),
                &ReadOptions {
                    one_password_account: Some("other".into()),
                    ..start_options()
                },
            )
            .await
            .unwrap();
        assert_eq!(run.calls(), 5);
    }

    #[tokio::test]
    async fn option_reads_refuse_bad_accounts_vaults_and_references_before_a_process() {
        let run = TimedRun::new(Duration::ZERO);
        let reader = reader("account", run.clone());
        for options in [
            ReadOptions {
                one_password_account: Some("--help".into()),
                ..start_options()
            },
            ReadOptions {
                one_password_vault: Some("../x".into()),
                ..start_options()
            },
        ] {
            let failure = reader
                .read_with(&reference(REF), &options)
                .await
                .unwrap_err();
            assert_eq!(failure.code, ReadFailureCode::InvalidReference);
        }
        // Two segments without a default vault are not a reference.
        let failure = reader
            .read_with(&reference("op://item/field"), &start_options())
            .await
            .unwrap_err();
        assert_eq!(failure.code, ReadFailureCode::InvalidReference);
        assert_eq!(run.calls(), 0);
        assert_eq!(
            with_default_vault("op://v/i/f", Some("Other")).unwrap(),
            "op://v/i/f",
            "three segments keep their own vault"
        );
    }

    #[test]
    fn loads_valid_one_password_accounts_from_data_dir_and_skips_invalid_entries() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_accounts_from_data_dir(dir.path()).is_empty());

        std::fs::write(
            dir.path().join(PROVIDERS_FILE),
            serde_json::json!({
                "1password": { "kind": "one_password", "config": { "account": "team.1password.com" } },
                "bad-account": { "kind": "one_password", "config": { "account": "--help" } },
                "other-kind": { "kind": "bitwarden", "config": { "account": "bw.example" } },
                "bad slug!": { "kind": "one_password", "config": { "account": "acct" } }
            })
            .to_string(),
        )
        .unwrap();
        let accounts = load_accounts_from_data_dir(dir.path());
        assert_eq!(
            accounts,
            HashMap::from([("1password".to_owned(), "team.1password.com".to_owned())])
        );

        std::fs::write(dir.path().join(PROVIDERS_FILE), "not json").unwrap();
        assert!(load_accounts_from_data_dir(dir.path()).is_empty());
    }
}
