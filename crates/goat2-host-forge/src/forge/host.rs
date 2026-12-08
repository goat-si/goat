//! Host-level forge coordinator: wires `ForgeService`, `HelperBackend`, `CredentialStore`,
//! thread-to-PR links, per-repo Git action serialization, and PR surface polling leases.
//!
//! Behaviour references (GOAT v1 @ 916b5ccc1b2):
//! - `apps/server/src/pullRequest/PullRequestService.ts:159-173` (cache & poll cadence: detail
//!   60s, merged 10m, checks 15s; zero requests when no PR surface is open)
//! - `apps/server/src/git/linkCreatedPullRequest.ts` & `refreshPushedPullRequests.ts` (link
//!   created PR to thread, invalidate & refresh linked PR immediately after push)
//! - `apps/server/src/git/GitManager.ts:2213-2347,2955-3150` (stacked commit/push/create-PR).

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use goat2_contracts::{
    ForgeProviderStatus, GitActionResult, GitCheckoutBranchResult, GitCreateBranchResult,
    GitDeleteBranchResult, GitInitResult, GitPullResult, GitPushStepStatus, GitStatusResult,
    PullRequestDetail, PullRequestState, PullRequestSummary, ThreadId, ThreadPullRequestStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{broadcast, watch};

use super::azure_credentials::{AzureCredentialConfig, AzureCredentialProblem, AzureCredentials};
use super::cli_credentials::{CliCredentialConfig, CliCredentialProblem, CliCredentials};
use super::credentials::{CredentialSource, CredentialStore};
use super::git_actions::isolated_fetch::{UpstreamFetchCoordinator, UpstreamRefreshOutcome};
use super::git_actions::text_generation::GitTextGenerator;
use super::git_actions::{
    CheckoutBranchInput, CreateBranchInput, CreatePrInput, DeleteBranchInput, ForgePrDriver,
    GitActionError, GitStatusOptions, GitTextOptions, PublishRepositoryLookup, StackedActionInput,
    checkout_branch, create_branch, delete_branch, ensure_repo_root, init_repository,
    read_git_status, resolve_common_dir, run_stacked_action_with_text_options,
};
use super::gitea_credentials::{GiteaCredentialConfig, GiteaCredentials};
use super::github_app::{GithubAppCredentials, GithubAppOptions};
use super::helper::{GitLabCliCredentialSource, HelperBackend, HelperConfig};
use super::vcs_broadcaster::{
    VcsBranchSubscription, VcsStatusBroadcaster, VcsStatusSubscription, VcsWatcherEventCounts,
};
use super::{
    ExecutionContext, ForgeError, ForgeOperation, ForgeRead, ForgeService, PullRequestListRef,
    PullRequestRef, SurfaceId,
};
use crate::secrets::ReferenceReader;
use crate::worktree::git::{Git, GitFailureReason, GroupGuard};

#[path = "gitea.rs"]
mod gitea;
#[path = "issue_validation.rs"]
mod issue_validation;
#[path = "pr_checkout.rs"]
mod pr_checkout;
#[path = "pr_reads.rs"]
mod pr_reads;
#[path = "pr_search.rs"]
mod pr_search;
pub use pr_search::PullRequestSearchInput;
#[path = "linked_refresh.rs"]
mod linked_refresh;
#[path = "pr_writes.rs"]
mod pr_writes;
pub use linked_refresh::{ForgeQuotaEntry, LinkedRefresh};
#[path = "publish_fence.rs"]
mod publish_fence;

/// Default polling intervals for open `subscribe_pull_request` surfaces (v1
/// `PullRequestService.ts:159-173`).
pub const DEFAULT_OPEN_POLL: Duration = Duration::from_secs(60);
pub const DEFAULT_CHECKS_PENDING_POLL: Duration = Duration::from_secs(15);
pub const DEFAULT_MERGED_POLL: Duration = Duration::from_secs(10 * 60);

const GH_CLI_TIMEOUT: Duration = Duration::from_secs(30);
const GH_OUTPUT_CAP: usize = 1024 * 1024;
const GH_DISCOVER_OPEN_PRS_LIMIT: &str = "20";
const INVALIDATE_CHANNEL_CAP: usize = 64;
const THREAD_PRS_FILE: &str = "thread-prs.json";
const LOCAL_EXECUTION_CONTEXT: &str = "local";

#[derive(Debug, thiserror::Error)]
pub enum PullRequestListError {
    #[error(transparent)]
    Forge(#[from] ForgeError),
    #[error("{0}")]
    ChosenAccount(String),
}

pub struct PullRequestListInput {
    pub cwd: PathBuf,
    pub host: Option<String>,
    pub repository: Option<String>,
    pub query: Option<String>,
    pub author: Option<String>,
    pub draft: Option<bool>,
    pub review: Option<String>,
    pub checks: Option<String>,
    pub labels: Option<Vec<String>>,
    pub state: goat2_contracts::PullRequestListState,
    pub involvement: goat2_contracts::PullRequestInvolvement,
    pub limit: u8,
    pub cursor: Option<goat2_contracts::PullRequestListCursor>,
}

pub struct PublishRepositoryInput {
    pub cwd: PathBuf,
    pub provider: String,
    pub repository: String,
    pub expected_account: String,
    pub visibility: goat2_contracts::PublishVisibility,
    pub remote_name: String,
    pub protocol: goat2_contracts::PublishProtocol,
}

struct GhProcessOutput {
    success: bool,
    exit_code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

/// Parse only a complete, included HTTP response; never infer status from free-form stderr.
fn parse_github_included_response(raw: &[u8]) -> Result<(u16, Value), GitActionError> {
    let text = std::str::from_utf8(raw).map_err(|_| {
        GitActionError::ForgeFailed("Repository state could not be verified.".into())
    })?;
    let (headers, body) = text
        .split_once("\r\n\r\n")
        .or_else(|| text.split_once("\n\n"))
        .or_else(|| text.split_once("\n\r\n"))
        .ok_or_else(|| {
            GitActionError::ForgeFailed("Repository state could not be verified.".into())
        })?;
    let mut status = headers
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace();
    let version = status.next().unwrap_or_default();
    let code_text = status.next().unwrap_or_default();
    let code = if code_text.len() == 3 {
        code_text.parse::<u16>().ok()
    } else {
        None
    };
    let reason = status.collect::<Vec<_>>().join(" ");
    let mut json_content = false;
    let mut content_types = 0;
    for line in headers.lines().skip(1) {
        let (key, value) = line.split_once(':').ok_or_else(|| {
            GitActionError::ForgeFailed("Repository state could not be verified.".into())
        })?;
        if key.eq_ignore_ascii_case("content-type") {
            content_types += 1;
            let media = value
                .trim()
                .split(';')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            json_content = media == "application/json"
                || (media.starts_with("application/") && media.ends_with("+json"));
        }
    }
    if !matches!(version, "HTTP/1.1" | "HTTP/2.0" | "HTTP/3.0")
        || !json_content
        || content_types != 1
    {
        return Err(GitActionError::ForgeFailed(
            "Repository state could not be verified.".into(),
        ));
    }
    let code = code.ok_or_else(|| {
        GitActionError::ForgeFailed("Repository state could not be verified.".into())
    })?;
    if (code == 404 && reason != "Not Found") || (code == 200 && reason != "OK") {
        return Err(GitActionError::ForgeFailed(
            "Repository state could not be verified.".into(),
        ));
    }
    let value: Value = serde_json::from_str(body).map_err(|_| {
        GitActionError::ForgeFailed("Repository state could not be verified.".into())
    })?;
    if !value.is_object() {
        return Err(GitActionError::ForgeFailed(
            "Repository state could not be verified.".into(),
        ));
    }
    Ok((code, value))
}

fn parse_github_lookup_response(
    output: GhProcessOutput,
) -> Result<PublishRepositoryLookup, GitActionError> {
    let (status, value) = parse_github_included_response(&output.stdout)?;
    let status_field_valid = value
        .get("status")
        .is_none_or(|field| field == "404" || field.as_u64() == Some(404));
    let errors_absent = value.get("errors").is_none_or(Value::is_null);
    if status == 404
        && output.exit_code == Some(1)
        && value.get("message").and_then(Value::as_str) == Some("Not Found")
        && status_field_valid
        && errors_absent
    {
        let stderr = std::str::from_utf8(&output.stderr).map_err(|_| {
            GitActionError::ForgeFailed("Repository state could not be verified.".into())
        })?;
        if stderr.trim() == "gh: Not Found (HTTP 404)" {
            return Ok(PublishRepositoryLookup::ConfirmedAbsent);
        }
    }
    if status != 200 || !output.success {
        return Err(GitActionError::ForgeFailed(
            "Repository state could not be verified.".into(),
        ));
    }
    if value
        .get("full_name")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err(GitActionError::ForgeFailed(
            "Repository state could not be verified.".into(),
        ));
    }
    Ok(PublishRepositoryLookup::Existing {
        full_name: value
            .get("full_name")
            .and_then(Value::as_str)
            .map(str::to_owned),
        owner: value
            .get("owner")
            .and_then(Value::as_str)
            .map(str::to_owned),
        visibility: value
            .get("visibility")
            .and_then(Value::as_str)
            .map(str::to_owned),
        archived: value.get("archived").and_then(Value::as_bool),
    })
}

fn safe_github_identity(value: Option<String>, allow_slash: bool) -> String {
    let value = value
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 256
                && v.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || b"-_.".contains(&b) || (allow_slash && b == b'/')
                })
        })
        .unwrap_or_else(|| "unknown".into());
    crate::worktree::redact::redact_log_text(&value)
}

fn existing_publish_error(
    repository: &str,
    full_name: Option<String>,
    owner: Option<String>,
    visibility: Option<String>,
    archived: Option<bool>,
) -> ForgeHostError {
    let full_name = safe_github_identity(full_name, true);
    let owner = safe_github_identity(owner, false);
    let visibility = match visibility.as_deref() {
        Some("public") => "public",
        Some("private") => "private",
        Some("internal") => "internal",
        _ => "unknown",
    };
    let archived = match archived {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    };
    ForgeHostError::Precondition(format!(
        "Repository https://github.com/{repository} already exists (reported name: {full_name}, owner: {owner}, visibility: {visibility}, archived: {archived}). GOAT will not attach or push to it. Delete or rename it on GitHub before publishing again."
    ))
}

// Adapted from v1 packages/shared/src/git.ts:157-198 @ 916b5ccc1b2.
fn parse_origin(remote: &str) -> Option<(String, String)> {
    let remote = remote.trim();
    if let Some(server) = azure_server_origin(remote) {
        return Some(server);
    }
    let (host, path) = if remote.contains("://") {
        let url = url::Url::parse(remote).ok()?;
        if !matches!(url.scheme(), "https" | "http" | "ssh" | "git") {
            return None;
        }
        let name = url.host_str()?;
        // A web remote's explicit port is part of the forge host (GitHub Enterprise on :8443); an SSH
        // remote's port is only the SSH port (ssh://git@gitlab.example.com:2222/...), so it is dropped.
        let authority = match url.port() {
            Some(port) if matches!(url.scheme(), "https" | "http") => format!("{name}:{port}"),
            _ => name.to_owned(),
        };
        (
            authority.to_ascii_lowercase(),
            url.path().trim_matches('/').to_owned(),
        )
    } else {
        let (authority, path) = remote.split_once(':')?;
        let host = authority.rsplit('@').next()?.to_ascii_lowercase();
        if host.is_empty() || host.contains(['/', '\\', ' ']) {
            return None;
        }
        (host, path.trim_matches('/').to_owned())
    };
    let lower_path = path.to_ascii_lowercase();
    if let Some(azure) = azure_origin(&host, &lower_path) {
        return Some(azure);
    }
    let repository = lower_path
        .strip_suffix(".git")
        .unwrap_or(&lower_path)
        .to_owned();
    if repository.split('/').count() != 2
        || repository
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    Some((host, repository))
}
/// Azure DevOps Services hosts (the cloud service under both of its names).
fn is_azure_devops_host(host: &str) -> bool {
    host == "dev.azure.com" || host.ends_with(".visualstudio.com")
}

/// Azure DevOps remotes keep v1's repository key: the web path up to and including _git/<name>,
/// lowercase, a trailing .git kept (v1 source-control-azure-devops shared/definition.ts:35-60,
/// docs/design/forge-azure-devops.md section 1). SSH spellings map to the web host.
fn azure_origin(host: &str, path: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = path.split('/').collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return None;
    }
    match (host, parts.as_slice()) {
        ("ssh.dev.azure.com", ["v3", org, project, repo]) => Some((
            "dev.azure.com".to_owned(),
            format!("{org}/{project}/_git/{repo}"),
        )),
        ("vs-ssh.visualstudio.com", ["v3", org, project, repo])
            if org.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
        {
            Some((
                format!("{org}.visualstudio.com"),
                format!("{project}/_git/{repo}"),
            ))
        }
        _ if is_azure_devops_host(host) && parts.len() >= 2 && parts[parts.len() - 2] == "_git" => {
            Some((host.to_owned(), path.to_owned()))
        }
        _ => None,
    }
}

/// Azure DevOps Server runs on any host; its HTTP(S) remotes are known by the _git route
/// (v1 definition.ts:12, Orca repository-ref.ts parseGitHttpPath). The key keeps the port, since
/// servers on different ports are different servers (v1 parseChangeRequestUrl).
fn azure_server_origin(remote: &str) -> Option<(String, String)> {
    let url = url::Url::parse(remote).ok()?;
    // HTTPS only: a stored credential is looked up under https://<host> (code review R2 P2).
    if url.scheme() != "https" || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let name = url.host_str()?.to_ascii_lowercase();
    if is_azure_devops_host(&name) {
        return None;
    }
    let path = url.path().trim_matches('/').to_ascii_lowercase();
    let parts: Vec<&str> = path.split('/').collect();
    // <collection path...>/<project>/_git/<repo>: at least a collection and a project before _git.
    if parts.len() < 4
        || parts.len() > 6
        || parts[parts.len() - 2] != "_git"
        || parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return None;
    }
    let host = match url.port() {
        Some(port) => format!("{name}:{port}"),
        None => name,
    };
    Some((host, path))
}

/// Maximum number of linked pull request detail fetches executed concurrently.
pub const THREAD_PR_FETCH_CONCURRENCY: usize = 4;
/// Default TTL for per-(repo, branch) open-PR discovery cache entries
/// (v1 `PR_LOOKUP_CACHE_TTL`, `apps/server/src/git/gitManagerLimits.ts:6`).
pub const DISCOVERY_CACHE_TTL: Duration = Duration::from_secs(60);
/// Upper bound on cached `(canonical_cwd, branch)` discovery entries.
const DISCOVERY_CACHE_CAPACITY: usize = 256;

#[derive(Debug, Clone)]
struct DiscoveryCacheEntry {
    prs: Vec<PullRequestSummary>,
    fetched_at: Instant,
}

type DiscoveryOutcome = Result<Vec<PullRequestSummary>, GitActionError>;

struct InflightDiscovery {
    id: u64,
    rx: watch::Receiver<Option<DiscoveryOutcome>>,
}

#[derive(Default)]
struct DiscoveryCacheState {
    entries: HashMap<(PathBuf, String), DiscoveryCacheEntry>,
    inflight: HashMap<(PathBuf, String), InflightDiscovery>,
    epochs: HashMap<PathBuf, u64>,
    next_inflight_id: u64,
}

struct InflightDiscoveryGuard {
    state: Arc<Mutex<DiscoveryCacheState>>,
    key: (PathBuf, String),
    id: u64,
    armed: bool,
}

impl InflightDiscoveryGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for InflightDiscoveryGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut cache = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if cache
            .inflight
            .get(&self.key)
            .is_some_and(|e| e.id == self.id)
        {
            cache.inflight.remove(&self.key);
        }
    }
}

/// Explicit allowlist of non-secret environment variables forwarded to the `gh` CLI fallback.
/// Never forwards `GOAT2_HOST_TOKEN`, `GOAT2_*`, `OPENAI_*`, `ANTHROPIC_*`, `GH_TOKEN`, or
/// other ambient secrets.
pub(super) const GH_ENV_ALLOWLIST: [&str; 25] = [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "GH_CONFIG_DIR",
    "GH_HOST",
    // Windows (forge::child_env): without SystemRoot gh (Go) cannot load Winsock or the crypto DLLs, and it keeps
    // its config under %AppData% and its token in the credential manager.
    "SystemRoot",
    "windir",
    "SystemDrive",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "HOMEDRIVE",
    "HOMEPATH",
    "PATHEXT",
    "TEMP",
    "TMP",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForgePollCadence {
    pub open_interval: Duration,
    pub checks_pending_interval: Duration,
    pub merged_interval: Duration,
}

impl Default for ForgePollCadence {
    fn default() -> Self {
        Self {
            open_interval: DEFAULT_OPEN_POLL,
            checks_pending_interval: DEFAULT_CHECKS_PENDING_POLL,
            merged_interval: DEFAULT_MERGED_POLL,
        }
    }
}

/// Optional host configuration for [`ForgeHost`]. Tests inject fake or scoped backends/drivers
/// and fast polling cadences without spawning Node or touching the network.
#[derive(Clone, Default)]
pub struct ForgeHostConfig {
    pub service: Option<ForgeService>,
    pub helper: Option<Arc<HelperBackend>>,
    pub pr_driver: Option<Arc<dyn ForgePrDriver>>,
    pub credential_source: Option<Arc<dyn CredentialSource>>,
    pub text_generator: Option<Arc<dyn GitTextGenerator>>,
    pub poll: ForgePollCadence,
    pub git: Git,
    /// The user's GitHub CLI / GH_TOKEN login, used when the store has no credential for a host.
    /// Production (`ForgeHost::open` without a config) always reads it; test configs opt in here.
    pub cli_credentials: Option<CliCredentialConfig>,
    /// The user's Azure CLI / AZURE_DEVOPS_EXT_PAT login for Azure DevOps Services hosts, same rule.
    pub azure_credentials: Option<AzureCredentialConfig>,
    /// The user's tea / Gitea environment login for hosts it names (gitea_credentials.rs). Production
    /// builds it on the forge helper; test configs inject one here.
    pub gitea_credentials: Option<Arc<GiteaCredentials>>,
    /// GitHub App device sign-in (forge/github_app.rs). Production reads github-app.json and the
    /// build-time client ID; test configs opt in here with a loopback fake GitHub.
    pub github_app: Option<GithubAppOptions>,
}

impl std::fmt::Debug for ForgeHostConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgeHostConfig")
            .field("service", &self.service.is_some())
            .field("helper", &self.helper.is_some())
            .field("pr_driver", &self.pr_driver.is_some())
            .field("credential_source", &self.credential_source.is_some())
            .field("text_generator", &self.text_generator.is_some())
            .field("poll", &self.poll)
            .field("cli_credentials", &self.cli_credentials.is_some())
            .field("azure_credentials", &self.azure_credentials.is_some())
            .field("gitea_credentials", &self.gitea_credentials.is_some())
            .field("github_app", &self.github_app.is_some())
            .finish()
    }
}

/// Options for [`ForgeHost::git_status_with_options`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GitStatusReadOptions {
    pub include_pr: bool,
    pub include_branch_changes: bool,
    pub refresh_upstream: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ForgeHostError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    Precondition(String),
    #[error("{0}")]
    RetryablePrecondition(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    NotAllowed(String),
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Disabled(String),
    #[error("{0}")]
    Busy(String),
    #[error("forge rate limit reached")]
    RateLimited { retry_at: Option<u64> },
    #[error("{0}")]
    Timeout(String),
    #[error("{0}")]
    Failed(String),
    #[error("rerun batch outcome is unknown")]
    PartialRerunUnknown { accepted_runs: u8 },
    #[error("{message}")]
    Partial {
        message: String,
        recovery: Vec<String>,
    },
}

/// Structured error returned by [`ForgeHost::git_run_action`] carrying whether any repository
/// mutation occurred (`mutated == false` -> passing pre-mutation refusal) and any completed
/// steps (`details` on partial failure).
#[derive(Debug, Clone)]
pub struct GitRunActionError {
    pub error: ForgeHostError,
    pub mutated: bool,
    pub completed: Option<Value>,
}

impl From<GitActionError> for ForgeHostError {
    fn from(value: GitActionError) -> Self {
        match value {
            GitActionError::InvalidRequest(msg) => Self::InvalidRequest(msg),
            GitActionError::Precondition(msg) => Self::Precondition(msg),
            GitActionError::NotFound(msg) => Self::NotFound(msg),
            GitActionError::Unavailable(msg) => Self::Unavailable(msg),
            GitActionError::GitFailed(msg) | GitActionError::ForgeFailed(msg) => Self::Failed(msg),
        }
    }
}

