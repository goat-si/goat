//! H-28: Dynamic workflow OS sandbox confinement, SHA-256 TOCTOU-safe script verification,
//! immutable read-only staging, and hard 1 MiB input payload & streaming output cap
//! (PRD Part 2: `03-prompt-diet-and-mcp-governance`).
//!
//! Security guarantees:
//! 1. **Fail-closed OS sandbox confinement**: Every dynamic workflow runs strictly through
//!    `goat2-sandbox-exec` (`prepare_sandboxed_captured_tokio_command`, zero `pre_exec`,
//!    `spawn_guard::spawn_locked`). Missing launcher, invalid policy, or unsupported OS
//!    (including Windows until AppContainer/network isolation ships) fails closed — never falls
//!    back to unsandboxed host execution.
//! 2. **SHA-256 TOCTOU-safe script verification & immutable staging**:
//!    - File scripts are opened ONCE with `O_NOFOLLOW` (Unix) / symlink check, verified as a
//!      regular file, stream-read capped at `WORKFLOW_MAX_PAYLOAD_BYTES` (1 MiB), constant-time
//!      SHA-256 verified against the required 64-hex digest, and checked for in-place inode/size
//!      drift.
//!    - Verified script bytes and serialized JSON payload (`<= 1 MiB`) are written into a private,
//!      host-owned `0500` staging directory (`0400` files) OUTSIDE the workspace and scratch dir,
//!      re-hashed after write, mounted **read-only** inside the sandbox, and executed directly
//!      from the immutable staged path — closing the TOCTOU window completely.
//! 3. **Hard 1 MiB input payload & streaming output cap**:
//!    - Script bytes `<= 1 MiB` and serialized JSON payload `<= 1 MiB` enforced before spawn.
//!    - `stdout` and `stderr` are drained concurrently against a single shared `1 MiB` streaming
//!      budget; exceeding 1 MiB immediately terminates the child process group and fails closed
//!      with [`WorkflowError::OutputLimitExceeded`] without unbounded host allocation.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use goat2_sandbox::{
    EnvPolicy, NetworkPolicy, ResourceLimits, SandboxPolicy, is_dangerous_env_key,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;

use crate::sandbox::{
    DEFAULT_SANDBOX_ENV_ALLOW_KEYS, HostSandboxError, SandboxTempDir,
    prepare_sandboxed_captured_tokio_command,
};

/// Hard maximum byte size for a dynamic workflow script OR serialized JSON input payload (1 MiB).
pub const WORKFLOW_MAX_PAYLOAD_BYTES: usize = 1024 * 1024;

/// Hard maximum combined `stdout + stderr` byte size captured from a dynamic workflow run (1 MiB).
pub const WORKFLOW_MAX_OUTPUT_BYTES: usize = 1024 * 1024;

/// Default wall-clock execution timeout for a dynamic workflow (30 seconds).
pub const DEFAULT_WORKFLOW_TIMEOUT_MS: u64 = 30_000;

/// Maximum wall-clock execution timeout for a dynamic workflow (5 minutes).
pub const MAX_WORKFLOW_TIMEOUT_MS: u64 = 300_000;

/// Stable fail-closed error codes for H-28 dynamic workflow execution.
pub const ERR_WORKFLOW_SANDBOX_REQUIRED: &str = "workflow_sandbox_required";
pub const ERR_WORKFLOW_SCRIPT_HASH_MISMATCH: &str = "workflow_script_hash_mismatch";
pub const ERR_WORKFLOW_TOCTOU_DETECTED: &str = "workflow_toctou_detected";
pub const ERR_WORKFLOW_SYMLINK_REJECTED: &str = "workflow_symlink_rejected";
pub const ERR_WORKFLOW_PAYLOAD_TOO_LARGE: &str = "workflow_payload_too_large";
pub const ERR_WORKFLOW_OUTPUT_CAP_EXCEEDED: &str = "workflow_output_cap_exceeded";
pub const ERR_WORKFLOW_TIMEOUT: &str = "workflow_timeout";
pub const ERR_WORKFLOW_INVALID_INPUT: &str = "workflow_invalid_input";

