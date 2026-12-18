//! Single-use login-shell exec approvals with exact byte SHA-256 pinning, canonical CWD binding,
//! fresh approval IDs on unsandboxed retries, and approval-wait decoupling from exec deadlines.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::exec_guard::is_posix_env_assignment_token;
use crate::permission_ceiling::{ExecApprovalError, PermissionCeiling, canonicalize_existing_dir};

/// Default bounded capacity for pending allow-once grants and retained consumed replay IDs.
pub const DEFAULT_MAX_ALLOW_ONCE_ENTRIES: usize = 4096;

/// Execution confinement mode bound to an approval ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecExecutionMode {
    Sandboxed,
    Unsandboxed,
}

/// Compute lowercase hex SHA-256 over the exact raw script bytes (no normalization).
pub fn compute_script_bytes_sha256(script_bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(script_bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Constant-time equality comparison for equal-length ASCII hex digests.
fn ct_eq_hex(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Skip a leading `env` wrapper (`/usr/bin/env`, `env`, `-i`, `-u VAR`, `KEY=VAL`, `--`) to locate
/// the real invoked shell binary and its argument slice.
fn unwrap_env_prefix<'a>(argv: &'a [&'a str]) -> &'a [&'a str] {
    let Some(first) = argv.first().copied() else {
        return argv;
    };
    let basename = Path::new(first)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(first);
    if basename != "env" {
        return argv;
    }
    let mut idx = 1usize;
    while idx < argv.len() {
        let tok = argv[idx];
        if tok == "--" {
            return &argv[idx + 1..];
        }
        if tok == "-i" || tok == "-" || tok == "-0" || tok == "--ignore-environment" {
            idx += 1;
            continue;
        }
        if matches!(tok, "-u" | "-C" | "--unset" | "--chdir") {
            idx = idx.saturating_add(2);
            continue;
        }
        if tok.starts_with("-u")
            || tok.starts_with("--unset=")
            || tok.starts_with("--chdir=")
            || is_posix_env_assignment_token(tok)
        {
            idx += 1;
            continue;
        }
        break;
    }
    &argv[idx..]
}

/// Extract the exact raw script bytes when `argv` invokes a POSIX login shell with a single `-c`
/// script (`sh -lc`, `bash -l -c`, `bash -o login -c`, `env bash -lc`, attached `-lc<script>`,
/// etc.).
///
/// Security invariants:
/// - Stops option parsing immediately at `-c` so script contents or trailing arguments never get
///   misinterpreted as shell flags.
/// - Rejects trailing positional arguments (`$0`, `$1`, ...) after a login-shell `-c <script>`
///   fail-closed so unpinned arguments cannot smuggle code into `eval "$1"`.
/// - Returns `Ok(None)` for non-shell or non-login shell commands.
pub fn extract_login_shell_single_script(
    argv: &[&str],
) -> Result<Option<Vec<u8>>, ExecApprovalError> {
    let effective = unwrap_env_prefix(argv);
    let Some(program) = effective.first().copied() else {
        return Ok(None);
    };
    let basename = Path::new(program)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(program);
    let is_shell = matches!(
        basename,
        "sh" | "bash" | "zsh" | "dash" | "fish" | "ash" | "ksh" | "-sh" | "-bash" | "-zsh"
    );
    if !is_shell {
        return Ok(None);
    }

    let mut is_login = basename.starts_with('-');
    let mut i = 1usize;
    while i < effective.len() {
        let arg = effective[i];
        if arg == "--" {
            break;
        }
        if arg == "-l" || arg == "--login" {
            is_login = true;
            i += 1;
            continue;
        }
        if arg == "-o" {
            let Some(&opt) = effective.get(i + 1) else {
                return Err(ExecApprovalError::InvalidInput(
                    "shell -o flag requires an option name".into(),
                ));
            };
            if opt == "login" {
                is_login = true;
            }
            i += 2;
            continue;
        }
        if arg == "-ologin" {
            is_login = true;
            i += 1;
            continue;
        }
        if arg == "-c" {
            let Some(&body) = effective.get(i + 1) else {
                return Err(ExecApprovalError::InvalidInput(
                    "shell -c flag requires a script payload".into(),
                ));
            };
            if !is_login {
                return Ok(None);
            }
            if i + 2 < effective.len() {
                return Err(ExecApprovalError::InvalidInput(
                    "trailing positional arguments after login-shell -c script are forbidden on single-script approval"
                        .into(),
                ));
            }
            return Ok(Some(body.as_bytes().to_vec()));
        }
        if arg.starts_with('-') && !arg.starts_with("--") && arg.len() > 2 {
            let flags = &arg[1..];
            if let Some(c_pos) = flags.find('c') {
                let before_c = &flags[..c_pos];
                let after_c = &flags[c_pos + 1..];
                if before_c.contains('l') {
                    is_login = true;
                }
                // Attached script payload (`-lc'echo hi'`) or remaining flag cluster (`-cl`).
                let (script_bytes, next_idx) = if !after_c.is_empty()
                    && after_c.bytes().all(|b| b.is_ascii_alphabetic())
                    && effective.get(i + 1).is_some()
                    && after_c.contains('l')
                {
                    is_login = true;
                    let body = effective[i + 1];
                    (body.as_bytes().to_vec(), i + 2)
                } else if !after_c.is_empty() {
                    (after_c.as_bytes().to_vec(), i + 1)
                } else {
                    let Some(&body) = effective.get(i + 1) else {
                        return Err(ExecApprovalError::InvalidInput(
                            "combined shell -lc flag requires a script payload".into(),
                        ));
                    };
                    (body.as_bytes().to_vec(), i + 2)
                };
                if !is_login {
                    return Ok(None);
                }
                if next_idx < effective.len() {
                    return Err(ExecApprovalError::InvalidInput(
                        "trailing positional arguments after login-shell -c script are forbidden on single-script approval"
                            .into(),
                    ));
                }
                return Ok(Some(script_bytes));
            }
            if flags.contains('l') {
                is_login = true;
            }
            i += 1;
            continue;
        }
        // First non-option operand stops shell option parsing.
        break;
    }

    Ok(None)
}

/// Sealed single-use execution approval bound to canonical CWD, execution mode, ceiling, and
/// (for login-shell invocations) exact raw script byte SHA-256 digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowOnceGrant {
    approval_id: String,
    canonical_cwd: PathBuf,
    script_sha256: Option<String>,
    execution_mode: ExecExecutionMode,
    ceiling: PermissionCeiling,
}

impl AllowOnceGrant {
    /// Issue a single-use approval for a login-shell single-script invocation, pinning the exact
    /// raw script byte SHA-256 and canonicalized CWD.
    pub fn issue_login_shell(
        approval_id: impl Into<String>,
        cwd: &Path,
        script_bytes: &[u8],
        execution_mode: ExecExecutionMode,
        ceiling: PermissionCeiling,
    ) -> Result<Self, ExecApprovalError> {
        let approval_id = validate_approval_id(approval_id.into())?;
        if script_bytes.is_empty() {
            return Err(ExecApprovalError::InvalidInput(
                "login-shell script payload must not be empty".into(),
            ));
        }
        let canonical_cwd = canonicalize_existing_dir(cwd)?;
        let digest = compute_script_bytes_sha256(script_bytes);
        Ok(Self {
            approval_id,
            canonical_cwd,
            script_sha256: Some(digest),
            execution_mode,
            ceiling: ceiling.normalized(),
        })
    }

    /// Issue a single-use approval for a direct command (non-login-shell) bound to canonical CWD
    /// and execution mode.
    pub fn issue_direct(
        approval_id: impl Into<String>,
        cwd: &Path,
        execution_mode: ExecExecutionMode,
        ceiling: PermissionCeiling,
    ) -> Result<Self, ExecApprovalError> {
        let approval_id = validate_approval_id(approval_id.into())?;
        let canonical_cwd = canonicalize_existing_dir(cwd)?;
        Ok(Self {
            approval_id,
            canonical_cwd,
            script_sha256: None,
            execution_mode,
            ceiling: ceiling.normalized(),
        })
    }

    pub fn approval_id(&self) -> &str {
        &self.approval_id
    }

    pub fn canonical_cwd(&self) -> &Path {
        &self.canonical_cwd
    }

    pub fn script_sha256(&self) -> Option<&str> {
        self.script_sha256.as_deref()
    }

    pub const fn execution_mode(&self) -> ExecExecutionMode {
        self.execution_mode
    }

    pub fn ceiling(&self) -> PermissionCeiling {
        self.ceiling.clone()
    }
}

/// Bounded registry enforcing single-use consumption, canonical CWD verification, login-shell
/// SHA-256 verification, strict direct vs. login-shell type separation, and fresh approval IDs
/// for unsandboxed retries.
#[derive(Debug, Default)]
pub struct AllowOnceRegistry {
    pending: HashMap<String, AllowOnceGrant>,
    consumed: HashSet<String>,
    consumed_order: VecDeque<String>,
    max_entries: usize,
}

impl AllowOnceRegistry {
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_MAX_ALLOW_ONCE_ENTRIES)
    }

    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            pending: HashMap::new(),
            consumed: HashSet::new(),
            consumed_order: VecDeque::new(),
            max_entries: max_entries.max(1),
        }
    }

    /// Register a newly minted allow-once grant. Rejects reusing any already-known or consumed ID.
    pub fn register(&mut self, grant: AllowOnceGrant) -> Result<(), ExecApprovalError> {
        if self.consumed.contains(&grant.approval_id) {
            return Err(ExecApprovalError::ApprovalAlreadyConsumed {
                approval_id: grant.approval_id,
            });
        }
        if self.pending.contains_key(&grant.approval_id) {
            return Err(ExecApprovalError::InvalidInput(format!(
                "duplicate approval_id {:?}",
                grant.approval_id
            )));
        }
        if self.pending.len() >= self.max_entries {
            return Err(ExecApprovalError::RegistryFull {
                limit: self.max_entries,
            });
        }
        self.pending.insert(grant.approval_id.clone(), grant);
        Ok(())
    }

    /// Verify and atomically consume an allow-once approval.
    ///
    /// Security invariants:
    /// - Reusing a consumed ID fails closed with [`ExecApprovalError::ApprovalAlreadyConsumed`]
    ///   (or [`ExecApprovalError::UnsandboxedRetryRequiresNewApprovalId`] when retrying unsandboxed).
    /// - Reusing a `Sandboxed` approval ID for an `Unsandboxed` execution fails closed with
    ///   [`ExecApprovalError::UnsandboxedRetryRequiresNewApprovalId`].
    /// - Direct approvals (`script_sha256 == None`) MUST NOT authorize login-shell script execution
    ///   (`login_shell_script_bytes == Some(_)`), and vice versa.
    /// - Any canonical CWD mismatch or single-byte login-shell script mutation fails closed.
    pub fn consume_and_verify(
        &mut self,
        approval_id: &str,
        execution_cwd: &Path,
        login_shell_script_bytes: Option<&[u8]>,
        requested_mode: ExecExecutionMode,
    ) -> Result<AllowOnceGrant, ExecApprovalError> {
        if self.consumed.contains(approval_id) {
            return if requested_mode == ExecExecutionMode::Unsandboxed {
                Err(ExecApprovalError::UnsandboxedRetryRequiresNewApprovalId {
                    approval_id: approval_id.to_owned(),
                })
            } else {
                Err(ExecApprovalError::ApprovalAlreadyConsumed {
                    approval_id: approval_id.to_owned(),
                })
            };
        }

        let Some(grant) = self.pending.get(approval_id) else {
            return Err(ExecApprovalError::UnknownApprovalId {
                approval_id: approval_id.to_owned(),
            });
        };

        // Unsandboxed retries MUST present a brand-new approval ID explicitly minted for Unsandboxed.
        if requested_mode == ExecExecutionMode::Unsandboxed
            && grant.execution_mode != ExecExecutionMode::Unsandboxed
        {
            return Err(ExecApprovalError::UnsandboxedRetryRequiresNewApprovalId {
                approval_id: approval_id.to_owned(),
            });
        }
        if grant.execution_mode != requested_mode {
            return Err(ExecApprovalError::InvalidInput(format!(
                "approval {:?} was issued for {:?}, not {:?}",
                approval_id, grant.execution_mode, requested_mode
            )));
        }

        let actual_cwd = canonicalize_existing_dir(execution_cwd)?;
        if actual_cwd != grant.canonical_cwd {
            return Err(ExecApprovalError::CwdMismatch {
                approval_id: approval_id.to_owned(),
                expected: grant.canonical_cwd.clone(),
                actual: actual_cwd,
            });
        }

        match (grant.script_sha256.as_deref(), login_shell_script_bytes) {
            (Some(expected_sha), Some(bytes)) => {
                let actual_sha = compute_script_bytes_sha256(bytes);
                if !ct_eq_hex(expected_sha, &actual_sha) {
                    return Err(ExecApprovalError::ScriptHashMismatch {
                        approval_id: approval_id.to_owned(),
                        expected: expected_sha.to_owned(),
                        actual: actual_sha,
                    });
                }
            }
            (Some(expected_sha), None) => {
                return Err(ExecApprovalError::ScriptHashMismatch {
                    approval_id: approval_id.to_owned(),
                    expected: expected_sha.to_owned(),
                    actual: "<missing-script-bytes>".to_owned(),
                });
            }
            (None, Some(_)) => {
                return Err(ExecApprovalError::InvalidInput(format!(
                    "direct approval {approval_id:?} cannot authorize a login-shell script; a script-pinned approval is required"
                )));
            }
            (None, None) => {}
        }

        let consumed_grant = self.pending.remove(approval_id).ok_or_else(|| {
            ExecApprovalError::UnknownApprovalId {
                approval_id: approval_id.to_owned(),
            }
        })?;
        self.record_consumed_id(approval_id.to_owned());
        Ok(consumed_grant)
    }

    fn record_consumed_id(&mut self, approval_id: String) {
        while self.consumed.len() >= self.max_entries {
            if let Some(oldest) = self.consumed_order.pop_front() {
                self.consumed.remove(&oldest);
            } else {
                break;
            }
        }
        self.consumed.insert(approval_id.clone());
        self.consumed_order.push_back(approval_id);
    }
}