/// Why no credential source could be resolved: a host-side error, or the CLI login's own reason
/// (kept typed so the PR list can map it to a precise forge error).
enum SourceFailure {
    Host(ForgeHostError),
    Cli(CliCredentialProblem),
    Azure(AzureCredentialProblem),
}

impl From<ForgeHostError> for SourceFailure {
    fn from(value: ForgeHostError) -> Self {
        Self::Host(value)
    }
}

impl From<ForgeError> for ForgeHostError {
    fn from(value: ForgeError) -> Self {
        match value {
            ForgeError::NotFound => Self::NotFound(value.to_string()),
            ForgeError::Unavailable => Self::Unavailable(value.to_string()),
            ForgeError::CheckoutUnsupported => Self::Unavailable(value.to_string()),
            ForgeError::Unauthenticated | ForgeError::Forbidden => {
                Self::Unavailable(value.to_string())
            }
            ForgeError::BadRequest => Self::InvalidRequest(value.to_string()),
            ForgeError::WritePrecondition => Self::Precondition(value.to_string()),
            ForgeError::NoRepository => Self::Unavailable(value.to_string()),
            ForgeError::Busy => Self::Busy(value.to_string()),
            ForgeError::RateLimited { retry_at } => Self::RateLimited { retry_at },
            ForgeError::Timeout => Self::Timeout(value.to_string()),
            ForgeError::PayloadTooLarge => Self::InvalidRequest(value.to_string()),
            ForgeError::PartialRerunUnknown { .. } => Self::Failed(value.to_string()),
            ForgeError::SurfaceClosed
            | ForgeError::Invalidated
            | ForgeError::Cancelled
            | ForgeError::OriginViewerUnavailable
            | ForgeError::Transport
            | ForgeError::BackendFailed => Self::Failed(value.to_string()),
        }
    }
}

/// Non-secret persisted link (or unlink tombstone) between a thread and its pull request
/// (v1 `ThreadPullRequestLink` / `stack-dismissed`, `packages/shared/src/threadPullRequests.ts:3-8`
/// @ 064e2b2814d).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedPullRequest {
    pub cwd: PathBuf,
    pub summary: PullRequestSummary,
    /// RFC 3339 timestamp when this link was attached (v1 `ThreadSettlementService.ts:111-118`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_at: Option<String>,
    /// Unlink tombstone: persisted so discovery skips this PR until explicitly re-linked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dismissed: bool,
}

fn pr_identity_key(
    host: &str,
    repository: &str,
    number: NonZeroU32,
) -> (String, String, NonZeroU32) {
    (
        host.to_ascii_lowercase(),
        repository.to_ascii_lowercase(),
        number,
    )
}

/// GOAT 1 `ThreadPullRequestService.ts:56-67` (@ 064e2b2814d): skip already-merged/closed PRs
/// whose state-specific terminal timestamp (`mergedAt` / `closedAt`, never `updatedAt`) predates
/// the thread's creation (reused branch names).
pub fn is_historical_pr_for_thread(
    thread_created_at: Option<&str>,
    pr: &PullRequestSummary,
) -> bool {
    let terminal_raw = match &pr.state {
        PullRequestState::Merged => pr.merged_at.as_deref(),
        PullRequestState::Closed => pr.closed_at.as_deref(),
        PullRequestState::Open | PullRequestState::Unknown(_) => None,
    };
    let Some(terminal_raw) = terminal_raw else {
        return false;
    };
    let Some(created_raw) = thread_created_at else {
        return false;
    };
    let Ok(created_at) = chrono::DateTime::parse_from_rfc3339(created_raw) else {
        return false;
    };
    let Ok(terminal_at) = chrono::DateTime::parse_from_rfc3339(terminal_raw) else {
        return false;
    };
    terminal_at < created_at
}

fn primary_linked_pr(entries: &[LinkedPullRequest]) -> Option<&LinkedPullRequest> {
    entries
        .iter()
        .rev()
        .find(|link| !link.dismissed && link.summary.state == PullRequestState::Open)
        .or_else(|| entries.iter().rev().find(|link| !link.dismissed))
}

impl LinkedPullRequest {
    pub fn identity_key(&self) -> (String, String, NonZeroU32) {
        pr_identity_key(
            &self.summary.host,
            &self.summary.repository,
            self.summary.number,
        )
    }

    pub fn pr_ref(&self) -> PullRequestRef {
        PullRequestRef {
            cwd: self.cwd.clone(),
            host: self.summary.host.clone(),
            repository: self.summary.repository.clone(),
            number: self.summary.number,
        }
    }
}

/// RAII visibility lease held by an open `subscribe_pull_request` subscription.
/// Dropping the lease closes the underlying `ForgeService` surface immediately.
pub struct PrSurfaceLease {
    service: Option<ForgeService>,
    surface_id: Option<SurfaceId>,
    active_surfaces: Arc<AtomicUsize>,
    request: PullRequestRef,
}

impl PrSurfaceLease {
    pub fn request(&self) -> &PullRequestRef {
        &self.request
    }

    pub async fn read_detail(&self) -> Result<PullRequestDetail, ForgeHostError> {
        let Some(service) = &self.service else {
            return Err(ForgeHostError::Disabled(
                "forge service is not configured on this host".to_owned(),
            ));
        };
        let Some(id) = self.surface_id else {
            return Err(ForgeHostError::Unavailable(
                "forge surface is not open".to_owned(),
            ));
        };
        match service.read_contract_detail(id).await {
            Ok(detail) => Ok(detail),
            Err(ForgeError::Unavailable) if !service.is_scoped() => {
                // Compatibility fallback for fake test backends that implement summary-only reads.
                let summary = service.read(id).await?;
                Ok(PullRequestDetail {
                    merge_queue: None,
                    required_contexts: None,
                    required_policy: None,
                    merge_queue_removal: None,
                    closing_issues: None,
                    maintainer_can_modify: None,
                    can_edit_maintainer_edits: None,
                    summary,
                    body: None,
                    head_sha: None,
                    reviewers: None,
                    assignees: None,
                    milestone: None,
                    checks: None,
                    merge_state_status: None,
                    behind_by: None,
                    merge_capabilities: None,
                })
            }
            Err(err) => Err(err.into()),
        }
    }
}

