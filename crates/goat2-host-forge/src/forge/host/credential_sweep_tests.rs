//! Credential reads per harvest and per sweep, with a fake gh that counts its token reads.

use std::collections::HashMap;
use std::ffi::OsString;
use std::num::NonZeroU32;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use serde_json::{Value, json};

use super::ForgeCredentialSweep;
use crate::forge::ForgeService;
use crate::forge::cli_credentials::CliCredentialConfig;
use crate::forge::host::{ForgeHost, ForgeHostConfig, RepoActivityHarvestInput};
use crate::forge::native::github_test_backend as test_backend;
use crate::forge::native::replay::{Exchange, ReplayServer};
use crate::forge::native::{NativeProvider, NativeSelection, RouterForgeBackend};
use crate::forge::protocol::WatchFingerprintRead;

const FAKE_GH: &str = r#"#!/bin/sh
PATH=$PATH:/usr/bin:/bin; export PATH
dir="$(dirname "$0")"
case "$1 $2" in
  "auth token")
    echo read >> "$dir/reads.log"
    if [ "$5" = "--user" ]; then echo "token-$6"; else echo token-alice; fi;;
  "api --hostname")
    echo "${GH_TOKEN#token-}";;
  *) exit 1;;
esac
"#;

struct Fixture {
    dir: tempfile::TempDir,
    server: ReplayServer,
    host: Arc<ForgeHost>,
}

impl Fixture {
    async fn new(exchanges: Vec<Exchange>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let program = bin.join("gh");
        std::fs::write(&program, FAKE_GH).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let server = ReplayServer::start(exchanges, "token-alice").await;
        let router = Arc::new(RouterForgeBackend::with_backends(
            Ok(NativeSelection::of([NativeProvider::Github])),
            [(NativeProvider::Github, test_backend(server.origin()))],
        ));
        let env: HashMap<String, OsString> = HashMap::from([
            ("PATH".to_owned(), bin.clone().into_os_string()),
            ("HOME".to_owned(), dir.path().as_os_str().to_owned()),
        ]);
        let host = ForgeHost::open(
            dir.path().to_path_buf(),
            Some(ForgeHostConfig {
                service: Some(ForgeService::with_credentials(router)),
                cli_credentials: Some(CliCredentialConfig {
                    gh_program: Some(program),
                    env: Some(env),
                    search_dirs: Some(Vec::new()),
                    timeout: None,
                }),
                ..Default::default()
            }),
            None,
        );
        Self { dir, server, host }
    }

    /// `gh auth token` runs so far.
    fn token_reads(&self) -> usize {
        std::fs::read_to_string(self.dir.path().join("bin/reads.log"))
            .unwrap_or_default()
            .lines()
            .count()
    }
}

/// The empty pulls and issues answers for one repository, requested with `token`.
fn quiet(repository: &str, token: &str) -> [Exchange; 2] {
    let bearer = format!("Bearer {token}");
    [
        "pulls?state=all&sort=updated&direction=desc",
        "issues?state=all&sort=updated&direction=asc",
    ]
    .map(|list| {
        Exchange::new(
            "GET",
            &format!("/repos/{repository}/{list}&per_page=30&page=1"),
            200,
        )
        .expect_header("authorization", &bearer)
        .json(json!([]))
    })
}

