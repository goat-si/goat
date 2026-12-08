//! The project's setup script (`runOnWorktreeCreate`), run in a new worktree.
//!
//! Adapted from v1 `project/ProjectSetupScriptRunner.ts:500-732` and
//! `packages/shared/src/projectScripts.ts:96-112`. v1 types the script into a terminal shell and
//! watches for a completion sentinel; GOAT 2 has no terminal yet (Part 3), so the host runs the
//! script as a login shell command (`$SHELL -l -c`) in the worktree, with the same environment,
//! and reads its output lines. Semantics as v1 (`ThreadLaunchService.ts:780-822`): a script with
//! `async: false` must exit 0 before the agent starts; an async script (the default) keeps running
//! while the agent works and its failure only marks the setup step failed.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use tokio::io::AsyncReadExt;

#[cfg(unix)]
use super::git::{GroupGuard, LineSplitter};
#[cfg(unix)]
use tokio::process::Command;

/// The fields of v1 `ProjectScript` (`packages/contracts/src/project.ts:35-50`) the setup step
/// reads. Replaced by the contracts type once C5 lands.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectScriptSpec {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub run_on_worktree_create: bool,
    #[serde(default, rename = "async")]
    pub run_async: Option<bool>,
}

impl ProjectScriptSpec {
    /// `async: script.async !== false` (`ProjectSetupScriptRunner.ts:722`).
    pub fn is_async(&self) -> bool {
        self.run_async != Some(false)
    }
}

/// v1 `setupProjectScript` (`projectScripts.ts:110-112`): the first `runOnWorktreeCreate` script.
pub fn setup_project_script(scripts: &[ProjectScriptSpec]) -> Option<&ProjectScriptSpec> {
    scripts.iter().find(|s| s.run_on_worktree_create)
}

/// Converts persisted contract `ProjectScript` entries to `ProjectScriptSpec` and returns the
/// first `runOnWorktreeCreate` script, if any.
pub fn project_scripts_setup_script(
    scripts: &[goat2_contracts::ProjectScript],
) -> Option<ProjectScriptSpec> {
    let specs: Vec<ProjectScriptSpec> = scripts
        .iter()
        .map(|s| ProjectScriptSpec {
            id: s.id.as_str().to_owned(),
            name: s.name.as_str().to_owned(),
            command: s.command.as_str().to_owned(),
            run_on_worktree_create: s.run_on_worktree_create,
            run_async: s.run_async,
        })
        .collect();
    setup_project_script(&specs).cloned()
}

/// The first `runOnWorktreeCreate` script from `goat.json` (or legacy `t3.json`, using the
/// lenient `projects::goat_file` loader) inside `root_or_worktree`.
pub fn goat_json_setup_script(root_or_worktree: &Path) -> Option<ProjectScriptSpec> {
    let file = crate::projects::goat_file::load_goat_project_file(root_or_worktree)?;
    let scripts: Vec<ProjectScriptSpec> = file
        .scripts
        .unwrap_or_default()
        .into_iter()
        .map(|s| ProjectScriptSpec {
            id: s.name.as_str().to_owned(),
            name: s.name.as_str().to_owned(),
            command: s.command.as_str().to_owned(),
            run_on_worktree_create: s.run_on_worktree_create.unwrap_or(false),
            run_async: s.run_async,
        })
        .collect();
    setup_project_script(&scripts).cloned()
}

/// Unified setup-script resolution shared across worktree preparation, restore, and approval
/// seeding (GOAT 1 parity: `packages/shared/src/projectScripts.ts:33,46`):
/// - When `project_scripts` is non-empty, stored scripts are configured and take full precedence
///   (if none has `runOnWorktreeCreate`, no setup script runs).
/// - Only when `project_scripts` is empty ("unconfigured") does resolution fall back to
///   `goat.json` (or legacy `t3.json`) inside `root_or_worktree`.
pub fn resolve_setup_script(
    project_scripts: &[goat2_contracts::ProjectScript],
    root_or_worktree: &Path,
) -> Option<ProjectScriptSpec> {
    if !project_scripts.is_empty() {
        return project_scripts_setup_script(project_scripts);
    }
    goat_json_setup_script(root_or_worktree)
}

/// Loads the live project's configured `scripts` from `<data_dir>/projects.json` matching
/// `project_root` (read-only; returns empty if `projects.json` is absent, unreadable, or has no
/// matching live project).
pub fn load_project_scripts_for_root(
    data_dir: &Path,
    project_root: &Path,
) -> Vec<goat2_contracts::ProjectScript> {
    let path = data_dir.join(crate::projects::PROJECTS_FILE_NAME);
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    let Ok(file) = serde_json::from_slice::<goat2_contracts::ProjectsFile>(&bytes) else {
        return Vec::new();
    };
    let target_key = project_root_key(project_root);
    file.projects
        .into_iter()
        .find(|p| {
            p.deleted_at.is_none()
                && project_root_key(Path::new(p.workspace_root.as_str())) == target_key
        })
        .map(|p| p.scripts)
        .unwrap_or_default()
}

/// Resolves the effective setup script for a worktree using `<data_dir>/projects.json`'s
/// `project.scripts` for `project_root`, falling back to `worktree/goat.json` (or `t3.json`).
/// Serializes policy writes with the final file-action check and process spawn.
pub static REPOSITORY_ACTION_POLICY_LOCK: Mutex<()> = Mutex::new(());

fn project_for_repository_policy(
    data_dir: &Path,
    project_root: &Path,
) -> std::io::Result<Option<goat2_contracts::Project>> {
    let path = data_dir.join(crate::projects::PROJECTS_FILE_NAME);
    match std::fs::read(path) {
        Ok(bytes) => {
            let file: goat2_contracts::ProjectsFile = serde_json::from_slice(&bytes)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            let key = project_root_key(project_root);
            Ok(file.projects.into_iter().find(|p| {
                p.deleted_at.is_none()
                    && project_root_key(Path::new(p.workspace_root.as_str())) == key
            }))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Returns the selected script and whether it came from an untrusted repository file.
pub fn resolve_project_setup_with_source(
    data_dir: &Path,
    project_root: &Path,
    worktree: &Path,
) -> std::io::Result<Option<(ProjectScriptSpec, bool)>> {
    match select_project_setup(data_dir, project_root, worktree) {
        Err(e) if repository_action_is_disabled(&e) => Ok(None),
        result => result,
    }
}

pub(super) fn select_project_setup(
    data_dir: &Path,
    project_root: &Path,
    worktree: &Path,
) -> std::io::Result<Option<(ProjectScriptSpec, bool)>> {
    let project = project_for_repository_policy(data_dir, project_root)?;
    if let Some(project) = project {
        if !project.scripts.is_empty() {
            return Ok(project_scripts_setup_script(&project.scripts).map(|s| (s, false)));
        }
        if project.repository_actions_enabled == Some(false) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                RepositoryActionRefusal::Disabled,
            ));
        }
    }
    Ok(goat_json_setup_script(worktree).map(|s| (s, true)))
}

pub fn resolve_setup_script_for_project(
    data_dir: &Path,
    project_root: &Path,
    worktree: &Path,
) -> Option<ProjectScriptSpec> {
    resolve_project_setup_with_source(data_dir, project_root, worktree)
        .ok()
        .flatten()
        .map(|(s, _)| s)
}

/// Why the selected repository action may no longer start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RepositoryActionRefusal {
    #[error("Repository actions are disabled for this project")]
    Disabled,
    #[error("Repository setup action changed before execution")]
    Changed,
}

pub fn repository_action_is_disabled(error: &std::io::Error) -> bool {
    matches!(
        error
            .get_ref()
            .and_then(|e| e.downcast_ref::<RepositoryActionRefusal>()),
        Some(RepositoryActionRefusal::Disabled)
    )
}

fn copy_spawn_error(error: &std::io::Error) -> std::io::Error {
    if let Some(refusal) = error
        .get_ref()
        .and_then(|e| e.downcast_ref::<RepositoryActionRefusal>())
    {
        std::io::Error::new(error.kind(), *refusal)
    } else {
        std::io::Error::new(error.kind(), error.to_string())
    }
}

/// Revalidate a file action and spawn synchronously before releasing the policy lock.
pub fn with_repository_action_spawn<T>(
    data_dir: &Path,
    project_root: &Path,
    worktree: &Path,
    expected: &ProjectScriptSpec,
    spawn: impl FnOnce() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let _guard = REPOSITORY_ACTION_POLICY_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if project_for_repository_policy(data_dir, project_root)?
        .is_some_and(|p| p.scripts.is_empty() && p.repository_actions_enabled == Some(false))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            RepositoryActionRefusal::Disabled,
        ));
    }
    match resolve_project_setup_with_source(data_dir, project_root, worktree)? {
        Some((actual, true)) if actual == *expected => spawn(),
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            RepositoryActionRefusal::Changed,
        )),
    }
}

/// v1 `projectScriptRuntimeEnv` (`projectScripts.ts:96-108`) with its legacy `T3CODE_*` names
/// (`legacyT3Names.ts:50-55,110-117`): what v1 sets in every project script and drawer terminal.
pub fn project_script_runtime_env(
    project_root: &Path,
    worktree: Option<&Path>,
) -> Vec<(String, String)> {
    let mut env = vec![(
        "GOAT_PROJECT_ROOT".to_string(),
        project_root.to_string_lossy().into_owned(),
    )];
    if let Some(w) = worktree {
        env.push((
            "GOAT_WORKTREE_PATH".into(),
            w.to_string_lossy().into_owned(),
        ));
    }
    let legacy: Vec<(String, String)> = env
        .iter()
        .map(|(k, v)| (k.replacen("GOAT_", "T3CODE_", 1), v.clone()))
        .collect();
    env.extend(legacy);
    env
}