impl Drop for PrSurfaceLease {
    fn drop(&mut self) {
        if let (Some(service), Some(id)) = (&self.service, self.surface_id.take()) {
            service.close_surface(id);
        }
        self.active_surfaces.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Host-wide forge coordinator owned by `core::Inner`.
pub struct ForgeHost {
    data_dir: PathBuf,
    service: Option<ForgeService>,
    helper: Option<Arc<HelperBackend>>,
    credentials: Option<Arc<CredentialStore>>,
    credential_source: Option<Arc<dyn CredentialSource>>,
    cli_credentials: Option<Arc<CliCredentials>>,
    azure_credentials: Option<Arc<AzureCredentials>>,
    gitea_credentials: Option<Arc<GiteaCredentials>>,
    github_app: Option<GithubAppCredentials>,
    secret_reader: Option<Arc<dyn ReferenceReader>>,
    pr_driver: Arc<dyn ForgePrDriver>,
    has_explicit_pr_driver: bool,
    text_generator: Option<Arc<dyn GitTextGenerator>>,
    git: Git,
    poll: ForgePollCadence,
    repo_locks: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
    upstream_fetcher: Arc<UpstreamFetchCoordinator>,
    automatic_git_fetch_interval_tx: watch::Sender<u32>,
    vcs_broadcaster: Arc<VcsStatusBroadcaster>,
    thread_prs: Mutex<HashMap<ThreadId, Vec<LinkedPullRequest>>>,
    thread_prs_save_lock: Mutex<()>,
    discovery_cache: Arc<Mutex<DiscoveryCacheState>>,
    pr_invalidated: broadcast::Sender<PullRequestRef>,
    pr_refresh_tx: watch::Sender<u64>,
    active_surfaces: Arc<AtomicUsize>,
    /// Linked pull requests' fingerprints as of their last summary read (linked_refresh.rs).
    linked_seen: Mutex<linked_refresh::LinkedSeen>,
}

/// Whether `cwd` names a folder on this host: an absolute path in this OS's own form that is an
/// existing directory here. A thread started on another machine can carry a folder that is none
/// of that: empty, relative, another OS's form (a drive path read on Unix, a rooted Unix path read
/// on Windows), or an absolute path of this OS that only exists over there. The disk check is
/// bounded ([goat2_engine_api::fs_gate]); a folder that does not answer is not used.
pub async fn is_local_folder(cwd: &Path) -> bool {
    if !cwd.is_absolute() {
        return false;
    }
    let folder = cwd.to_path_buf();
    goat2_engine_api::fs_gate::probe(cwd, move || folder.is_dir())
        .await
        .unwrap_or(false)
}

impl ForgeHost {
    /// Open the host forge coordinator. Performs zero network I/O and spawns no helper process.
    ///
    /// When `config` is `None` (production default), falls back to the `GOAT2_FORGE_HELPER_*`
    /// environment variables if set. When `config` is `Some(cfg)`, respects `cfg.service` and
    /// `cfg.helper` explicitly without consulting ambient `GOAT2_FORGE_HELPER_*` env vars so
    /// isolated test hosts never inherit a running GOAT 2 app's bundled forge helper.
    pub fn open(
        data_dir: PathBuf,
        config: Option<ForgeHostConfig>,
        secret_reader: Option<Arc<dyn ReferenceReader>>,
    ) -> Arc<Self> {
        Self::open_with_text_generator(data_dir, config, secret_reader, None)
    }

    /// Configure host text generation without changing the default helper discovery behavior.
    pub fn open_with_text_generator(
        data_dir: PathBuf,
        config: Option<ForgeHostConfig>,
        secret_reader: Option<Arc<dyn ReferenceReader>>,
        text_generator: Option<Arc<dyn GitTextGenerator>>,
    ) -> Arc<Self> {
        let allow_env_helper = config.is_none();
        let cfg = config.unwrap_or_default();
        let credentials = CredentialStore::open(data_dir.join("forge-credentials")).ok();
        let cli_credentials = if allow_env_helper {
            Some(CliCredentialConfig::default())
        } else {
            cfg.cli_credentials.clone()
        }
        .map(CliCredentials::new);
        let github_app = if allow_env_helper {
            Some(GithubAppOptions::default())
        } else {
            cfg.github_app.clone()
        }
        .zip(credentials.clone())
        .map(|(options, store)| GithubAppCredentials::new(data_dir.clone(), store, options));
        let azure_credentials = if allow_env_helper {
            Some(AzureCredentialConfig::default())
        } else {
            cfg.azure_credentials.clone()
        }
        .map(AzureCredentials::new);
        let (service, helper) = match (cfg.service, cfg.helper) {
            (Some(svc), helper) => (Some(svc), helper),
            (None, Some(helper)) => (
                Some(ForgeService::with_credentials(helper.clone())),
                Some(helper),
            ),
            (None, None) if allow_env_helper => match default_helper_config()
                .map(|cfg| helper_config_with_credential_context(cfg, &data_dir))
            {
                Some(helper_cfg) => {
                    let helper = Arc::new(HelperBackend::new(helper_cfg));
                    let service = ForgeService::with_credentials(helper.clone());
                    (Some(service), Some(helper))
                }
                None => (None, None),
            },
            (None, None) => (None, None),
        };
        let has_explicit_pr_driver = cfg.pr_driver.is_some();
        // The tea / Gitea environment login verifies its account through the helper, so it exists
        // only beside one (production) or when a test injects it.
        let gitea_credentials = cfg.gitea_credentials.clone().or_else(|| {
            allow_env_helper
                .then_some(helper.as_ref())
                .flatten()
                .map(|helper| {
                    GiteaCredentials::new(GiteaCredentialConfig::default(), helper.clone())
                })
        });
        let pr_driver = cfg.pr_driver.unwrap_or_else(|| {
            Arc::new(GhCliPrDriver {
                program: PathBuf::from("gh"),
                credentials: cli_credentials.clone(),
            })
        });
        let thread_prs = load_thread_prs(&data_dir);
        let (pr_invalidated, _) = broadcast::channel(INVALIDATE_CHANNEL_CAP);
        let upstream_fetcher = Arc::new(UpstreamFetchCoordinator::new());
        let (automatic_git_fetch_interval_tx, automatic_git_fetch_interval_rx) =
            watch::channel(goat2_contracts::DEFAULT_AUTOMATIC_GIT_FETCH_INTERVAL_MS);
        let vcs_broadcaster = VcsStatusBroadcaster::new(
            cfg.git.clone(),
            Arc::clone(&upstream_fetcher),
            automatic_git_fetch_interval_rx,
        );
        let (pr_refresh_tx, _) = watch::channel(0u64);
        Arc::new(Self {
            data_dir,
            service,
            helper,
            credentials,
            credential_source: cfg.credential_source,
            cli_credentials,
            azure_credentials,
            gitea_credentials,
            github_app,
            secret_reader,
            pr_driver,
            has_explicit_pr_driver,
            text_generator: cfg.text_generator.or(text_generator),
            git: cfg.git,
            poll: cfg.poll,
            repo_locks: Mutex::new(HashMap::new()),
            upstream_fetcher,
            automatic_git_fetch_interval_tx,
            vcs_broadcaster,
            thread_prs: Mutex::new(thread_prs),
            thread_prs_save_lock: Mutex::new(()),
            discovery_cache: Arc::new(Mutex::new(DiscoveryCacheState::default())),
            pr_invalidated,
            pr_refresh_tx,
            active_surfaces: Arc::new(AtomicUsize::new(0)),
            linked_seen: Mutex::new(HashMap::new()),
        })
    }

    fn discovery_cache_key(cwd: &Path, branch: &str) -> (PathBuf, String) {
        let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        (canonical, branch.to_owned())
    }

    pub fn invalidate_discovery_cache(&self, cwd: &Path, branch: Option<&str>) {
        let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let mut cache = self.discovery_cache.lock().expect("forge discovery cache");
        let next_epoch = cache
            .epochs
            .get(&canonical)
            .copied()
            .unwrap_or(0)
            .wrapping_add(1);
        cache.epochs.insert(canonical.clone(), next_epoch);
        match branch {
            Some(b) => {
                let key = (canonical, b.to_owned());
                cache.entries.remove(&key);
                cache.inflight.remove(&key);
            }
            None => {
                cache.entries.retain(|(k_cwd, _), _| k_cwd != &canonical);
                cache.inflight.retain(|(k_cwd, _), _| k_cwd != &canonical);
            }
        }
    }

    /// Bounded TTL-cached, single-flight wrapper around `self.pr_driver.find_open_prs(cwd, branch)`.
    /// Concurrent callers for the same `(canonical_cwd, branch)` share one `gh pr list` invocation;
    /// successful empty and non-empty answers are cached for `DISCOVERY_CACHE_TTL` (60 s) unless
    /// invalidated (push, branch change, explicit refresh), while errors are never cached so
    /// transient failures can retry.
    async fn discover_open_prs_cached(
        &self,
        cwd: &Path,
        branch: &str,
    ) -> Result<Vec<PullRequestSummary>, GitActionError> {
        enum DiscoveryStep {
            Hit(Vec<PullRequestSummary>),
            Join(watch::Receiver<Option<DiscoveryOutcome>>),
            Lead {
                tx: watch::Sender<Option<DiscoveryOutcome>>,
                inflight_id: u64,
                started_epoch: u64,
            },
        }
        let key = Self::discovery_cache_key(cwd, branch);
        loop {
            let step = {
                let mut cache = self.discovery_cache.lock().expect("forge discovery cache");
                if let Some(entry) = cache.entries.get(&key)
                    && entry.fetched_at.elapsed() < DISCOVERY_CACHE_TTL
                {
                    DiscoveryStep::Hit(entry.prs.clone())
                } else if let Some(existing) = cache.inflight.get(&key) {
                    DiscoveryStep::Join(existing.rx.clone())
                } else {
                    cache.next_inflight_id = cache.next_inflight_id.wrapping_add(1);
                    let inflight_id = cache.next_inflight_id;
                    let started_epoch = cache.epochs.get(&key.0).copied().unwrap_or(0);
                    let (tx, rx) = watch::channel(None);
                    cache.inflight.insert(
                        key.clone(),
                        InflightDiscovery {
                            id: inflight_id,
                            rx,
                        },
                    );
                    DiscoveryStep::Lead {
                        tx,
                        inflight_id,
                        started_epoch,
                    }
                }
            };
            let (tx, inflight_id, started_epoch) = match step {
                DiscoveryStep::Hit(prs) => return Ok(prs),
                DiscoveryStep::Join(mut rx) => {
                    if let Ok(guard) = rx.wait_for(|v| v.is_some()).await
                        && let Some(outcome) = guard.as_ref()
                    {
                        return outcome.clone();
                    }
                    // Leader was cancelled before publishing a result; retry cleanly.
                    continue;
                }
                DiscoveryStep::Lead {
                    tx,
                    inflight_id,
                    started_epoch,
                } => (tx, inflight_id, started_epoch),
            };

            let mut guard = InflightDiscoveryGuard {
                state: self.discovery_cache.clone(),
                key: key.clone(),
                id: inflight_id,
                armed: true,
            };
            let result = match self.gitea_branch_prs(cwd, branch).await {
                Some(result) => result,
                None => self.pr_driver.find_open_prs(cwd, branch).await,
            };
            {
                let mut cache = self.discovery_cache.lock().expect("forge discovery cache");
                if cache
                    .inflight
                    .get(&key)
                    .is_some_and(|e| e.id == inflight_id)
                {
                    cache.inflight.remove(&key);
                }
                guard.disarm();
                let current_epoch = cache.epochs.get(&key.0).copied().unwrap_or(0);
                if let Ok(found) = &result
                    && current_epoch == started_epoch
                {
                    let now = Instant::now();
                    cache.entries.retain(|_, entry| {
                        now.saturating_duration_since(entry.fetched_at) < DISCOVERY_CACHE_TTL
                    });
                    if cache.entries.len() >= DISCOVERY_CACHE_CAPACITY
                        && !cache.entries.contains_key(&key)
                        && let Some(oldest_key) = cache
                            .entries
                            .iter()
                            .min_by_key(|(_, entry)| entry.fetched_at)
                            .map(|(k, _)| k.clone())
                    {
                        cache.entries.remove(&oldest_key);
                    }
                    cache.entries.insert(
                        key,
                        DiscoveryCacheEntry {
                            prs: found.clone(),
                            fetched_at: now,
                        },
                    );
                }
            }
            let _ = tx.send(Some(result.clone()));
            return result;
        }
    }

    /// True when this host has a forge service configured and wired (`host_status.forge`,
    /// PART1.md split-feature capability switch).
    pub fn serves_forge(&self) -> bool {
        self.service.is_some()
    }

    /// The folder a call that names its pull request runs from: `cwd` when it is a folder on this
    /// host, else the host's data folder. The host's own forge logins and stored credentials resolve
    /// there without a checkout, as they do for provider status and the glab login.
    pub async fn credential_context_cwd(&self, cwd: &Path) -> PathBuf {
        // The data folder itself is this host's by definition: no disk check for it, so links
        // and watches already moved to the credential context cost nothing on each sweep.
        if cwd == self.data_dir || is_local_folder(cwd).await {
            cwd.to_path_buf()
        } else {
            self.data_dir.clone()
        }
    }

    /// True when headless PR discovery may call `pr_driver` (true whenever a forge service is
    /// configured or a test injected an explicit PR driver; false on isolated default test hosts
    /// so unit tests never spawn ambient `gh`).
    pub fn can_discover_prs(&self) -> bool {
        self.service.is_some() || self.has_explicit_pr_driver
    }

    pub fn poll_cadence(&self) -> ForgePollCadence {
        self.poll
    }

    pub fn active_surface_count(&self) -> usize {
        self.active_surfaces.load(Ordering::SeqCst)
    }

    pub fn credentials(&self) -> Option<Arc<CredentialStore>> {
        self.credentials.clone()
    }

    /// GitHub App sign-in for this host (Settings frame `forge_github_app`; lane F's lookup order
    /// may use [GithubAppCredentials::source_for_host]). None only when the credential store is
    /// unavailable or a test config leaves it off.
    pub fn github_app(&self) -> Option<&GithubAppCredentials> {
        self.github_app.as_ref()
    }

    pub fn subscribe_invalidations(&self) -> broadcast::Receiver<PullRequestRef> {
        self.pr_invalidated.subscribe()
    }

    pub fn pr_refresh_epoch(&self) -> u64 {
        *self.pr_refresh_tx.borrow()
    }

    pub fn subscribe_refreshes(&self) -> watch::Receiver<u64> {
        self.pr_refresh_tx.subscribe()
    }

    /// Advance the host-wide PR refresh epoch and notify `subscribe_pull_request_refreshes`
    /// subscribers (v1 `PullRequestService.subscribeRefreshes`). Uses `send_modify` so updates
    /// are strictly serialized and retained even when zero receivers are currently subscribed.
    pub fn bump_refresh_epoch(&self) -> u64 {
        let mut next = 0;
        self.pr_refresh_tx.send_modify(|epoch| {
            *epoch = epoch
                .saturating_add(1)
                .min(goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER);
            next = *epoch;
        });
        next
    }

    /// Cleanly drain and retire the lazy forge-helper child process (if ever started).
    pub async fn shutdown(&self) {
        if let Some(helper) = &self.helper {
            let _ = helper.shutdown().await;
        }
    }

    /// The publish journal's pending stage, for git_status (lane right panel row 19).
    async fn pending_publish(
        &self,
        cwd: &Path,
    ) -> Result<Option<goat2_contracts::PendingRepositoryPublish>, ForgeHostError> {
        if let Some(common) = resolve_common_dir(&self.git, cwd).await?
            && let Some(intent) = publish_fence::read(&common).map_err(ForgeHostError::Failed)?
            && intent.stage != publish_fence::Stage::Pushed
        {
            return Ok(Some(goat2_contracts::PendingRepositoryPublish {
                repository: intent.repository,
                expected_account: intent.expected_account,
                visibility: intent.visibility,
                remote_name: intent.remote_name,
                protocol: intent.protocol,
                stage: match intent.stage {
                    publish_fence::Stage::Prepared => {
                        goat2_contracts::PendingPublishStage::Prepared
                    }
                    publish_fence::Stage::Creating => {
                        goat2_contracts::PendingPublishStage::Creating
                    }
                    publish_fence::Stage::Created => goat2_contracts::PendingPublishStage::Created,
                    publish_fence::Stage::RemoteAdded => {
                        goat2_contracts::PendingPublishStage::RemoteAdded
                    }
                    publish_fence::Stage::Pushed => {
                        return Err(ForgeHostError::Failed(
                            "Invalid publish recovery state.".into(),
                        ));
                    }
                },
            }));
        }
        Ok(None)
    }

    fn repo_lock(&self, common_dir: PathBuf) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.repo_locks.lock().expect("forge repo locks");
        locks
            .entry(common_dir)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// The per-repository write lock, for tests that check a cancelled write still holds it.
    #[cfg(all(test, unix))]
    pub(crate) fn repo_lock_for_tests(&self, key: PathBuf) -> Arc<tokio::sync::Mutex<()>> {
        self.repo_lock(key)
    }

    /// Resolve a credential source for a scoped `ForgeService` request: the stored credential for
    /// the host, else the user's GitHub login (GH_TOKEN / `gh auth token`, cli_credentials.rs).
    async fn resolve_credential_source(
        &self,
        host: Option<&str>,
        repository: Option<&str>,
    ) -> Result<(Arc<dyn CredentialSource>, Option<String>), ForgeHostError> {
        self.resolve_credential_source_typed(host, repository)
            .await
            .map_err(|failure| match failure {
                SourceFailure::Host(error) => error,
                SourceFailure::Cli(problem) => ForgeHostError::Unavailable(problem.message()),
                SourceFailure::Azure(problem) => ForgeHostError::Unavailable(problem.message()),
            })
    }

    async fn resolve_credential_source_typed(
        &self,
        host: Option<&str>,
        repository: Option<&str>,
    ) -> Result<(Arc<dyn CredentialSource>, Option<String>), SourceFailure> {
        if let Some(src) = &self.credential_source {
            return Ok((src.clone(), host.map(str::to_owned)));
        }
        let store = self.credentials.as_ref();
        if let Some(host) = host {
            let normalized = super::cli_credentials::normalize_host(host)
                .ok_or(SourceFailure::Cli(CliCredentialProblem::InvalidHost))?;
            if let Some(store) = store {
                let origin = format!("https://{normalized}");
                if let Some(id) = store.find_for_origin(&origin).map_err(|_| {
                    ForgeHostError::Unavailable("forge credential unavailable".to_owned())
                })? {
                    return Ok((
                        Arc::new(store.source(id, self.secret_reader.clone())),
                        Some(host.to_owned()),
                    ));
                }
            }
            // Azure DevOps Services hosts: the Azure login only (docs/design/forge-azure-devops.md);
            // the organization comes from the PR repository and is checked before any child runs.
            if is_azure_devops_host(&normalized) {
                return Ok((
                    self.azure_credential_source(&normalized, repository)
                        .await?,
                    Some(normalized),
                ));
            }
            // A host the user's tea login or Gitea environment names (gitea_credentials.rs). Other
            // hosts get None here and keep every step below unchanged.
            if let Some(gitea) = &self.gitea_credentials
                && let Some(source) = gitea.source_for(&normalized).await
            {
                return match source.snapshot().await {
                    Ok(_) => Ok((source, Some(normalized))),
                    Err(_) => Err(ForgeHostError::Unavailable(format!(
                        "The Gitea login for {normalized} could not be verified. Check the token for this server (GITEA_SERVER_TOKEN with GITEA_SERVER_URL, GITEA_TOKEN with GITEA_CLI_HOST, or the tea login for {normalized} in `tea login list`), then retry."
                    ))
                    .into()),
                };
            }
            // GitLab hosts are gitlab.com and the host GITLAB_HOST names (never a GitHub host); everything
            // else goes to the GitHub login, whose typed problem is returned as is.
            let gitlab_host = normalized == "gitlab.com"
                || self
                    .cli_credentials
                    .as_ref()
                    .is_some_and(|cli| cli.is_gitlab_host(&normalized));
            if !gitlab_host {
                return Ok((
                    self.cli_credential_source(&normalized).await?,
                    Some(normalized),
                ));
            }
            // The glab login through the forge helper, which proves the glab binary refuses cross-origin
            // redirects and checks the account before any token is used (apps/forge-helper/src/drivers/gitlab.ts).
            if let Some(helper) = &self.helper {
                let source = Arc::new(GitLabCliCredentialSource::new(
                    helper.clone(),
                    self.data_dir.clone(),
                    format!("https://{normalized}"),
                    None,
                ));
                if source.snapshot().await.is_ok() {
                    return Ok((source, Some(normalized)));
                }
            }
            return Err(ForgeHostError::Unavailable(format!(
                "No forge credential is configured for {normalized}. Run `glab auth login --hostname {normalized}`, then retry."
            ))
            .into());
        }
        let stored = match store {
            Some(store) => store.find_any().map_err(|_| {
                ForgeHostError::Unavailable("forge credential unavailable".to_owned())
            })?,
            None => None,
        };
        let Some((id, origin)) = stored else {
            // No stored credential: the GitHub login on this host, if there is one.
            return match self.cli_credential_source("github.com").await {
                Ok(source) => Ok((source, Some("github.com".to_owned()))),
                Err(_) => Err(ForgeHostError::Unavailable(
                    "No forge credential is configured.".to_owned(),
                )
                .into()),
            };
        };
        let Some(store) = store else {
            return Err(ForgeHostError::Unavailable(
                "forge credential store is unavailable".to_owned(),
            )
            .into());
        };
        let authority = url::Url::parse(&origin).ok().and_then(|u| {
            let h = u.host_str()?.to_owned();
            Some(match u.port() {
                Some(p) => format!("{h}:{p}"),
                None => h,
            })
        });
        Ok((
            Arc::new(store.source(id, self.secret_reader.clone())),
            authority,
        ))
    }

    /// The user's CLI login for `host`. One snapshot is read first only to report a missing login
    /// with what to run; the returned source reads the login again for every snapshot.
    async fn cli_credential_source(
        &self,
        host: &str,
    ) -> Result<Arc<dyn CredentialSource>, SourceFailure> {
        let Some(cli) = &self.cli_credentials else {
            return Err(ForgeHostError::Unavailable(
                "No forge credential is configured for this host.".to_owned(),
            )
            .into());
        };
        cli.resolve(host).await.map_err(SourceFailure::Cli)?;
        Ok(Arc::new(cli.source(host)))
    }

    /// Supply live host settings for every CLI credential snapshot.
    pub fn set_github_account_choices_getter(
        &self,
        getter: Arc<dyn Fn() -> HashMap<String, String> + Send + Sync>,
    ) {
        if let Some(cli) = &self.cli_credentials {
            cli.set_choices_getter(getter);
        }
    }

    /// The user's Azure login for 'host' and the organization 'repository' names. One snapshot is
    /// read first only to report a missing login with what to run; the returned source reads the
    /// login again for every snapshot.
    async fn azure_credential_source(
        &self,
        host: &str,
        repository: Option<&str>,
    ) -> Result<Arc<dyn CredentialSource>, SourceFailure> {
        let Some(azure) = &self.azure_credentials else {
            return Err(ForgeHostError::Unavailable(
                "No forge credential is configured for this host.".to_owned(),
            )
            .into());
        };
        let source = azure
            .source(host, repository)
            .ok_or(SourceFailure::Azure(AzureCredentialProblem::NotApplicable))?;
        azure
            .resolve(host, repository)
            .await
            .map_err(SourceFailure::Azure)?;
        Ok(source)
    }

    /// Atomically mutate and persist `thread-prs.json` before committing to in-memory state so a
    /// disk failure can never leave memory ahead of persisted tombstones/links.
    fn mutate_thread_prs<R>(
        &self,
        mutate: impl FnOnce(&mut HashMap<ThreadId, Vec<LinkedPullRequest>>) -> (bool, R),
    ) -> std::io::Result<R> {
        let _save_guard = self.thread_prs_save_lock.lock().expect("thread prs save");
        let mut candidate = self.thread_prs.lock().expect("thread prs").clone();
        let (dirty, result) = mutate(&mut candidate);
        if dirty {
            save_thread_prs(&self.data_dir, &candidate)?;
            *self.thread_prs.lock().expect("thread prs") = candidate;
        }
        Ok(result)
    }

    /// Run `f` with the thread's visible (non-dismissed) linked PRs while holding
    /// `thread_prs_save_lock`, so callers can evaluate PR state and commit a thread decision
    /// atomically against concurrent link, unlink, discovery, or summary mutations without
    /// blocking concurrent read-only card projections (`linked_thread_prs`).
    pub fn with_linked_thread_prs<R>(
        &self,
        thread_id: &ThreadId,
        f: impl FnOnce(&[LinkedPullRequest]) -> R,
    ) -> R {
        let _save_guard = self.thread_prs_save_lock.lock().expect("thread prs save");
        let visible: Vec<LinkedPullRequest> = self
            .thread_prs
            .lock()
            .expect("thread prs")
            .get(thread_id)
            .map(|list| list.iter().filter(|e| !e.dismissed).cloned().collect())
            .unwrap_or_default();
        f(&visible)
    }

    /// Explicitly link (or update in place) a PR on a thread, clearing any unlink tombstone, and
    /// return an error if persisting `thread-prs.json` fails.
    pub fn try_link_thread_pr(
        &self,
        thread_id: ThreadId,
        cwd: PathBuf,
        summary: PullRequestSummary,
    ) -> Result<(), ForgeHostError> {
        let pr_ref = PullRequestRef {
            cwd: cwd.clone(),
            host: summary.host.clone(),
            repository: summary.repository.clone(),
            number: summary.number,
        };
        let key = pr_identity_key(&summary.host, &summary.repository, summary.number);
        self.mutate_thread_prs(|map| {
            let list = map.entry(thread_id).or_default();
            if let Some(existing) = list.iter_mut().find(|l| l.identity_key() == key) {
                let linked_at = if !existing.dismissed && existing.linked_at.is_some() {
                    existing.linked_at.clone()
                } else {
                    Some(now_rfc3339())
                };
                existing.cwd = cwd;
                existing.summary = summary;
                existing.linked_at = linked_at;
                existing.dismissed = false;
            } else {
                list.push(LinkedPullRequest {
                    cwd,
                    summary,
                    linked_at: Some(now_rfc3339()),
                    dismissed: false,
                });
            }
            (true, ())
        })
        .map_err(|err| {
            ForgeHostError::Failed(format!("failed to persist linked pull request: {err}"))
        })?;
        self.invalidate_pr(&pr_ref);
        Ok(())
    }

    /// Link (or update in place) a PR on a thread without overwriting sibling linked PRs, and
    /// persist the non-secret mapping atomically. Explicitly linking a previously unlinked PR
    /// clears its unlink tombstone (v1 `Orchestrator.ts:3353-3365` @ 064e2b2814d).
    pub fn link_thread_pr(&self, thread_id: ThreadId, cwd: PathBuf, summary: PullRequestSummary) {
        if let Err(err) = self.try_link_thread_pr(thread_id, cwd, summary) {
            tracing::warn!(error = %err, "failed to persist thread PR link");
        }
    }

    /// The stored link entry for `pr` on `thread_id`, tombstoned or not, so a caller can put it
    /// back with [Self::restore_thread_pr_link] if a step after its link fails.
    pub fn thread_pr_link_entry(
        &self,
        thread_id: &ThreadId,
        pr: &goat2_contracts::PullRequestRef,
    ) -> Option<LinkedPullRequest> {
        let key = pr_identity_key(&pr.host, &pr.repository, pr.number);
        self.thread_prs
            .lock()
            .expect("thread prs")
            .get(thread_id)?
            .iter()
            .find(|l| l.identity_key() == key)
            .cloned()
    }

    /// Put back the link entry [Self::thread_pr_link_entry] returned (`None` removes the link),
    /// persisting it before memory changes, and invalidate the pull request.
    pub fn restore_thread_pr_link(
        &self,
        thread_id: &ThreadId,
        pr: &goat2_contracts::PullRequestRef,
        prior: Option<LinkedPullRequest>,
    ) -> Result<(), ForgeHostError> {
        let key = pr_identity_key(&pr.host, &pr.repository, pr.number);
        let mut refs = Vec::new();
        self.mutate_thread_prs(|map| {
            let list = map.entry(thread_id.clone()).or_default();
            let index = list.iter().position(|l| l.identity_key() == key);
            if let Some(index) = index {
                refs.push(list[index].pr_ref());
            }
            match (index, prior) {
                (Some(index), Some(prior)) => list[index] = prior,
                (Some(index), None) => {
                    list.remove(index);
                }
                (None, Some(prior)) => list.push(prior),
                (None, None) => {}
            }
            if list.is_empty() {
                map.remove(thread_id);
            }
            (true, ())
        })
        .map_err(|err| {
            ForgeHostError::Failed(format!("failed to restore linked pull request: {err}"))
        })?;
        for pr_ref in refs {
            self.invalidate_pr(&pr_ref);
        }
        Ok(())
    }

    /// Record an unlink tombstone for a matching linked PR on `thread_id`, persist it atomically
    /// before mutating in-memory state so reload cannot resurrect the link, and invalidate that PR.
    /// Returns `Ok(true)` if a visible link was unlinked (v1 `Orchestrator.ts:3335-3347`).
    pub fn unlink_thread_pr(
        &self,
        thread_id: &ThreadId,
        pr: &goat2_contracts::PullRequestRef,
    ) -> Result<bool, ForgeHostError> {
        let target = pr_identity_key(&pr.host, &pr.repository, pr.number);
        let removed_refs = self
            .mutate_thread_prs(|map| {
                let mut removed = Vec::new();
                if let Some(list) = map.get_mut(thread_id) {
                    for link in list.iter_mut() {
                        if !link.dismissed && link.identity_key() == target {
                            link.dismissed = true;
                            removed.push(link.pr_ref());
                        }
                    }
                }
                let dirty = !removed.is_empty();
                (dirty, removed)
            })
            .map_err(|err| {
                ForgeHostError::Failed(format!("failed to persist pull request unlink: {err}"))
            })?;
        if removed_refs.is_empty() {
            return Ok(false);
        }
        for pr_ref in removed_refs {
            self.invalidate_pr(&pr_ref);
        }
        Ok(true)
    }

    /// True if `thread_id` holds an unlink tombstone for `(host, repository, number)`.
    pub fn is_pr_dismissed(
        &self,
        thread_id: &ThreadId,
        host: &str,
        repository: &str,
        number: NonZeroU32,
    ) -> bool {
        let target = pr_identity_key(host, repository, number);
        self.thread_prs
            .lock()
            .expect("thread prs")
            .get(thread_id)
            .is_some_and(|list| {
                list.iter()
                    .any(|link| link.dismissed && link.identity_key() == target)
            })
    }

    /// Update an existing non-dismissed linked PR summary in place without reviving tombstones or
    /// creating new links. Returns `true` if the stored entry changed.
    pub fn update_linked_pr_summary(
        &self,
        thread_id: &ThreadId,
        cwd: PathBuf,
        summary: PullRequestSummary,
    ) -> bool {
        let target = pr_identity_key(&summary.host, &summary.repository, summary.number);
        let changed = match self.mutate_thread_prs(|map| {
            let mut dirty = false;
            if let Some(list) = map.get_mut(thread_id)
                && let Some(slot) = list
                    .iter_mut()
                    .find(|l| !l.dismissed && l.identity_key() == target)
                && (slot.summary != summary || slot.cwd != cwd)
            {
                slot.cwd = cwd;
                slot.summary = summary;
                dirty = true;
            }
            (dirty, dirty)
        }) {
            Ok(dirty) => dirty,
            Err(err) => {
                tracing::warn!(error = %err, "failed to persist updated PR summary");
                false
            }
        };
        if changed {
            self.bump_refresh_epoch();
        }
        changed
    }

    /// Atomically link discovered PR candidates onto `thread_id`, skipping tombstoned PRs and
    /// new historical closed/merged PRs predating `thread_created_at` (exempting already-linked
    /// visible PRs per v1 `ThreadPullRequestService.ts:283-286`). Never resurrects an unlinked PR
    /// even under concurrent unlink. Returns the newly linked or updated summaries.
    fn link_discovered_prs(
        &self,
        thread_id: &ThreadId,
        cwd: &Path,
        candidates: Vec<PullRequestSummary>,
        thread_created_at: Option<&str>,
    ) -> Vec<PullRequestSummary> {
        if candidates.is_empty() {
            return Vec::new();
        }
        let touched = match self.mutate_thread_prs(|map| {
            let list = map.entry(thread_id.clone()).or_default();
            let mut touched: Vec<PullRequestSummary> = Vec::new();
            let mut changed = false;
            for found in candidates {
                let key = pr_identity_key(&found.host, &found.repository, found.number);
                if let Some(existing) = list.iter_mut().find(|l| l.identity_key() == key) {
                    if existing.dismissed {
                        continue;
                    }
                    if existing.summary != found || existing.cwd != cwd {
                        existing.cwd = cwd.to_path_buf();
                        existing.summary = found.clone();
                        changed = true;
                        touched.push(found);
                    }
                } else {
                    if is_historical_pr_for_thread(thread_created_at, &found) {
                        continue;
                    }
                    list.push(LinkedPullRequest {
                        cwd: cwd.to_path_buf(),
                        summary: found.clone(),
                        linked_at: Some(now_rfc3339()),
                        dismissed: false,
                    });
                    changed = true;
                    touched.push(found);
                }
            }
            if list.is_empty() {
                map.remove(thread_id);
            }
            (changed, touched)
        }) {
            Ok(touched) => touched,
            Err(err) => {
                tracing::warn!(error = %err, "failed to persist discovered PR links");
                Vec::new()
            }
        };
        for summary in &touched {
            let pr_ref = PullRequestRef {
                cwd: cwd.to_path_buf(),
                host: summary.host.clone(),
                repository: summary.repository.clone(),
                number: summary.number,
            };
            self.invalidate_pr(&pr_ref);
        }
        touched
    }

    /// Headless branch PR discovery for `thread_id` (v1 `ThreadPullRequestService.ts:340-415`):
    /// discovers open PRs for the current upstream-tracked branch, rechecks checkout branch after
    /// async I/O before committing, skips tombstoned and historical PRs, persists any new or
    /// updated links, and returns `Ok(true)` if linked PR state changed.
    pub async fn discover_branch_prs(
        &self,
        thread_id: &ThreadId,
        cwd: &Path,
        branch: Option<&str>,
        thread_created_at: Option<&str>,
        refresh: bool,
    ) -> Result<bool, ForgeHostError> {
        let status = read_git_status(&self.git, cwd).await?;
        if !status.is_repo || !status.has_upstream {
            return Ok(false);
        }
        let Some(branch_name) = branch.or(status.ref_name.as_deref()) else {
            return Ok(false);
        };
        if refresh {
            self.invalidate_discovery_cache(cwd, Some(branch_name));
        }
        let discovered = self.discover_open_prs_cached(cwd, branch_name).await?;
        if discovered.is_empty() {
            return Ok(false);
        }
        // Recheck checkout state after async discovery I/O (v1 ThreadPullRequestService.ts:355-375).
        let current = read_git_status(&self.git, cwd).await?;
        if !current.is_repo
            || !current.has_upstream
            || current.ref_name.as_deref() != Some(branch_name)
        {
            return Ok(false);
        }
        let touched = self.link_discovered_prs(thread_id, cwd, discovered, thread_created_at);
        Ok(!touched.is_empty())
    }

    /// Return all visible (non-dismissed) pull requests linked to `thread_id`.
    pub fn linked_thread_prs(&self, thread_id: &ThreadId) -> Vec<LinkedPullRequest> {
        self.thread_prs
            .lock()
            .expect("thread prs")
            .get(thread_id)
            .map(|list| list.iter().filter(|l| !l.dismissed).cloned().collect())
            .unwrap_or_default()
    }

    /// Return all thread IDs that currently have at least one visible (non-dismissed) linked PR.
    pub fn linked_thread_ids(&self) -> Vec<ThreadId> {
        let mut ids: Vec<ThreadId> = self
            .thread_prs
            .lock()
            .expect("thread prs")
            .iter()
            .filter(|(_, links)| links.iter().any(|l| !l.dismissed))
            .map(|(tid, _)| tid.clone())
            .collect();
        ids.sort();
        ids
    }

    /// Find threads linked to a PR (v1 apps/server/src/ws.ts:2564-2572), ignoring tombstones.
    pub fn pull_request_linked_threads(
        &self,
        pr: &goat2_contracts::PullRequestRef,
    ) -> Vec<ThreadId> {
        let target = pr_identity_key(&pr.host, &pr.repository, pr.number);
        let mut threads: Vec<_> = self
            .thread_prs
            .lock()
            .expect("thread prs")
            .iter()
            .filter(|(_, links)| {
                links
                    .iter()
                    .any(|link| !link.dismissed && link.identity_key() == target)
            })
            .map(|(thread, _)| thread.clone())
            .collect();
        threads.sort();
        threads
    }

    /// Backward-compatible primary PR accessor (prefers the most recently linked open PR, else
    /// the most recently linked visible PR).
    pub fn linked_thread_pr(&self, thread_id: &ThreadId) -> Option<LinkedPullRequest> {
        self.thread_prs
            .lock()
            .expect("thread prs")
            .get(thread_id)
            .and_then(|list| primary_linked_pr(list))
            .cloned()
    }

    /// Remove all linked PRs and tombstones for a deleted thread, persisting and invalidating any
    /// active links that were removed.
    pub fn forget_thread_prs(&self, thread_id: &ThreadId) {
        let removed_refs = match self.mutate_thread_prs(|map| match map.remove(thread_id) {
            Some(links) if !links.is_empty() => (
                true,
                links
                    .into_iter()
                    .filter(|l| !l.dismissed)
                    .map(|l| l.pr_ref())
                    .collect(),
            ),
            _ => (false, Vec::new()),
        }) {
            Ok(removed) => removed,
            Err(err) => {
                tracing::warn!(error = %err, "failed to persist forgotten thread PRs");
                Vec::new()
            }
        };
        for pr_ref in removed_refs {
            self.invalidate_pr(&pr_ref);
        }
    }

    /// Invalidate cached forge entries for `pr`, wake open `subscribe_pull_request` surfaces, and
    /// advance the PR refresh epoch.
    pub fn invalidate_pr(&self, pr: &PullRequestRef) {
        if let Some(service) = &self.service {
            service.invalidate(pr);
        }
        let _ = self.pr_invalidated.send(pr.clone());
        self.bump_refresh_epoch();
    }

    /// Invalidate every visible linked PR for `thread_id` and every visible linked PR across
    /// threads whose canonical `cwd` matches (e.g. after a push).
    pub fn invalidate_linked_for_cwd(&self, cwd: &Path, thread_id: Option<&ThreadId>) {
        let mut refs = Vec::new();
        let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        {
            let map = self.thread_prs.lock().expect("thread prs");
            if let Some(tid) = thread_id
                && let Some(links) = map.get(tid)
            {
                for link in links.iter().filter(|l| !l.dismissed) {
                    let r = link.pr_ref();
                    if !refs.contains(&r) {
                        refs.push(r);
                    }
                }
            }
            for links in map.values() {
                for link in links.iter().filter(|l| !l.dismissed) {
                    let link_canon =
                        std::fs::canonicalize(&link.cwd).unwrap_or_else(|_| link.cwd.clone());
                    if link_canon == canonical {
                        let r = link.pr_ref();
                        if !refs.contains(&r) {
                            refs.push(r);
                        }
                    }
                }
            }
        }
        for r in refs {
            self.invalidate_pr(&r);
        }
    }

    /// Update the live automatic background Git fetch interval (milliseconds; 0 disables
    /// periodic background upstream fetches while leaving explicit refreshes enabled).
    pub fn set_automatic_git_fetch_interval(&self, interval_ms: u32) {
        let _ = self.automatic_git_fetch_interval_tx.send(interval_ms);
    }

    /// Open a ref-counted live VCS status subscription for `cwd`.
    pub async fn subscribe_vcs_status(
        &self,
        cwd: &Path,
        include_branch_changes: bool,
    ) -> Result<VcsStatusSubscription, ForgeHostError> {
        self.vcs_broadcaster
            .subscribe_status(cwd, include_branch_changes)
            .await
            .map_err(Into::into)
    }

    /// Open a lightweight ref-counted live current-branch subscription for `cwd`.
    pub async fn subscribe_vcs_branch(
        &self,
        cwd: &Path,
    ) -> Result<VcsBranchSubscription, ForgeHostError> {
        self.vcs_broadcaster
            .subscribe_branch(cwd)
            .await
            .map_err(Into::into)
    }

    /// OS events delivered to the live VCS watchers for `cwd` (observability for
    /// live tests; see `VcsStatusBroadcaster::watcher_event_counts`).
    #[doc(hidden)]
    pub fn vcs_watcher_event_counts(&self, cwd: &Path) -> VcsWatcherEventCounts {
        self.vcs_broadcaster.watcher_event_counts(cwd)
    }

    /// Explicit user-triggered isolated upstream fetch that broadcasts any updated status to
    /// active `subscribe_vcs_status` subscribers and returns the fresh status snapshot.
    pub async fn vcs_refresh_upstream(
        &self,
        cwd: &Path,
        thread_id: Option<&ThreadId>,
        include_pr: bool,
        include_branch_changes: bool,
    ) -> Result<GitStatusResult, ForgeHostError> {
        let mut status = self
            .vcs_broadcaster
            .refresh_upstream_now(cwd, include_branch_changes)
            .await?;
        if status.is_repo {
            self.attach_publish_pending(cwd, &mut status).await;
        }
        if include_pr && status.is_repo {
            self.enrich_status_pr(cwd, thread_id, &mut status).await;
        }
        Ok(status)
    }

    /// Populate `publish_pending` from the repository publish journal when present.
    pub async fn attach_publish_pending(&self, cwd: &Path, status: &mut GitStatusResult) {
        if !status.is_repo {
            return;
        }
        if let Ok(pending) = Box::pin(self.pending_publish(cwd)).await {
            status.publish_pending = pending.map(Box::new);
        }
    }

    /// Attach linked or open PR summary to a status snapshot when requested (`include_pr`).
    pub async fn enrich_status_pr(
        &self,
        cwd: &Path,
        thread_id: Option<&ThreadId>,
        status: &mut GitStatusResult,
    ) {
        if !status.is_repo {
            return;
        }
        let mut fallback_linked: Option<PullRequestSummary> = None;
        if let Some(tid) = thread_id
            && let Some(branch) = status.ref_name.as_deref()
        {
            let linked = self.linked_thread_prs(tid);
            let matching: Vec<&LinkedPullRequest> = linked
                .iter()
                .filter(|l| l.summary.head_branch == branch)
                .collect();
            if let Some(open_matched) = matching
                .iter()
                .rev()
                .find(|l| l.summary.state == PullRequestState::Open)
            {
                status.pr = Some(open_matched.summary.clone());
                return;
            }
            fallback_linked = matching.last().map(|l| l.summary.clone());
        }
        if let Some(branch) = status.ref_name.as_deref()
            && status.has_upstream
            && let Ok(found_list) = self.discover_open_prs_cached(cwd, branch).await
            && !found_list.is_empty()
        {
            if let Some(tid) = thread_id {
                self.link_discovered_prs(tid, cwd, found_list.clone(), None);
                // Re-read current visible links under the lock so a concurrent unlink or
                // forget during discovery can never leak a dismissed PR while preserving
                // discovery order.
                let visible_keys: std::collections::HashSet<(String, String, NonZeroU32)> = self
                    .linked_thread_prs(tid)
                    .into_iter()
                    .map(|l| l.identity_key())
                    .collect();
                if let Some(first_visible) = found_list.into_iter().find(|found| {
                    visible_keys.contains(&pr_identity_key(
                        &found.host,
                        &found.repository,
                        found.number,
                    ))
                }) {
                    status.pr = Some(first_visible);
                    return;
                }
            } else {
                status.pr = found_list.into_iter().next();
                return;
            }
        }
        if let Some(fallback) = fallback_linked {
            let fallback_key =
                pr_identity_key(&fallback.host, &fallback.repository, fallback.number);
            let still_visible = match thread_id {
                Some(tid) => self
                    .linked_thread_prs(tid)
                    .iter()
                    .any(|l| l.identity_key() == fallback_key),
                None => true,
            };
            if still_visible {
                status.pr = Some(fallback);
            }
        }
    }

    /// Read local Git status (and optionally attach linked/open PR summary).
    /// Best-effort isolated non-interactive upstream fetch for `cwd` (never locks working tree
    /// or writes `FETCH_HEAD`).
    pub async fn refresh_upstream(&self, cwd: &Path) -> UpstreamRefreshOutcome {
        let outcome = self.upstream_fetcher.refresh_for_cwd(&self.git, cwd).await;
        if outcome == UpstreamRefreshOutcome::Updated {
            self.vcs_broadcaster.notify_upstream_updated(cwd).await;
        }
        outcome
    }

    pub async fn git_status(
        &self,
        cwd: &Path,
        thread_id: Option<&ThreadId>,
        include_pr: bool,
    ) -> Result<GitStatusResult, ForgeHostError> {
        self.git_status_with_options(
            cwd,
            thread_id,
            GitStatusReadOptions {
                include_pr,
                include_branch_changes: false,
                refresh_upstream: false,
            },
        )
        .await
    }

    /// Discover committed GitHub PR templates for a selected or automatically resolved base.
    pub async fn git_pr_templates(
        &self,
        cwd: &Path,
        base: Option<&str>,
    ) -> Result<Vec<[String; 2]>, ForgeHostError> {
        Ok(super::git_actions::read_pr_template_choices(&self.git, cwd, base).await?)
    }

    pub async fn git_status_with_options(
        &self,
        cwd: &Path,
        thread_id: Option<&ThreadId>,
        options: GitStatusReadOptions,
    ) -> Result<GitStatusResult, ForgeHostError> {
        if options.refresh_upstream {
            let _ = self.refresh_upstream(cwd).await;
        }
        let mut status = super::git_actions::read_status_for_request(
            &self.git,
            cwd,
            GitStatusOptions {
                include_branch_changes: options.include_branch_changes,
            },
            options.refresh_upstream,
        )
        .await?;
        // Boxed helper: an inline publish-fence read grows every git_status future on the remote panel path.
        if status.is_repo {
            status.publish_pending = Box::pin(self.pending_publish(cwd)).await?.map(Box::new);
        }
        if options.include_pr && status.is_repo {
            self.enrich_status_pr(cwd, thread_id, &mut status).await;
        }
        Ok(status)
    }

    /// Resolve the actual checkout containing a Git command's working directory.
    pub async fn git_worktree_root(&self, cwd: &Path) -> Result<PathBuf, ForgeHostError> {
        Ok(ensure_repo_root(&self.git, cwd).await?)
    }

    /// The lock shared by Git mutations in this repository.
    pub async fn git_repository_lock(
        &self,
        cwd: &Path,
    ) -> Result<Option<Arc<tokio::sync::Mutex<()>>>, ForgeHostError> {
        Ok(resolve_common_dir(&self.git, cwd)
            .await?
            .map(|common| self.repo_lock(common)))
    }

    /// Create a local Git branch, serialized per repository.
    pub async fn git_create_branch(
        &self,
        input: CreateBranchInput,
    ) -> Result<GitCreateBranchResult, ForgeHostError> {
        let lock = self.git_repository_lock(&input.cwd).await?;
        let guard = match lock {
            Some(l) => Some(l.lock_owned().await),
            None => None,
        };
        self.git_create_branch_guarded(input, guard.as_ref()).await
    }

    /// Run while the caller retains the repository mutation guard.
    pub async fn git_create_branch_guarded(
        &self,
        input: CreateBranchInput,
        _guard: Option<&tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<GitCreateBranchResult, ForgeHostError> {
        let cwd = input.cwd.clone();
        let checkout = input.checkout;
        let result = create_branch(&self.git, input).await?;
        if checkout {
            self.invalidate_discovery_cache(&cwd, None);
        }
        self.vcs_broadcaster.notify_mutation(&cwd);
        Ok(result)
    }

    /// Switch to an existing local branch or track a remote-tracking branch, serialized per
    /// repository.
    pub async fn git_checkout_branch(
        &self,
        input: CheckoutBranchInput,
    ) -> Result<GitCheckoutBranchResult, ForgeHostError> {
        let lock = self.git_repository_lock(&input.cwd).await?;
        let guard = match lock {
            Some(l) => Some(l.lock_owned().await),
            None => None,
        };
        self.git_checkout_branch_guarded(input, guard.as_ref())
            .await
    }

    /// Run while the caller retains the repository mutation guard.
    pub async fn git_checkout_branch_guarded(
        &self,
        input: CheckoutBranchInput,
        _guard: Option<&tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<GitCheckoutBranchResult, ForgeHostError> {
        let cwd = input.cwd.clone();
        let result = checkout_branch(&self.git, input).await?;
        self.invalidate_discovery_cache(&cwd, None);
        self.vcs_broadcaster.notify_mutation(&cwd);
        Ok(result)
    }

    /// Publish a local repository without a primary remote to GitHub (lane right panel row 19): create it,
    /// add the remote and push with upstream, fenced by the publish journal so a retry never creates twice.
    pub async fn publish_repository(
        self: &Arc<Self>,
        input: PublishRepositoryInput,
    ) -> Result<goat2_contracts::PublishRepositoryResult, ForgeHostError> {
        let host = Arc::clone(self);
        tokio::spawn(async move { host.publish_repository_inner(input).await })
            .await
            .map_err(|_| {
                ForgeHostError::Failed(
                    "Publishing was interrupted; check GitHub and the remote before retrying."
                        .into(),
                )
            })?
    }

    async fn publish_repository_inner(
        &self,
        input: PublishRepositoryInput,
    ) -> Result<goat2_contracts::PublishRepositoryResult, ForgeHostError> {
        use crate::worktree::git::{GitOptions, NON_INTERACTIVE_ENV};
        use goat2_contracts::PublishProtocol;
        if input.provider != "github" {
            return Err(ForgeHostError::Unavailable(
                "Publishing is currently supported only for GitHub.".into(),
            ));
        }
        let components: Vec<_> = input.repository.split('/').collect();
        if components.len() != 2
            || components.iter().any(|p| {
                p.is_empty()
                    || p.starts_with('-')
                    || !p
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                    || *p == "."
                    || *p == ".."
            })
        {
            return Err(ForgeHostError::InvalidRequest(
                "Use a GitHub owner/repository name.".into(),
            ));
        }
        if input.remote_name.is_empty()
            || input.remote_name.starts_with('-')
            || !input
                .remote_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return Err(ForgeHostError::InvalidRequest(
                "Invalid remote name.".into(),
            ));
        }
        let common = resolve_common_dir(&self.git, &input.cwd)
            .await?
            .ok_or_else(|| ForgeHostError::Precondition("Not a Git repository.".into()))?;
        let lock = self.repo_lock(common.clone());
        let _guard = lock.lock().await;
        let existing = publish_fence::read(&common).map_err(ForgeHostError::Failed)?;
        if let Some(saved) = &existing
            && (!saved.repository.eq_ignore_ascii_case(&input.repository)
                || !saved
                    .expected_account
                    .eq_ignore_ascii_case(&input.expected_account)
                || saved.visibility != input.visibility
                || saved.remote_name != input.remote_name
                || saved.protocol != input.protocol)
        {
            return Err(ForgeHostError::Precondition(format!(
                "A previous publish for https://github.com/{} may already have created a repository. Resume that publish or reconcile it before choosing a different target.",
                saved.repository
            )));
        }
        let status = read_git_status(&self.git, &input.cwd).await?;
        if !status.is_repo || (existing.is_none() && status.has_primary_remote) {
            return Err(ForgeHostError::Precondition(
                "Repository already has a remote or is not a Git repository.".into(),
            ));
        }
        let branch = status.ref_name.ok_or_else(|| {
            ForgeHostError::Precondition("Check out a branch before publishing.".into())
        })?;
        if existing
            .as_ref()
            .is_some_and(|saved| saved.branch != branch)
        {
            return Err(ForgeHostError::Precondition("The branch changed since publishing started. Check out the original branch to resume.".into()));
        }
        let remote_ref = format!("refs/remotes/{}/probe", input.remote_name);
        self.git
            .run(
                "publish.validate_remote",
                &input.cwd,
                &["check-ref-format", &remote_ref],
                GitOptions {
                    timeout: Some(Duration::from_secs(10)),
                    max_stdout: Some(4096),
                    max_stderr: Some(4096),
                    ..Default::default()
                },
            )
            .await
            .map_err(|error| {
                if error.reason == GitFailureReason::NonZeroExit {
                    ForgeHostError::InvalidRequest("Invalid remote name.".into())
                } else {
                    ForgeHostError::Unavailable("Could not validate the remote name.".into())
                }
            })?;
        self.pr_driver
            .check_publish_ready(&input.cwd)
            .await
            .map_err(ForgeHostError::from)?;
        let account = self
            .pr_driver
            .publish_account(&input.cwd)
            .await
            .map_err(ForgeHostError::from)?;
        if !account.eq_ignore_ascii_case(&input.expected_account) {
            return Err(ForgeHostError::Precondition("The active GitHub CLI account changed. Reopen the dialog and review the account before publishing.".into()));
        }
        let remotes = super::git_actions::list_remotes(&self.git, &input.cwd).await?;
        if existing.is_none() && !remotes.is_empty() {
            return Err(ForgeHostError::Precondition(
                "Repository already has a remote.".into(),
            ));
        }
        let https = format!("https://github.com/{}", input.repository);
        let ssh = format!("git@github.com:{}.git", input.repository);
        let is_new = existing.is_none();
        let mut intent = match existing {
            Some(saved) => saved,
            None => {
                let record = publish_fence::Intent {
                    version: 1,
                    repository: input.repository.clone(),
                    expected_account: input.expected_account.clone(),
                    visibility: input.visibility,
                    remote_name: input.remote_name.clone(),
                    protocol: input.protocol,
                    remote_url: if matches!(input.protocol, PublishProtocol::Https) {
                        https.clone()
                    } else {
                        ssh.clone()
                    },
                    branch: branch.clone(),
                    stage: publish_fence::Stage::Prepared,
                };
                publish_fence::write(&common, &record, true).map_err(ForgeHostError::Failed)?;
                record
            }
        };
        let mut remote_url = intent.remote_url.clone();
        if intent.stage == publish_fence::Stage::Creating {
            let lookup_account = self.pr_driver.publish_account(&input.cwd).await.map_err(|_| ForgeHostError::Unavailable(format!("Could not verify the GitHub CLI account. Check GitHub as {} before publishing again.", input.expected_account)))?;
            if !lookup_account.eq_ignore_ascii_case(&input.expected_account) {
                return Err(ForgeHostError::Precondition(format!(
                    "The GitHub CLI account changed. Switch gh back to {} before publishing again.",
                    input.expected_account
                )));
            }
            match self
                .pr_driver
                .lookup_published_repository(&input.cwd, &input.repository)
                .await
            {
                Ok(PublishRepositoryLookup::Existing {
                    full_name,
                    owner,
                    visibility,
                    archived,
                }) => {
                    return Err(existing_publish_error(
                        &input.repository,
                        full_name,
                        owner,
                        visibility,
                        archived,
                    ));
                }
                Ok(PublishRepositoryLookup::ConfirmedAbsent) => {
                    intent.stage = publish_fence::Stage::Prepared;
                    publish_fence::write(&common, &intent, false)
                        .map_err(ForgeHostError::Failed)?;
                }
                Err(_) => {
                    return Err(ForgeHostError::Failed(format!(
                        "Could not confirm whether https://github.com/{} exists. No remote was added or pushed; the recovery record remains. Check GitHub as {} or switch gh back to that account before trying again.",
                        input.repository, input.expected_account
                    )));
                }
            }
        }
        let freshly_started = is_new || intent.stage == publish_fence::Stage::Prepared;
        // Prepared records precede the external effect. A Creating record was checked above;
        // an existing or unconfirmed repository is never attached or pushed.
        let repo = if freshly_started {
            if !remotes.is_empty() {
                return Err(ForgeHostError::Precondition(
                    "Repository already has a remote.".into(),
                ));
            }
            let current_account =
                self.pr_driver
                    .publish_account(&input.cwd)
                    .await
                    .map_err(|_| {
                        ForgeHostError::Unavailable(
                            "GitHub CLI account could not be verified.".into(),
                        )
                    })?;
            if !current_account.eq_ignore_ascii_case(&input.expected_account) {
                return Err(ForgeHostError::Precondition("The active GitHub CLI account changed. Reopen the dialog and review the account before publishing.".into()));
            }
            if !super::git_actions::list_remotes(&self.git, &input.cwd)
                .await?
                .is_empty()
            {
                return Err(ForgeHostError::Precondition(
                    "Repository already has a remote.".into(),
                ));
            }
            intent.stage = publish_fence::Stage::Creating;
            publish_fence::write(&common, &intent, false).map_err(ForgeHostError::Failed)?;
            let last_remotes = super::git_actions::list_remotes(&self.git, &input.cwd).await;
            if !matches!(&last_remotes, Ok(remotes) if remotes.is_empty()) {
                // No provider call has started; retain a retryable pre-effect record.
                intent.stage = publish_fence::Stage::Prepared;
                publish_fence::write(&common, &intent, false).map_err(ForgeHostError::Failed)?;
                return match last_remotes {
                    Ok(_) => Err(ForgeHostError::Precondition(
                        "Repository already has a remote.".into(),
                    )),
                    Err(error) => Err(error.into()),
                };
            }
            self.pr_driver.create_repository(&input.cwd, &input.repository, input.visibility).await.map_err(|_| ForgeHostError::Failed(format!("Repository creation outcome is unknown. Check https://github.com/{} and resume to reconcile before retrying.", input.repository)))?
        } else {
            goat2_contracts::PublishedRepository {
                provider: "github".into(),
                name_with_owner: input.repository.clone(),
                url: https.clone(),
                ssh_url: ssh.clone(),
            }
        };
        if repo.provider != "github"
            || !repo.name_with_owner.eq_ignore_ascii_case(&input.repository)
            || !repo.url.eq_ignore_ascii_case(&https)
            || !repo.ssh_url.eq_ignore_ascii_case(&ssh)
        {
            return Err(ForgeHostError::Failed(format!(
                "Repository {} may have been created, but its URLs could not be verified. Check GitHub before retrying.",
                input.repository
            )));
        }
        if intent.stage == publish_fence::Stage::Creating {
            intent.stage = publish_fence::Stage::Created;
            publish_fence::write(&common, &intent, false).map_err(ForgeHostError::Failed)?;
        }
        let options = || GitOptions {
            env: NON_INTERACTIVE_ENV
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            timeout: Some(Duration::from_secs(120)),
            max_stdout: Some(64 * 1024),
            max_stderr: Some(64 * 1024),
            ..Default::default()
        };
        // A non-GOAT Git process may have added a remote while the provider call ran.
        let remotes = super::git_actions::list_remotes(&self.git, &input.cwd).await?;
        if !remotes.is_empty() && (remotes.len() != 1 || remotes[0] != input.remote_name) {
            return Err(ForgeHostError::Precondition(format!(
                "Repository {} may already exist; an unrelated Git remote prevents resuming.",
                repo.url
            )));
        }
        if remotes.is_empty() {
            self.git.run("publish.add_remote", &input.cwd, &["remote", "add", "--", &input.remote_name, &remote_url], options()).await.map_err(|_| ForgeHostError::Failed(format!("Repository {} was created, but the remote could not be added. Resume publishing to retry.", repo.url)))?;
        } else {
            let key = format!("remote.{}.url", input.remote_name);
            let configured = self
                .git
                .run(
                    "publish.remote_url",
                    &input.cwd,
                    &["config", "--local", "--get-all", &key],
                    options(),
                )
                .await
                .map_err(|_| {
                    ForgeHostError::Precondition(
                        "Could not verify the existing remote; publishing stopped.".into(),
                    )
                })?;
            let values: Vec<_> = configured.stdout.lines().collect();
            if configured.stdout_truncated
                || configured.stdout_unfinished
                || values.len() != 1
                || (values[0] != remote_url
                    && !(matches!(input.protocol, PublishProtocol::Auto) && values[0] == https))
            {
                return Err(ForgeHostError::Precondition(format!(
                    "Repository {} may already exist; the configured remote differs from the publish target.",
                    repo.url
                )));
            }
            remote_url = values[0].to_owned();
            let push_key = format!("remote.{}.pushurl", input.remote_name);
            let mut opts = options();
            opts.allow_non_zero_exit = true;
            let push_url = self
                .git
                .run(
                    "publish.push_url",
                    &input.cwd,
                    &["config", "--local", "--get-all", &push_key],
                    opts,
                )
                .await
                .map_err(|_| {
                    ForgeHostError::Precondition(
                        "Could not verify the push URL; publishing stopped.".into(),
                    )
                })?;
            if push_url.success()
                || push_url.exit_code != Some(1)
                || push_url.stdout_truncated
                || push_url.stdout_unfinished
            {
                return Err(ForgeHostError::Precondition(
                    "A configured push URL prevents safely resuming this publish.".into(),
                ));
            }
        }
        intent.remote_url = remote_url.clone();
        if intent.stage != publish_fence::Stage::Pushed {
            intent.stage = publish_fence::Stage::RemoteAdded;
            publish_fence::write(&common, &intent, false).map_err(ForgeHostError::Failed)?;
        }
        let mut head_opts = options();
        head_opts.allow_non_zero_exit = true;
        let has_head = self
            .git
            .run(
                "publish.head",
                &input.cwd,
                &["rev-parse", "--verify", "HEAD"],
                head_opts,
            )
            .await
            .map_err(|_| {
                ForgeHostError::Failed(format!(
                    "Repository {} and remote were created, but HEAD could not be checked.",
                    input.repository
                ))
            })?
            .success();
        if !has_head {
            return Ok(goat2_contracts::PublishRepositoryResult {
                repository: repo,
                remote_name: input.remote_name,
                remote_url,
                branch,
                upstream_branch: None,
                status: goat2_contracts::PublishStatus::RemoteAdded,
            });
        }
        let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
        let mut push = self
            .git
            .run(
                "publish.push",
                &input.cwd,
                &["push", "--set-upstream", "--", &input.remote_name, &refspec],
                options(),
            )
            .await;
        if matches!(input.protocol, PublishProtocol::Auto)
            && push.as_ref().err().is_some_and(|e| {
                let detail = e.detail.to_ascii_lowercase();
                e.reason == GitFailureReason::NonZeroExit
                    && (detail.contains("permission denied (publickey)")
                        || detail.contains("host key verification failed"))
            })
        {
            self.git
                .run(
                    "publish.switch_https",
                    &input.cwd,
                    &["remote", "set-url", "--", &input.remote_name, &https],
                    options(),
                )
                .await
                .map_err(|_| {
                    ForgeHostError::Failed(format!(
                        "Repository {} and remote were created, but switching to HTTPS failed.",
                        input.repository
                    ))
                })?;
            remote_url = https;
            push = self
                .git
                .run(
                    "publish.push_https",
                    &input.cwd,
                    &["push", "--set-upstream", "--", &input.remote_name, &refspec],
                    options(),
                )
                .await;
        }
        push.map_err(|_| ForgeHostError::Failed(format!("Repository {} and remote were created, but the push failed. Check the remote before retrying.", input.repository)))?;
        intent.remote_url = remote_url.clone();
        intent.stage = publish_fence::Stage::Pushed;
        publish_fence::write(&common, &intent, false).map_err(ForgeHostError::Failed)?;
        Ok(goat2_contracts::PublishRepositoryResult {
            repository: repo,
            remote_name: input.remote_name.clone(),
            remote_url,
            branch: branch.clone(),
            upstream_branch: Some(format!("{}/{branch}", input.remote_name)),
            status: goat2_contracts::PublishStatus::Pushed,
        })
    }

    /// Initialize Git, serialized with other writes to the same repository. cwd is the folder the
    /// caller validated; it must still resolve to itself, so a symlink swapped after the check never
    /// moves the new .git elsewhere, and git runs on that resolved folder.
    pub async fn git_init(&self, cwd: PathBuf) -> Result<GitInitResult, ForgeHostError> {
        let canonical = tokio::fs::canonicalize(&cwd)
            .await
            .map_err(|_| ForgeHostError::Unavailable("Workspace folder is unavailable.".into()))?;
        if canonical != cwd {
            return Err(ForgeHostError::Precondition(
                "Workspace folder changed while initializing Git.".into(),
            ));
        }
        let target_key = canonical.join(".git");
        let target_guard = self.repo_lock(target_key.clone()).lock_owned().await;
        let common = resolve_common_dir(&self.git, &canonical).await?;
        let common_guard = match common.filter(|key| *key != target_key) {
            Some(key) => Some(self.repo_lock(key).lock_owned().await),
            None => None,
        };
        // Owned guards ride with the git run until git exits (GitOptions::hold_until_exit).
        let held: Arc<dyn std::any::Any + Send + Sync> = Arc::new((target_guard, common_guard));
        let result = init_repository(&self.git, &canonical, Some(held)).await?;
        self.invalidate_discovery_cache(&cwd, None);
        Ok(result)
    }

    /// Delete a local Git branch safely, serialized per repository.
    pub async fn git_delete_branch(
        &self,
        input: DeleteBranchInput,
    ) -> Result<GitDeleteBranchResult, ForgeHostError> {
        let lock = resolve_common_dir(&self.git, &input.cwd)
            .await?
            .map(|common| self.repo_lock(common));
        let _guard = match &lock {
            Some(l) => Some(l.lock().await),
            None => None,
        };
        let cwd = input.cwd.clone();
        let branch = input.branch.clone();
        let result = delete_branch(&self.git, input).await?;
        self.invalidate_discovery_cache(&cwd, Some(&branch));
        self.vcs_broadcaster.notify_mutation(&cwd);
        Ok(result)
    }

    /// Run a local stacked Git action (`commit`, `push`, `create_pr`, `commit_push`,
    /// `commit_push_pr`), serialized per repository. Links created/opened PRs to `thread_id` and
    /// invalidates PR caches on push (including on partial failure after push succeeded).
    pub async fn git_run_action(
        &self,
        input: StackedActionInput,
        thread_id: Option<ThreadId>,
    ) -> Result<GitActionResult, GitRunActionError> {
        let lock = self
            .git_repository_lock(&input.cwd)
            .await
            .map_err(|e| GitRunActionError {
                error: e,
                mutated: false,
                completed: None,
            })?;
        let guard = match lock {
            Some(l) => Some(l.lock_owned().await),
            None => None,
        };
        self.git_run_action_guarded(input, thread_id, &GitTextOptions::default(), guard.as_ref())
            .await
    }

    /// Run while the caller retains the repository mutation guard. A blank commit message, branch
    /// name or PR text is generated with the given options only while the host text generator is
    /// ready (HostStatus.gitTextGeneration); otherwise the action runs as without a generator.
    pub async fn git_run_action_guarded(
        &self,
        input: StackedActionInput,
        thread_id: Option<ThreadId>,
        options: &GitTextOptions,
        _guard: Option<&tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<GitActionResult, GitRunActionError> {
        if !super::git_actions::progress::admission_allowed() {
            return Err(GitRunActionError {
                error: ForgeHostError::NotAllowed(
                    "peer authorization revoked before command admission".to_owned(),
                ),
                mutated: false,
                completed: None,
            });
        }
        let cwd = input.cwd.clone();
        match run_stacked_action_with_text_options(
            &self.git,
            self.pr_driver.as_ref(),
            self.text_generator
                .as_deref()
                .filter(|generator| generator.available()),
            input,
            options,
        )
        .await
        {
            Ok(result) => {
                if let Some(summary) = result.pr.summary.clone() {
                    self.invalidate_discovery_cache(&cwd, Some(&summary.head_branch));
                    let pr_ref = PullRequestRef {
                        cwd: cwd.clone(),
                        host: summary.host.clone(),
                        repository: summary.repository.clone(),
                        number: summary.number,
                    };
                    if let Some(tid) = thread_id.clone() {
                        // Link via link_discovered_prs so OpenedExisting or an in-flight action
                        // racing a concurrent unlink never silently clears an unlink tombstone;
                        // newly created PRs have no tombstone and are linked immediately.
                        let touched = self.link_discovered_prs(&tid, &cwd, vec![summary], None);
                        if touched.is_empty() {
                            self.invalidate_pr(&pr_ref);
                        }
                    } else {
                        self.invalidate_pr(&pr_ref);
                    }
                } else if result.push.status == GitPushStepStatus::Pushed {
                    self.invalidate_discovery_cache(&cwd, None);
                    self.invalidate_linked_for_cwd(&cwd, thread_id.as_ref());
                }
                self.vcs_broadcaster.notify_mutation(&cwd);
                Ok(result)
            }
            Err(failure) => {
                // Even if PR creation failed after push succeeded, invalidate linked PR surfaces!
                if failure.push.status == GitPushStepStatus::Pushed {
                    self.invalidate_discovery_cache(&cwd, None);
                    self.invalidate_linked_for_cwd(&cwd, thread_id.as_ref());
                }
                if failure.mutated {
                    self.vcs_broadcaster.notify_mutation(&cwd);
                }
                let completed = failure.mutated.then(|| {
                    json!({
                        "completed": {
                            "branch": failure.branch,
                            "commit": failure.commit,
                            "push": failure.push,
                            "pr": failure.pr,
                        }
                    })
                });
                Err(GitRunActionError {
                    error: failure.error.into(),
                    mutated: failure.mutated,
                    completed,
                })
            }
        }
    }

    /// Pull under the same repository lock used by other Git mutations.
    pub async fn git_pull(
        &self,
        cwd: PathBuf,
        thread_id: Option<ThreadId>,
    ) -> Result<GitPullResult, GitActionError> {
        let lock = resolve_common_dir(&self.git, &cwd)
            .await?
            .map(|common| self.repo_lock(common));
        let _guard = match &lock {
            Some(lock) => Some(lock.lock().await),
            None => None,
        };
        let result = super::git_actions::pull_current_branch(&self.git, &cwd).await?;
        self.invalidate_discovery_cache(&cwd, None);
        self.invalidate_linked_for_cwd(&cwd, thread_id.as_ref());
        self.vcs_broadcaster.notify_mutation(&cwd);
        Ok(result)
    }

    /// Probe forge providers through `ForgeService` (scoped or fake).
    pub async fn forge_providers(
        &self,
        cwd: Option<PathBuf>,
    ) -> Result<Vec<ForgeProviderStatus>, ForgeHostError> {
        let Some(service) = &self.service else {
            return Err(ForgeHostError::Disabled(
                "forge service is not configured on this host".to_owned(),
            ));
        };
        let target_cwd = cwd.unwrap_or_else(|| self.data_dir.clone());
        let mut gh_accounts = Vec::new();
        if let Some(cli) = &self.cli_credentials {
            for host in cli.known_hosts().await {
                if let Ok(accounts) = cli.list_accounts(&host).await {
                    gh_accounts.extend(accounts);
                }
            }
        }
        let read = if service.is_scoped() {
            let (source, authority) = match self.resolve_credential_source(None, None).await {
                Ok(source) => source,
                Err(ForgeHostError::Unavailable(message))
                    if message == "No forge credential is configured." =>
                {
                    let account = Box::pin(self.pr_driver.publish_account(&target_cwd))
                        .await
                        .ok();
                    let auth = goat2_contracts::ProviderAuth {
                        status: if account.is_some() {
                            goat2_contracts::ForgeAuthStatus::Authenticated
                        } else {
                            goat2_contracts::ForgeAuthStatus::KnownUnknown
                        },
                        account,
                        host: Some("github.com".into()),
                        detail: None,
                        accounts: None,
                    };
                    return Ok(vec![ForgeProviderStatus {
                        kind: "github".into(), label: "GitHub".into(), executable: Some("gh".into()),
                        status: if auth.account.is_some() { goat2_contracts::ForgeDiscoveryStatus::Available } else { goat2_contracts::ForgeDiscoveryStatus::Unknown("unknown".into()) },
                        version: None, install_hint: "Install and authenticate GitHub CLI.".into(),
                        detail: Some("Other forge provider status is unavailable because no forge credential is configured.".into()),
                        auth: goat2_contracts::ProviderAuth { status: goat2_contracts::ForgeAuthStatus::KnownUnknown, account: None, host: None, detail: None, accounts: Some(gh_accounts) },
                        publish_auth: Some(auth),
                        token_diagnostics: None,
                    }]);
                }
                Err(error) => return Err(error),
            };
            let host = match authority {
                Some(h) => h,
                None => {
                    // Derive host from the credential snapshot's origin so request_matches_origin succeeds.
                    let snap = source.snapshot().await.map_err(|_| {
                        ForgeHostError::Unavailable("forge credential unavailable".to_owned())
                    })?;
                    url::Url::parse(snap.identity().origin())
                        .ok()
                        .and_then(|u| {
                            let h = u.host_str()?.to_owned();
                            Some(match u.port() {
                                Some(p) => format!("{h}:{p}"),
                                None => h,
                            })
                        })
                        .ok_or_else(|| {
                            ForgeHostError::Unavailable("forge credential unavailable".to_owned())
                        })?
                }
            };
            let request = PullRequestRef {
                cwd: target_cwd.clone(),
                host,
                repository: "status/status".to_owned(),
                number: NonZeroU32::MIN,
            };
            service
                .read_fresh_scoped(
                    request,
                    ExecutionContext {
                        execution: LOCAL_EXECUTION_CONTEXT.to_owned(),
                        operation: ForgeOperation::ProviderStatus,
                    },
                    source,
                )
                .await
        } else {
            let request = PullRequestRef {
                cwd: target_cwd.clone(),
                host: "status.local".to_owned(),
                repository: "status/status".to_owned(),
                number: NonZeroU32::MIN,
            };
            service
                .read_fresh(request, ForgeOperation::ProviderStatus)
                .await
        };
        match read {
            Ok(ForgeRead::Providers(list)) => {
                let mut providers: Vec<ForgeProviderStatus> =
                    list.into_iter().map(Into::into).collect();
                if let Some(github) = providers
                    .iter_mut()
                    .find(|provider| provider.kind == "github")
                {
                    github.auth.accounts = Some(gh_accounts);
                    let account = Box::pin(self.pr_driver.publish_account(&target_cwd))
                        .await
                        .ok();
                    github.publish_auth = Some(goat2_contracts::ProviderAuth {
                        status: if account.is_some() {
                            goat2_contracts::ForgeAuthStatus::Authenticated
                        } else {
                            goat2_contracts::ForgeAuthStatus::KnownUnknown
                        },
                        account,
                        host: Some("github.com".into()),
                        detail: None,
                        accounts: None,
                    });
                }
                Ok(providers)
            }
            Ok(_) => Err(ForgeHostError::Failed(
                "unexpected forge provider response".to_owned(),
            )),
            Err(err) => Err(err.into()),
        }
    }

    pub async fn pull_request_list(
        &self,
        input: PullRequestListInput,
    ) -> Result<goat2_contracts::PullRequestListResult, PullRequestListError> {
        let PullRequestListInput {
            cwd,
            host,
            repository,
            query,
            author,
            draft,
            review,
            checks,
            labels,
            state,
            involvement,
            limit,
            cursor,
        } = input;
        let (host, repository) = match (host, repository) {
            (Some(host), Some(repository)) => (host, repository),
            (None, None) => {
                let remote = self
                    .git
                    .stdout(
                        "resolve origin",
                        &cwd,
                        &["config", "--local", "--get", "remote.origin.url"],
                    )
                    .await
                    .map_err(|err| {
                        if err.reason == GitFailureReason::NonZeroExit && err.exit_code == Some(1) {
                            ForgeError::NoRepository
                        } else {
                            ForgeError::Transport
                        }
                    })?;
                parse_origin(&remote).ok_or(ForgeError::NoRepository)?
            }
            _ => return Err(ForgeError::BadRequest.into()),
        };
        let service = self.service.as_ref().ok_or(ForgeError::Unavailable)?;
        let (source, _) = self
            .resolve_credential_source_typed(Some(&host), Some(repository.as_str()))
            .await
            .map_err(|error| {
                match error {
                    SourceFailure::Cli(
                        problem @ CliCredentialProblem::ChosenAccountUnavailable { .. },
                    ) => return PullRequestListError::ChosenAccount(problem.message()),
                    SourceFailure::Host(ForgeHostError::Unavailable(message))
                        if message == "forge credential unavailable"
                            || message == "forge credential store is unavailable" =>
                    {
                        ForgeError::Unavailable
                    }
                    SourceFailure::Host(_) => ForgeError::Unauthenticated,
                    SourceFailure::Cli(CliCredentialProblem::InvalidHost) => ForgeError::BadRequest,
                    SourceFailure::Cli(
                        CliCredentialProblem::GhMissing { .. }
                        | CliCredentialProblem::NotSignedIn { .. }
                        | CliCredentialProblem::Rejected { .. },
                    ) => ForgeError::Unauthenticated,
                    SourceFailure::Cli(CliCredentialProblem::Unreachable { .. }) => {
                        ForgeError::Transport
                    }
                    SourceFailure::Cli(CliCredentialProblem::Failed { .. }) => {
                        ForgeError::Unavailable
                    }
                    SourceFailure::Azure(
                        AzureCredentialProblem::NotApplicable
                        | AzureCredentialProblem::AzMissing { .. }
                        | AzureCredentialProblem::NotSignedIn { .. }
                        | AzureCredentialProblem::Rejected { .. },
                    ) => ForgeError::Unauthenticated,
                    SourceFailure::Azure(AzureCredentialProblem::Unreachable { .. }) => {
                        ForgeError::Transport
                    }
                    SourceFailure::Azure(AzureCredentialProblem::Failed { .. }) => {
                        ForgeError::Unavailable
                    }
                }
                .into()
            })?;
        let request = PullRequestListRef {
            cwd,
            host,
            repository,
            query,
            author,
            draft,
            review,
            checks,
            labels,
            state,
            involvement,
            limit,
            cursor,
        };
        match service
            .read_list_scoped(
                request,
                ExecutionContext {
                    execution: LOCAL_EXECUTION_CONTEXT.into(),
                    operation: ForgeOperation::PullRequestList,
                },
                source,
            )
            .await?
        {
            ForgeRead::List(page) => Ok(page),
            _ => Err(ForgeError::Transport.into()),
        }
    }

    /// Read one PR summary or full detail + checks through `ForgeService` (scoped or fake).
    pub async fn pull_request_activity(
        &self,
        cwd: PathBuf,
        pr: goat2_contracts::PullRequestRef,
    ) -> Result<super::protocol::PullRequestActivity, ForgeHostError> {
        if !cwd.is_absolute() {
            return Err(ForgeHostError::InvalidRequest(
                "cwd must be an absolute path.".to_owned(),
            ));
        }
        let service = self.service.as_ref().ok_or_else(|| {
            ForgeHostError::Disabled("forge service is not configured on this host".to_owned())
        })?;
        let request = PullRequestRef {
            cwd,
            host: pr.host,
            repository: pr.repository,
            number: pr.number,
        };
        let operation = ForgeOperation::PullRequestActivity;
        let read = if service.is_scoped() {
            let (source, _) = self
                .resolve_credential_source(Some(&request.host), Some(request.repository.as_str()))
                .await?;
            service
                .read_fresh_scoped(
                    request,
                    ExecutionContext {
                        execution: LOCAL_EXECUTION_CONTEXT.to_owned(),
                        operation,
                    },
                    source,
                )
                .await
        } else {
            service.read_fresh(request, operation).await
        };
        match read {
            Ok(ForgeRead::Activity(activity)) => Ok(activity),
            Ok(_) => Err(ForgeHostError::Failed(
                "unexpected forge activity response".to_owned(),
            )),
            Err(err) => Err(err.into()),
        }
    }

    /// Read one PR summary or full detail + checks through `ForgeService` (scoped or fake).
    pub async fn pull_request_get(
        &self,
        cwd: PathBuf,
        pr: goat2_contracts::PullRequestRef,
        include_detail: bool,
        refresh: bool,
    ) -> Result<(PullRequestSummary, Option<PullRequestDetail>), ForgeHostError> {
        if !cwd.is_absolute() {
            return Err(ForgeHostError::InvalidRequest(
                "cwd must be an absolute path.".to_owned(),
            ));
        }
        let Some(service) = &self.service else {
            return Err(ForgeHostError::Disabled(
                "forge service is not configured on this host".to_owned(),
            ));
        };
        let request = PullRequestRef {
            cwd,
            host: pr.host,
            repository: pr.repository,
            number: pr.number,
        };
        if service.is_scoped() {
            let (source, _) = self
                .resolve_credential_source(Some(&request.host), Some(request.repository.as_str()))
                .await?;
            let operation = if include_detail {
                ForgeOperation::PullRequestDetail
            } else {
                ForgeOperation::PullRequestSummary
            };
            let ctx = ExecutionContext {
                execution: LOCAL_EXECUTION_CONTEXT.to_owned(),
                operation,
            };
            if refresh {
                service.invalidate(&request);
                match service.read_fresh_scoped(request, ctx, source).await {
                    Ok(ForgeRead::Detail(d)) => {
                        let detail: PullRequestDetail = d.into();
                        let summary = detail.summary.clone();
                        Ok((summary, Some(detail)))
                    }
                    Ok(ForgeRead::DetailWithAssignees(d)) => {
                        let detail: PullRequestDetail = (*d).into();
                        let summary = detail.summary.clone();
                        Ok((summary, Some(detail)))
                    }
                    Ok(ForgeRead::Summary(s)) => Ok((s, None)),
                    Ok(_) => Err(ForgeHostError::Failed(
                        "unexpected forge response".to_owned(),
                    )),
                    Err(err) => Err(err.into()),
                }
            } else {
                let id = service.open_scoped_surface(request, ctx, source)?;
                let res = if include_detail {
                    service.read_contract_detail(id).await.map(|detail| {
                        let summary = detail.summary.clone();
                        (summary, Some(detail))
                    })
                } else {
                    service.read(id).await.map(|s| (s, None))
                };
                service.close_surface(id);
                res.map_err(Into::into)
            }
        } else if include_detail {
            let detail: PullRequestDetail = if refresh {
                service.invalidate(&request);
                match service
                    .read_fresh(request.clone(), ForgeOperation::PullRequestDetail)
                    .await
                {
                    Ok(ForgeRead::Detail(d)) => d.into(),
                    Ok(ForgeRead::DetailWithAssignees(d)) => (*d).into(),
                    Ok(_) => {
                        return Err(ForgeHostError::Failed(
                            "unexpected forge detail response".to_owned(),
                        ));
                    }
                    Err(err) => return Err(err.into()),
                }
            } else {
                let lease = self.open_pr_surface(request).await?;
                lease.read_detail().await?
            };
            let summary = detail.summary.clone();
            Ok((summary, Some(detail)))
        } else {
            let summary = if refresh {
                service.invalidate(&request);
                match service
                    .read_fresh(request, ForgeOperation::PullRequestSummary)
                    .await
                {
                    Ok(ForgeRead::Summary(s)) => s,
                    Ok(_) => {
                        return Err(ForgeHostError::Failed(
                            "unexpected forge summary response".to_owned(),
                        ));
                    }
                    Err(err) => return Err(err.into()),
                }
            } else {
                let id = service.open_surface(request);
                let res = service.read(id).await;
                service.close_surface(id);
                res?
            };
            Ok((summary, None))
        }
    }

    /// Read a thread's linked PR(s) (for the PR chip and multi-PR list), optionally discovering or
    /// refreshing them in place without overwriting siblings.
    pub async fn thread_pull_request(
        &self,
        thread_id: &ThreadId,
        thread_cwd: Option<PathBuf>,
        refresh: bool,
    ) -> Result<ThreadPullRequestStatus, ForgeHostError> {
        let mut linked = self.linked_thread_prs(thread_id);
        if refresh
            && let Some(cwd) = thread_cwd.as_deref()
            && let Ok(status) = read_git_status(&self.git, cwd).await
            && status.is_repo
            && status.has_upstream
            && let Some(branch) = status.ref_name.as_deref()
            && (linked.is_empty()
                || linked
                    .iter()
                    .any(|l| l.summary.head_branch == branch || l.summary.base_branch == branch))
        {
            self.invalidate_discovery_cache(cwd, Some(branch));
            if let Ok(discovered) = self.discover_open_prs_cached(cwd, branch).await
                && !discovered.is_empty()
            {
                let touched = self.link_discovered_prs(thread_id, cwd, discovered, None);
                if !touched.is_empty() {
                    linked = self.linked_thread_prs(thread_id);
                }
            }
        }
        if linked.is_empty() {
            return Ok(ThreadPullRequestStatus {
                pull_request: None,
                detail: None,
                pull_requests: None,
            });
        }
        if self.service.is_some() {
            // Only the primary (newest open) pull request's detail is shown, so only it is read in
            // full; the others go through the batched fingerprint, and merged or closed ones are
            // kept as linked (linked_refresh.rs).
            // With no open one, the newest linked PR is shown; its detail is read only on an
            // explicit refresh (a merged or closed PR does not change).
            let primary = linked
                .iter()
                .rposition(|entry| entry.summary.state == PullRequestState::Open)
                .or_else(|| refresh.then(|| linked.len() - 1));
            let others: Vec<_> = linked
                .iter()
                .enumerate()
                .filter(|(index, _)| Some(*index) != primary)
                .map(|(_, entry)| (entry.cwd.clone(), entry.summary.clone()))
                .collect();
            let primary_read = async {
                match primary.map(|index| &linked[index]) {
                    Some(entry) => {
                        let pr_ref = goat2_contracts::PullRequestRef {
                            host: entry.summary.host.clone(),
                            repository: entry.summary.repository.clone(),
                            number: entry.summary.number,
                        };
                        Some(
                            self.pull_request_get(entry.cwd.clone(), pr_ref, true, refresh)
                                .await,
                        )
                    }
                    None => None,
                }
            };
            // One after the other: together they would exceed THREAD_PR_FETCH_CONCURRENCY.
            let others = self
                .refresh_linked_summaries(thread_id, others, refresh)
                .await;
            let mut primary_read = primary_read.await;
            let mut others = others.into_iter();
            let fetched: Vec<_> = linked
                .into_iter()
                .enumerate()
                .map(|(index, entry)| {
                    let result = if Some(index) == primary {
                        primary_read.take().expect("primary read")
                    } else {
                        match others.next().expect("linked refresh per entry") {
                            LinkedRefresh::Kept(summary) => Ok((summary, None)),
                            LinkedRefresh::Read(result) => result.map(|summary| (summary, None)),
                        }
                    };
                    (entry, result)
                })
                .collect();

            let mut refreshed: Vec<(PullRequestSummary, Option<PullRequestDetail>)> =
                Vec::with_capacity(fetched.len());
            let mut updates: Vec<(PathBuf, PullRequestSummary)> = Vec::new();
            for (entry, result) in fetched {
                match result {
                    Ok((summary, detail)) => {
                        if summary != entry.summary {
                            updates.push((entry.cwd, summary.clone()));
                        }
                        refreshed.push((summary, detail));
                    }
                    Err(ForgeHostError::Unavailable(_) | ForgeHostError::RateLimited { .. }) => {
                        // Fall back to the cached linked summary if forge helper/credential is
                        // unavailable or the forge is paused for quota (one note per pause, not per PR).
                        refreshed.push((entry.summary, None));
                    }
                    Err(err) => {
                        // Never let one stale/deleted/unreachable linked PR discard sibling updates
                        // or fail the thread's multi-PR answer; fall back to its cached summary.
                        tracing::warn!(
                            thread_id = %thread_id,
                            pr_number = entry.summary.number.get(),
                            error = %err,
                            "linked PR refresh failed; keeping cached summary"
                        );
                        refreshed.push((entry.summary, None));
                    }
                }
            }
            if !updates.is_empty() {
                let changed = match self.mutate_thread_prs(|map| {
                    let mut dirty = false;
                    if let Some(entries) = map.get_mut(thread_id) {
                        for (cwd, summary) in updates {
                            let key =
                                pr_identity_key(&summary.host, &summary.repository, summary.number);
                            if let Some(slot) = entries
                                .iter_mut()
                                .find(|l| !l.dismissed && l.identity_key() == key)
                            {
                                slot.cwd = cwd;
                                slot.summary = summary;
                                dirty = true;
                            }
                        }
                    }
                    (dirty, dirty)
                }) {
                    Ok(dirty) => dirty,
                    Err(err) => {
                        tracing::warn!(error = %err, "failed to persist refreshed PR summaries");
                        false
                    }
                };
                if changed {
                    self.bump_refresh_epoch();
                }
            }
            // Drop any PR that was concurrently unlinked or forgotten while refresh was awaiting.
            let visible_keys: std::collections::HashSet<(String, String, NonZeroU32)> = self
                .linked_thread_prs(thread_id)
                .into_iter()
                .map(|l| l.identity_key())
                .collect();
            refreshed.retain(|(summary, _)| {
                visible_keys.contains(&pr_identity_key(
                    &summary.host,
                    &summary.repository,
                    summary.number,
                ))
            });
            if refreshed.is_empty() {
                return Ok(ThreadPullRequestStatus {
                    pull_request: None,
                    detail: None,
                    pull_requests: None,
                });
            }
            let primary_idx = refreshed
                .iter()
                .rposition(|(summary, _)| summary.state == PullRequestState::Open)
                .unwrap_or(refreshed.len() - 1);
            let primary_summary = refreshed[primary_idx].0.clone();
            let primary_detail = refreshed[primary_idx].1.clone();
            let pull_requests: Vec<PullRequestSummary> =
                refreshed.into_iter().map(|(summary, _)| summary).collect();
            return Ok(ThreadPullRequestStatus {
                pull_request: Some(primary_summary),
                detail: primary_detail,
                pull_requests: Some(pull_requests),
            });
        }
        let linked = self.linked_thread_prs(thread_id);
        if linked.is_empty() {
            return Ok(ThreadPullRequestStatus {
                pull_request: None,
                detail: None,
                pull_requests: None,
            });
        }
        let primary = primary_linked_pr(&linked)
            .expect("linked is non-empty")
            .summary
            .clone();
        let pull_requests: Vec<PullRequestSummary> =
            linked.into_iter().map(|l| l.summary).collect();
        Ok(ThreadPullRequestStatus {
            pull_request: Some(primary),
            detail: None,
            pull_requests: Some(pull_requests),
        })
    }

    /// Open a visibility lease on `request` for `subscribe_pull_request` (handles both scoped
    /// production `ForgeService` and fake test `ForgeService` without panicking).
    pub async fn open_pr_surface(
        &self,
        request: PullRequestRef,
    ) -> Result<PrSurfaceLease, ForgeHostError> {
        let Some(service) = &self.service else {
            return Err(ForgeHostError::Disabled(
                "forge service is not configured on this host".to_owned(),
            ));
        };
        let surface_id = if service.is_scoped() {
            let (source, _) = self
                .resolve_credential_source(Some(&request.host), Some(request.repository.as_str()))
                .await?;
            service.open_scoped_surface(
                request.clone(),
                ExecutionContext {
                    execution: LOCAL_EXECUTION_CONTEXT.to_owned(),
                    operation: ForgeOperation::PullRequestDetail,
                },
                source,
            )?
        } else {
            service.open_surface(request.clone())
        };
        self.active_surfaces.fetch_add(1, Ordering::SeqCst);
        Ok(PrSurfaceLease {
            service: Some(service.clone()),
            surface_id: Some(surface_id),
            active_surfaces: self.active_surfaces.clone(),
            request,
        })
    }
}

/// Optional production `HelperConfig` from `GOAT2_FORGE_HELPER_NODE` + `GOAT2_FORGE_HELPER_ENTRY`
/// (+ optional `GOAT2_FORGE_HELPER_RUN_AS_NODE=1` for bundled Electron binaries).
/// Without `GOAT2_FORGE_HELPER_ENTRY` (a headless install: nothing sets it) the helper and Node the
/// server archive ships beside the host are used (`forge-helper/dist/main.js`, `node/bin/node`); nothing
/// else is guessed, so a host with neither stays without a forge helper.
fn default_helper_config() -> Option<HelperConfig> {
    helper_config_from_vars(
        std::env::var_os("GOAT2_FORGE_HELPER_NODE"),
        std::env::var_os("GOAT2_FORGE_HELPER_ENTRY"),
        std::env::var_os("GOAT2_FORGE_HELPER_RUN_AS_NODE"),
        goat2_engine_api::process::current_exe_dir().as_deref(),
    )
}

/// The production helper config with the host's credential context folder in its v1 settings: a
/// read sent from that folder (credential_context_cwd) names its pull request by URL, and the
/// helper reads it from the URL's own destination instead of looking for a checkout there. A data
/// folder that is not UTF-8 is left out, and such reads keep needing a checkout.
fn helper_config_with_credential_context(mut cfg: HelperConfig, data_dir: &Path) -> HelperConfig {
    if let (Some(init), Some(folder)) = (cfg.initialize.as_object_mut(), data_dir.to_str()) {
        let settings = init.entry("settings").or_insert_with(|| json!({}));
        if let Some(settings) = settings.as_object_mut() {
            settings.insert("credentialContext".to_owned(), json!(folder));
        }
    }
    cfg
}

/// V8 old-space ceiling of the forge helper, one process per machine (PERF-P1-04). Idle it holds about 10 MB of
/// heap; pull request lists, details and patches pass through it. Past the ceiling it dies with V8's
/// out-of-memory error and the supervisor starts it again.
const FORGE_HELPER_HEAP_MB: u32 = 512;

fn helper_config_from_vars(
    node: Option<std::ffi::OsString>,
    entry: Option<std::ffi::OsString>,
    run_as_node: Option<std::ffi::OsString>,
    exe_dir: Option<&Path>,
) -> Option<HelperConfig> {
    let node = node.filter(|v| !v.is_empty()).map(PathBuf::from);
    let (program, entry) = match entry.filter(|v| !v.is_empty()) {
        Some(entry) => (node?, entry),
        None => {
            let dir = exe_dir?;
            let entry = goat2_engine_api::process::bundled_helper_entry(dir, "forge-helper")?;
            let program = node.or_else(|| goat2_engine_api::process::bundled_node(dir))?;
            (program, entry.into_os_string())
        }
    };
    if !program.is_absolute() {
        return None;
    }
    Some(HelperConfig {
        program,
        args: vec![
            goat2_engine_api::process::node_heap_limit_arg(FORGE_HELPER_HEAP_MB),
            entry,
        ],
        initialize: json!({ "protocol": 1, "driver": "v1" }),
        timeout: Duration::from_secs(30),
        initialization_timeout: Some(Duration::from_secs(30)),
        run_as_node: run_as_node.is_some_and(|v| v == "1"),
    })
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PersistedThreadPrs {
    Many(Vec<LinkedPullRequest>),
    One(Box<LinkedPullRequest>),
}

fn load_thread_prs(data_dir: &Path) -> HashMap<ThreadId, Vec<LinkedPullRequest>> {
    let path = data_dir.join(THREAD_PRS_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    let Ok(raw) = serde_json::from_str::<HashMap<ThreadId, PersistedThreadPrs>>(&text) else {
        return HashMap::new();
    };
    let mut loaded = HashMap::with_capacity(raw.len());
    for (tid, entry) in raw {
        let items = match entry {
            PersistedThreadPrs::Many(list) => list,
            PersistedThreadPrs::One(single) => vec![*single],
        };
        let mut deduped: Vec<LinkedPullRequest> = Vec::with_capacity(items.len());
        for item in items {
            let key = item.identity_key();
            if let Some(existing) = deduped.iter_mut().find(|l| l.identity_key() == key) {
                *existing = item;
            } else {
                deduped.push(item);
            }
        }
        if !deduped.is_empty() {
            loaded.insert(tid, deduped);
        }
    }
    loaded
}

static THREAD_PRS_SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

fn save_thread_prs(
    data_dir: &Path,
    map: &HashMap<ThreadId, Vec<LinkedPullRequest>>,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(map)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(THREAD_PRS_FILE);
    let seq = THREAD_PRS_SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = data_dir.join(format!(
        "{THREAD_PRS_FILE}.tmp.{}.{seq}",
        std::process::id()
    ));
    if let Err(err) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Classify `gh` CLI stderr into fixed, secret-free errors (never leaks raw stderr to wire).
fn classify_gh_stderr(raw_stderr: &str) -> GitActionError {
    // Redact before inspection so even diagnostics never hold raw secrets.
    let redacted = crate::worktree::redact::redact_log_text(raw_stderr).to_ascii_lowercase();
    if redacted.contains("not logged")
        || redacted.contains("gh auth login")
        || redacted.contains("authentication")
        || redacted.contains("unauthorized")
        || redacted.contains("401")
    {
        return GitActionError::Precondition(
            "Forge provider is not authenticated. Sign in with `gh auth login` first.".to_owned(),
        );
    }
    if redacted.contains("rate limit") || redacted.contains("429") {
        return GitActionError::ForgeFailed("Forge rate limit reached.".to_owned());
    }
    if redacted.contains("already exists") {
        return GitActionError::ForgeFailed(
            "A pull request for this branch already exists.".to_owned(),
        );
    }
    if redacted.contains("not found") || redacted.contains("could not resolve") {
        return GitActionError::ForgeFailed("Pull request or repository not found.".to_owned());
    }
    GitActionError::ForgeFailed("Forge CLI request failed.".to_owned())
}

/// Production GitHub CLI PR driver (`gh pr list` / `gh pr create`), running with an allowlisted
/// environment (never inheriting host tokens/secrets), bounded output, and fixed sanitized errors.
#[derive(Debug, Clone)]
pub struct GhCliPrDriver {
    program: PathBuf,
    credentials: Option<Arc<CliCredentials>>,
}

impl Default for GhCliPrDriver {
    fn default() -> Self {
        Self {
            program: PathBuf::from("gh"),
            credentials: None,
        }
    }
}

impl GhCliPrDriver {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            credentials: None,
        }
    }

    pub fn with_credentials(program: impl Into<PathBuf>, credentials: Arc<CliCredentials>) -> Self {
        Self {
            program: program.into(),
            credentials: Some(credentials),
        }
    }

    async fn run_gh(
        &self,
        cwd: &Path,
        args: &[&str],
        stdin_body: Option<&str>,
    ) -> Result<String, GitActionError> {
        let output = self.capture_gh(cwd, args, stdin_body).await?;
        if !output.success {
            return Err(classify_gh_stderr(&String::from_utf8_lossy(&output.stderr)));
        }
        String::from_utf8(output.stdout)
            .map_err(|_| GitActionError::ForgeFailed("Forge CLI output was invalid.".into()))
    }

    async fn capture_gh(
        &self,
        cwd: &Path,
        args: &[&str],
        stdin_body: Option<&str>,
    ) -> Result<GhProcessOutput, GitActionError> {
        let binding = if let Some(cli) = &self.credentials
            && cli.has_account_choices()
        {
            let target = if args.starts_with(&["repo", "create"]) {
                "github.com".to_owned()
            } else if let Some(pos) = args.iter().position(|arg| *arg == "--hostname") {
                args.get(pos + 1)
                    .ok_or_else(|| {
                        GitActionError::Unavailable("Could not determine the GitHub host.".into())
                    })?
                    .to_string()
            } else if let Some(pos) = args.iter().position(|arg| *arg == "--repo") {
                args.get(pos + 1)
                    .and_then(|repo| repo.split('/').next())
                    .filter(|host| !host.is_empty())
                    .ok_or_else(|| {
                        GitActionError::Unavailable("Could not determine the GitHub host.".into())
                    })?
                    .to_owned()
            } else {
                let remote = Git::default().stdout("forge.action_origin", cwd, &["config", "--local", "--get", "remote.origin.url"]).await.map_err(|_| GitActionError::Unavailable("Could not determine the GitHub host for the selected account. Check the repository origin.".into()))?;
                parse_origin(&remote).map(|(host, _)| host).ok_or_else(|| GitActionError::Unavailable("Could not determine the GitHub host for the selected account. Check the repository origin.".into()))?
            };
            cli.selected_snapshot(&target)
                .await
                .map_err(|problem| GitActionError::Unavailable(problem.message()))?
                .map(|snapshot| (target, snapshot))
        } else {
            None
        };
        // env_clear changes the child's PATH, and std then forks for a bare name such as the default
        // `gh`: resolve it against the PATH the child gets (goat2_engine_api::path_env::resolve_program).
        let child_path = GH_ENV_ALLOWLIST
            .contains(&"PATH")
            .then(|| std::env::var_os("PATH"))
            .flatten();
        let program = goat2_engine_api::path_env::resolve_program(
            &self.program,
            child_path.as_deref(),
            Some(cwd),
        )
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                GitActionError::Unavailable("GitHub CLI (gh) is not installed.".to_owned())
            } else {
                GitActionError::Unavailable("Forge CLI could not be started.".to_owned())
            }
        })?;
        let mut cmd = Command::new(program);
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        cmd.no_console_window();
        // Clear ambient host environment completely; forward only the non-secret allowlist.
        cmd.env_clear();
        for key in GH_ENV_ALLOWLIST {
            if let Some(val) = std::env::var_os(key) {
                cmd.env(key, val);
            }
        }
        if args.starts_with(&["repo", "create"]) {
            cmd.env("GH_HOST", "github.com");
        }
        if let Some((host, snapshot)) = &binding {
            let secret = snapshot.value().ok_or_else(|| {
                GitActionError::Unavailable("GitHub CLI credential unavailable.".into())
            })?;
            if super::cli_credentials::uses_gh_token(host) {
                cmd.env("GH_TOKEN", secret.expose());
            } else {
                cmd.env("GH_HOST", host);
                cmd.env("GH_ENTERPRISE_TOKEN", secret.expose());
            }
        }
        cmd.args(args)
            .current_dir(cwd)
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1")
            .stdin(if stdin_body.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
        let mut child =
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    GitActionError::Unavailable("GitHub CLI (gh) is not installed.".to_owned())
                } else {
                    GitActionError::Unavailable("Forge CLI could not be started.".to_owned())
                }
            })?;
        let mut guard = GroupGuard::new(child.id());
        if let (Some(body), Some(mut stdin)) = (stdin_body, child.stdin.take()) {
            let owned = body.to_owned();
            tokio::spawn(async move {
                let _ = stdin.write_all(owned.as_bytes()).await;
            });
        }
        let mut stdout = child.stdout.take().expect("piped stdout");
        let mut stderr = child.stderr.take().expect("piped stderr");
        let mut read_out = tokio::spawn(async move {
            let mut buf = Vec::new();
            (&mut stdout)
                .take(GH_OUTPUT_CAP as u64)
                .read_to_end(&mut buf)
                .await?;
            Ok::<_, std::io::Error>(buf)
        });
        let mut read_err = tokio::spawn(async move {
            let mut buf = Vec::new();
            (&mut stderr).take(64 * 1024).read_to_end(&mut buf).await?;
            Ok::<_, std::io::Error>(buf)
        });
        let status = match tokio::time::timeout(GH_CLI_TIMEOUT, child.wait()).await {
            Ok(Ok(status)) => {
                guard.disarm();
                status
            }
            Ok(Err(_)) => {
                guard.kill();
                return Err(GitActionError::ForgeFailed(
                    "Forge CLI command failed.".to_owned(),
                ));
            }
            Err(_) => {
                guard.kill();
                let _ = child.kill().await;
                return Err(GitActionError::ForgeFailed(
                    "Forge CLI command timed out.".to_owned(),
                ));
            }
        };
        let readings = tokio::time::timeout(GH_CLI_TIMEOUT, async {
            ((&mut read_out).await, (&mut read_err).await)
        })
        .await;
        let (out_bytes, err_bytes) = match readings {
            Ok((Ok(Ok(out)), Ok(Ok(err)))) => (out, err),
            _ => {
                read_out.abort();
                read_err.abort();
                return Err(GitActionError::ForgeFailed(
                    "Forge CLI output could not be read completely.".into(),
                ));
            }
        };
        if out_bytes.len() >= GH_OUTPUT_CAP || err_bytes.len() >= 64 * 1024 {
            return Err(GitActionError::ForgeFailed(
                "Forge CLI output exceeded its limit.".into(),
            ));
        }
        Ok(GhProcessOutput {
            success: status.success(),
            exit_code: status.code(),
            stdout: out_bytes,
            stderr: err_bytes,
        })
    }
    async fn github_repository_for_remote(
        &self,
        cwd: &Path,
        remote: &str,
        push: bool,
    ) -> Result<String, GitActionError> {
        let args = if push {
            vec!["remote", "get-url", "--push", "--all", "--", remote]
        } else {
            vec!["remote", "get-url", "--", remote]
        };
        let url = Git::default()
            .stdout("forge.pr_remote_url", cwd, &args)
            .await
            .map_err(|_| {
                GitActionError::Precondition("Could not resolve the PR base remote.".into())
            })?;
        let mut urls = url.lines();
        let first = urls.next().unwrap_or("");
        if urls.next().is_some() {
            return Err(GitActionError::Precondition(
                "A PR head remote must have exactly one push URL.".into(),
            ));
        }
        let (host, repository) = parse_origin(first).ok_or_else(|| {
            GitActionError::Precondition(
                "The PR base remote is not a supported GitHub repository URL.".into(),
            )
        })?;
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
            || !repository
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
        {
            return Err(GitActionError::Precondition(
                "The PR remote has an invalid GitHub repository identity.".into(),
            ));
        }
        Ok(format!("{host}/{repository}"))
    }

