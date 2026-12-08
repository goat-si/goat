//! Forge host inputs, configuration, poll cadence, errors and helper process configuration.

use super::*;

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

/// Explicit allowlist of non-secret environment variables forwarded to the `gh` CLI fallback.
/// Never forwards `GOAT2_HOST_TOKEN`, `GOAT2_*`, `OPENAI_*`, `ANTHROPIC_*`, `GH_TOKEN`, or
/// other ambient secrets.
pub(in crate::forge) const GH_ENV_ALLOWLIST: [&str; 25] = [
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
    /// The `gh` program the default PR driver runs (`gh` on PATH when unset); tests point it at a fake.
    pub gh_program: Option<PathBuf>,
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
            .field("gh_program", &self.gh_program)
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
pub(super) enum SourceFailure {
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

/// Optional production `HelperConfig` from `GOAT2_FORGE_HELPER_NODE` + `GOAT2_FORGE_HELPER_ENTRY`
/// (+ optional `GOAT2_FORGE_HELPER_RUN_AS_NODE=1` for bundled Electron binaries).
/// Without `GOAT2_FORGE_HELPER_ENTRY` (a headless install: nothing sets it) the helper and Node the
/// server archive ships beside the host are used (`forge-helper/dist/main.js`, `node/bin/node`); nothing
/// else is guessed, so a host with neither stays without a forge helper.
pub(super) fn default_helper_config() -> Option<HelperConfig> {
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
pub(super) fn helper_config_with_credential_context(
    mut cfg: HelperConfig,
    data_dir: &Path,
) -> HelperConfig {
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
pub(super) const FORGE_HELPER_HEAP_MB: u32 = 512;

pub(super) fn helper_config_from_vars(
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