/// Network access permitted to a sandboxed dynamic workflow.
/// Structurally omits `AllowAll` so dynamic workflows can never gain unrestricted egress.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowNetworkMode {
    #[default]
    Deny,
    LoopbackOnly,
}

impl WorkflowNetworkMode {
    pub const fn to_sandbox_policy(self) -> NetworkPolicy {
        match self {
            Self::Deny => NetworkPolicy::Deny,
            Self::LoopbackOnly => NetworkPolicy::LoopbackOnly,
        }
    }
}

/// Source of the workflow script to verify and execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowScriptSource {
    /// Script file on disk with a mandatory 64-character lowercase SHA-256 digest.
    File {
        path: PathBuf,
        expected_sha256: String,
    },
    /// Inline script text with optional pinned SHA-256 digest and safe filename extension.
    Inline {
        content: String,
        expected_sha256: Option<String>,
        extension: Option<String>,
    },
}

/// Resource limits enforced on the sandboxed workflow process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkflowResourceLimits {
    pub max_cpu_seconds: u64,
    pub max_memory_bytes: Option<u64>,
    pub max_open_files: u64,
    /// Optional per-UID process cap (`RLIMIT_NPROC` on Unix, Job Object active-process limit on
    /// Windows). Defaults to `None` because Unix `RLIMIT_NPROC` counts every thread/process owned
    /// by the UID host-wide rather than per process tree.
    pub max_processes: Option<u64>,
}

impl Default for WorkflowResourceLimits {
    fn default() -> Self {
        Self {
            max_cpu_seconds: 30,
            max_memory_bytes: None,
            max_open_files: 128,
            max_processes: None,
        }
    }
}

/// Execution request for [`run_sandboxed_workflow`].
#[derive(Debug, Clone)]
pub struct WorkflowRunRequest {
    pub interpreter: PathBuf,
    pub interpreter_args: Vec<String>,
    pub script: WorkflowScriptSource,
    pub payload: Value,
    pub workspace_root: PathBuf,
    pub allow_workspace_write: bool,
    pub network: WorkflowNetworkMode,
    pub timeout: Duration,
    pub limits: WorkflowResourceLimits,
    pub launcher_bin: Option<PathBuf>,
    pub env_overrides: Vec<(String, String)>,
}

/// Verified, redacted result of a sandboxed dynamic workflow execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRunResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub script_sha256: String,
    pub payload_bytes: usize,
    pub output_bytes: usize,
    pub sandboxed: bool,
}

/// Fail-closed error returned by [`run_sandboxed_workflow`].
#[derive(Debug, thiserror::Error)]
pub enum WorkflowError {
    #[error("{ERR_WORKFLOW_INVALID_INPUT}: {0}")]
    InvalidInput(String),
    #[error("{ERR_WORKFLOW_SYMLINK_REJECTED}: script path {0:?} is a symlink or non-regular file")]
    SymlinkRejected(PathBuf),
    #[error(
        "{ERR_WORKFLOW_PAYLOAD_TOO_LARGE}: {kind} exceeds 1 MiB cap ({actual} > {limit} bytes)"
    )]
    PayloadTooLarge {
        kind: &'static str,
        limit: usize,
        actual: usize,
    },
    #[error("{ERR_WORKFLOW_SCRIPT_HASH_MISMATCH}: expected SHA-256 {expected}, got {actual}")]
    ScriptHashMismatch { expected: String, actual: String },
    #[error("{ERR_WORKFLOW_TOCTOU_DETECTED}: script file changed during verification ({0})")]
    ToctouDetected(String),
    #[error("{ERR_WORKFLOW_SANDBOX_REQUIRED}: {0}")]
    SandboxRequired(String),
    #[error(
        "{ERR_WORKFLOW_OUTPUT_CAP_EXCEEDED}: workflow output exceeded 1 MiB cap ({limit_bytes} bytes)"
    )]
    OutputLimitExceeded {
        limit_bytes: usize,
        captured_bytes: usize,
    },
    #[error("{ERR_WORKFLOW_TIMEOUT}: workflow timed out after {timeout_ms} ms")]
    TimedOut { timeout_ms: u64 },
    #[error("workflow I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl WorkflowError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) => ERR_WORKFLOW_INVALID_INPUT,
            Self::SymlinkRejected(_) => ERR_WORKFLOW_SYMLINK_REJECTED,
            Self::PayloadTooLarge { .. } => ERR_WORKFLOW_PAYLOAD_TOO_LARGE,
            Self::ScriptHashMismatch { .. } => ERR_WORKFLOW_SCRIPT_HASH_MISMATCH,
            Self::ToctouDetected(_) => ERR_WORKFLOW_TOCTOU_DETECTED,
            Self::SandboxRequired(_) => ERR_WORKFLOW_SANDBOX_REQUIRED,
            Self::OutputLimitExceeded { .. } => ERR_WORKFLOW_OUTPUT_CAP_EXCEEDED,
            Self::TimedOut { .. } => ERR_WORKFLOW_TIMEOUT,
            Self::Io(_) => "workflow_io_error",
        }
    }
}

