//! `project.clone`: v1 `SourceControlRepositoryService.cloneRepository`
//! (`apps/server/src/sourceControl/SourceControlRepositoryService.ts:240-483` @ 916b5ccc1b2) with
//! `packages/shared/src/cloneUrl.ts:1-75` (protocol rewrite) and the SSH rejection patterns of
//! `apps/server/src/vcs/gitFailureClassification.ts:11-15`.
//!
//! Clone only: the folder is never registered as a project (PRD part5/projects.md section 3,
//! part5/mcp.md: registration is a separate `project.create`), and a failed clone never deletes the
//! destination (v1 keeps `discardClone` as a separate, explicit operation). Looking a repository up by
//! provider and name needs the forge module (P3-G); until then such a request is refused with that
//! reason.

use std::path::PathBuf;
use std::time::Duration;

use goat2_contracts::ProjectCloneFailureReason;

/// v1 CLONE_ENV (SourceControlRepositoryService.ts:82-88) + `worktree/git.rs` NON_INTERACTIVE_ENV:
/// piped progress at once, no credential/askpass prompt that would hang without a terminal,
/// English messages.
const CLONE_ENV: [(&str, &str); 7] = [
    ("GCM_INTERACTIVE", "never"),
    ("GIT_ASKPASS", ""),
    ("GIT_PROGRESS_DELAY", "0"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("LANGUAGE", "C"),
    ("SSH_ASKPASS", ""),
    ("SSH_ASKPASS_REQUIRE", "never"),
];
/// Inherited Git repository selectors that would redirect `git clone` away from the pinned
/// destination folder (matching `worktree/git.rs` and `projects/named.rs`).
const REPOSITORY_SELECTORS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_QUARANTINE_PATH",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];
/// Default stderr-silence stall timeout for `git clone`. Active clones that emit progress reset
/// this deadline; wedged/silent clones abort cleanly and release the `CLAIMED` permit.
pub const DEFAULT_CLONE_STALL_TIMEOUT: Duration = Duration::from_secs(180);
/// Non-progress stderr lines kept for the failure text (v1 :373-376).
const STDERR_TAIL: usize = 4;

fn should_scrub_clone_env_key(key: &std::ffi::OsStr) -> bool {
    let text = key.to_string_lossy();
    CLONE_ENV
        .iter()
        .any(|(name, _)| text.eq_ignore_ascii_case(name))
        || REPOSITORY_SELECTORS
            .iter()
            .any(|name| text.eq_ignore_ascii_case(name))
        || goat2_engine_api::process::is_host_runtime_env_key(&text)
        || text
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("GOAT2_"))
        || text.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE")
}

fn build_clone_env(
    inherited: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    let mut env: Vec<(std::ffi::OsString, std::ffi::OsString)> = inherited
        .into_iter()
        .filter(|(key, _)| !should_scrub_clone_env_key(key))
        .collect();
    for (name, value) in CLONE_ENV {
        env.push((
            std::ffi::OsString::from(name),
            std::ffi::OsString::from(value),
        ));
    }
    env
}

/// Whether a failed clone may have left anything behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneEffect {
    /// Refused before anything was written: no folder made, no git started.
    None,
    /// Failed after the parent folder was made or git started: a partial clone may be on disk.
    Unknown,
}

/// v1 SourceControlRepositoryError for `cloneRepository`: `detail` is shown to the person.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub struct CloneError {
    pub detail: String,
    pub reason: ProjectCloneFailureReason,
    /// Set when git refused over SSH (authentication or host key), so an HTTPS retry may help.
    pub ssh_rejection: bool,
    pub effect: CloneEffect,
    /// Structured redacted notice when cleanup could not remove a partial clone staging directory.
    pub leftover_notice: Option<String>,
}