fn input(repository: &str) -> RepoActivityHarvestInput {
    RepoActivityHarvestInput {
        host: "github.com".into(),
        repository: repository.into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn one_harvest_reads_the_login_once() {
    let fixture = Fixture::new(quiet("acme/web", "token-alice").into()).await;
    let harvest = fixture
        .host
        .harvest_repo_activity(input("acme/web"))
        .await
        .unwrap();
    assert_eq!(harvest.viewer_login.as_deref(), Some("alice"));
    assert_eq!(fixture.token_reads(), 1);
    fixture.server.finish().unwrap();
}

#[tokio::test]
async fn a_fifteen_repository_sweep_reads_the_host_login_once() {
    let repositories: Vec<String> = (0..15).map(|n| format!("acme/r{n}")).collect();
    let exchanges = repositories
        .iter()
        .flat_map(|repository| quiet(repository, "token-alice"))
        .collect();
    let fixture = Fixture::new(exchanges).await;
    let sweep = ForgeCredentialSweep::new();
    for repository in &repositories {
        fixture
            .host
            .harvest_repo_activity_with(input(repository), &sweep)
            .await
            .unwrap();
    }
    assert_eq!(fixture.token_reads(), 1);
    assert!(!format!("{sweep:?}").contains("token-alice"));
    fixture.server.finish().unwrap();
}

#[tokio::test]
async fn separately_routed_repositories_never_share_a_token() {
    let order = [
        ("acme/web", "token-alice"),
        ("acme/api", "token-bob"),
        ("acme/docs", "token-alice"),
        ("acme/api", "token-bob"),
    ];
    let exchanges = order
        .iter()
        .flat_map(|(repository, token)| quiet(repository, token))
        .collect();
    let fixture = Fixture::new(exchanges).await;
    fixture
        .host
        .set_github_repo_account_routes_getter(Arc::new(|| {
            HashMap::from([
                ("github.com/acme/web".to_owned(), "alice".to_owned()),
                ("github.com/acme/api".to_owned(), "bob".to_owned()),
                ("github.com/acme/docs".to_owned(), "alice".to_owned()),
            ])
        }));
    let sweep = ForgeCredentialSweep::new();
    for (repository, token) in order {
        let harvest = fixture
            .host
            .harvest_repo_activity_with(input(repository), &sweep)
            .await
            .unwrap();
        assert_eq!(
            harvest.viewer_login.as_deref(),
            token.strip_prefix("token-")
        );
    }
    assert_eq!(fixture.token_reads(), 2, "one per routed account");
    fixture.server.finish().unwrap();
}

#[tokio::test]
async fn a_new_sweep_reads_the_login_again() {
    let mut exchanges: Vec<Exchange> = quiet("acme/web", "token-alice").into();
    exchanges.extend(quiet("acme/web", "token-alice"));
    let fixture = Fixture::new(exchanges).await;
    for _ in 0..2 {
        fixture
            .host
            .harvest_repo_activity_with(input("acme/web"), &ForgeCredentialSweep::new())
            .await
            .unwrap();
    }
    assert_eq!(fixture.token_reads(), 2);
    fixture.server.finish().unwrap();
}

#[tokio::test]
async fn the_watch_fingerprint_sweep_reuses_the_harvest_login() {
    let pull_request = json!({
        "number": 1, "state": "OPEN", "mergeable": "MERGEABLE", "mergeStateStatus": "CLEAN",
        "isDraft": false, "headRefOid": "0".repeat(40), "updatedAt": "2026-12-10T10:00:00Z",
        "comments": { "totalCount": 0, "nodes": [] },
        "reviews": { "totalCount": 0, "nodes": [] },
        "reviewThreads": { "totalCount": 0 },
        "mergeQueueRemovals": { "filteredCount": 0 },
        "commits": { "nodes": [{ "commit": { "statusCheckRollup": Value::Null } }] },
    });
    let mut exchanges: Vec<Exchange> = quiet("acme/web", "token-alice").into();
    exchanges.push(
        Exchange::new("POST", "/graphql", 200)
            .expect_header("authorization", "Bearer token-alice")
            .json(json!({"data": {
                "goatRateLimit": { "cost": 1 },
                "p0": { "nameWithOwner": "acme/web", "pullRequest": pull_request },
            }})),
    );
    let fixture = Fixture::new(exchanges).await;
    let sweep = ForgeCredentialSweep::new();
    fixture
        .host
        .harvest_repo_activity_with(input("acme/web"), &sweep)
        .await
        .unwrap();
    let target = (
        fixture.dir.path().to_path_buf(),
        goat2_contracts::PullRequestRef {
            host: "github.com".into(),
            repository: "acme/web".into(),
            number: NonZeroU32::new(1).unwrap(),
        },
    );
    let reads = fixture
        .host
        .pull_request_watch_sweep_fingerprints_with(&[target], &sweep)
        .await
        .unwrap();
    assert!(matches!(reads[..], [WatchFingerprintRead::Found(_)]));
    assert_eq!(fixture.token_reads(), 1);
    fixture.server.finish().unwrap();
}

#[tokio::test]
async fn a_harvest_with_releases_and_runs_decodes_the_typed_answer() {
    let mut exchanges: Vec<Exchange> = quiet("acme/web", "token-alice").into();
    exchanges.push(
        Exchange::new("GET", "/repos/acme/web/releases?per_page=5", 200).json(json!([{
            "tag_name": "v1.0.0",
            "name": null,
            "published_at": "2026-12-01T00:00:00Z",
            "html_url": "https://github.com/acme/web/releases/tag/v1.0.0",
            "draft": false,
            "prerelease": false,
            "assets": [{ "name": "app.dmg", "size": 7 }],
        }])),
    );
    exchanges.push(
        Exchange::new(
            "GET",
            "/repos/acme/web/actions/runs?per_page=10&status=completed",
            200,
        )
        .json(json!({"total_count": 1, "workflow_runs": [{
            "id": 30433642000_u64,
            "name": "Release",
            "display_title": "Release v1.0.0",
            "event": "release",
            "head_branch": "v1.0.0",
            "conclusion": "failure",
            "updated_at": "2026-12-01T00:10:00Z",
            "html_url": "https://github.com/acme/web/actions/runs/30433642000",
        }]})),
    );
    let fixture = Fixture::new(exchanges).await;
    let harvest = fixture
        .host
        .harvest_repo_activity(RepoActivityHarvestInput {
            include_releases_and_runs: true,
            ..input("acme/web")
        })
        .await
        .unwrap();
    assert_eq!(harvest.releases[0].tag, "v1.0.0");
    assert_eq!(harvest.releases[0].name, None);
    assert_eq!(harvest.releases[0].assets[0].size, 7);
    assert_eq!(harvest.workflow_runs[0].run_id, 30_433_642_000);
    assert!(harvest.workflow_runs[0].is_release);
    assert!(!harvest.workflow_runs[0].is_default_branch);
    fixture.server.finish().unwrap();
}
