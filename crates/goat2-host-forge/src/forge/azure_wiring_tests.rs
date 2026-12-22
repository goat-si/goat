//! The Azure DevOps login reaches ForgeHost reads (docs/design/forge-azure-devops.md section 2):
//! a fake az, a fake connectionData probe and a fake scoped backend; no network, no real login.

use super::*;
#[cfg(unix)]
use crate::forge::azure_credentials::{IdentityProbe, ProbeError, ProbeResponse};
#[cfg(unix)]
use crate::forge::credentials::CredentialIdentity;
#[cfg(unix)]
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeRead, PullRequestListRef,
    PullRequestRef as ScopedRef, ScopedForgeBackend,
};
#[cfg(unix)]
use crate::secrets::SecretValue;
#[cfg(unix)]
use futures_util::FutureExt;
#[cfg(unix)]
use futures_util::future::BoxFuture;
#[cfg(unix)]
use std::ffi::OsString;

#[cfg(unix)]
const JWT: &str = "eyJ0eXAiOiJKV1QifQ.eyJ1cG4iOiJhbGljZSJ9.c2lnLWFsaWNl";
#[cfg(unix)]
const FAKE_AZ: &str = r#"#!/bin/sh
PATH=/usr/bin:/bin:$PATH; export PATH
dir="$(dirname "$0")"
echo "$*" >> "$dir/calls.log"
case "$1 $2" in
  "account get-access-token")
    if [ -f "$AZURE_CONFIG_DIR/token" ]; then cat "$AZURE_CONFIG_DIR/token"; exit 0; fi
    echo "ERROR: Please run 'az login' to setup account." >&2; exit 1;;
esac
exit 2
"#;

#[cfg(unix)]
struct Probe;
#[async_trait]
#[cfg(unix)]
impl IdentityProbe for Probe {
    async fn get(&self, url: &str, authorization: &str) -> Result<ProbeResponse, ProbeError> {
        assert!(
            url.starts_with("https://dev.azure.com/org/_apis/connectionData"),
            "{url}"
        );
        if authorization != format!("Bearer {JWT}") {
            return Ok(ProbeResponse {
                status: 401,
                content_type: String::new(),
                body: Vec::new(),
            });
        }
        let body = json!({ "authenticatedUser": { "id": "11111111-2222-4333-8444-555555555555",
            "properties": { "Account": { "$value": "alice@example.com" } } } });
        Ok(ProbeResponse {
            status: 200,
            content_type: "application/json".into(),
            body: body.to_string().into_bytes(),
        })
    }
}

/// provider, origin, account, "repository|value matched".
#[cfg(unix)]
type Seen = (String, String, Option<String>, String);

#[derive(Default)]
#[cfg(unix)]
struct Backend {
    seen: Mutex<Vec<Seen>>,
}
#[cfg(unix)]
impl Backend {
    fn record(&self, repository: &str, identity: &CredentialIdentity, value: Option<&SecretValue>) {
        self.seen.lock().unwrap().push((
            identity.provider().to_owned(),
            identity.origin().to_owned(),
            identity.account().map(str::to_owned),
            format!(
                "{repository}|{}",
                value.map(|v| v.expose() == JWT).unwrap_or(false)
            ),
        ));
    }
}
#[cfg(unix)]
impl ScopedForgeBackend for Backend {
    fn dispatch(
        &self,
        request: &ScopedRef,
        _context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        self.record(&request.repository, identity, Some(value));
        let request = request.clone();
        Ok(async move {
            Ok(PullRequestSummary {
                host: request.host,
                repository: request.repository,
                number: request.number,
                url: "https://dev.azure.com/org/proj/_git/repo/pullrequest/7".into(),
                state: PullRequestState::Open,
                title: "Azure change".into(),
                head_branch: "feature".into(),
                base_branch: "main".into(),
                is_draft: false,
                updated_at: None,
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
            })
        }
        .boxed())
    }
    fn dispatch_list(
        &self,
        request: &PullRequestListRef,
        _context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        self.record(&request.repository, identity, value);
        let request = request.clone();
        Ok(async move {
            Ok(ForgeRead::List(goat2_contracts::PullRequestListResult {
                scope_id: "scope".into(),
                host: request.host,
                repository: request.repository,
                items: Vec::new(),
                truncated: false,
                continues: false,
                server_filtered_fields: None,
                next_cursor: None,
            }))
        }
        .boxed())
    }
}