/// [project_script_runtime_env] plus the colour settings of `ProjectSetupScriptRunner.ts:543-551`.
pub fn setup_script_env(project_root: &Path, worktree: Option<&Path>) -> Vec<(String, String)> {
    let mut env = project_script_runtime_env(project_root, worktree);
    env.push(("COLORTERM".into(), String::new()));
    env.push(("NO_COLOR".into(), "1".into()));
    env.push(("FORCE_COLOR".into(), "0".into()));
    env
}

/// Optional runtime environment overrides for setup scripts.
#[derive(Debug, Clone, Default)]
pub struct SetupScriptEnvOptions<'a> {
    /// Per-worktree scratch folder (`GOAT_SCRATCH`), kept under `~/.cache/goat2/scratch/`.
    pub scratch_dir: Option<&'a Path>,
    /// User home directory used to locate the single machine-shared `pnpm` store.
    pub home: Option<&'a Path>,
}

/// Controls cancellation, repository policy revalidation, and start acknowledgment.
#[derive(Default)]
pub struct SetupScriptGuardOptions<'a> {
    pub cancel: Option<tokio::sync::watch::Receiver<bool>>,
    pub file_policy_data_dir: Option<&'a Path>,
    pub started_tx: Option<tokio::sync::oneshot::Sender<std::io::Result<()>>>,
}

static PROBED_PNPM_STORE_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

