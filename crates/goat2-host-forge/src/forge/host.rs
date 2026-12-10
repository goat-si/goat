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
use super::helper::{HelperBackend, HelperConfig};
use super::native::{NativeContext, RouterForgeBackend};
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
#[path = "template_reads.rs"]
mod template_reads;
pub use pr_search::PullRequestSearchInput;
#[path = "linked_refresh.rs"]
mod linked_refresh;
#[path = "pr_writes.rs"]
mod pr_writes;
pub use linked_refresh::{ForgeQuotaEntry, LinkedRefresh, LinkedRefreshRequest};
#[path = "spend_host.rs"]
mod spend_host;
pub use spend_host::ForgeSpend;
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

/// Repository identity whose fork parent was read from its authoritative host.
#[derive(Debug, Clone)]
pub struct VerifiedRepositoryParent {
    pub host: String,
    pub remote: String,
    pub repository: String,
    pub parent: Option<String>,
}

/// Host-wide forge coordinator owned by `core::Inner`.
pub struct ForgeHost {
    data_dir: PathBuf,
    service: Option<ForgeService>,
    /// Every credential-scoped forge call goes through this router (native providers by default,
    /// the forge helper only when `GOAT2_FORGE_NATIVE` keeps a provider on it; `native.rs`).
    router: Option<Arc<RouterForgeBackend>>,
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
    discovery_invalidated: broadcast::Sender<PathBuf>,
    pr_invalidated: broadcast::Sender<PullRequestRef>,
    pr_refresh_tx: watch::Sender<u64>,
    active_surfaces: Arc<AtomicUsize>,
    /// Linked pull requests' fingerprints as of their last summary read (linked_refresh.rs).
    linked_seen: Mutex<linked_refresh::LinkedSeen>,
    /// Recent watch fingerprints shared by the watch sweep and linked refreshes (pr_writes.rs).
    watch_fingerprints: Mutex<pr_writes::FingerprintCache>,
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
        // Test configs inject a helper (or a whole service) and never read GOAT2_FORGE_NATIVE, so an
        // isolated test host never inherits the running app's native selection.
        let (service, router) = match (cfg.service, cfg.helper) {
            (Some(svc), helper) => (
                Some(svc),
                helper.map(|helper| Arc::new(RouterForgeBackend::helper_only(helper))),
            ),
            (None, Some(helper)) => {
                let router = Arc::new(RouterForgeBackend::helper_only(helper));
                (
                    Some(ForgeService::with_credentials(router.clone())),
                    Some(router),
                )
            }
            (None, None) if allow_env_helper => {
                let context = NativeContext {
                    credential_context: Some(data_dir.clone()),
                    ..NativeContext::default()
                };
                // The helper is configured only when GOAT2_FORGE_NATIVE leaves a provider on it;
                // by default every provider is native and the host holds no forge helper at all.
                let router = RouterForgeBackend::from_env(
                    || {
                        default_helper_config()
                            .map(|cfg| helper_config_with_credential_context(cfg, &data_dir))
                            .map(|helper_cfg| Arc::new(HelperBackend::new(helper_cfg)))
                    },
                    &context,
                );
                if router.is_inert() {
                    (None, None)
                } else {
                    let router = Arc::new(router);
                    (
                        Some(ForgeService::with_credentials(router.clone())),
                        Some(router),
                    )
                }
            }
            (None, None) => (None, None),
        };
        let has_explicit_pr_driver = cfg.pr_driver.is_some();
        // The tea / Gitea environment login verifies its account through the router (the helper, or
        // the native Forgejo backend), so it exists only beside one (production) or when a test
        // injects it.
        let gitea_credentials = cfg.gitea_credentials.clone().or_else(|| {
            allow_env_helper
                .then_some(router.as_ref())
                .flatten()
                .map(|router| {
                    GiteaCredentials::new(GiteaCredentialConfig::default(), router.clone())
                })
        });
        let pr_driver = cfg.pr_driver.unwrap_or_else(|| {
            Arc::new(GhCliPrDriver {
                program: cfg
                    .gh_program
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("gh")),
                credentials: cli_credentials.clone(),
            })
        });
        let thread_prs = load_thread_prs(&data_dir);
        let (pr_invalidated, _) = broadcast::channel(INVALIDATE_CHANNEL_CAP);
        let (discovery_invalidated, _) = broadcast::channel(INVALIDATE_CHANNEL_CAP);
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
            router,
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
            discovery_invalidated,
            pr_invalidated,
            pr_refresh_tx,
            active_surfaces: Arc::new(AtomicUsize::new(0)),
            linked_seen: Mutex::new(HashMap::new()),
            watch_fingerprints: Mutex::new(Default::default()),
        })
    }
}

mod config;
mod discovery;
mod gh_cli;
mod git_ops;
mod origin;
mod pr_queries;
mod publish;
mod state;
mod thread_links;
mod thread_pr;
mod vcs_status;

pub use config::*;
pub use discovery::*;
pub use gh_cli::*;
pub(super) use origin::parse_origin;
use origin::*;
pub use thread_links::*;

#[cfg(test)]
mod host_config_tests;

// Every case drives a fake `gh` shell script, so the whole module is Unix-only.
#[cfg(all(test, unix))]
mod pr_base_provider_tests;

#[cfg(test)]
#[path = "azure_wiring_tests.rs"]
mod azure_wiring_tests;
