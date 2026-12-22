use std::num::NonZeroU32;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use goat2_contracts::{PullRequestListResult, PullRequestState, PullRequestSummary};

use super::super::super::cli_credentials::CliCredentialConfig;
use super::super::super::credentials::{
    CredentialError, CredentialIdentity, CredentialMetadata, CredentialSnapshot, CredentialSource,
};
use super::super::super::git_actions::{CreatePrInput, ForgePrDriver, GitActionError};
use super::super::super::gitea_credentials::{
    GiteaAccountReader, GiteaCredentialConfig, GiteaCredentials,
};
use super::super::super::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeRead, ForgeService,
    PullRequestListRef, ScopedForgeBackend,
};
use super::super::{ForgeHost, ForgeHostConfig};
use super::gitea_remote;
use crate::secrets::SecretValue;

#[test]
fn gitea_remote_keeps_http_ports_and_refuses_subpaths() {
    assert_eq!(
        gitea_remote("http://Gitea.Local:3000/acme/web.git"),
        Some(("gitea.local:3000".into(), "acme/web".into()))
    );
    assert_eq!(
        gitea_remote("git@gitea.corp.test:acme/web.git"),
        Some(("gitea.corp.test".into(), "acme/web".into()))
    );
    assert_eq!(
        gitea_remote("ssh://git@gitea.corp.test:2222/acme/web.git"),
        Some(("gitea.corp.test".into(), "acme/web".into()))
    );
    assert_eq!(gitea_remote("https://example.com/gitea/acme/web.git"), None);
    assert_eq!(gitea_remote("https://example.com/acme/../web"), None);
    assert_eq!(gitea_remote("file:///srv/acme/web.git"), None);
}

/// Answers pr.list from a fixed page and records what it was asked; no helper, no network.
struct FakeList {
    page: Mutex<Option<PullRequestListResult>>,
    asked: Mutex<Vec<PullRequestListRef>>,
    identities: Mutex<Vec<CredentialIdentity>>,
}

impl ScopedForgeBackend for FakeList {
    fn dispatch(
        &self,
        _request: &super::super::super::PullRequestRef,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        Err(Box::new(super::super::super::ForgeError::Unavailable))
    }
    fn dispatch_list(
        &self,
        request: &PullRequestListRef,
        _context: &ExecutionContext,
        identity: &CredentialIdentity,
        _value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        self.asked.lock().unwrap().push(request.clone());
        self.identities.lock().unwrap().push(identity.clone());
        let mut page = self.page.lock().unwrap().clone().expect("one page");
        page.scope_id = String::new();
        Ok(async move { Ok(ForgeRead::List(page)) }.boxed())
    }
}

struct FixedSource;
#[async_trait]
impl CredentialSource for FixedSource {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        CredentialSnapshot::external(
            CredentialMetadata {
                provider: "forgejo".into(),
                origin: "http://forgejo.example:8443".into(),
                account: Some("me".into()),
                secret_kind: None,
            },
            SecretValue::new("CANARY-gitea-discovery"),
        )
    }
}

/// gh must never run for a Gitea remote.
struct NoGh(Mutex<u32>);
#[async_trait]
impl ForgePrDriver for NoGh {
    async fn check_ready(&self, _cwd: &Path) -> Result<(), GitActionError> {
        Ok(())
    }
    async fn find_open_pr(
        &self,
        _cwd: &Path,
        _head_branch: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        *self.0.lock().unwrap() += 1;
        Ok(None)
    }
    async fn create_pr(
        &self,
        _cwd: &Path,
        _input: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        Err(GitActionError::Unavailable("stub".into()))
    }
}

fn summary(number: u32, head: &str, state: PullRequestState) -> PullRequestSummary {
    PullRequestSummary {
        host: "forgejo.example:8443".into(),
        repository: "me/web".into(),
        number: NonZeroU32::new(number).unwrap(),
        url: format!("http://forgejo.example:8443/me/web/pulls/{number}"),
        state,
        title: format!("PR {number}"),
        head_branch: head.into(),
        base_branch: "main".into(),
        is_draft: false,
        updated_at: Some("2026-12-07T00:00:00Z".into()),
        synced_at: "2026-12-07T00:00:00Z".into(),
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
        watching: None,
    }
}

fn git(cwd: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("spawn git");
    assert!(out.status.success(), "git {args:?} failed");
}