fn probe_pnpm_store_path() -> Option<PathBuf> {
    let mut pnpm = std::process::Command::new("pnpm");
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    pnpm.no_console_window();
    pnpm.args(["store", "path"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // std output()'s stdio, spawned under the host's spawn lock (goat2_engine_api::spawn_guard);
    // the wait runs outside it.
    let output = goat2_engine_api::spawn_guard::spawn_locked(|| pnpm.spawn())
        .and_then(std::process::Child::wait_with_output)
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let trimmed = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

/// Resolves the shared `pnpm` store directory from explicit environment overrides
/// (`npm_config_store_dir` / `PNPM_STORE_DIR`) or falls back to probing `pnpm store path`.
/// Returns `None` when neither environment overrides nor a probed store path are available.
pub fn resolve_pnpm_store_dir_from_env_or_probe<F>(
    npm_config_store_dir: Option<&str>,
    pnpm_store_dir: Option<&str>,
    probe: F,
) -> Option<PathBuf>
where
    F: FnOnce() -> Option<PathBuf>,
{
    if let Some(dir) = npm_config_store_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = pnpm_store_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    probe().filter(|p| !p.as_os_str().is_empty())
}

/// Returns the single machine-shared `pnpm` store directory.
///
/// Preserves `npm_config_store_dir` or `PNPM_STORE_DIR` when already set in the environment;
/// otherwise probes `pnpm store path` once and caches the result. Returns `None` when `pnpm`
/// is unavailable instead of guessing a store path.
pub fn shared_pnpm_store_dir(_home: Option<&Path>) -> Option<PathBuf> {
    let env_npm = std::env::var("npm_config_store_dir").ok();
    let env_pnpm = std::env::var("PNPM_STORE_DIR").ok();
    resolve_pnpm_store_dir_from_env_or_probe(env_npm.as_deref(), env_pnpm.as_deref(), || {
        PROBED_PNPM_STORE_DIR
            .get_or_init(probe_pnpm_store_path)
            .clone()
    })
}

/// Builds the full setup script environment including `GOAT_SCRATCH` and the shared `pnpm` store.
pub fn setup_script_env_with_options(
    project_root: &Path,
    worktree: Option<&Path>,
    opts: &SetupScriptEnvOptions<'_>,
) -> Vec<(String, String)> {
    let mut env = setup_script_env(project_root, worktree);
    if let Some(scratch) = opts.scratch_dir {
        env.push((
            "GOAT_SCRATCH".into(),
            scratch.to_string_lossy().into_owned(),
        ));
    }
    if let Some(store) = shared_pnpm_store_dir(opts.home) {
        let store_str = store.to_string_lossy().into_owned();
        env.push(("npm_config_store_dir".into(), store_str.clone()));
        env.push(("PNPM_STORE_DIR".into(), store_str));
    }
    env
}

/// File storing SHA-256 approved setup script digests under `<data_dir>`.
pub const APPROVED_SETUP_SCRIPTS_FILE: &str = "approved-setup-scripts.json";
/// Environment variable controlling fail-closed SHA-256 enforcement for worktree setup scripts.
///
/// A new worktree thread's preparation enforces by default: an unapproved or changed setup
/// script is refused with an approval card (Approve & Run / Skip / Cancel). Set to `"0"` or
/// `"false"` to opt out. Surfaces without that card (restore) enforce only when set to `"1"`
/// or `"true"`.
pub const ENFORCE_SETUP_SCRIPT_DIGEST_ENV: &str = "GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST";
/// Environment variable controlling the fail-closed SHA-256 gate for the repository's
/// `post-checkout` hook during `git worktree add`.
///
/// Where the gate applies, a hook that is unapproved or changed since its approval (in
/// `approved-setup-scripts.json`) is refused. A new worktree thread's preparation gates by
/// default (with an approval card); `"0"`/`"false"` opts out. Surfaces without that card
/// (restore, PR checkout, agent worktree handoff) gate only when set to `"1"` or `"true"`;
/// otherwise they run the hook unchecked, approved or not.
pub const ENFORCE_WORKTREE_HOOK_DIGEST_ENV: &str = "GOAT2_ENFORCE_WORKTREE_HOOK_DIGEST";
const APPROVED_SETUP_SCRIPTS_VERSION: u32 = 1;

/// Process-wide mutex serializing read-modify-write updates to `approved-setup-scripts.json` so
/// concurrent approvals/revocations never clobber one another.
static APPROVAL_STORE_LOCK: Mutex<()> = Mutex::new(());

/// `Some(true)` for `"1"`/`"true"`, `Some(false)` for `"0"`/`"false"`, `None` when unset or
/// anything else (the surface's default applies).
fn enforcement_env(name: &str) -> Option<bool> {
    let value = std::env::var(name).ok()?;
    let trimmed = value.trim();
    if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") {
        Some(true)
    } else if trimmed == "0" || trimmed.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

/// Whether a new worktree thread's preparation verifies its setup script digest: on by default
/// (the refusal offers the person an approval card), off only with
/// `GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST=0` (or `false`).
pub fn setup_script_digest_enforcement_env_enabled() -> bool {
    enforcement_env(ENFORCE_SETUP_SCRIPT_DIGEST_ENV).unwrap_or(true)
}

/// Whether a surface without an approval card (restore) verifies its setup script digest: only
/// when `GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST` is explicitly `"1"` or `"true"`.
pub fn setup_script_digest_enforcement_env_opted_in() -> bool {
    enforcement_env(ENFORCE_SETUP_SCRIPT_DIGEST_ENV) == Some(true)
}

/// Whether a new worktree thread's preparation refuses an unapproved `post-checkout` hook: on by
/// default (the refusal offers the person an approval card), off only with
/// `GOAT2_ENFORCE_WORKTREE_HOOK_DIGEST=0` (or `false`). Where it gates, an approved hook that
/// changed is refused too.
pub fn worktree_hook_digest_enforcement_env_enabled() -> bool {
    enforcement_env(ENFORCE_WORKTREE_HOOK_DIGEST_ENV).unwrap_or(true)
}

/// Whether a surface without an approval card (restore, PR checkout, agent worktree handoff)
/// refuses an unapproved hook: only when `GOAT2_ENFORCE_WORKTREE_HOOK_DIGEST` is `"1"`/`"true"`,
/// so repositories with standard `post-checkout` hooks (Git LFS, Husky) keep working there.
pub fn worktree_hook_digest_enforcement_env_opted_in() -> bool {
    enforcement_env(ENFORCE_WORKTREE_HOOK_DIGEST_ENV) == Some(true)
}

fn format_sha256_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn is_valid_sha256_hex(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Canonical project-root key used to scope approved setup script digests per project.
pub fn project_root_key(project_root: &Path) -> String {
    let real = std::fs::canonicalize(project_root)
        .unwrap_or_else(|_| super::directory::normalize(project_root));
    real.to_string_lossy().into_owned()
}

fn update_script_base_hash(hasher: &mut Sha256, script: &ProjectScriptSpec) {
    hasher.update(script.name.as_bytes());
    hasher.update(b"\0");
    hasher.update(script.command.as_bytes());
    hasher.update(b"\0");
    if script.is_async() {
        hasher.update(b"async");
    } else {
        hasher.update(b"sync");
    }
}

/// Deterministic SHA-256 hex digest over canonicalized setup script fields
/// (`name`, `command`, and sync/async execution mode).
pub fn compute_script_sha256(script: &ProjectScriptSpec) -> String {
    let mut hasher = Sha256::new();
    update_script_base_hash(&mut hasher, script);
    format_sha256_hex(&hasher.finalize())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ShellToken {
    Word(String),
    Separator,
    Redirect,
}

fn tokenize_shell_command(command: &str) -> Vec<ShellToken> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut chars = command.chars().peekable();

    let flush_word = |buf: &mut String, out: &mut Vec<ShellToken>| {
        if !buf.is_empty() {
            out.push(ShellToken::Word(std::mem::take(buf)));
        }
    };

    while let Some(c) = chars.next() {
        if escaped {
            current.push(c);
            escaped = false;
            continue;
        }
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                current.push(c);
            }
            continue;
        }
        if in_double {
            match c {
                '"' => in_double = false,
                '\\' => {
                    if let Some(&next) = chars.peek() {
                        if matches!(next, '"' | '\\' | '$' | '`' | '\n') {
                            current.push(chars.next().unwrap());
                        } else {
                            current.push('\\');
                        }
                    } else {
                        current.push('\\');
                    }
                }
                _ => current.push(c),
            }
            continue;
        }
        match c {
            '\\' => escaped = true,
            '\'' => in_single = true,
            '"' => in_double = true,
            '\n' => {
                flush_word(&mut current, &mut tokens);
                tokens.push(ShellToken::Separator);
            }
            c if c.is_ascii_whitespace() => {
                flush_word(&mut current, &mut tokens);
            }
            ';' => {
                flush_word(&mut current, &mut tokens);
                tokens.push(ShellToken::Separator);
            }
            '|' => {
                flush_word(&mut current, &mut tokens);
                if chars.peek() == Some(&'|') {
                    chars.next();
                }
                tokens.push(ShellToken::Separator);
            }
            '&' => {
                flush_word(&mut current, &mut tokens);
                if chars.peek() == Some(&'&') {
                    chars.next();
                    tokens.push(ShellToken::Separator);
                } else if chars.peek() == Some(&'>') {
                    chars.next();
                    if chars.peek() == Some(&'>') {
                        chars.next();
                    }
                    tokens.push(ShellToken::Redirect);
                } else {
                    tokens.push(ShellToken::Separator);
                }
            }
            '>' | '<' => {
                let is_fd_prefix =
                    !current.is_empty() && current.bytes().all(|b| b.is_ascii_digit());
                if is_fd_prefix {
                    current.clear();
                } else {
                    flush_word(&mut current, &mut tokens);
                }
                if chars.peek() == Some(&c) || (c == '>' && chars.peek() == Some(&'&')) {
                    chars.next();
                }
                tokens.push(ShellToken::Redirect);
            }
            _ => current.push(c),
        }
    }
    flush_word(&mut current, &mut tokens);
    tokens
}

fn is_env_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && name.bytes().enumerate().all(|(i, b)| {
            if i == 0 {
                b.is_ascii_alphabetic() || b == b'_'
            } else {
                b.is_ascii_alphanumeric() || b == b'_'
            }
        })
}

fn is_script_interpreter(word: &str) -> bool {
    let base = Path::new(word)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(word);
    matches!(
        base,
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "ksh"
            | "fish"
            | "node"
            | "bun"
            | "deno"
            | "tsx"
            | "ts-node"
            | "python"
            | "python3"
            | "ruby"
            | "perl"
            | "php"
            | "pwsh"
            | "source"
            | "."
    )
}

fn is_relative_file_candidate(word: &str) -> bool {
    if word.is_empty() || word.starts_with('-') || word.starts_with('/') || word.contains("://") {
        return false;
    }
    // Reject Windows drive-letter absolute paths or NUL bytes.
    if word.contains('\0')
        || (word.len() >= 2
            && word.as_bytes()[0].is_ascii_alphabetic()
            && word.as_bytes()[1] == b':')
    {
        return false;
    }
    true
}

fn extract_referenced_script_candidates(command: &str) -> Vec<String> {
    let tokens = tokenize_shell_command(command);
    let mut candidates = Vec::new();
    let mut segment: Vec<(String, bool)> = Vec::new();
    let mut skip_redirect_target = false;

    let mut flush_segment = |seg: &mut Vec<(String, bool)>| {
        if seg.is_empty() {
            return;
        }
        let words: Vec<&str> = seg
            .iter()
            .filter_map(|(w, is_redir)| (!is_redir).then_some(w.as_str()))
            .collect();
        let mut idx = 0;
        while idx < words.len() && is_env_assignment(words[idx]) {
            idx += 1;
        }
        // Unwrap leading `env` / `exec` wrappers.
        while idx < words.len() {
            let base = Path::new(words[idx])
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(words[idx]);
            if base == "env" {
                idx += 1;
                while idx < words.len() {
                    let w = words[idx];
                    if is_env_assignment(w) {
                        idx += 1;
                    } else if matches!(w, "-u" | "--unset" | "-C" | "--chdir" | "-S") {
                        idx += 2;
                    } else if w.starts_with('-') {
                        idx += 1;
                    } else {
                        break;
                    }
                }
            } else if base == "exec" {
                idx += 1;
            } else {
                break;
            }
        }
        if idx < words.len() {
            let cmd = words[idx];
            if is_relative_file_candidate(cmd) && (cmd.contains('/') || cmd.contains('\\')) {
                candidates.push(cmd.to_owned());
            } else if is_script_interpreter(cmd) {
                let mut arg_idx = idx + 1;
                while arg_idx < words.len() {
                    let w = words[arg_idx];
                    if matches!(w, "-c" | "-e" | "--eval" | "-m" | "--print" | "-p") {
                        // Inline code / module invocation: do not treat the inline argument as a file.
                        break;
                    }
                    if w == "--" {
                        arg_idx += 1;
                        if let Some(&script_arg) = words.get(arg_idx)
                            && is_relative_file_candidate(script_arg)
                        {
                            candidates.push(script_arg.to_owned());
                        }
                        break;
                    }
                    if w.starts_with('-') {
                        arg_idx += 1;
                        continue;
                    }
                    if is_relative_file_candidate(w) {
                        candidates.push(w.to_owned());
                    }
                    break;
                }
            }
        }
        // Also capture any explicit relative `./...` or `../...` path token (non-redirection).
        for &w in &words {
            if (w.starts_with("./") || w.starts_with("../")) && is_relative_file_candidate(w) {
                candidates.push(w.to_owned());
            }
        }
        seg.clear();
    };

    for tok in tokens {
        match tok {
            ShellToken::Separator => {
                skip_redirect_target = false;
                flush_segment(&mut segment);
            }
            ShellToken::Redirect => {
                skip_redirect_target = true;
            }
            ShellToken::Word(word) => {
                segment.push((word, skip_redirect_target));
                skip_redirect_target = false;
            }
        }
    }
    flush_segment(&mut segment);
    candidates
}

/// Deterministic SHA-256 hex digest over setup script metadata AND the exact file bytes of any
/// local relative script files referenced inside `worktree`.
///
/// Rejects symlinks or relative paths that escape `worktree` fail-closed.
pub fn compute_script_sha256_in_worktree(
    script: &ProjectScriptSpec,
    worktree: &Path,
) -> Result<String, ScriptDigestError> {
    let real_worktree =
        std::fs::canonicalize(worktree).map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!("could not resolve worktree {}: {err}", worktree.display()),
        })?;

    let mut referenced_files: BTreeMap<String, PathBuf> = BTreeMap::new();
    for raw_rel in extract_referenced_script_candidates(&script.command) {
        let rel = Path::new(&raw_rel);
        let joined = worktree.join(rel);
        let has_parent_dir = rel.components().any(|c| matches!(c, Component::ParentDir));

        match std::fs::symlink_metadata(&joined) {
            Ok(_) => {
                let real_target = std::fs::canonicalize(&joined).map_err(|err| {
                    ScriptDigestError::StoreUnreadable {
                        detail: format!(
                            "could not resolve referenced script \"{raw_rel}\" in {}: {err}",
                            worktree.display()
                        ),
                    }
                })?;
                if !real_target.starts_with(&real_worktree) {
                    return Err(ScriptDigestError::StoreUnreadable {
                        detail: format!(
                            "referenced script \"{raw_rel}\" escapes worktree {}",
                            worktree.display()
                        ),
                    });
                }
                if real_target.is_file() {
                    let key = real_target
                        .strip_prefix(&real_worktree)
                        .unwrap_or(&real_target)
                        .to_string_lossy()
                        .replace('\\', "/");
                    referenced_files.insert(key, real_target);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if has_parent_dir {
                    let normalized = super::directory::normalize(&real_worktree.join(rel));
                    if !normalized.starts_with(&real_worktree) {
                        return Err(ScriptDigestError::StoreUnreadable {
                            detail: format!(
                                "referenced script \"{raw_rel}\" escapes worktree {}",
                                worktree.display()
                            ),
                        });
                    }
                }
            }
            Err(err) => {
                return Err(ScriptDigestError::StoreUnreadable {
                    detail: format!(
                        "could not inspect referenced script \"{raw_rel}\" in {}: {err}",
                        worktree.display()
                    ),
                });
            }
        }
    }

    let mut hasher = Sha256::new();
    update_script_base_hash(&mut hasher, script);
    for (rel_key, file_path) in referenced_files {
        let bytes =
            std::fs::read(&file_path).map_err(|err| ScriptDigestError::StoreUnreadable {
                detail: format!(
                    "could not read referenced script \"{rel_key}\" ({}): {err}",
                    file_path.display()
                ),
            })?;
        hasher.update(b"\0file:");
        hasher.update(rel_key.as_bytes());
        hasher.update(b"\0");
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }
    Ok(format_sha256_hex(&hasher.finalize()))
}