    fn github_head_selector(
        base: &str,
        head: &str,
        branch: &str,
    ) -> Result<String, GitActionError> {
        if base == head {
            return Ok(branch.to_owned());
        }
        let mut base_parts = base.split('/');
        let mut head_parts = head.split('/');
        let (Some(base_host), Some(_), Some(base_name), None) = (
            base_parts.next(),
            base_parts.next(),
            base_parts.next(),
            base_parts.next(),
        ) else {
            return Err(GitActionError::Precondition(
                "Could not identify the PR base repository.".into(),
            ));
        };
        let (Some(head_host), Some(owner), Some(head_name), None) = (
            head_parts.next(),
            head_parts.next(),
            head_parts.next(),
            head_parts.next(),
        ) else {
            return Err(GitActionError::Precondition(
                "Could not identify the PR head repository.".into(),
            ));
        };
        if base_host != head_host || base_name != head_name {
            return Err(GitActionError::Precondition("The pushed head repository cannot be addressed as a fork of the selected base repository.".into()));
        }
        Ok(format!("{owner}:{branch}"))
    }

    async fn list_open_prs(
        &self,
        cwd: &Path,
        head_branch: &str,
        limit: &str,
        repository: Option<&str>,
        expected_head: Option<&str>,
    ) -> Result<Vec<PullRequestSummary>, GitActionError> {
        if head_branch.is_empty() || head_branch.starts_with('-') {
            return Err(GitActionError::InvalidRequest(
                "Invalid head branch name.".to_owned(),
            ));
        }
        let fields = if expected_head.is_some() {
            "number,title,url,state,isDraft,headRefName,baseRefName,updatedAt,mergedAt,closedAt,headRepository,headRepositoryOwner"
        } else {
            "number,title,url,state,isDraft,headRefName,baseRefName,updatedAt,mergedAt,closedAt"
        };
        let mut args = vec![
            "pr",
            "list",
            "--head",
            head_branch,
            "--state",
            "open",
            "--limit",
            limit,
            "--json",
            fields,
        ];
        if let Some(repository) = repository {
            args.extend(["--repo", repository]);
        }
        let stdout = self.run_gh(cwd, &args, None).await?;
        let list: Vec<GhPrJson> = serde_json::from_str(&stdout).map_err(|_| {
            GitActionError::ForgeFailed("Failed to parse forge pull request response.".to_owned())
        })?;
        let synced_at = now_rfc3339();
        let full_page = expected_head.is_some() && list.len() >= 100;
        let mut results = Vec::with_capacity(list.len());
        for item in list {
            if let Some(expected) = expected_head {
                let owner = item
                    .head_repository_owner
                    .as_ref()
                    .map(|value| value.login.as_str());
                let name = item
                    .head_repository
                    .as_ref()
                    .map(|value| value.name.as_str());
                let (Some(owner), Some(name)) = (owner, name) else {
                    return Err(GitActionError::ForgeFailed(
                        "Forge did not identify a pull request head repository.".into(),
                    ));
                };
                let expected_path = expected.split_once('/').map(|(_, path)| path).unwrap_or("");
                if !format!("{owner}/{name}").eq_ignore_ascii_case(expected_path) {
                    continue;
                }
            }
            let (host, repo_name, parsed_number) =
                parse_pr_url_identity(&item.url).ok_or_else(|| {
                    GitActionError::ForgeFailed(
                        "Forge returned an invalid pull request URL.".to_owned(),
                    )
                })?;
            if repository
                .is_some_and(|target| !format!("{host}/{repo_name}").eq_ignore_ascii_case(target))
            {
                return Err(GitActionError::ForgeFailed(
                    "Forge returned a pull request from a different repository.".into(),
                ));
            }
            let number = NonZeroU32::new(item.number).unwrap_or(parsed_number);
            let merged_at = item.merged_at.filter(|s| !s.trim().is_empty());
            let closed_at = item.closed_at.filter(|s| !s.trim().is_empty());
            results.push(PullRequestSummary {
                host,
                repository: repo_name,
                number,
                url: item.url,
                state: gh_state(&item.state),
                title: item.title,
                head_branch: item.head_ref_name,
                base_branch: item.base_ref_name,
                is_draft: item.is_draft,
                updated_at: item.updated_at,
                synced_at: synced_at.clone(),
                author: None,
                additions: None,
                deletions: None,
                changed_files: None,
                review_decision: None,
                checks_state: None,
                mergeability: None,
                rebase_required: None,
                labels: None,
                viewer_review_requested: None,
                merged_at,
                closed_at,
            });
        }
        if full_page && results.is_empty() {
            return Err(GitActionError::Precondition("Too many pull requests matched the head branch; narrow the repository's open requests first.".into()));
        }
        Ok(results)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPrJson {
    number: u32,
    title: String,
    url: String,
    state: String,
    is_draft: bool,
    head_ref_name: String,
    base_ref_name: String,
    #[serde(default)]
    head_repository: Option<GhHeadRepository>,
    #[serde(default)]
    head_repository_owner: Option<GhHeadOwner>,
    updated_at: Option<String>,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    closed_at: Option<String>,
}

#[derive(Deserialize)]
struct GhHeadRepository {
    name: String,
}
#[derive(Deserialize)]
struct GhHeadOwner {
    login: String,
}

fn parse_pr_url_identity(raw_url: &str) -> Option<(String, String, NonZeroU32)> {
    let parsed = url::Url::parse(raw_url.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let host_with_port = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };
    let parts: Vec<&str> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
    if parts.len() >= 4 && (parts[2] == "pull" || parts[2] == "pulls") {
        let number = parts[3].parse::<u32>().ok().and_then(NonZeroU32::new)?;
        let repository = format!("{}/{}", parts[0], parts[1]);
        return Some((host_with_port, repository, number));
    }
    None
}

fn gh_state(state: &str) -> PullRequestState {
    match state.to_ascii_uppercase().as_str() {
        "OPEN" => PullRequestState::Open,
        "MERGED" => PullRequestState::Merged,
        "CLOSED" => PullRequestState::Closed,
        other => PullRequestState::Unknown(other.to_ascii_lowercase()),
    }
}

fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[async_trait]
impl ForgePrDriver for GhCliPrDriver {
    async fn lookup_published_repository(
        &self,
        cwd: &Path,
        repository: &str,
    ) -> Result<PublishRepositoryLookup, GitActionError> {
        let path = format!("repos/{repository}");
        let output = self
            .capture_gh(
                cwd,
                &[
                    "api",
                    "--hostname",
                    "github.com",
                    "--include",
                    &path,
                    "--jq",
                    "{full_name: .full_name, owner: .owner.login, visibility: .visibility, archived: .archived}",
                ],
                None,
            )
            .await?;
        parse_github_lookup_response(output)
    }
    async fn publish_account(&self, cwd: &Path) -> Result<String, GitActionError> {
        let output = self
            .run_gh(
                cwd,
                &["api", "--hostname", "github.com", "user", "--jq", ".login"],
                None,
            )
            .await?;
        let account = output.trim();
        if account.is_empty()
            || account.len() > 100
            || !account
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(GitActionError::ForgeFailed(
                "GitHub CLI returned an invalid account.".into(),
            ));
        }
        Ok(account.to_owned())
    }
    async fn check_publish_ready(&self, cwd: &Path) -> Result<(), GitActionError> {
        self.run_gh(
            cwd,
            &["auth", "status", "--hostname", "github.com", "--active"],
            None,
        )
        .await
        .map(|_| ())
    }
    async fn create_repository(
        &self,
        cwd: &Path,
        repository: &str,
        visibility: goat2_contracts::PublishVisibility,
    ) -> Result<goat2_contracts::PublishedRepository, GitActionError> {
        let flag = match visibility {
            goat2_contracts::PublishVisibility::Private => "--private",
            goat2_contracts::PublishVisibility::Public => "--public",
        };
        let output = self
            .run_gh(cwd, &["repo", "create", repository, flag], None)
            .await?;
        let expected = format!("https://github.com/{repository}");
        if !output.lines().any(|line| {
            line.trim()
                .trim_end_matches('/')
                .eq_ignore_ascii_case(&expected)
        }) {
            return Err(GitActionError::ForgeFailed("Repository may have been created, but its URL could not be verified. Check GitHub before retrying.".into()));
        }
        Ok(goat2_contracts::PublishedRepository {
            provider: "github".into(),
            name_with_owner: repository.into(),
            url: expected,
            ssh_url: format!("git@github.com:{repository}.git"),
        })
    }
    async fn check_ready(&self, cwd: &Path) -> Result<(), GitActionError> {
        self.run_gh(cwd, &["auth", "status"], None)
            .await
            .map(|_| ())
    }

    async fn find_open_pr(
        &self,
        cwd: &Path,
        head_branch: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        Ok(self
            .list_open_prs(cwd, head_branch, "1", None, None)
            .await?
            .into_iter()
            .next())
    }

    async fn find_open_pr_for_base(
        &self,
        cwd: &Path,
        head_branch: &str,
        base_remote: &str,
        head_remote: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        let repository = self
            .github_repository_for_remote(cwd, base_remote, false)
            .await?;
        let head_repository = self
            .github_repository_for_remote(cwd, head_remote, true)
            .await?;
        Self::github_head_selector(&repository, &head_repository, head_branch)?;
        Ok(self
            .list_open_prs(
                cwd,
                head_branch,
                "100",
                Some(&repository),
                Some(&head_repository),
            )
            .await?
            .into_iter()
            .next())
    }

    async fn find_open_prs(
        &self,
        cwd: &Path,
        head_branch: &str,
    ) -> Result<Vec<PullRequestSummary>, GitActionError> {
        self.list_open_prs(cwd, head_branch, GH_DISCOVER_OPEN_PRS_LIMIT, None, None)
            .await
    }

    async fn create_pr(
        &self,
        cwd: &Path,
        input: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        let target_repository = self
            .github_repository_for_remote(cwd, &input.base_remote, false)
            .await?;
        let head_repository = self
            .github_repository_for_remote(cwd, &input.head_remote, true)
            .await?;
        let head =
            Self::github_head_selector(&target_repository, &head_repository, &input.head_branch)?;
        let mut args = vec![
            "pr",
            "create",
            "--repo",
            target_repository.as_str(),
            "--base",
            input.base_branch.as_str(),
            "--head",
            head.as_str(),
            "--title",
            input.title.as_str(),
            "--body-file",
            "-",
        ];
        if input.draft {
            args.push("--draft");
        }
        let stdout = self.run_gh(cwd, &args, Some(input.body.as_str())).await?;
        if let Ok(Some(found)) = self
            .find_open_pr_for_base(
                cwd,
                &input.head_branch,
                &input.base_remote,
                &input.head_remote,
            )
            .await
        {
            return Ok(found);
        }
        let url_line = stdout
            .lines()
            .rev()
            .find(|line| line.trim().starts_with("http://") || line.trim().starts_with("https://"))
            .map(str::trim)
            .ok_or_else(|| {
                GitActionError::ForgeFailed(
                    "Pull request was created, but its URL could not be read.".to_owned(),
                )
            })?;
        let (host, repository, number) = parse_pr_url_identity(url_line).ok_or_else(|| {
            GitActionError::ForgeFailed(
                "Pull request was created, but its URL could not be parsed.".to_owned(),
            )
        })?;
        if !format!("{host}/{repository}").eq_ignore_ascii_case(&target_repository) {
            return Err(GitActionError::ForgeFailed("A pull request may have been created, but its URL names a different repository. Check GitHub before retrying.".into()));
        }
        Ok(PullRequestSummary {
            host,
            repository,
            number,
            url: url_line.to_owned(),
            state: PullRequestState::Open,
            title: input.title,
            head_branch: input.head_branch,
            base_branch: input.base_branch,
            is_draft: input.draft,
            updated_at: None,
            synced_at: now_rfc3339(),
            author: None,
            additions: None,
            deletions: None,
            changed_files: None,
            review_decision: None,
            checks_state: None,
            mergeability: None,
            rebase_required: None,
            labels: None,
            viewer_review_requested: None,
            merged_at: None,
            closed_at: None,
        })
    }
}

#[cfg(test)]
mod host_config_tests {
    use super::*;
    use std::ffi::OsString;