#[cfg(test)]
pub use super::clone_policy::validate_ws_clone_destination_with_policy;
pub use super::clone_policy::{
    CASE_INSENSITIVE_PATHS, path_components_equal, validate_clone_path_with_policy_struct,
};
pub use super::clone_policy::{
    ClonePathPolicy, canonicalize_with_nonexistent_tail, check_hard_denylist,
    default_clone_allowed_roots, validate_ws_clone_destination,
    validate_ws_clone_destination_with_policy_struct,
};

impl CloneError {
    /// A refusal before any effect.
    pub fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            reason: ProjectCloneFailureReason::CloneFailed,
            ssh_rejection: false,
            effect: CloneEffect::None,
            leftover_notice: None,
        }
    }

    /// A failure after the first effect.
    pub fn unknown(detail: impl Into<String>) -> Self {
        Self {
            effect: CloneEffect::Unknown,
            ..Self::new(detail)
        }
    }

    pub fn with_reason(mut self, reason: ProjectCloneFailureReason) -> Self {
        self.reason = reason;
        self
    }

    pub fn with_effect(mut self, effect: CloneEffect) -> Self {
        self.effect = effect;
        self
    }

    pub fn with_leftover_notice(mut self, notice: impl Into<String>) -> Self {
        self.leftover_notice = Some(notice.into());
        self
    }
}

/// How long a clone may run; `timeout: None` = no total deadline (v1's MCP handler passes
/// `timeoutMs: null`, apps/server/src/mcp/toolkits/project/handlers.ts:237), while `stall_timeout`
/// defaults to [`DEFAULT_CLONE_STALL_TIMEOUT`] so wedged clones abort cleanly and release the
/// `CLAIMED` destination permit.
#[derive(Clone)]
pub struct CloneOptions {
    pub timeout: Option<Duration>,
    /// Maximum silence without stderr bytes before aborting a stalled clone.
    pub stall_timeout: Option<Duration>,
    /// The git program; `None` = `git` on PATH (tests use a stub).
    pub git: Option<PathBuf>,
    pub on_progress: Option<std::sync::Arc<dyn Fn(GitCloneProgressLine) + Send + Sync>>,
    /// Test-only readiness gate so fake-child stall tests wait for child startup before arming
    /// a short deadline.
    #[cfg(test)]
    pub(crate) stall_arm: Option<tokio::sync::watch::Receiver<bool>>,
}

impl Default for CloneOptions {
    fn default() -> Self {
        Self {
            timeout: None,
            stall_timeout: Some(DEFAULT_CLONE_STALL_TIMEOUT),
            git: None,
            on_progress: None,
            #[cfg(test)]
            stall_arm: None,
        }
    }
}

impl std::fmt::Debug for CloneOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloneOptions")
            .field("timeout", &self.timeout)
            .field("stall_timeout", &self.stall_timeout)
            .field("git", &self.git)
            .field("on_progress", &self.on_progress.is_some())
            .finish()
    }
}

mod destination;
mod execute;
mod process;
mod progress;
mod remote_url;
mod spawn;

pub use destination::{Claim, ClonePermit, FolderId, check_destination};
pub use execute::{
    StagedCloneResult, admit_clone_with_policy, execute_admitted_clone,
    execute_admitted_clone_staged, execute_admitted_clone_with_cancel,
    execute_ws_clone_with_cleanup,
};
#[cfg(test)]
pub(super) use execute::{admit_clone, clone_repository};
pub use progress::{
    GitCloneProgressLine, classify_git_clone_failure, is_git_filter_progress_line,
    parse_git_clone_progress_line,
};
pub use remote_url::{
    CloneProtocol, NormalizedWsCloneUrl, clone_url_for_protocol, clone_url_protocol,
    redact_remote_url, redact_url_credentials, validate_and_normalize_ws_clone_url,
};
pub use spawn::PinnedFolder;

#[cfg(test)]
mod env_and_stall_tests;
#[cfg(test)]
mod redaction_tests;
#[cfg(all(test, unix))]
mod spawn_tests;