/// Computes the lowercase hex SHA-256 digest of a hook or script file on disk.
pub fn compute_file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(format_sha256_hex(&hasher.finalize()))
}

/// Fail-closed errors from setup script and hook SHA-256 verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptDigestError {
    Unapproved {
        script_name: String,
        digest: String,
    },
    DigestMismatch {
        script_name: String,
        expected: String,
        actual: String,
    },
    StoreUnreadable {
        detail: String,
    },
}

impl std::fmt::Display for ScriptDigestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unapproved {
                script_name,
                digest,
            } => write!(
                f,
                "setup script \"{script_name}\" (sha256:{digest}) is not approved for execution (review it and choose Approve & Run, or save the project's scripts in Project Settings to approve this digest)"
            ),
            Self::DigestMismatch {
                script_name,
                expected,
                actual,
            } => write!(
                f,
                "setup script \"{script_name}\" SHA-256 mismatch (expected {expected}, got {actual}; review the change and choose Approve & Run, or re-save the project's scripts in Project Settings to approve the updated digest)"
            ),
            Self::StoreUnreadable { .. } => write!(
                f,
                "setup script digest verification failed; check the setup script, its referenced files, and the setup script approval store"
            ),
        }
    }
}

impl std::error::Error for ScriptDigestError {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApprovedScriptDigestsFile {
    version: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    goat_json_seeded: bool,
    /// True ONLY on a brand-new host whose one-time startup migration wrote a 0-entry file with
    /// no prior store and no seeded projects. Any approval, revocation, edit, or Dev import clears
    /// this to `false` so revoked approvals can never be restored by a later Dev import.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    startup_seeded_empty: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    projects: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    scripts: BTreeMap<String, String>,
}

/// Persisted or in-memory set of SHA-256 approved setup script digests, keyed by
/// `(project_root_key, script_name)` so approvals never collide across projects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApprovedScriptDigests {
    goat_json_seeded: bool,
    startup_seeded_empty: bool,
    projects: BTreeMap<String, BTreeMap<String, String>>,
    scripts: BTreeMap<String, String>,
}

impl ApprovedScriptDigests {
    pub fn new() -> Self {
        Self::default()
    }

    /// Computes and approves the SHA-256 digest of `script` scoped to `project_root` (including
    /// any referenced local script files inside `worktree`), returning the digest.
    pub fn approve_project_script(
        &mut self,
        project_root: &Path,
        worktree: &Path,
        script: &ProjectScriptSpec,
    ) -> Result<String, ScriptDigestError> {
        let digest = compute_script_sha256_in_worktree(script, worktree)?;
        self.approve_project_digest(project_root, script.name.clone(), digest.clone());
        Ok(digest)
    }

    /// Approves an explicit SHA-256 hex digest for `(project_root, script_name)`.
    pub fn approve_project_digest(
        &mut self,
        project_root: &Path,
        script_name: impl Into<String>,
        sha256_hex: impl Into<String>,
    ) {
        self.startup_seeded_empty = false;
        let key = project_root_key(project_root);
        self.projects
            .entry(key)
            .or_default()
            .insert(script_name.into(), sha256_hex.into().to_ascii_lowercase());
    }

    /// Removes approval for `(project_root, script_name)`.
    pub fn revoke_project_script(&mut self, project_root: &Path, script_name: &str) -> bool {
        let key = project_root_key(project_root);
        let removed = self
            .projects
            .get_mut(&key)
            .is_some_and(|scripts| scripts.remove(script_name).is_some());
        if self.projects.get(&key).is_some_and(BTreeMap::is_empty) {
            self.projects.remove(&key);
        }
        if removed {
            self.startup_seeded_empty = false;
        }
        removed
    }

    /// Returns the approved digest for `(project_root, script_name)`, if present.
    pub fn expected_project_digest(&self, project_root: &Path, script_name: &str) -> Option<&str> {
        let key = project_root_key(project_root);
        self.projects
            .get(&key)
            .and_then(|scripts| scripts.get(script_name))
            .map(String::as_str)
    }

    /// Computes and approves the SHA-256 digest of a repository hook (e.g. `"post-checkout"`)
    /// scoped to `project_root`, returning the digest.
    pub fn approve_project_hook(
        &mut self,
        project_root: &Path,
        hook_name: &str,
        hook_path: &Path,
    ) -> Result<String, ScriptDigestError> {
        let digest =
            compute_file_sha256(hook_path).map_err(|err| ScriptDigestError::StoreUnreadable {
                detail: format!("could not read hook {}: {err}", hook_path.display()),
            })?;
        self.approve_project_digest(project_root, hook_approval_key(hook_name), digest.clone());
        Ok(digest)
    }

    /// Returns the approved digest for a repository hook scoped to `project_root`, if present.
    pub fn expected_project_hook_digest(
        &self,
        project_root: &Path,
        hook_name: &str,
    ) -> Option<&str> {
        self.expected_project_digest(project_root, &hook_approval_key(hook_name))
    }

    /// Computes and approves the command-only SHA-256 digest of `script`, returning the digest.
    pub fn approve_script(&mut self, script: &ProjectScriptSpec) -> String {
        self.startup_seeded_empty = false;
        let digest = compute_script_sha256(script);
        self.scripts.insert(script.name.clone(), digest.clone());
        digest
    }

    /// Approves an explicit command-only SHA-256 hex digest for `script_name`.
    pub fn approve_digest(
        &mut self,
        script_name: impl Into<String>,
        sha256_hex: impl Into<String>,
    ) {
        self.startup_seeded_empty = false;
        self.scripts
            .insert(script_name.into(), sha256_hex.into().to_ascii_lowercase());
    }

    /// Removes command-only approval for `script_name`.
    pub fn revoke_script(&mut self, script_name: &str) -> bool {
        let removed = self.scripts.remove(script_name).is_some();
        if removed {
            self.startup_seeded_empty = false;
        }
        removed
    }

    /// Returns the command-only approved digest for `script_name`, if present.
    pub fn expected_digest(&self, script_name: &str) -> Option<&str> {
        self.scripts.get(script_name).map(String::as_str)
    }