/// Decouples human/policy approval-wait time from the command execution timeout.
///
/// The execution deadline (`exec_started_at + exec_timeout`) is ONLY armed once approval has been
/// granted, so slow approval waits never truncate the command's execution budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecoupledExecDeadline {
    approval_wait_started_at: Instant,
    approval_wait_budget: Duration,
    exec_timeout: Duration,
    exec_started_at: Option<Instant>,
    exec_deadline: Option<Instant>,
}

impl DecoupledExecDeadline {
    pub fn start_approval_wait(
        now: Instant,
        approval_wait_budget: Duration,
        exec_timeout: Duration,
    ) -> Result<Self, ExecApprovalError> {
        if approval_wait_budget.is_zero() || exec_timeout.is_zero() {
            return Err(ExecApprovalError::InvalidInput(
                "approval_wait_budget and exec_timeout must both be > 0".into(),
            ));
        }
        Ok(Self {
            approval_wait_started_at: now,
            approval_wait_budget,
            exec_timeout,
            exec_started_at: None,
            exec_deadline: None,
        })
    }

    /// Record approval completion at `now` and arm the independent command execution deadline.
    pub fn on_approval_granted(&mut self, now: Instant) -> Result<Instant, ExecApprovalError> {
        let waited = now.saturating_duration_since(self.approval_wait_started_at);
        if waited > self.approval_wait_budget {
            return Err(ExecApprovalError::ApprovalWaitTimedOut {
                budget_ms: self.approval_wait_budget.as_millis() as u64,
            });
        }
        let deadline = now.checked_add(self.exec_timeout).ok_or_else(|| {
            ExecApprovalError::InvalidInput(
                "exec_timeout overflows platform monotonic clock Instant".into(),
            )
        })?;
        self.exec_started_at = Some(now);
        self.exec_deadline = Some(deadline);
        Ok(deadline)
    }

    /// Remaining execution budget at `now`, or `None` if not yet armed or already expired.
    pub fn remaining_exec_budget(&self, now: Instant) -> Option<Duration> {
        let deadline = self.exec_deadline?;
        deadline.checked_duration_since(now)
    }

    /// Duration spent waiting for approval before execution started.
    pub fn approval_wait_elapsed(&self) -> Option<Duration> {
        self.exec_started_at
            .map(|started| started.saturating_duration_since(self.approval_wait_started_at))
    }

    pub const fn exec_timeout(&self) -> Duration {
        self.exec_timeout
    }
}

fn validate_approval_id(raw: String) -> Result<String, ExecApprovalError> {
    let trimmed = raw.trim().to_owned();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.contains('\0') {
        return Err(ExecApprovalError::InvalidInput(
            "approval_id must be a non-empty string <= 256 bytes without NUL".into(),
        ));
    }
    Ok(trimmed)
}