/// A checkout whose branch tracks a non-origin remote on a non-default port.
fn repo(fork_url: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(
        dir.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/upstream/web.git",
        ],
    );
    git(dir.path(), &["remote", "add", "fork", fork_url]);
    git(
        dir.path(),
        &["config", "branch.feature/login.remote", "fork"],
    );
    dir
}

fn host(data: &Path, page: PullRequestListResult) -> (Arc<ForgeHost>, Arc<FakeList>, Arc<NoGh>) {
    let backend = Arc::new(FakeList {
        page: Mutex::new(Some(page)),
        asked: Mutex::default(),
        identities: Mutex::default(),
    });
    let gh = Arc::new(NoGh(Mutex::new(0)));
    let forge = ForgeHost::open(
        data.to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(backend.clone())),
            credential_source: Some(Arc::new(FixedSource)),
            pr_driver: Some(gh.clone()),
            ..Default::default()
        }),
        None,
    );
    (forge, backend, gh)
}

fn page(items: Vec<PullRequestSummary>, truncated: bool) -> PullRequestListResult {
    PullRequestListResult {
        scope_id: String::new(),
        host: "forgejo.example:8443".into(),
        repository: "me/web".into(),
        items,
        truncated,
        continues: false,
        server_filtered_fields: None,
        next_cursor: None,
    }
}

#[tokio::test]
async fn gitea_upstream_is_discovered_through_the_admitted_list_never_gh() {
    let data = tempfile::tempdir().unwrap();
    let checkout = repo("http://forgejo.example:8443/me/web.git");
    let (forge, backend, gh) = host(
        data.path(),
        page(
            vec![
                summary(7, "feature/login", PullRequestState::Open),
                summary(8, "feature/other", PullRequestState::Open),
            ],
            false,
        ),
    );
    let found = forge
        .discover_open_prs_cached(checkout.path(), "feature/login")
        .await
        .unwrap();
    assert_eq!(
        found.iter().map(|p| p.number.get()).collect::<Vec<_>>(),
        [7]
    );
    let asked = backend.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].host, "forgejo.example:8443");
    assert_eq!(asked[0].repository, "me/web");
    assert_eq!(asked[0].query.as_deref(), Some("head:feature/login"));
    assert_eq!(asked[0].state, goat2_contracts::PullRequestListState::Open);
    assert_eq!(*gh.0.lock().unwrap(), 0);
}

#[tokio::test]
async fn a_capped_gitea_scan_without_a_match_is_an_error_not_a_cached_miss() {
    let data = tempfile::tempdir().unwrap();
    let checkout = repo("http://forgejo.example:8443/me/web.git");
    let (forge, backend, gh) = host(data.path(), page(Vec::new(), true));
    for _ in 0..2 {
        assert!(
            forge
                .discover_open_prs_cached(checkout.path(), "feature/login")
                .await
                .is_err()
        );
    }
    // Not cached: the second discovery asked again.
    assert_eq!(backend.asked.lock().unwrap().len(), 2);
    assert_eq!(*gh.0.lock().unwrap(), 0);
}

#[tokio::test]
async fn a_github_upstream_keeps_the_gh_driver() {
    let data = tempfile::tempdir().unwrap();
    let checkout = repo("https://github.com/me/web.git");
    let (forge, backend, gh) = host(data.path(), page(Vec::new(), false));
    let found = forge
        .discover_open_prs_cached(checkout.path(), "feature/login")
        .await
        .unwrap();
    assert!(found.is_empty());
    assert!(backend.asked.lock().unwrap().is_empty());
    assert_eq!(*gh.0.lock().unwrap(), 1);
}