    /// Loads `<data_dir>/approved-setup-scripts.json`, distinguishing a missing file (`Ok(None)`)
    /// from a present file (`Ok(Some(_))`). Any unreadable or malformed file fails closed with
    /// [`ScriptDigestError::StoreUnreadable`].
    pub fn load_from_data_dir_optional(data_dir: &Path) -> Result<Option<Self>, ScriptDigestError> {
        let path = data_dir.join(APPROVED_SETUP_SCRIPTS_FILE);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(ScriptDigestError::StoreUnreadable {
                    detail: format!("could not read {}: {err}", path.display()),
                });
            }
        };
        Self::parse_bytes(&bytes, &path).map(Some)
    }

    /// Parses and validates the JSON contents of an `approved-setup-scripts.json` file.
    pub fn parse_bytes(bytes: &[u8], path: &Path) -> Result<Self, ScriptDigestError> {
        let parsed: ApprovedScriptDigestsFile =
            serde_json::from_slice(bytes).map_err(|err| ScriptDigestError::StoreUnreadable {
                detail: format!("invalid JSON in {}: {err}", path.display()),
            })?;
        if parsed.version != APPROVED_SETUP_SCRIPTS_VERSION {
            return Err(ScriptDigestError::StoreUnreadable {
                detail: format!(
                    "unsupported version {} in {}",
                    parsed.version,
                    path.display()
                ),
            });
        }
        let mut projects = BTreeMap::new();
        for (project_key, script_map) in parsed.projects {
            let mut validated = BTreeMap::new();
            for (name, digest) in script_map {
                let normalized = digest.to_ascii_lowercase();
                if !is_valid_sha256_hex(&normalized) {
                    return Err(ScriptDigestError::StoreUnreadable {
                        detail: format!(
                            "invalid SHA-256 digest for project \"{project_key}\" script \"{name}\" in {}",
                            path.display()
                        ),
                    });
                }
                validated.insert(name, normalized);
            }
            if !validated.is_empty() {
                projects.insert(project_key, validated);
            }
        }
        let mut scripts = BTreeMap::new();
        for (name, digest) in parsed.scripts {
            let normalized = digest.to_ascii_lowercase();
            if !is_valid_sha256_hex(&normalized) {
                return Err(ScriptDigestError::StoreUnreadable {
                    detail: format!(
                        "invalid SHA-256 digest for script \"{name}\" in {}",
                        path.display()
                    ),
                });
            }
            scripts.insert(name, normalized);
        }
        Ok(Self {
            goat_json_seeded: parsed.goat_json_seeded,
            startup_seeded_empty: parsed.startup_seeded_empty
                && projects.is_empty()
                && scripts.is_empty(),
            projects,
            scripts,
        })
    }

    /// Retains only project approvals whose key satisfies `predicate`.
    pub fn retain_projects(&mut self, mut predicate: impl FnMut(&str) -> bool) {
        self.projects.retain(|key, _| predicate(key));
    }

    /// Total number of approved project script/hook digests and global script digests.
    pub fn entry_count(&self) -> usize {
        self.projects.values().map(BTreeMap::len).sum::<usize>() + self.scripts.len()
    }

    /// Loads `<data_dir>/approved-setup-scripts.json`. A missing file yields an empty approval
    /// table (which fails closed on any setup script); any unreadable or malformed file fails
    /// closed with [`ScriptDigestError::StoreUnreadable`].
    pub fn load_from_data_dir(data_dir: &Path) -> Result<Self, ScriptDigestError> {
        Ok(Self::load_from_data_dir_optional(data_dir)?.unwrap_or_default())
    }

    /// Atomically persists `<data_dir>/approved-setup-scripts.json` via write-and-rename (0600 on Unix).
    pub fn save_to_data_dir(&self, data_dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let path = data_dir.join(APPROVED_SETUP_SCRIPTS_FILE);
        let tmp = data_dir.join(format!(
            ".{APPROVED_SETUP_SCRIPTS_FILE}.tmp-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let payload = ApprovedScriptDigestsFile {
            version: APPROVED_SETUP_SCRIPTS_VERSION,
            goat_json_seeded: self.goat_json_seeded,
            startup_seeded_empty: self.startup_seeded_empty && self.entry_count() == 0,
            projects: self.projects.clone(),
            scripts: self.scripts.clone(),
        };
        let mut bytes = serde_json::to_vec_pretty(&payload)?;
        bytes.push(b'\n');
        let result = (|| -> std::io::Result<()> {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, &path)?;
            #[cfg(unix)]
            std::fs::File::open(data_dir)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    /// Atomically persists `<data_dir>/approved-setup-scripts.json` (0600 on Unix) only if it does
    /// not already exist on disk. Returns `Ok(true)` if written, `Ok(false)` if the file already existed.
    pub fn save_to_data_dir_if_absent(&self, data_dir: &Path) -> std::io::Result<bool> {
        std::fs::create_dir_all(data_dir)?;
        let path = data_dir.join(APPROVED_SETUP_SCRIPTS_FILE);
        if std::fs::symlink_metadata(&path).is_ok() {
            return Ok(false);
        }
        let tmp = data_dir.join(format!(
            ".{APPROVED_SETUP_SCRIPTS_FILE}.tmp-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let payload = ApprovedScriptDigestsFile {
            version: APPROVED_SETUP_SCRIPTS_VERSION,
            goat_json_seeded: self.goat_json_seeded,
            startup_seeded_empty: self.startup_seeded_empty && self.entry_count() == 0,
            projects: self.projects.clone(),
            scripts: self.scripts.clone(),
        };
        let mut bytes = serde_json::to_vec_pretty(&payload)?;
        bytes.push(b'\n');
        let write_new = |dest: &Path| -> std::io::Result<()> {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(dest)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            if let Err(err) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
                drop(file);
                let _ = std::fs::remove_file(dest);
                return Err(err);
            }
            Ok(())
        };
        if let Err(err) = write_new(&tmp) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        match std::fs::hard_link(&tmp, &path) {
            Ok(()) => {
                let _ = std::fs::remove_file(&tmp);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = std::fs::remove_file(&tmp);
                return Ok(false);
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(err);
            }
        }
        #[cfg(unix)]
        if let Err(error) = std::fs::File::open(data_dir).and_then(|d| d.sync_all()) {
            tracing::warn!(%error, "approved setup scripts imported, but the folder sync failed");
        }
        Ok(true)
    }
}

/// Read `<data_dir>/approved-setup-scripts.json` without following symlinks and with a bounded
/// size cap, returning `Ok(None)` if absent, `Ok(Some(digests))` if a regular valid file, or
/// `Err(())` if symlink, non-regular, oversized, or unreadable (failing closed).
fn load_existing_approvals_nofollow(data_dir: &Path) -> Result<Option<ApprovedScriptDigests>, ()> {
    const MAX_BYTES: u64 = 16 * 1024 * 1024;
    let path = data_dir.join(APPROVED_SETUP_SCRIPTS_FILE);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(());
    }
    let mut open_opts = std::fs::OpenOptions::new();
    open_opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = open_opts.open(&path).map_err(|_| ())?;
    let opened = file.metadata().map_err(|_| ())?;
    if !opened.is_file() || opened.len() > MAX_BYTES {
        return Err(());
    }
    let mut buf = Vec::new();
    std::io::Read::by_ref(&mut file)
        .take(MAX_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| ())?;
    if buf.len() as u64 > MAX_BYTES {
        return Err(());
    }
    ApprovedScriptDigests::parse_bytes(&buf, &path)
        .map(Some)
        .map_err(|_| ())
}

/// Whether `<data_dir>/approved-setup-scripts.json` has already been configured, edited, imported,
/// or had approvals revoked (or is non-regular / unreadable, failing closed).
/// Only a missing file or a pristine empty startup seed (`startup_seeded_empty && entry_count == 0`)
/// counts as unconfigured.
pub fn has_existing_approved_setup_scripts(data_dir: &Path) -> bool {
    match load_existing_approvals_nofollow(data_dir) {
        Ok(None) => false,
        Ok(Some(existing)) => !(existing.startup_seeded_empty && existing.entry_count() == 0),
        Err(()) => true,
    }
}

/// Persists validated approved setup scripts into `data_dir` only if
/// `<data_dir>/approved-setup-scripts.json` is missing or is still a pristine startup-seeded empty
/// file (`startup_seeded_empty && entry_count == 0`). Never overwrites user-configured, imported,
/// edited, revoked-to-empty, unreadable, or symlink targets. Serialized with `APPROVAL_STORE_LOCK`.
pub fn import_approved_setup_scripts_if_absent(
    data_dir: &Path,
    approved: &ApprovedScriptDigests,
) -> Result<bool, ScriptDigestError> {
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let path = data_dir.join(APPROVED_SETUP_SCRIPTS_FILE);
    let mut payload = approved.clone();
    payload.goat_json_seeded = true;
    payload.startup_seeded_empty = false;
    match load_existing_approvals_nofollow(data_dir) {
        Ok(None) => payload.save_to_data_dir_if_absent(data_dir).map_err(|err| {
            ScriptDigestError::StoreUnreadable {
                detail: format!("could not persist {}: {err}", path.display()),
            }
        }),
        Ok(Some(existing)) if existing.startup_seeded_empty && existing.entry_count() == 0 => {
            payload.save_to_data_dir(data_dir).map_err(|err| {
                ScriptDigestError::StoreUnreadable {
                    detail: format!("could not persist {}: {err}", path.display()),
                }
            })?;
            Ok(true)
        }
        Ok(Some(_)) | Err(()) => Ok(false),
    }
}

/// Namespaced approval key stored inside `ApprovedScriptDigests` for a repository hook.
pub fn hook_approval_key(hook_name: &str) -> String {
    format!("hook:{hook_name}")
}

fn is_hook_approval_key(key: &str) -> bool {
    key.starts_with("hook:")
}

/// Approves a project's setup script (hashing command metadata plus any local relative script
/// files in `worktree`) and persists it to `<data_dir>/approved-setup-scripts.json`.
pub fn approve_project_setup_script(
    data_dir: &Path,
    project_root: &Path,
    worktree: &Path,
    script: &ProjectScriptSpec,
) -> Result<String, ScriptDigestError> {
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let mut approved = ApprovedScriptDigests::load_from_data_dir(data_dir)?;
    let digest = approved.approve_project_script(project_root, worktree, script)?;
    approved
        .save_to_data_dir(data_dir)
        .map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!(
                "could not persist {}: {err}",
                data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
            ),
        })?;
    Ok(digest)
}

/// Approves a repository git hook (such as `"post-checkout"`) scoped to `project_root` and
/// persists its SHA-256 digest to `<data_dir>/approved-setup-scripts.json`.
pub fn approve_project_worktree_hook(
    data_dir: &Path,
    project_root: &Path,
    hook_name: &str,
    hook_path: &Path,
) -> Result<String, ScriptDigestError> {
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let mut approved = ApprovedScriptDigests::load_from_data_dir(data_dir)?;
    let digest = approved.approve_project_hook(project_root, hook_name, hook_path)?;
    approved
        .save_to_data_dir(data_dir)
        .map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!(
                "could not persist {}: {err}",
                data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
            ),
        })?;
    Ok(digest)
}

/// Why a person's approval from a refusal card was not recorded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShownApprovalError {
    /// The digest the client sent is not a SHA-256 hex digest.
    #[error("The approval does not name a SHA-256 digest.")]
    InvalidDigest,
    /// The project no longer selects a script or hook to approve.
    #[error("There is nothing to approve for this project any more.")]
    NothingToApprove,
    /// The script or hook changed after the card showed it; nothing was approved.
    #[error(
        "The script changed after it was shown (now sha256:{actual}); review it again before approving."
    )]
    Changed { actual: String },
    #[error("{0}")]
    Store(ScriptDigestError),
}

fn persist_project_digest(
    data_dir: &Path,
    project_root: &Path,
    key: String,
    digest: &str,
) -> Result<(), ShownApprovalError> {
    let mut approved =
        ApprovedScriptDigests::load_from_data_dir(data_dir).map_err(ShownApprovalError::Store)?;
    approved.approve_project_digest(project_root, key, digest.to_owned());
    approved.save_to_data_dir(data_dir).map_err(|err| {
        ShownApprovalError::Store(ScriptDigestError::StoreUnreadable {
            detail: format!(
                "could not persist {}: {err}",
                data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
            ),
        })
    })
}

fn shown_digest(expected: &str) -> Result<String, ShownApprovalError> {
    let expected = expected.trim().to_ascii_lowercase();
    if is_valid_sha256_hex(&expected) {
        Ok(expected)
    } else {
        Err(ShownApprovalError::InvalidDigest)
    }
}