/// Compute lowercase hexadecimal SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Validate and normalize a 64-character hex SHA-256 digest.
pub fn parse_sha256_hex(raw: &str) -> Result<String, WorkflowError> {
    let trimmed = raw.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(WorkflowError::InvalidInput(
            "expectedSha256 must be a 64-character hexadecimal SHA-256 digest".into(),
        ));
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// Constant-time equality comparison for two equal-length ASCII hex digests.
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

fn sanitize_extension(ext: Option<&str>) -> &'static str {
    match ext.map(str::trim).unwrap_or("") {
        "py" => "py",
        "sh" => "sh",
        "js" => "js",
        "mjs" => "mjs",
        "ts" => "ts",
        _ => "script",
    }
}

/// Host-owned immutable staging bundle (`0500` directory, `0400` files on Unix) kept strictly
/// outside the workspace and sandbox scratch dir. Restores `0700` on `Drop` so cleanup never fails
/// with `EACCES`.
pub struct StagedWorkflowBundle {
    dir: PathBuf,
    script_path: PathBuf,
    input_path: PathBuf,
    script_sha256: String,
    payload_bytes: usize,
}

impl StagedWorkflowBundle {
    pub fn staging_dir(&self) -> &Path {
        &self.dir
    }

    pub fn script_path(&self) -> &Path {
        &self.script_path
    }

    pub fn input_path(&self) -> &Path {
        &self.input_path
    }

    pub fn script_sha256(&self) -> &str {
        &self.script_sha256
    }

    pub fn payload_bytes(&self) -> usize {
        self.payload_bytes
    }
}