#[cfg(unix)]
struct Fixture {
    dir: tempfile::TempDir,
    backend: Arc<Backend>,
    host: Arc<ForgeHost>,
}

#[cfg(unix)]
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let config = dir.path().join("azure-config");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(bin.join("az"), FAKE_AZ).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(bin.join("az"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let env: HashMap<String, OsString> = HashMap::from([
        ("PATH".to_owned(), bin.clone().into_os_string()),
        ("HOME".to_owned(), dir.path().as_os_str().to_owned()),
        ("AZURE_CONFIG_DIR".to_owned(), config.into_os_string()),
    ]);
    let backend = Arc::new(Backend::default());
    let host = ForgeHost::open(
        dir.path().join("data"),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(backend.clone())),
            // No gh anywhere: a GitHub host keeps its own sign-in hint.
            cli_credentials: Some(CliCredentialConfig {
                gh_program: None,
                env: Some(HashMap::from([(
                    "PATH".to_owned(),
                    OsString::from("/nonexistent-goat-test-path"),
                )])),
                search_dirs: Some(Vec::new()),
                timeout: None,
            }),
            azure_credentials: Some(AzureCredentialConfig {
                az_program: None,
                env: Some(env),
                search_dirs: Some(Vec::new()),
                timeout: None,
                probe: Some(Arc::new(Probe)),
            }),
            ..Default::default()
        }),
        None,
    );
    Fixture { dir, backend, host }
}