/// Records a person's approval of the setup script a refusal card showed (`expected_digest`).
///
/// The script `worktree` selects now is hashed again (command plus referenced local files) under
/// the repository-action policy lock; only when that digest still equals what the person saw is
/// it stored, so a script changed after the card was drawn is never approved by that click.
///
/// Must ONLY be called from the person-authenticated `approve_worktree_script` WS frame (never
/// from agent/bot MCP paths or a forwarded peer command).
pub fn approve_shown_setup_script(
    data_dir: &Path,
    project_root: &Path,
    worktree: &Path,
    expected_digest: &str,
) -> Result<String, ShownApprovalError> {
    let expected = shown_digest(expected_digest)?;
    let _policy = REPOSITORY_ACTION_POLICY_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let (script, _) = match select_project_setup(data_dir, project_root, worktree) {
        Ok(Some(selected)) => selected,
        Ok(None) => return Err(ShownApprovalError::NothingToApprove),
        Err(e) if repository_action_is_disabled(&e) => {
            return Err(ShownApprovalError::NothingToApprove);
        }
        Err(e) => {
            return Err(ShownApprovalError::Store(
                ScriptDigestError::StoreUnreadable {
                    detail: e.to_string(),
                },
            ));
        }
    };
    let actual =
        compute_script_sha256_in_worktree(&script, worktree).map_err(ShownApprovalError::Store)?;
    if actual != expected {
        return Err(ShownApprovalError::Changed { actual });
    }
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    persist_project_digest(data_dir, project_root, script.name.clone(), &actual)?;
    Ok(actual)
}

/// Records a person's approval of the repository hook a refusal card showed (`expected_digest`),
/// under the same key and project identity [`ApprovedScriptDigests::expected_project_hook_digest`]
/// reads (`hook:<name>` for `repo_root`). The hook file is hashed again first; a hook changed
/// after the card was drawn is not approved.
///
/// Must ONLY be called from the person-authenticated `approve_worktree_script` WS frame.
pub fn approve_shown_worktree_hook(
    data_dir: &Path,
    repo_root: &Path,
    hook_name: &str,
    hook_path: &Path,
    expected_digest: &str,
) -> Result<String, ShownApprovalError> {
    let expected = shown_digest(expected_digest)?;
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let actual = compute_file_sha256(hook_path).map_err(|err| {
        ShownApprovalError::Store(ScriptDigestError::StoreUnreadable {
            detail: format!("could not read hook {}: {err}", hook_path.display()),
        })
    })?;
    if actual != expected {
        return Err(ShownApprovalError::Changed { actual });
    }
    persist_project_digest(data_dir, repo_root, hook_approval_key(hook_name), &actual)?;
    Ok(actual)
}

fn has_project_setup_script_approval_in_memory(
    approved: &ApprovedScriptDigests,
    project_root: &Path,
) -> bool {
    let key = project_root_key(project_root);
    approved
        .projects
        .get(&key)
        .is_some_and(|entries| entries.keys().any(|name| !is_hook_approval_key(name)))
}

fn revoke_project_setup_scripts_in_memory(
    approved: &mut ApprovedScriptDigests,
    project_root: &Path,
) -> bool {
    let key = project_root_key(project_root);
    let Some(entries) = approved.projects.get_mut(&key) else {
        return false;
    };
    let before = entries.len();
    entries.retain(|name, _| is_hook_approval_key(name));
    let changed = entries.len() != before;
    if changed {
        approved.startup_seeded_empty = false;
    }
    if entries.is_empty() {
        approved.projects.remove(&key);
    }
    changed
}

/// Seeds a setup script approval for a newly created/opened project if no non-hook setup script
/// approval already exists for `project_root`.
///
/// Idempotent under retries/replays: once an approval exists for `project_root`, repeated calls
/// neither revoke it nor silently overwrite it with a tampered `goat.json`.
///
/// Must ONLY be called from person-authenticated UI paths (never from agent/bot MCP paths).
pub fn seed_project_setup_script_approval_if_unapproved(
    data_dir: &Path,
    project_root: &Path,
    scripts: &[goat2_contracts::ProjectScript],
) -> Result<Option<String>, ScriptDigestError> {
    let _policy = REPOSITORY_ACTION_POLICY_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let setup = if scripts.is_empty() {
        resolve_project_setup_with_source(data_dir, project_root, project_root)
            .map_err(|e| ScriptDigestError::StoreUnreadable {
                detail: e.to_string(),
            })?
            .and_then(|(script, file)| file.then_some(script))
    } else {
        project_scripts_setup_script(scripts)
    };
    let Some(setup) = setup else {
        return Ok(None);
    };
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let mut approved = ApprovedScriptDigests::load_from_data_dir(data_dir)?;
    if has_project_setup_script_approval_in_memory(&approved, project_root) {
        return Ok(None);
    }
    let digest = approved.approve_project_script(project_root, project_root, &setup)?;
    approved
        .save_to_data_dir(data_dir)
        .map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!(
                "could not persist {}: {err}",
                data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
            ),
        })?;
    Ok(Some(digest))
}

/// Replaces any existing non-hook setup script approvals for `project_root` with the SHA-256
/// digest of `script` (including any local relative script files in `worktree`) and persists it
/// to `<data_dir>/approved-setup-scripts.json`.
pub fn replace_project_setup_script_approval(
    data_dir: &Path,
    project_root: &Path,
    worktree: &Path,
    script: &ProjectScriptSpec,
) -> Result<String, ScriptDigestError> {
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let mut approved = ApprovedScriptDigests::load_from_data_dir(data_dir)?;
    revoke_project_setup_scripts_in_memory(&mut approved, project_root);
    let digest = approved.approve_project_script(project_root, worktree, script)?;
    approved
        .save_to_data_dir(data_dir)
        .map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!(
                "could not persist {}: {err}",
                data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
            ),
        })?;
    Ok(digest)
}

/// Synchronizes a person-configured project's setup script approval in
/// `<data_dir>/approved-setup-scripts.json` deterministically from `scripts` alone (never
/// flipping based on prior store state):
/// - When `scripts` is non-empty (stored scripts override `goat.json`, matching GOAT 1):
///   revokes stale non-hook setup script approvals for `project_root`, and approves the explicit
///   `runOnWorktreeCreate` script if present (or leaves revoked if none, since nothing will run).
/// - When `scripts` is empty (`scripts: []`): keeps an existing unchanged `goat.json` approval if
///   its current digest already matches `approved`; otherwise revokes stale setup script approvals
///   and leaves it unapproved (never silently approving an unapproved or agent-modified `goat.json`).
///
/// Must ONLY be called from person-authenticated UI paths (never from agent/bot MCP paths).
pub fn sync_project_setup_script_approval(
    data_dir: &Path,
    project_root: &Path,
    scripts: &[goat2_contracts::ProjectScript],
) -> Result<Option<String>, ScriptDigestError> {
    let _policy = REPOSITORY_ACTION_POLICY_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let file_setup = if scripts.is_empty() {
        resolve_project_setup_with_source(data_dir, project_root, project_root)
            .map_err(|e| ScriptDigestError::StoreUnreadable {
                detail: e.to_string(),
            })?
            .and_then(|(script, file)| file.then_some(script))
    } else {
        None
    };
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let mut approved = ApprovedScriptDigests::load_from_data_dir(data_dir)?;
    if !scripts.is_empty() {
        let explicit_setup = project_scripts_setup_script(scripts);
        let revoked = revoke_project_setup_scripts_in_memory(&mut approved, project_root);
        let digest = match explicit_setup {
            Some(setup) => {
                Some(approved.approve_project_script(project_root, project_root, &setup)?)
            }
            None => None,
        };
        if revoked || digest.is_some() {
            approved.save_to_data_dir(data_dir).map_err(|err| {
                ScriptDigestError::StoreUnreadable {
                    detail: format!(
                        "could not persist {}: {err}",
                        data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
                    ),
                }
            })?;
        }
        return Ok(digest);
    }

    if let Some(goat_setup) = file_setup
        && let Ok(existing_digest) = verify_setup_script_digest_for_project(
            project_root,
            project_root,
            &goat_setup,
            &approved,
        )
    {
        let key = project_root_key(project_root);
        let mut trimmed = false;
        if let Some(entries) = approved.projects.get_mut(&key) {
            let before = entries.len();
            entries.retain(|name, _| is_hook_approval_key(name) || name == &goat_setup.name);
            trimmed = entries.len() != before;
        }
        if trimmed {
            approved.save_to_data_dir(data_dir).map_err(|err| {
                ScriptDigestError::StoreUnreadable {
                    detail: format!(
                        "could not persist {}: {err}",
                        data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
                    ),
                }
            })?;
        }
        return Ok(Some(existing_digest));
    }

    let revoked = revoke_project_setup_scripts_in_memory(&mut approved, project_root);
    if revoked {
        approved
            .save_to_data_dir(data_dir)
            .map_err(|err| ScriptDigestError::StoreUnreadable {
                detail: format!(
                    "could not persist {}: {err}",
                    data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
                ),
            })?;
    }
    Ok(None)
}