/// Answers the Gitea viewer read from a fixed table; no helper, no network.
struct FakeAccounts(Vec<(&'static str, &'static str, &'static str)>);
#[async_trait]
impl GiteaAccountReader for FakeAccounts {
    async fn account(&self, origin: &str, token: &SecretValue) -> Result<String, CredentialError> {
        self.0
            .iter()
            .find(|(o, t, _)| *o == origin && *t == token.expose())
            .map(|(_, _, account)| (*account).to_owned())
            .ok_or(CredentialError::Unavailable)
    }
}

/// No gh or glab anywhere (as host.rs isolated_cli), plus a Gitea login read only from \`gitea_env\`.
fn isolated(gitea_env: &[(&str, &str)]) -> ForgeHostConfig {
    let env = |pairs: &[(&str, &str)]| {
        Some(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), std::ffi::OsString::from(*v)))
                .collect(),
        )
    };
    ForgeHostConfig {
        cli_credentials: Some(CliCredentialConfig {
            gh_program: None,
            env: env(&[("PATH", "/nonexistent-goat-test-path")]),
            search_dirs: Some(Vec::new()),
            timeout: None,
        }),
        gitea_credentials: Some(GiteaCredentials::new(
            GiteaCredentialConfig {
                env: env(gitea_env),
                tea_config: Some("/nonexistent-goat-test-path/tea/config.yml".into()),
            },
            Arc::new(FakeAccounts(vec![(
                "http://git.corp.test:3000",
                "CANARY-gitea-env",
                "alice",
            )])),
        )),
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
async fn a_gitea_host_resolves_through_its_login_and_other_hosts_keep_their_hints() {
    let data = tempfile::tempdir().unwrap();
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(isolated(&[
            ("GITEA_TOKEN", "CANARY-gitea-env"),
            ("GITEA_SERVER_URL", "http://git.corp.test:3000"),
        ])),
        None,
    );
    let (source, host) = forge
        .resolve_credential_source(Some("git.corp.test:3000"), None)
        .await
        .unwrap();
    assert_eq!(host.as_deref(), Some("git.corp.test:3000"));
    let snapshot = source.snapshot().await.unwrap();
    assert_eq!(snapshot.identity().provider(), "forgejo");
    assert_eq!(snapshot.identity().origin(), "http://git.corp.test:3000");
    assert_eq!(snapshot.identity().account(), Some("alice"));
    // Hosts the Gitea login does not name keep their own sign-in hints.
    let error = credential_error(&forge, "github.com").await;
    assert!(error.contains("GitHub CLI (gh) was not found"), "{error}");
    assert!(!error.contains("Gitea"), "{error}");
    let error = credential_error(&forge, "gitlab.com").await;
    assert!(
        error.contains("glab auth login --hostname gitlab.com"),
        "{error}"
    );
    assert!(!error.contains("Gitea"), "{error}");
}

#[tokio::test]
async fn a_gitea_login_that_cannot_be_verified_gets_a_gitea_hint() {
    let data = tempfile::tempdir().unwrap();
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(isolated(&[
            ("GITEA_TOKEN", "CANARY-not-in-table"),
            ("GITEA_CLI_HOST", "https://bad.corp.test"),
        ])),
        None,
    );
    let error = credential_error(&forge, "bad.corp.test").await;
    assert!(error.contains("Gitea login for bad.corp.test"), "{error}");
    assert!(
        !error.contains("gh auth") && !error.contains("glab"),
        "{error}"
    );
    assert!(!error.contains("CANARY"), "{error}");
}

#[tokio::test]
async fn a_self_hosted_gitea_named_by_the_environment_is_discovered_through_the_resolver() {
    let data = tempfile::tempdir().unwrap();
    let checkout = repo("http://git.corp.test:3000/me/web.git");
    let backend = Arc::new(FakeList {
        page: Mutex::new(Some(PullRequestListResult {
            host: "git.corp.test:3000".into(),
            ..page(
                vec![summary(7, "feature/login", PullRequestState::Open)],
                false,
            )
        })),
        asked: Mutex::default(),
        identities: Mutex::default(),
    });
    let gh = Arc::new(NoGh(Mutex::new(0)));
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(backend.clone())),
            pr_driver: Some(gh.clone()),
            ..isolated(&[
                ("GITEA_TOKEN", "CANARY-gitea-env"),
                ("GITEA_SERVER_URL", "http://git.corp.test:3000"),
            ])
        }),
        None,
    );
    let found = forge
        .discover_open_prs_cached(checkout.path(), "feature/login")
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(backend.asked.lock().unwrap()[0].host, "git.corp.test:3000");
    let identity = backend.identities.lock().unwrap()[0].clone();
    assert_eq!(identity.provider(), "forgejo");
    assert_eq!(identity.origin(), "http://git.corp.test:3000");
    assert_eq!(identity.account(), Some("alice"));
    assert_eq!(*gh.0.lock().unwrap(), 0);
}