impl Drop for StagedWorkflowBundle {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
            let _ =
                std::fs::set_permissions(&self.script_path, std::fs::Permissions::from_mode(0o600));
            let _ =
                std::fs::set_permissions(&self.input_path, std::fs::Permissions::from_mode(0o600));
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Verify a workflow script (with `O_NOFOLLOW` single-open + SHA-256 + TOCTOU drift detection) and
/// serialize its JSON payload (`<= 1 MiB`), staging both into an immutable read-only host directory.
pub fn verify_and_stage_workflow(
    script: &WorkflowScriptSource,
    payload: &Value,
) -> Result<StagedWorkflowBundle, WorkflowError> {
    let payload_bytes = serde_json::to_vec(payload)
        .map_err(|e| WorkflowError::InvalidInput(format!("failed to serialize payload: {e}")))?;
    if payload_bytes.len() > WORKFLOW_MAX_PAYLOAD_BYTES {
        return Err(WorkflowError::PayloadTooLarge {
            kind: "input payload",
            limit: WORKFLOW_MAX_PAYLOAD_BYTES,
            actual: payload_bytes.len(),
        });
    }

    let (script_bytes, script_sha256, ext) = match script {
        WorkflowScriptSource::File {
            path,
            expected_sha256,
        } => {
            let expected = parse_sha256_hex(expected_sha256)?;
            let (bytes, digest) = read_and_verify_script_file(path, &expected)?;
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            (bytes, digest, sanitize_extension(ext.as_deref()))
        }
        WorkflowScriptSource::Inline {
            content,
            expected_sha256,
            extension,
        } => {
            let bytes = content.as_bytes();
            if bytes.len() > WORKFLOW_MAX_PAYLOAD_BYTES {
                return Err(WorkflowError::PayloadTooLarge {
                    kind: "inline script",
                    limit: WORKFLOW_MAX_PAYLOAD_BYTES,
                    actual: bytes.len(),
                });
            }
            let digest = sha256_hex(bytes);
            if let Some(raw_expected) = expected_sha256 {
                let expected = parse_sha256_hex(raw_expected)?;
                if !ct_eq_hex(&digest, &expected) {
                    return Err(WorkflowError::ScriptHashMismatch {
                        expected,
                        actual: digest,
                    });
                }
            }
            (
                bytes.to_vec(),
                digest,
                sanitize_extension(extension.as_deref()),
            )
        }
    };

    stage_verified_bundle(&script_bytes, &script_sha256, ext, &payload_bytes)
}

fn read_and_verify_script_file(
    path: &Path,
    expected_sha256: &str,
) -> Result<(Vec<u8>, String), WorkflowError> {
    if !path.is_absolute() {
        return Err(WorkflowError::InvalidInput(
            "workflow script path must be absolute".into(),
        ));
    }
    let pre_meta = std::fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            WorkflowError::InvalidInput(format!("workflow script not found: {}", path.display()))
        } else {
            WorkflowError::Io(e)
        }
    })?;
    if pre_meta.file_type().is_symlink() || !pre_meta.file_type().is_file() {
        return Err(WorkflowError::SymlinkRejected(path.to_path_buf()));
    }

    let file = open_regular_nofollow(path)?;
    let fd_meta = file.metadata()?;
    if !fd_meta.file_type().is_file() {
        return Err(WorkflowError::SymlinkRejected(path.to_path_buf()));
    }
    #[cfg(unix)]
    let (fd_dev, fd_ino) = {
        use std::os::unix::fs::MetadataExt;
        (fd_meta.dev(), fd_meta.ino())
    };
    if fd_meta.len() > WORKFLOW_MAX_PAYLOAD_BYTES as u64 {
        return Err(WorkflowError::PayloadTooLarge {
            kind: "script file",
            limit: WORKFLOW_MAX_PAYLOAD_BYTES,
            actual: usize::try_from(fd_meta.len()).unwrap_or(usize::MAX),
        });
    }

    let mut bytes = Vec::with_capacity(usize::try_from(fd_meta.len()).unwrap_or(0));
    file.take((WORKFLOW_MAX_PAYLOAD_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > WORKFLOW_MAX_PAYLOAD_BYTES {
        return Err(WorkflowError::PayloadTooLarge {
            kind: "script file",
            limit: WORKFLOW_MAX_PAYLOAD_BYTES,
            actual: bytes.len(),
        });
    }

    let actual_sha256 = sha256_hex(&bytes);
    if !ct_eq_hex(&actual_sha256, expected_sha256) {
        return Err(WorkflowError::ScriptHashMismatch {
            expected: expected_sha256.to_owned(),
            actual: actual_sha256,
        });
    }

    // Re-stat the path to detect any concurrent swap/unlink/truncation during read.
    let post_meta = std::fs::symlink_metadata(path)
        .map_err(|_| WorkflowError::ToctouDetected("script path disappeared during read".into()))?;
    if post_meta.file_type().is_symlink() || !post_meta.file_type().is_file() {
        return Err(WorkflowError::ToctouDetected(
            "script path replaced with symlink or non-regular file".into(),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if post_meta.dev() != fd_dev
            || post_meta.ino() != fd_ino
            || post_meta.len() != bytes.len() as u64
        {
            return Err(WorkflowError::ToctouDetected(
                "script inode or length changed during verification".into(),
            ));
        }
    }
    #[cfg(not(unix))]
    {
        if post_meta.len() != bytes.len() as u64 {
            return Err(WorkflowError::ToctouDetected(
                "script length changed during verification".into(),
            ));
        }
    }

    Ok((bytes, actual_sha256))
}

fn open_regular_nofollow(path: &Path) -> Result<File, WorkflowError> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    opts.open(path).map_err(|e| {
        #[cfg(unix)]
        if e.raw_os_error() == Some(libc::ELOOP) {
            return WorkflowError::SymlinkRejected(path.to_path_buf());
        }
        WorkflowError::Io(e)
    })
}

fn stage_verified_bundle(
    script_bytes: &[u8],
    script_sha256: &str,
    ext: &str,
    payload_bytes: &[u8],
) -> Result<StagedWorkflowBundle, WorkflowError> {
    let raw_dir = crate::sandbox::sandbox_temp_base()
        .join(format!("goat2-wf-stage-{}", uuid::Uuid::new_v4().simple()));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&raw_dir)?;
    // Canonicalize so macOS /var -> /private/var matches Seatbelt/Landlock rules.
    let dir = std::fs::canonicalize(&raw_dir).unwrap_or(raw_dir);
    let script_path = dir.join(format!("workflow.{ext}"));
    let input_path = dir.join("input.json");

    write_private_readonly_file(&script_path, script_bytes)?;
    write_private_readonly_file(&input_path, payload_bytes)?;

    // Post-write re-hash verification before sealing the staging directory read-only.
    let verify_bytes = std::fs::read(&script_path)?;
    let verify_hash = sha256_hex(&verify_bytes);
    if !ct_eq_hex(&verify_hash, script_sha256) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(WorkflowError::ToctouDetected(
            "staged workflow script digest verification failed".into(),
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500))?;
    }

    Ok(StagedWorkflowBundle {
        dir,
        script_path,
        input_path,
        script_sha256: script_sha256.to_owned(),
        payload_bytes: payload_bytes.len(),
    })
}