/// One-time startup migration:
/// - If `<data_dir>/approved-setup-scripts.json` does not exist yet, seeds approvals for all
///   already-persisted live projects in `projects.json` using the unified
///   [`resolve_setup_script`] resolution (`project.scripts` with `goat.json` fallback) and marks
///   `goat_json_seeded = true`.
/// - If `<data_dir>/approved-setup-scripts.json` already exists from a pre-hotfix build where
///   `goat_json_seeded` is `false`, performs a one-time backfill ONLY for live projects with empty
///   `project.scripts` and no existing setup-script approval (never overwriting an existing or
///   mismatched digest and never touching `project.scripts`), then marks `goat_json_seeded = true`.
/// - Once `goat_json_seeded` is `true`, returns `Ok(0)` immediately on every later restart so
///   Bot MCP callers can never get auto-approved across restarts.
pub fn seed_existing_project_approvals_once(
    data_dir: &Path,
    projects: &[goat2_contracts::Project],
) -> Result<usize, ScriptDigestError> {
    let _policy = REPOSITORY_ACTION_POLICY_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let (mut approved, upgrade_goat_json_only) =
        match ApprovedScriptDigests::load_from_data_dir_optional(data_dir)? {
            Some(existing) if existing.goat_json_seeded => return Ok(0),
            Some(existing) => (existing, true),
            None => (ApprovedScriptDigests::new(), false),
        };
    let mut seeded = 0usize;
    for project in projects {
        if project.deleted_at.is_some() || project.archived_at.is_some() {
            continue;
        }
        if project.scripts.is_empty() && project.repository_actions_enabled == Some(false) {
            continue;
        }
        let root = Path::new(project.workspace_root.as_str());
        if !root.is_dir() {
            continue;
        }
        if project.scripts.is_empty() {
            let current = resolve_project_setup_with_source(data_dir, root, root).map_err(|e| {
                ScriptDigestError::StoreUnreadable {
                    detail: e.to_string(),
                }
            })?;
            if !matches!(current, Some((_, true))) {
                continue;
            }
        }
        let setup = if upgrade_goat_json_only {
            if !project.scripts.is_empty()
                || has_project_setup_script_approval_in_memory(&approved, root)
            {
                continue;
            }
            goat_json_setup_script(root)
        } else {
            resolve_setup_script(&project.scripts, root)
        };
        let Some(setup) = setup else {
            continue;
        };
        if approved.approve_project_script(root, root, &setup).is_ok() {
            seeded += 1;
        }
    }
    // Always persist the store with `goat_json_seeded = true` (even when `seeded == 0`) so
    // neither the initial migration nor the one-time `goat.json` upgrade backfill can re-run on
    // later restarts or approve scripts written later by Bot MCP callers into `projects.json`.
    approved.goat_json_seeded = true;
    approved.startup_seeded_empty =
        !upgrade_goat_json_only && seeded == 0 && approved.entry_count() == 0;
    approved
        .save_to_data_dir(data_dir)
        .map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!(
                "could not persist {}: {err}",
                data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).display()
            ),
        })?;
    Ok(seeded)
}

/// Policy controlling where setup script SHA-256 approvals are loaded from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SetupScriptApproval {
    /// Load approvals from `<data_dir>/approved-setup-scripts.json`.
    ///
    /// A new worktree thread's preparation: enforces unless `GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST` is
    /// `"0"` or `"false"` (its refusal card offers Approve & Run). When enforcing, missing
    /// approvals and corrupt or unreadable stores fail closed; when opted out, no digest check is
    /// performed, including for previously approved scripts.
    #[default]
    FromDataDir,
    /// Like [`Self::FromDataDir`] for a surface without the approval card (an agent's
    /// `worktree.handoff`): verifies only when `GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST` is explicitly
    /// `"1"`/`"true"`, and gates the `post-checkout` hook only when that hook's variable is.
    FromDataDirOptIn,
    /// Load approvals from `<data_dir>/approved-setup-scripts.json` and always enforce
    /// fail-closed even when the approval file does not exist or the env var is disabled.
    StrictFromDataDir,
    /// Use an explicit in-memory approval set (always fail-closed for unapproved or modified scripts).
    Explicit(ApprovedScriptDigests),
}

/// Fail-closed SHA-256 verification of a project's worktree setup script (including referenced
/// local relative script files in `worktree`) against `approved`.
pub fn verify_setup_script_digest_for_project(
    project_root: &Path,
    worktree: &Path,
    script: &ProjectScriptSpec,
    approved: &ApprovedScriptDigests,
) -> Result<String, ScriptDigestError> {
    let actual = compute_script_sha256_in_worktree(script, worktree)?;
    let Some(expected) = approved.expected_project_digest(project_root, &script.name) else {
        return Err(ScriptDigestError::Unapproved {
            script_name: script.name.clone(),
            digest: actual,
        });
    };
    if !is_valid_sha256_hex(expected) {
        return Err(ScriptDigestError::StoreUnreadable {
            detail: format!("invalid approved digest for script \"{}\"", script.name),
        });
    }
    if expected.eq_ignore_ascii_case(&actual) {
        Ok(actual)
    } else {
        Err(ScriptDigestError::DigestMismatch {
            script_name: script.name.clone(),
            expected: expected.to_ascii_lowercase(),
            actual,
        })
    }
}

/// Fail-closed SHA-256 verification of a worktree setup script against `approved` (command-only).
pub fn verify_setup_script_digest(
    script: &ProjectScriptSpec,
    approved: &ApprovedScriptDigests,
) -> Result<String, ScriptDigestError> {
    let actual = compute_script_sha256(script);
    let Some(expected) = approved.expected_digest(&script.name) else {
        return Err(ScriptDigestError::Unapproved {
            script_name: script.name.clone(),
            digest: actual,
        });
    };
    if !is_valid_sha256_hex(expected) {
        return Err(ScriptDigestError::StoreUnreadable {
            detail: format!("invalid approved digest for script \"{}\"", script.name),
        });
    }
    if expected.eq_ignore_ascii_case(&actual) {
        Ok(actual)
    } else {
        Err(ScriptDigestError::DigestMismatch {
            script_name: script.name.clone(),
            expected: expected.to_ascii_lowercase(),
            actual,
        })
    }
}