    #[cfg(unix)]
    async fn port_origin_action(choice: &str) -> Result<String, GitActionError> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let gh = dir.path().join("gh");
        std::fs::write(&gh, r#"#!/bin/sh
case "$1 $2" in
  'auth token') [ "$4" = 'enterprise.example:8443' ] && [ "$6" = bob ] && { printf 'tok-bob\n'; exit 0; }; exit 1;;
  'api --hostname') [ "$3" = 'enterprise.example:8443' ] && [ "$GH_HOST" = 'enterprise.example:8443' ] && [ "$GH_ENTERPRISE_TOKEN" = tok-bob ] && { printf 'bob\n'; exit 0; }; exit 1;;
  'pr create') [ "$GH_HOST" = 'enterprise.example:8443' ] && [ "$GH_ENTERPRISE_TOKEN" = tok-bob ] && { printf 'chosen\n'; exit 0; }; printf 'active\n'; exit 0;;
esac
exit 1
"#).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cli = CliCredentials::new(CliCredentialConfig {
            gh_program: Some(gh.clone()),
            env: Some(HashMap::from([
                ("PATH".into(), dir.path().as_os_str().to_owned()),
                ("HOME".into(), dir.path().as_os_str().to_owned()),
            ])),
            search_dirs: Some(vec![]),
            timeout: None,
        });
        let choice = choice.to_owned();
        cli.set_choices_getter(Arc::new(move || {
            HashMap::from([("enterprise.example:8443".into(), choice.clone())])
        }));
        assert!(
            goat2_host_testkit::git()
                .args(["init", "-q"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(
            goat2_host_testkit::git()
                .args([
                    "remote",
                    "add",
                    "origin",
                    "https://enterprise.example:8443/org/repo.git"
                ])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        GhCliPrDriver::with_credentials(gh, cli)
            .run_gh(dir.path(), &["pr", "create"], None)
            .await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn port_origin_uses_selected_account() {
        assert_eq!(port_origin_action("bob").await.unwrap().trim(), "chosen");
    }

    #[test]
    fn origin_host_keeps_a_web_port_and_drops_an_ssh_port() {
        let host = |remote: &str| parse_origin(remote).map(|(host, _)| host);
        assert_eq!(
            host("https://Enterprise.Example:8443/org/repo.git").as_deref(),
            Some("enterprise.example:8443")
        );
        assert_eq!(
            host("https://github.com:443/org/repo.git").as_deref(),
            Some("github.com")
        );
        assert_eq!(
            host("ssh://git@gitlab.example.com:2222/group/repo.git").as_deref(),
            Some("gitlab.example.com")
        );
        assert_eq!(
            host("ssh://git@ssh.github.com:443/org/repo.git").as_deref(),
            Some("ssh.github.com")
        );
        assert_eq!(
            host("git@github.com:org/repo.git").as_deref(),
            Some("github.com")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn port_origin_missing_account_fails_closed() {
        let error = port_origin_action("missing").await.unwrap_err().to_string();
        assert!(error.contains("missing") && error.contains("enterprise.example:8443"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn gh_actions_use_selected_token_and_fail_closed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let gh = dir.path().join("gh");
        let script = r#"#!/bin/sh
case "$1 $2" in
  'auth token') [ "$6" = bob ] && { printf 'tok-bob\n'; exit 0; }; exit 1;;
  'api --hostname') [ "$GH_TOKEN" = tok-bob ] && { printf 'bob\n'; exit 0; }; exit 1;;
  'repo create'|'pr create') [ "$GH_TOKEN" = tok-bob ] && { printf 'chosen\n'; exit 0; }; [ -z "$GH_TOKEN" ] && { printf 'active\n'; exit 0; }; exit 1;;
esac
exit 1
"#;
        std::fs::write(&gh, script).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cli = CliCredentials::new(CliCredentialConfig {
            gh_program: Some(gh.clone()),
            env: Some(HashMap::from([
                ("PATH".into(), dir.path().as_os_str().to_owned()),
                ("HOME".into(), dir.path().as_os_str().to_owned()),
            ])),
            search_dirs: Some(vec![]),
            timeout: None,
        });
        let choices = Arc::new(std::sync::Mutex::new(HashMap::from([(
            "github.com".to_owned(),
            "bob".to_owned(),
        )])));
        let shared = choices.clone();
        cli.set_choices_getter(Arc::new(move || shared.lock().unwrap().clone()));
        let driver = GhCliPrDriver::with_credentials(gh, cli);
        assert!(
            goat2_host_testkit::git()
                .args(["init", "-q"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(
            goat2_host_testkit::git()
                .args(["remote", "add", "origin", "https://github.com/org/repo.git"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            driver
                .run_gh(dir.path(), &["pr", "create"], None)
                .await
                .unwrap()
                .trim(),
            "chosen"
        );
        assert_eq!(
            driver
                .run_gh(dir.path(), &["repo", "create", "org/repo"], None)
                .await
                .unwrap()
                .trim(),
            "chosen"
        );
        choices
            .lock()
            .unwrap()
            .insert("github.com".into(), "missing".into());
        assert!(
            driver
                .run_gh(dir.path(), &["repo", "create", "org/repo"], None)
                .await
                .unwrap_err()
                .to_string()
                .contains("missing")
        );
        choices.lock().unwrap().clear();
        assert_eq!(
            driver
                .run_gh(dir.path(), &["repo", "create", "org/repo"], None)
                .await
                .unwrap()
                .trim(),
            "active"
        );
    }

    fn isolated_cli(env: &[(&str, &str)]) -> ForgeHostConfig {
        ForgeHostConfig {
            cli_credentials: Some(CliCredentialConfig {
                gh_program: None,
                env: Some(
                    env.iter()
                        .map(|(key, value)| ((*key).to_owned(), std::ffi::OsString::from(*value)))
                        .collect(),
                ),
                search_dirs: Some(Vec::new()),
                timeout: None,
            }),
            ..Default::default()
        }
    }

    async fn credential_error(host: &ForgeHost, name: &str) -> String {
        match host.resolve_credential_source(Some(name), None).await {
            Ok(_) => panic!("expected no credential for {name}"),
            Err(error) => error.to_string(),
        }
    }

    #[tokio::test]
    async fn gitlab_and_github_hosts_get_their_own_sign_in_hint() {
        let dir = tempfile::tempdir().unwrap();
        // No gh or glab anywhere: an empty PATH and no install folders.
        let host = ForgeHost::open(
            dir.path().to_owned(),
            Some(isolated_cli(&[
                ("PATH", "/nonexistent-goat-test-path"),
                ("GITLAB_HOST", "Git.Acme.Example"),
            ])),
            None,
        );
        for gitlab in ["gitlab.com", "git.acme.example"] {
            let error = credential_error(&host, gitlab).await;
            assert!(
                error.contains(&format!("glab auth login --hostname {gitlab}")),
                "{error}"
            );
            assert!(!error.contains("gh auth login"), "{error}");
        }
        let error = credential_error(&host, "github.com").await;
        assert!(error.contains("GitHub CLI (gh) was not found"), "{error}");
        assert!(
            !error.contains("glab auth login --hostname github.com"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn gitlab_host_cannot_claim_a_github_host() {
        let dir = tempfile::tempdir().unwrap();
        for (gitlab_host, github_host) in [
            ("github.com", "github.com"),
            ("tenant.ghe.com", "tenant.ghe.com"),
        ] {
            let host = ForgeHost::open(
                dir.path().to_owned(),
                Some(isolated_cli(&[
                    ("PATH", "/nonexistent-goat-test-path"),
                    ("GITLAB_HOST", gitlab_host),
                ])),
                None,
            );
            let error = credential_error(&host, github_host).await;
            assert!(!error.contains("glab auth login"), "{error}");
        }
    }

    #[test]
    fn github_lookup_accepts_only_a_complete_unambiguous_404() {
        let output = |success, stdout: &str, stderr: &str| GhProcessOutput {
            success,
            exit_code: Some(if success { 0 } else { 1 }),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        };
        let not_found = "HTTP/2.0 404 Not Found\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\"}";
        let mut killed = output(false, not_found, "gh: Not Found (HTTP 404)");
        killed.exit_code = None;
        assert!(parse_github_lookup_response(killed).is_err());
        assert!(matches!(
            parse_github_lookup_response(output(false, not_found, "gh: Not Found (HTTP 404)\n")),
            Ok(PublishRepositoryLookup::ConfirmedAbsent)
        ));
        for (success, body, error) in [
            (true, not_found, "gh: Not Found (HTTP 404)"),
            (false, not_found, "gh: rate limit (HTTP 429)"),
            (
                false,
                "HTTP/2.0 403 Forbidden\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\"}",
                "gh: Not Found (HTTP 404)",
            ),
            (
                false,
                "HTTP/2.0 404 Not Found\nContent-Type: application/json\r\n\r\n{broken",
                "gh: Not Found (HTTP 404)",
            ),
            (
                false,
                "HTTP/2.0 404 Not Found\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\",\"errors\":[{\"message\":\"rate limit\"}]}",
                "gh: Not Found (HTTP 404)",
            ),
            (
                false,
                "HTTP/2.0 404 Not Found\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\",\"status\":\"403\"}",
                "gh: Not Found (HTTP 404)",
            ),
            (
                false,
                "HTTP/2.0 404 Not Found\n\n{\"message\":\"Not Found\"}",
                "gh: Not Found (HTTP 404)",
            ),
            (false, "not an HTTP response", "gh: Not Found (HTTP 404)"),
            (
                false,
                "HTTP/2.0 404\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\"}",
                "gh: Not Found (HTTP 404)",
            ),
            (
                false,
                "HTTP/2.0 0404 Not Found\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\"}",
                "gh: Not Found (HTTP 404)",
            ),
            (
                false,
                "HTTP/2.0 404 Not Found\nContent-Type: text/plain\r\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\"}",
                "gh: Not Found (HTTP 404)",
            ),
            (
                false,
                "HTTP/2.0 404 Not Found\nContent-Type: invalid+json\r\n\r\n{\"message\":\"Not Found\"}",
                "gh: Not Found (HTTP 404)",
            ),
            (
                true,
                "HTTP/2.0 200 OK\nContent-Type: application/json\r\n\r\n{}",
                "",
            ),
        ] {
            assert!(parse_github_lookup_response(output(success, body, error)).is_err());
        }
        let existing = "HTTP/2.0 200 OK\nContent-Type: application/json\r\n\r\n{\"full_name\":\"owner/repo\",\"owner\":\"owner\",\"visibility\":\"public\",\"archived\":false}";
        assert!(
            matches!(parse_github_lookup_response(output(true, existing, "")), Ok(PublishRepositoryLookup::Existing { visibility: Some(value), archived: Some(false), .. }) if value == "public")
        );
        let partial = "HTTP/2.0 200 OK\nContent-Type: application/json\r\n\r\n{\"full_name\":\"owner/repo\",\"owner\":null,\"visibility\":\"public\",\"archived\":null}";
        assert!(
            matches!(parse_github_lookup_response(output(true, partial, "")), Ok(PublishRepositoryLookup::Existing { owner: None, visibility: Some(value), archived: None, .. }) if value == "public")
        );
    }

    #[test]
    fn existing_repository_error_shows_safe_state_even_when_it_differs() {
        let error = existing_publish_error(
            "owner/repo",
            Some("other/repo".into()),
            Some("other".into()),
            None,
            Some(true),
        )
        .to_string();
        assert!(error.contains("https://github.com/owner/repo"));
        assert!(error.contains("reported name: other/repo"));
        assert!(error.contains("owner: other"));
        assert!(error.contains("visibility: unknown"));
        assert!(error.contains("archived: yes"));
    }

    // goat2_server_full_archive: a headless install has no GOAT2_FORGE_HELPER_* variables; the forge helper and
    // Node the server archive ships beside goat2-host serve PR list, detail and watch.
    #[test]
    fn a_headless_install_uses_the_forge_helper_and_node_beside_the_host() {
        let dir = tempfile::tempdir().unwrap();
        assert!(helper_config_from_vars(None, None, None, Some(dir.path())).is_none());
        let entry = dir.path().join("forge-helper").join("dist").join("main.js");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, "// helper").unwrap();
        // The helper alone is not enough: the forge helper needs an absolute Node.
        assert!(helper_config_from_vars(None, None, None, Some(dir.path())).is_none());
        let node = if cfg!(windows) {
            dir.path().join("node").join("node.exe")
        } else {
            dir.path().join("node").join("bin").join("node")
        };
        std::fs::create_dir_all(node.parent().unwrap()).unwrap();
        std::fs::write(&node, "node").unwrap();
        let cfg = helper_config_from_vars(None, None, None, Some(dir.path()))
            .expect("bundled forge helper");
        assert_eq!(cfg.program, node);
        // PERF-P1-04: the heap ceiling goes before the entry.
        assert_eq!(
            cfg.args,
            vec![
                OsString::from("--max-old-space-size=512"),
                entry.into_os_string()
            ]
        );
        assert!(!cfg.run_as_node);
        // An explicit entry still needs its explicit Node (the desktop app sets both).
        assert!(
            helper_config_from_vars(
                None,
                Some(OsString::from("/app/forge-helper/dist/main.js")),
                None,
                Some(dir.path())
            )
            .is_none()
        );
    }

    // An explicit-URL read from a thread folder that is not on this host runs from the host's data
    // folder (credential_context_cwd); the helper must know that folder so it reads such a request
    // from the URL's own destination instead of looking for a checkout there.
    #[tokio::test]
    async fn the_production_helper_learns_the_host_credential_context_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (node, entry) = if cfg!(windows) {
            (r"C:\node\node.exe", r"C:\goat\forge-helper\main.js")
        } else {
            ("/opt/node/bin/node", "/opt/goat/forge-helper/main.js")
        };
        let cfg = helper_config_from_vars(
            Some(OsString::from(node)),
            Some(OsString::from(entry)),
            None,
            None,
        )
        .expect("helper config");
        let cfg = helper_config_with_credential_context(cfg, dir.path());
        assert_eq!(cfg.initialize["protocol"], json!(1));
        assert_eq!(cfg.initialize["driver"], json!("v1"));
        assert_eq!(
            cfg.initialize["settings"]["credentialContext"],
            json!(dir.path().to_str().unwrap()),
            "{}",
            cfg.initialize
        );
        let host = ForgeHost::open(
            dir.path().to_path_buf(),
            Some(ForgeHostConfig::default()),
            None,
        );
        assert_eq!(
            host.credential_context_cwd(Path::new("repo/x")).await,
            dir.path(),
            "reads from a foreign folder run from the folder the helper was told about"
        );
        let absent = dir.path().join("elsewhere").join("repo");
        assert_eq!(
            host.credential_context_cwd(&absent).await,
            dir.path(),
            "an absolute folder that does not exist here is another machine's"
        );
        let checkout = dir.path().join("checkout");
        std::fs::create_dir_all(&checkout).unwrap();
        assert_eq!(host.credential_context_cwd(&checkout).await, checkout);
    }

    #[test]
    fn helper_config_from_vars_parses_run_as_node_and_serves_forge() {
        let node_path = if cfg!(windows) {
            r"C:\Program Files\GOAT\GOAT.exe"
        } else {
            "/Applications/GOAT.app/Contents/MacOS/GOAT"
        };
        let entry_path = if cfg!(windows) {
            r"C:\Program Files\GOAT\resources\forge-helper.cjs"
        } else {
            "/Applications/GOAT.app/Contents/Resources/forge-helper.cjs"
        };

        // 1. With GOAT2_FORGE_HELPER_RUN_AS_NODE=1 -> run_as_node == true.
        let cfg_on = helper_config_from_vars(
            Some(OsString::from(node_path)),
            Some(OsString::from(entry_path)),
            Some(OsString::from("1")),
            None,
        )
        .expect("helper config with run_as_node=1");
        assert_eq!(cfg_on.program, PathBuf::from(node_path));
        // The packaged app's Electron as Node gets the heap ceiling too (its fuses turn NODE_OPTIONS off).
        assert_eq!(
            cfg_on.args,
            vec![
                OsString::from("--max-old-space-size=512"),
                OsString::from(entry_path)
            ]
        );
        assert!(cfg_on.run_as_node);

        // 2. With GOAT2_FORGE_HELPER_RUN_AS_NODE unset -> run_as_node == false.
        let cfg_off = helper_config_from_vars(
            Some(OsString::from(node_path)),
            Some(OsString::from(entry_path)),
            None,
            None,
        )
        .expect("helper config with run_as_node unset");
        assert!(!cfg_off.run_as_node);

        // 3. Relative program path or missing vars -> None.
        assert!(
            helper_config_from_vars(
                Some(OsString::from("node")),
                Some(OsString::from(entry_path)),
                Some(OsString::from("1")),
                None,
            )
            .is_none()
        );
        assert!(
            helper_config_from_vars(None, Some(OsString::from(entry_path)), None, None).is_none()
        );
        assert!(
            helper_config_from_vars(Some(OsString::from(node_path)), None, None, None).is_none()
        );

        // 4. ForgeHost constructed with this configured helper reports serves_forge() == true.
        let dir = tempfile::tempdir().unwrap();
        let host_explicit = ForgeHost::open(
            dir.path().to_path_buf(),
            Some(ForgeHostConfig {
                helper: Some(Arc::new(HelperBackend::new(cfg_on))),
                ..Default::default()
            }),
            None,
        );
        assert!(host_explicit.serves_forge());

        // 5. Explicit `Some(ForgeHostConfig::default())` stays unconfigured even if ambient
        // `GOAT2_FORGE_HELPER_*` vars are present in the enclosing GOAT 2 environment.
        let host_default = ForgeHost::open(
            dir.path().to_path_buf(),
            Some(ForgeHostConfig::default()),
            None,
        );
        assert!(!host_default.serves_forge());
    }

    #[cfg(unix)]
    thread_local! {
        static FORKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[cfg(unix)]
    unsafe extern "C" fn count_fork() {
        FORKS.with(|forks| forks.set(forks.get() + 1));
    }

    /// Forks made by the calling thread so far: `fork` runs `pthread_atfork` prepare handlers in
    /// the forking thread, `posix_spawn` never does.
    #[cfg(unix)]
    fn forks_on_this_thread() -> usize {
        static REGISTER: std::sync::Once = std::sync::Once::new();
        REGISTER.call_once(|| {
            // SAFETY: the handler only bumps a const-initialized thread-local counter.
            assert_eq!(
                unsafe { libc::pthread_atfork(Some(count_fork), None, None) },
                0
            );
        });
        FORKS.with(std::cell::Cell::get)
    }

    /// The PR driver clears the environment, and std forks for a bare program name once the
    /// child's PATH changed (macOS `_notify_fork_child`, backlog P1 "pre_exec forces fork+exec").
    /// The production default is the bare `gh`; before it was resolved this spawn forked once.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_bare_gh_name_is_resolved_without_fork() {
        let dir = tempfile::tempdir().unwrap();
        let before = forks_on_this_thread();
        let error = GhCliPrDriver::new("goat2-no-such-gh-cli")
            .run_gh(dir.path(), &["pr", "list"], None)
            .await
            .unwrap_err();
        assert_eq!(forks_on_this_thread(), before, "the gh spawn forked");
        assert!(
            matches!(&error, GitActionError::Unavailable(message) if message == "GitHub CLI (gh) is not installed."),
            "unexpected error: {error:?}"
        );
    }
}

#[cfg(test)]
#[path = "azure_wiring_tests.rs"]
mod azure_wiring_tests;