fn write_private_readonly_file(path: &Path, bytes: &[u8]) -> Result<(), WorkflowError> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o400))?;
    }
    Ok(())
}

/// Build the fail-closed [`SandboxPolicy`] for a verified staged workflow bundle.
pub fn build_workflow_sandbox_policy(
    req: &WorkflowRunRequest,
    staged: &StagedWorkflowBundle,
    scratch: &SandboxTempDir,
) -> Result<SandboxPolicy, WorkflowError> {
    if !req.workspace_root.is_absolute() {
        return Err(WorkflowError::InvalidInput(
            "workspace_root must be an absolute path".into(),
        ));
    }
    if !req.interpreter.is_absolute() {
        return Err(WorkflowError::InvalidInput(
            "interpreter must be an absolute path".into(),
        ));
    }
    for (k, _) in &req.env_overrides {
        if is_dangerous_env_key(k) {
            return Err(WorkflowError::InvalidInput(format!(
                "dangerous environment variable '{k}' is forbidden in workflow sandbox"
            )));
        }
    }

    let workspace = std::fs::canonicalize(&req.workspace_root).map_err(|_| {
        WorkflowError::InvalidInput(format!(
            "workspace_root does not exist: {}",
            req.workspace_root.display()
        ))
    })?;
    if !workspace.is_dir() {
        return Err(WorkflowError::InvalidInput(
            "workspace_root must be a directory".into(),
        ));
    }
    // Ensure staging dir is strictly outside workspace and scratch dir.
    if staged.staging_dir().starts_with(&workspace)
        || staged.staging_dir().starts_with(scratch.path())
    {
        return Err(WorkflowError::SandboxRequired(
            "staging directory must remain outside writable roots".into(),
        ));
    }

    let mut read_paths = default_workflow_read_paths();
    for extra in [
        workspace.clone(),
        staged.staging_dir().to_path_buf(),
        req.interpreter
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/usr/bin")),
    ] {
        if !read_paths.contains(&extra) {
            read_paths.push(extra);
        }
    }

    let mut write_paths = vec![scratch.path().to_path_buf()];
    if req.allow_workspace_write && !write_paths.contains(&workspace) {
        write_paths.push(workspace.clone());
    }

    let mut env_set = BTreeMap::new();
    let scratch_str = scratch.path().to_string_lossy().into_owned();
    env_set.insert("TMPDIR".into(), scratch_str.clone());
    env_set.insert("TEMP".into(), scratch_str.clone());
    env_set.insert("TMP".into(), scratch_str);
    env_set.insert(
        "GOAT_WORKFLOW_INPUT_PATH".into(),
        staged.input_path().to_string_lossy().into_owned(),
    );
    env_set.insert(
        "GOAT_WORKFLOW_SCRIPT_SHA256".into(),
        staged.script_sha256().to_owned(),
    );
    env_set.insert("PYTHONDONTWRITEBYTECODE".into(), "1".into());

    let mut allow_keys: Vec<String> = DEFAULT_SANDBOX_ENV_ALLOW_KEYS
        .iter()
        .map(|k| (*k).to_owned())
        .collect();
    for (k, _) in &req.env_overrides {
        if !allow_keys.iter().any(|existing| existing == k) {
            allow_keys.push(k.clone());
        }
    }

    let policy = SandboxPolicy {
        version: goat2_sandbox::POLICY_VERSION,
        read_paths,
        write_paths,
        network: req.network.to_sandbox_policy(),
        env: EnvPolicy {
            scrub_all: true,
            allow_keys,
            set: env_set,
        },
        limits: ResourceLimits {
            max_cpu_seconds: Some(req.limits.max_cpu_seconds.max(1)),
            max_memory_bytes: req.limits.max_memory_bytes,
            max_open_files: Some(req.limits.max_open_files.max(16)),
            max_processes: req.limits.max_processes.map(|n| n.max(4)),
            max_file_size_bytes: Some((WORKFLOW_MAX_OUTPUT_BYTES as u64) * 4),
            disable_core_dumps: true,
        },
        allow_exec: true,
        allow_fork: true,
        working_dir: Some(workspace),
    };
    policy
        .validate()
        .map_err(|e| WorkflowError::SandboxRequired(e.to_string()))?;
    Ok(policy)
}