#[cfg(unix)]
impl Fixture {
    fn login(&self) {
        std::fs::write(
            self.dir.path().join("azure-config").join("token"),
            format!("{JWT}\n"),
        )
        .unwrap();
    }
    fn az_calls(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("bin").join("calls.log")).unwrap_or_default()
    }
    fn list_input(&self, host: &str, repository: &str) -> PullRequestListInput {
        PullRequestListInput {
            cwd: self.dir.path().to_owned(),
            host: Some(host.to_owned()),
            repository: Some(repository.to_owned()),
            query: None,
            author: None,
            draft: None,
            review: None,
            checks: None,
            labels: None,
            state: goat2_contracts::PullRequestListState::Open,
            involvement: goat2_contracts::PullRequestInvolvement::All,
            limit: 10,
            cursor: None,
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn an_az_login_reaches_azure_pr_reads_and_lists_with_its_verified_account() {
    let fx = fixture();
    fx.login();
    let pr = goat2_contracts::PullRequestRef {
        host: "dev.azure.com".into(),
        repository: "org/proj/_git/repo".into(),
        number: NonZeroU32::new(7).unwrap(),
    };
    let (summary, _) = fx
        .host
        .pull_request_get(fx.dir.path().to_owned(), pr, false, true)
        .await
        .unwrap();
    assert_eq!(summary.title, "Azure change");
    fx.host
        .pull_request_list(fx.list_input("dev.azure.com", "org/proj/_git/repo"))
        .await
        .unwrap();
    let seen = fx.backend.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    for (provider, origin, account, rest) in seen {
        assert_eq!(provider, "azure-devops");
        assert_eq!(origin, "https://dev.azure.com");
        assert_eq!(account.as_deref(), Some("alice@example.com"));
        assert_eq!(rest, "org/proj/_git/repo|true");
    }
    assert!(fx.az_calls().contains("account get-access-token"));
}

#[cfg(unix)]
#[tokio::test]
async fn azure_failures_stay_typed_and_never_fall_through_to_another_login() {
    let fx = fixture();
    // Signed out: the PR list says so as an authentication problem, the read names az login.
    let error = fx
        .host
        .pull_request_list(fx.list_input("dev.azure.com", "org/proj/_git/repo"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            PullRequestListError::Forge(ForgeError::Unauthenticated)
        ),
        "{error:?}"
    );
    let message = match fx
        .host
        .resolve_credential_source(Some("dev.azure.com"), Some("org/proj/_git/repo"))
        .await
    {
        Ok(_) => panic!("signed out"),
        Err(error) => error.to_string(),
    };
    assert!(
        message.contains("az login") && !message.contains("gh auth"),
        "{message}"
    );
    // No organization, or one this host does not serve: refused before az runs.
    let calls_before = fx.az_calls();
    for (host, repository) in [
        ("dev.azure.com", None),
        ("org.visualstudio.com", Some("other/proj/_git/repo")),
    ] {
        let result = fx
            .host
            .resolve_credential_source(Some(host), repository)
            .await;
        assert!(result.is_err(), "{host} {repository:?}");
    }
    assert_eq!(fx.az_calls(), calls_before);
    // Other hosts keep their own steps: GitHub still asks for gh, never for az.
    let message = match fx
        .host
        .resolve_credential_source(Some("github.com"), Some("owner/repo"))
        .await
    {
        Ok(_) => panic!("no gh"),
        Err(error) => error.to_string(),
    };
    assert!(
        message.contains("GitHub CLI (gh) was not found"),
        "{message}"
    );
    assert!(fx.backend.seen.lock().unwrap().is_empty());
}

#[test]
fn azure_remotes_parse_to_v1_repository_keys() {
    for (remote, host, repository) in [
        (
            "https://org@dev.azure.com/org/Proj/_git/Repo",
            "dev.azure.com",
            "org/proj/_git/repo",
        ),
        (
            "git@ssh.dev.azure.com:v3/org/proj/repo",
            "dev.azure.com",
            "org/proj/_git/repo",
        ),
        (
            "ssh://git@ssh.dev.azure.com/v3/org/proj/repo",
            "dev.azure.com",
            "org/proj/_git/repo",
        ),
        (
            "https://org.visualstudio.com/DefaultCollection/proj/_git/repo",
            "org.visualstudio.com",
            "defaultcollection/proj/_git/repo",
        ),
        (
            "org@vs-ssh.visualstudio.com:v3/org/proj/repo",
            "org.visualstudio.com",
            "proj/_git/repo",
        ),
        // v1 keeps .git in Azure names.
        (
            "https://dev.azure.com/org/proj/_git/repo.git",
            "dev.azure.com",
            "org/proj/_git/repo.git",
        ),
    ] {
        assert_eq!(
            parse_origin(remote),
            Some((host.to_owned(), repository.to_owned())),
            "{remote}"
        );
    }
    // Azure DevOps Server: any host, known by its _git route; the port stays in the key.
    for (remote, host, repository) in [
        (
            "https://ado.example.com/tfs/Coll/Proj/_git/Repo",
            "ado.example.com",
            "tfs/coll/proj/_git/repo",
        ),
        (
            "https://ado.example.com:8443/Coll/proj/_git/repo",
            "ado.example.com:8443",
            "coll/proj/_git/repo",
        ),
    ] {
        assert_eq!(
            parse_origin(remote),
            Some((host.to_owned(), repository.to_owned())),
            "{remote}"
        );
    }
    assert_eq!(
        parse_origin("https://ado.example.com/proj/_git/repo"),
        None,
        "a server key names its collection"
    );
    assert_eq!(
        parse_origin("https://ado.example.com/tfs/coll/proj/_git/repo?x=1"),
        None
    );
    assert_eq!(
        parse_origin("http://ado.example.com/tfs/coll/proj/_git/repo"),
        None,
        "no https credential could match"
    );
    assert_eq!(parse_origin("https://dev.azure.com/org/proj/repo"), None);
    assert_eq!(parse_origin("git@ssh.dev.azure.com:v3/org/../repo"), None);
    // Other forges keep the owner/name rule.
    assert_eq!(
        parse_origin("git@github.com:Owner/Repo.git"),
        Some(("github.com".into(), "owner/repo".into()))
    );
}