/// Fail-closed SHA-256 verification of a hook or script file on disk against `expected_sha256`.
pub fn verify_hook_file_digest(
    hook_path: &Path,
    expected_sha256: &str,
) -> Result<String, ScriptDigestError> {
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if !is_valid_sha256_hex(&expected) {
        return Err(ScriptDigestError::StoreUnreadable {
            detail: format!(
                "expected SHA-256 digest for {} is malformed",
                hook_path.display()
            ),
        });
    }
    let actual =
        compute_file_sha256(hook_path).map_err(|err| ScriptDigestError::StoreUnreadable {
            detail: format!("could not read hook {}: {err}", hook_path.display()),
        })?;
    if actual == expected {
        Ok(actual)
    } else {
        Err(ScriptDigestError::DigestMismatch {
            script_name: hook_path.display().to_string(),
            expected,
            actual,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetupCompletion {
    /// `None` when the script was killed by a signal.
    pub exit_code: Option<i32>,
    pub duration: Duration,
}

/// The shell scripts run in: `$SHELL`, else `/bin/sh`.
pub fn default_shell() -> PathBuf {
    std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/bin/sh"))
}

/// v1 `PARTIAL_LINE_MAX_LENGTH` (`ProjectSetupScriptRunner.ts:143`): an unterminated line is cut
/// here, so a script printing without newlines cannot grow memory.
#[cfg(unix)]
const PARTIAL_LINE_MAX: usize = 4_096;
/// After the shell exits, how long its pipes are still read: a background child it started may
/// hold them open for as long as it runs.
#[cfg(unix)]
const EXIT_DRAIN: Duration = Duration::from_secs(1);

/// Runs the script until its shell exits. Each output line goes to `on_line`. Dropping the
/// future kills the script's process group until the output drain after the shell's exit ends;
/// after that, anything the shell left running in the background is left alone.
#[cfg(unix)]
pub async fn run_setup_script(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
) -> std::io::Result<SetupCompletion> {
    let home = std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let scratch_dir = home.as_deref().and_then(|h| {
        super::directory::resolve_worktree_scratch_dir(Some(h), worktree, worktree).ok()
    });
    let opts = SetupScriptEnvOptions {
        scratch_dir: scratch_dir.as_deref(),
        home: home.as_deref(),
    };
    run_setup_script_with_options(shell, script, project_root, worktree, &opts, on_line).await
}

/// Runs the setup script with explicit scratch directory and home options (injecting
/// `GOAT_SCRATCH`, `npm_config_store_dir`, and `PNPM_STORE_DIR` into the child environment).
#[cfg(unix)]
pub async fn run_setup_script_with_options(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
) -> std::io::Result<SetupCompletion> {
    run_setup_script_cancellable(shell, script, project_root, worktree, opts, on_line, None).await
}

/// Resolves once `cancel` reads true; never without one.
#[cfg(unix)]
async fn cancelled(cancel: &mut Option<tokio::sync::watch::Receiver<bool>>) {
    match cancel.as_mut() {
        Some(c) => {
            // A dropped sender cannot cancel any more.
            if c.wait_for(|stop| *stop).await.is_err() {
                std::future::pending::<()>().await;
            }
        }
        None => std::future::pending().await,
    }
}

/// [`run_setup_script_with_options`] that a Stop can end: once `cancel` reads true before the
/// shell exits, the script's process group is killed and reaped, and the run ends with
/// `ErrorKind::Interrupted`.
#[cfg(unix)]
pub async fn run_setup_script_cancellable(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> std::io::Result<SetupCompletion> {
    run_setup_script_guarded(
        shell,
        script,
        project_root,
        worktree,
        opts,
        on_line,
        SetupScriptGuardOptions {
            cancel,
            ..Default::default()
        },
    )
    .await
}

#[cfg(unix)]
pub async fn run_setup_script_guarded(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    guard: SetupScriptGuardOptions<'_>,
) -> std::io::Result<SetupCompletion> {
    run_setup_script_guarded_with_started(
        shell,
        script,
        project_root,
        worktree,
        opts,
        on_line,
        guard,
    )
    .await
}

#[cfg(unix)]
pub async fn run_setup_script_guarded_with_started(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    guard: SetupScriptGuardOptions<'_>,
) -> std::io::Result<SetupCompletion> {
    let SetupScriptGuardOptions {
        mut cancel,
        file_policy_data_dir,
        started_tx,
    } = guard;
    if cancel.as_ref().is_some_and(|c| *c.borrow()) {
        return Err(setup_stopped());
    }
    if let Some(scratch) = opts.scratch_dir {
        std::fs::create_dir_all(scratch)?;
    }
    let started = Instant::now();
    let mut cmd = Command::new(shell);
    // Keep this host's own runtime wiring (data dir, port, owner id, helpers, tokens) out of
    // project setup scripts before applying the script's own GOAT_PROJECT_ROOT/GOAT_SCRATCH env.
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    cmd.arg("-l")
        .arg("-c")
        .arg(&script.command)
        .current_dir(worktree);
    for (k, v) in setup_script_env_with_options(project_root, Some(worktree), opts) {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    // The merged output pipe is made, and the shell spawned, under the host's spawn lock
    // (goat2_engine_api::spawn_guard) in two separate calls.
    let (merged, writer) = goat2_engine_api::spawn_guard::create_locked(std::io::pipe)?;
    cmd.stdout(Stdio::from(writer.try_clone()?))
        .stderr(Stdio::from(writer));
    cmd.process_group(0);
    // The person's own setup commands (often npm or pnpm): no inspector from the host's environment.
    goat2_engine_api::node_inspector::remove_inspector_node_options(cmd.as_std_mut(), true);
    let mut spawn = || goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn());
    let spawned = if let Some(data_dir) = file_policy_data_dir {
        with_repository_action_spawn(data_dir, project_root, worktree, script, spawn)
    } else {
        spawn()
    };
    if let Some(tx) = started_tx {
        let status = spawned.as_ref().map(|_| ()).map_err(copy_spawn_error);
        let _ = tx.send(status);
    }
    let mut child = spawned?;
    // The command holds the parent's copies of the pipe's write end; without them the reader sees
    // the end of output once the script (and anything it left running) closes its own.
    drop(cmd);
    let mut guard = GroupGuard::new(child.id());
    let mut readers = Vec::new();
    // One redaction state for all output.
    let state = Arc::new(std::sync::Mutex::new(super::redact::LineState::default()));
    // Cleared once the run is over: later output (from anything the script left running) is
    // still read, so its writers never hit a closed pipe, but no longer logged.
    let forward = Arc::new(std::sync::atomic::AtomicBool::new(true));
    // Stops logging on every way out: the end of the run, an error, or the future being dropped.
    let stop_logging = StopLogging {
        state: state.clone(),
        forward: forward.clone(),
    };
    readers.push(tokio::spawn(read_lines(
        tokio::net::unix::pipe::Receiver::from_owned_fd(std::os::fd::OwnedFd::from(merged))?,
        on_line.clone(),
        state.clone(),
        forward.clone(),
    )));
    // The shell's exit is awaited without reaping it: until it is reaped its pid reserves the
    // process group id, so the guard (a stop, or the future dropped) can signal the group during
    // the drain below without reaching an unrelated group that reused the id.
    let pid = child
        .id()
        .and_then(|id| libc::id_t::try_from(id).ok())
        .ok_or_else(|| std::io::Error::other("the setup shell has no pid"))?;
    let exited = tokio::task::spawn_blocking(move || {
        loop {
            // SAFETY: waitid writes into this zeroed siginfo; WNOWAIT leaves the child waitable.
            let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
            let rc =
                unsafe { libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOWAIT) };
            if rc == 0 {
                break Ok(());
            }
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::Interrupted {
                break Err(err);
            }
        }
    });
    tokio::select! {
        result = exited => result.map_err(std::io::Error::other)??,
        () = cancelled(&mut cancel) => {
            guard.kill_now();
            child.wait().await?;
            return Err(setup_stopped());
        }
    }
    let drain = async {
        for r in &mut readers {
            let _ = r.await;
        }
    };
    tokio::select! {
        biased;
        () = cancelled(&mut cancel) => {
            guard.kill_now();
            child.wait().await?;
            return Err(setup_stopped());
        }
        _ = tokio::time::timeout(EXIT_DRAIN, drain) => {}
    }
    // No await between disarming and reaping: once reaped, the group id is no longer ours.
    guard.disarm();
    let status = child.wait().await?;
    // A background child the script started may still hold the pipe: keep reading (and
    // discarding) until it closes it, so it never gets SIGPIPE; the readers end on their own.
    drop(stop_logging);
    drop(readers);
    Ok(SetupCompletion {
        exit_code: status.code(),
        duration: started.elapsed(),
    })
}

/// Refused on non-Unix hosts until platform shell support is added.
#[cfg(not(unix))]
pub async fn run_setup_script(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
) -> std::io::Result<SetupCompletion> {
    run_setup_script_with_options(
        shell,
        script,
        project_root,
        worktree,
        &SetupScriptEnvOptions::default(),
        on_line,
    )
    .await
}

#[cfg(not(unix))]
pub async fn run_setup_script_with_options(
    _shell: &Path,
    _script: &ProjectScriptSpec,
    _project_root: &Path,
    _worktree: &Path,
    _opts: &SetupScriptEnvOptions<'_>,
    _on_line: Arc<dyn Fn(&str) + Send + Sync>,
) -> std::io::Result<SetupCompletion> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Setup scripts run on macOS and Linux for now; this host cannot run them yet.",
    ))
}

#[cfg(not(unix))]
pub async fn run_setup_script_cancellable(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    _cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> std::io::Result<SetupCompletion> {
    run_setup_script_with_options(shell, script, project_root, worktree, opts, on_line).await
}

#[cfg(not(unix))]
pub async fn run_setup_script_guarded(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    guard: SetupScriptGuardOptions<'_>,
) -> std::io::Result<SetupCompletion> {
    run_setup_script_cancellable(
        shell,
        script,
        project_root,
        worktree,
        opts,
        on_line,
        guard.cancel,
    )
    .await
}

#[cfg(not(unix))]
pub async fn run_setup_script_guarded_with_started(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    guard: SetupScriptGuardOptions<'_>,
) -> std::io::Result<SetupCompletion> {
    let SetupScriptGuardOptions {
        cancel,
        file_policy_data_dir,
        started_tx,
    } = guard;
    let result = run_setup_script_guarded(
        shell,
        script,
        project_root,
        worktree,
        opts,
        on_line,
        SetupScriptGuardOptions {
            cancel,
            file_policy_data_dir,
            started_tx: None,
        },
    )
    .await;
    if let Some(tx) = started_tx {
        let status = result.as_ref().map(|_| ()).map_err(copy_spawn_error);
        let _ = tx.send(status);
    }
    result
}

/// How a setup script ended by Stop reads: `ErrorKind::Interrupted`.
pub fn setup_stopped() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Interrupted, "Setup stopped")
}

/// Ends logging for a run when dropped, under the state lock every logged line holds, so no line
/// reaches the log after it.
#[cfg(unix)]
struct StopLogging {
    state: Arc<std::sync::Mutex<super::redact::LineState>>,
    forward: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(unix)]
impl Drop for StopLogging {
    fn drop(&mut self) {
        let _state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.forward
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(unix)]
async fn read_lines(
    mut reader: impl tokio::io::AsyncRead + Unpin,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    state: Arc<std::sync::Mutex<super::redact::LineState>>,
    forward: Arc<std::sync::atomic::AtomicBool>,
) {
    let mut lines = LineSplitter::new(PARTIAL_LINE_MAX);
    let mut buf = vec![0u8; 8192];
    let mut sink = |raw: &str, cut: bool| {
        // v1 `stripTerminalControl` (`ProjectSetupScriptRunner.ts:154-160`) happens in the redactor, before
        // it looks for credentials: complete CSI/OSC sequences and control characters are dropped,
        // a leftover escape hides the rest. The line is redacted whole, then cut for display.
        let mut state = state.lock().unwrap();
        let line = super::redact::redact_log_line(raw, &mut state);
        if cut {
            // The dropped rest of the line is unseen: hide what may continue it.
            state.hide_rest();
        }
        // Checked under the lock the run takes to stop logging.
        if !line.trim().is_empty() && forward.load(std::sync::atomic::Ordering::SeqCst) {
            on_line(&line);
        }
    };
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let state = state.lock().unwrap();
                if forward.load(std::sync::atomic::Ordering::SeqCst) {
                    on_line(&format!(
                        "GOAT could not read the rest of the setup script's output ({}).",
                        e.kind()
                    ));
                }
                drop(state);
                break;
            }
            Ok(n) => {
                lines.push(&buf[..n], &mut sink);
                // A line not finished yet that names a credential (a prompt waiting for its
                // value) hides what follows at once.
                if lines.partial_names_credential() {
                    state.lock().unwrap().hide_rest();
                }
            }
        }
    }
    lines.emit(&mut sink);
}
