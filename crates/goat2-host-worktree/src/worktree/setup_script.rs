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
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::OnceCell;

mod approval;
mod approval_store;
mod digest;
mod run;

pub use approval::*;
pub use approval_store::*;
pub use digest::*;
pub use run::*;

/// Persisted or in-memory set of SHA-256 approved setup script digests, keyed by
/// `(project_root_key, script_name)` so approvals never collide across projects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApprovedScriptDigests {
    goat_json_seeded: bool,
    startup_seeded_empty: bool,
    projects: BTreeMap<String, BTreeMap<String, String>>,
    scripts: BTreeMap<String, String>,
}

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
    // Auto-bootstrapped managed bare repos are fail-closed: repository actions stay disabled.
    if crate::worktree::managed_repo::is_managed_repo_or_linked_worktree(data_dir, project_root)
        || crate::worktree::managed_repo::is_managed_repo_or_linked_worktree(data_dir, worktree)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            RepositoryActionRefusal::Disabled,
        ));
    }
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
    if crate::worktree::managed_repo::is_managed_repo_or_linked_worktree(data_dir, project_root)
        || crate::worktree::managed_repo::is_managed_repo_or_linked_worktree(data_dir, worktree)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            RepositoryActionRefusal::Disabled,
        ));
    }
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

/// The `GOAT_*` names set in every project script and drawer terminal (v1 `projectScripts.ts:96-108`).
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

/// How long a script waits for pnpm to say where its store folder is. It then starts without the folder, and pnpm uses its own.
const PNPM_STORE_WAIT: Duration = Duration::from_secs(5);

/// How long pnpm has for its answer. A launcher that downloads pnpm first can need minutes, and when it is cut off, what it has
/// loaded stays behind in the person's home folder.
const PNPM_ANSWER_LIMIT: Duration = Duration::from_secs(300);

/// What pnpm said about its store folder, None when it had no answer.
static PROBED_PNPM_STORE_DIR: OnceCell<Option<PathBuf>> = OnceCell::const_new();

/// The answer of a pnpm behind the Vault fence. It is kept apart, because agents can change that pnpm, and what it says must
/// not reach a script that runs without the fence later.
static FENCED_PNPM_STORE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Held while a pnpm behind the fence is asked.
static ASKING_FENCED_PNPM: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn probe_pnpm_store_path() -> Option<PathBuf> {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let mut pnpm = tokio::process::Command::new("pnpm");
    pnpm.no_console_window();
    pnpm.args(["store", "path"]).stdin(Stdio::null());
    let asked = goat2_host_kit::fenced_start::output_behind_fence(&mut pnpm);
    let output = tokio::time::timeout(PNPM_ANSWER_LIMIT, asked)
        .await
        .unwrap_or_else(|late| Err(late.into()));
    // Without a store folder a script runs all the same and pnpm uses its own.
    let output = output
        .inspect_err(|error| goat2_host_kit::fenced_start::log_refusal("pnpm store path", error))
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

/// Ask pnpm for its store folder, unless its answer is known. Scripts that start meanwhile wait for the same question, also when it
/// stays without an answer.
async fn ask_pnpm_for_its_store() {
    if goat2_engine_api::vault_fence::installed().is_none() {
        PROBED_PNPM_STORE_DIR
            .get_or_init(probe_pnpm_store_path)
            .await;
    } else if let Ok(_asking) = ASKING_FENCED_PNPM.try_lock() {
        // A failure is not kept, because the fence can be the reason and may work next time.
        if FENCED_PNPM_STORE_DIR.get().is_none()
            && let Some(found) = probe_pnpm_store_path().await
        {
            let _ = FENCED_PNPM_STORE_DIR.set(found);
        }
    } else {
        // It is being asked for another script.
        drop(ASKING_FENCED_PNPM.lock().await);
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
/// otherwise gives what pnpm said when [setup_script_env_off_runtime] asked it. Returns `None`
/// while there is no answer instead of guessing a store path.
pub fn shared_pnpm_store_dir(_home: Option<&Path>) -> Option<PathBuf> {
    let env_npm = std::env::var("npm_config_store_dir").ok();
    let env_pnpm = std::env::var("PNPM_STORE_DIR").ok();
    resolve_pnpm_store_dir_from_env_or_probe(env_npm.as_deref(), env_pnpm.as_deref(), || {
        if goat2_engine_api::vault_fence::installed().is_some() {
            return FENCED_PNPM_STORE_DIR.get().cloned();
        }
        PROBED_PNPM_STORE_DIR.get().cloned().flatten()
    })
}

/// [setup_script_env_with_options] for a script that is about to start. If nobody knows pnpm's store folder yet, pnpm is asked
/// first. That question goes on when the wait for it ends, also when this future is dropped, and its answer serves later scripts.
pub async fn setup_script_env_off_runtime(
    project_root: &Path,
    worktree: Option<&Path>,
    opts: &SetupScriptEnvOptions<'_>,
) -> std::io::Result<Vec<(String, String)>> {
    if shared_pnpm_store_dir(opts.home).is_none() {
        let asked = tokio::spawn(ask_pnpm_for_its_store());
        if tokio::time::timeout(PNPM_STORE_WAIT, asked).await.is_err() {
            tracing::warn!("pnpm has not said yet where its store is, a script starts without it");
        }
    }
    Ok(setup_script_env_with_options(project_root, worktree, opts))
}

/// Builds the full setup script environment including `GOAT_SCRATCH` and the shared `pnpm` store, as far as it is known.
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