fn default_workflow_read_paths() -> Vec<PathBuf> {
    #[cfg(unix)]
    {
        let mut paths = vec![PathBuf::from("/bin"), PathBuf::from("/usr/bin")];
        #[cfg(target_os = "linux")]
        let candidates = [
            "/lib",
            "/lib64",
            "/usr/lib",
            "/usr/lib64",
            "/usr/libexec",
            "/usr/share",
            "/etc",
            "/dev",
            "/proc/self",
        ];
        #[cfg(target_os = "macos")]
        let candidates = [
            "/System",
            "/Library",
            "/usr/lib",
            "/usr/share",
            "/usr/local",
            "/opt/homebrew",
            "/private/etc",
            "/dev",
        ];
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let candidates: [&str; 0] = [];
        for candidate in candidates {
            let p = PathBuf::from(candidate);
            if p.exists() && !paths.contains(&p) {
                paths.push(p);
            }
        }
        paths
    }
    #[cfg(not(unix))]
    {
        Vec::new()
    }
}

/// Verify, stage immutably, and execute a dynamic workflow strictly inside the OS sandbox with
/// a hard 1 MiB input payload cap and 1 MiB combined streaming output cap.
pub async fn run_sandboxed_workflow(
    req: &WorkflowRunRequest,
) -> Result<WorkflowRunResult, WorkflowError> {
    let staged = verify_and_stage_workflow(&req.script, &req.payload)?;
    let scratch =
        SandboxTempDir::create().map_err(|e| WorkflowError::SandboxRequired(e.to_string()))?;
    let policy = build_workflow_sandbox_policy(req, &staged, &scratch)?;

    let mut args: Vec<std::ffi::OsString> = req
        .interpreter_args
        .iter()
        .map(std::ffi::OsString::from)
        .collect();
    args.push(staged.script_path().as_os_str().to_os_string());

    let mut cmd = prepare_sandboxed_captured_tokio_command(
        &req.interpreter,
        &args,
        policy.working_dir.as_deref().unwrap_or(&req.workspace_root),
        &req.env_overrides,
        &policy,
        req.launcher_bin.as_deref(),
    )
    .map_err(|e: HostSandboxError| WorkflowError::SandboxRequired(e.to_string()))?;

    cmd.kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).map_err(|e| {
        WorkflowError::SandboxRequired(format!("failed to spawn sandboxed workflow: {e}"))
    })?;

    #[cfg(unix)]
    let child_pgid = child.id().and_then(|pid| i32::try_from(pid).ok());

    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| WorkflowError::SandboxRequired("missing stdout pipe".into()))?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| WorkflowError::SandboxRequired("missing stderr pipe".into()))?;

    let total_bytes = Arc::new(AtomicUsize::new(0));
    let overflowed = Arc::new(AtomicBool::new(false));
    let overflow_notify = Arc::new(tokio::sync::Notify::new());

    let stdout_task = tokio::spawn(drain_bounded(
        stdout_pipe,
        Arc::clone(&total_bytes),
        Arc::clone(&overflowed),
        Arc::clone(&overflow_notify),
    ));
    let stderr_task = tokio::spawn(drain_bounded(
        stderr_pipe,
        Arc::clone(&total_bytes),
        Arc::clone(&overflowed),
        Arc::clone(&overflow_notify),
    ));

    let timeout = req.timeout.clamp(
        Duration::from_millis(1),
        Duration::from_millis(MAX_WORKFLOW_TIMEOUT_MS),
    );

    let wait_outcome = tokio::select! {
        biased;
        _ = overflow_notify.notified() => {
            kill_child_group(&mut child, #[cfg(unix)] child_pgid).await;
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            return Err(WorkflowError::OutputLimitExceeded {
                limit_bytes: WORKFLOW_MAX_OUTPUT_BYTES,
                captured_bytes: total_bytes.load(Ordering::Acquire),
            });
        }
        res = tokio::time::timeout(timeout, child.wait()) => res,
    };

    let status = match wait_outcome {
        Ok(Ok(status)) => status,
        Ok(Err(err)) => {
            kill_child_group(
                &mut child,
                #[cfg(unix)]
                child_pgid,
            )
            .await;
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            return Err(WorkflowError::Io(err));
        }
        Err(_) => {
            kill_child_group(
                &mut child,
                #[cfg(unix)]
                child_pgid,
            )
            .await;
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            return Err(WorkflowError::TimedOut {
                timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
            });
        }
    };

    let stdout_bytes = stdout_task.await.unwrap_or_default();
    let stderr_bytes = stderr_task.await.unwrap_or_default();

    if overflowed.load(Ordering::Acquire) {
        return Err(WorkflowError::OutputLimitExceeded {
            limit_bytes: WORKFLOW_MAX_OUTPUT_BYTES,
            captured_bytes: total_bytes.load(Ordering::Acquire),
        });
    }

    let output_bytes = stdout_bytes.len().saturating_add(stderr_bytes.len());
    let raw_stderr = String::from_utf8_lossy(&stderr_bytes);
    if !status.success() && raw_stderr.trim_start().starts_with("goat2-sandbox-exec:") {
        return Err(WorkflowError::SandboxRequired(
            goat2_secret_redaction::redact_text(raw_stderr.trim()),
        ));
    }

    let stdout = goat2_secret_redaction::redact_text(&String::from_utf8_lossy(&stdout_bytes));
    let stderr = goat2_secret_redaction::redact_text(&raw_stderr);
    let exit_code = status.code().unwrap_or(-1);

    Ok(WorkflowRunResult {
        exit_code,
        stdout,
        stderr,
        script_sha256: staged.script_sha256().to_owned(),
        payload_bytes: staged.payload_bytes(),
        output_bytes,
        sandboxed: true,
    })
}

async fn drain_bounded<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    total_bytes: Arc<AtomicUsize>,
    overflowed: Arc<AtomicBool>,
    overflow_notify: Arc<tokio::sync::Notify>,
) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if overflowed.load(Ordering::Acquire) {
            break;
        }
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let prev = total_bytes.fetch_add(n, Ordering::AcqRel);
                if prev.saturating_add(n) > WORKFLOW_MAX_OUTPUT_BYTES {
                    overflowed.store(true, Ordering::Release);
                    overflow_notify.notify_waiters();
                    break;
                }
                out.extend_from_slice(&chunk[..n]);
            }
        }
    }
    out
}

async fn kill_child_group(child: &mut tokio::process::Child, #[cfg(unix)] pgid: Option<i32>) {
    #[cfg(unix)]
    if let Some(pgid) = pgid {
        let _ = unsafe { libc::killpg(pgid, libc::SIGKILL) };
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

#[cfg(test)]
#[path = "workflow_sandbox_tests.rs"]
mod tests;
