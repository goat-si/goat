//! Incremental GitHub repository activity harvest (`ForgeHost::harvest_repo_activity`).

use serde::{Deserialize, Serialize};

use super::*;
use crate::forge::RepositoryRef;

/// Input for [`ForgeHost::harvest_repo_activity`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoActivityHarvestInput {
    pub cwd: Option<PathBuf>,
    pub host: String,
    pub repository: String,
    /// Inclusive RFC3339 lower bound shared by PRs (unless `pr_watermark_iso` is set) and issues
    /// (unless `issue_watermark_iso` is set).
    pub watermark_iso: Option<String>,
    /// Optional RFC3339 lower bound overriding `watermark_iso` for pull requests.
    pub pr_watermark_iso: Option<String>,
    /// Optional RFC3339 lower bound overriding `watermark_iso` for issues (`since=`).
    pub issue_watermark_iso: Option<String>,
    /// Page size (`per_page`, `1..=100`, defaults to `30`).
    pub limit: Option<u8>,
    /// Also read recent releases and failed default-branch or release workflow runs (up to three
    /// more conditional requests per repository). Off: the pulls and issues requests only.
    pub include_releases_and_runs: bool,
}

/// One harvested GitHub pull request returned in ascending `(updated_at, number)` order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HarvestedPullRequest {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub draft: bool,
    pub head_sha: String,
    pub updated_at: String,
    pub merged_at: Option<String>,
    pub author_login: String,
    pub requested_reviewers: Vec<String>,
    pub html_url: String,
}

/// One harvested GitHub issue (excluding pull requests) returned in ascending `(updated_at, number)` order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HarvestedIssue {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub updated_at: String,
    pub author_login: String,
    pub assignee_logins: Vec<String>,
    pub html_url: String,
}

/// One file attached to a release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HarvestedReleaseAsset {
    pub name: String,
    pub size: u64,
}

/// One published (never draft) release, in ascending `(published_at, tag)` order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HarvestedRelease {
    pub tag: String,
    pub name: Option<String>,
    pub published_at: String,
    pub html_url: String,
    pub draft: bool,
    pub prerelease: bool,
    pub assets: Vec<HarvestedReleaseAsset>,
}

/// One completed workflow run that concluded `failure`, `timed_out` or `action_required` on the
/// default branch or for a release, in ascending `(updated_at, run_id)` order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HarvestedWorkflowRun {
    pub run_id: u64,
    /// The run's title (GitHub's `display_title`).
    pub run_name: String,
    pub workflow_name: String,
    /// Head branch or tag name.
    pub head_ref: Option<String>,
    pub html_url: String,
    pub conclusion: String,
    pub updated_at: String,
    pub is_default_branch: bool,
    /// Started by a release, or on a tag of this repository.
    pub is_release: bool,
}

/// Incremental repository activity harvest across pull requests and issues.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepoActivityHarvest {
    pub host: String,
    pub repository: String,
    pub viewer_login: Option<String>,
    pub pull_requests: Vec<HarvestedPullRequest>,
    pub issues: Vec<HarvestedIssue>,
    pub prs_truncated: bool,
    pub issues_truncated: bool,
    /// Empty unless [RepoActivityHarvestInput::include_releases_and_runs] was set.
    #[serde(default)]
    pub releases: Vec<HarvestedRelease>,
    /// Empty unless [RepoActivityHarvestInput::include_releases_and_runs] was set.
    #[serde(default)]
    pub workflow_runs: Vec<HarvestedWorkflowRun>,
}

fn validate_rfc3339_opt(
    value: Option<&str>,
    field: &str,
) -> Result<Option<String>, ForgeHostError> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(ForgeHostError::InvalidRequest(format!(
            "{field} must be a non-empty RFC3339 timestamp."
        )));
    }
    chrono::DateTime::parse_from_rfc3339(trimmed).map_err(|_| {
        ForgeHostError::InvalidRequest(format!("{field} must be a valid RFC3339 timestamp."))
    })?;
    Ok(Some(trimmed.to_owned()))
}

fn valid_repo_slug(repo: &str) -> bool {
    let parts: Vec<_> = repo.split('/').collect();
    parts.len() == 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 100
                && *part != "."
                && *part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
}

impl ForgeHost {
    /// Incrementally harvest pull requests and issues for a GitHub `(host, owner/repo)`.
    ///
    /// Runs strictly at background quota priority (`allow_reserve: false`) with conditional ETag
    /// caching (`304 Not Modified`), returning items sorted in ascending `(updated_at, number)`
    /// order so callers can advance watermarks safely without dropping tied or truncated items.
    pub async fn harvest_repo_activity(
        &self,
        input: RepoActivityHarvestInput,
    ) -> Result<RepoActivityHarvest, ForgeHostError> {
        self.harvest_repo_activity_in(input, None).await
    }

    /// [Self::harvest_repo_activity] as one step of a sweep: a CLI login `sweep` already holds for
    /// this forge host and account route is used without reading it again.
    pub async fn harvest_repo_activity_with(
        &self,
        input: RepoActivityHarvestInput,
        sweep: &ForgeCredentialSweep,
    ) -> Result<RepoActivityHarvest, ForgeHostError> {
        self.harvest_repo_activity_in(input, Some(sweep)).await
    }

    async fn harvest_repo_activity_in(
        &self,
        input: RepoActivityHarvestInput,
        sweep: Option<&ForgeCredentialSweep>,
    ) -> Result<RepoActivityHarvest, ForgeHostError> {
        let cwd = match input.cwd {
            Some(path) => {
                if !path.is_absolute() {
                    return Err(ForgeHostError::InvalidRequest(
                        "cwd must be an absolute path.".to_owned(),
                    ));
                }
                path
            }
            None => self.data_dir.clone(),
        };
        let host = input.host.trim().to_owned();
        if host.is_empty()
            || host.contains(['/', '@', '?', '#', '\\'])
            || host.chars().any(char::is_control)
        {
            return Err(ForgeHostError::InvalidRequest(
                "host must be a valid forge host authority.".to_owned(),
            ));
        }
        let repository = input.repository.trim().to_owned();
        if !valid_repo_slug(&repository) {
            return Err(ForgeHostError::InvalidRequest(
                "repository must be in owner/repo format.".to_owned(),
            ));
        }
        if let Some(limit) = input.limit
            && !(1..=100).contains(&limit)
        {
            return Err(ForgeHostError::InvalidRequest(
                "limit must be between 1 and 100.".to_owned(),
            ));
        }
        let watermark_iso = validate_rfc3339_opt(input.watermark_iso.as_deref(), "watermark_iso")?;
        let pr_watermark_iso =
            validate_rfc3339_opt(input.pr_watermark_iso.as_deref(), "pr_watermark_iso")?;
        let issue_watermark_iso =
            validate_rfc3339_opt(input.issue_watermark_iso.as_deref(), "issue_watermark_iso")?;

        let service = self.service.as_ref().ok_or_else(|| {
            ForgeHostError::Disabled("forge service is not configured on this host".to_owned())
        })?;
        if !service.is_scoped() {
            return Err(ForgeHostError::Unavailable(
                "repository activity harvest requires a scoped forge backend".to_owned(),
            ));
        }

        let (_, snapshot) = self
            .resolve_credential_snapshot(&host, &repository, sweep)
            .await?;
        if snapshot.identity().provider() != "github" {
            return Err(ForgeHostError::Unavailable(
                "repository activity harvest is only supported for GitHub repositories".to_owned(),
            ));
        }

        let request = RepositoryRef {
            cwd,
            host: host.clone(),
            repository: repository.clone(),
        };
        let mut params = serde_json::Map::new();
        if let Some(v) = watermark_iso {
            params.insert("watermarkIso".into(), json!(v));
        }
        if let Some(v) = pr_watermark_iso {
            params.insert("prWatermarkIso".into(), json!(v));
        }
        if let Some(v) = issue_watermark_iso {
            params.insert("issueWatermarkIso".into(), json!(v));
        }
        if let Some(limit) = input.limit {
            params.insert("limit".into(), json!(limit));
        }
        if input.include_releases_and_runs {
            params.insert("includeReleasesAndRuns".into(), json!(true));
        }
        let raw = service
            .dispatch_repo_activity_feed(&request, &snapshot, &Value::Object(params))
            .await
            .map_err(ForgeHostError::from)?;
        let mut harvest: RepoActivityHarvest = serde_json::from_value(raw).map_err(|_| {
            ForgeHostError::Failed("invalid repository activity feed response".to_owned())
        })?;
        if !harvest.host.eq_ignore_ascii_case(&host)
            || !harvest.repository.eq_ignore_ascii_case(&repository)
        {
            return Err(ForgeHostError::Failed(
                "repository activity feed response did not match request".to_owned(),
            ));
        }
        if harvest.viewer_login.is_none() {
            harvest.viewer_login = snapshot
                .identity()
                .account()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
        Ok(harvest)
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::forge::credentials::{
        CredentialError, CredentialMetadata, CredentialSnapshot, CredentialSource,
    };
    use crate::forge::native::replay::{Exchange, ReplayServer};
    use crate::forge::native::{NativeProvider, NativeSelection, RouterForgeBackend};
    use crate::secrets::SecretValue;

    const TEST_FIXED_NOW: u64 = 1_796_947_200_000;
    const TEST_TOKEN: &str = "replay-github-token-CANARY";

    struct StaticSource(CredentialSnapshot);

    #[async_trait]
    impl CredentialSource for StaticSource {
        async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
            Ok(self.0.clone())
        }
    }

    fn github_snapshot(account: Option<&str>) -> CredentialSnapshot {
        CredentialSnapshot::external(
            CredentialMetadata {
                provider: "github".into(),
                origin: "https://github.com".into(),
                account: account.map(str::to_owned),
                secret_kind: None,
            },
            SecretValue::new(TEST_TOKEN),
        )
        .unwrap()
    }

    fn open_host_with_server(
        dir: &tempfile::TempDir,
        origin: &str,
        snapshot: CredentialSnapshot,
    ) -> Arc<ForgeHost> {
        let backend = crate::forge::native::github_test_backend(origin);
        let router = Arc::new(RouterForgeBackend::with_backends(
            Ok(NativeSelection::of([NativeProvider::Github])),
            [(NativeProvider::Github, backend)],
        ));
        ForgeHost::open(
            dir.path().to_path_buf(),
            Some(ForgeHostConfig {
                service: Some(ForgeService::with_credentials(router)),
                credential_source: Some(Arc::new(StaticSource(snapshot))),
                ..Default::default()
            }),
            None,
        )
    }

    fn pr_payload(
        number: u64,
        updated_at: &str,
        state: &str,
        merged_at: Option<&str>,
        reviewers: &[&str],
    ) -> Value {
        json!({
            "number": number,
            "title": format!("PR {number}"),
            "state": state,
            "draft": number.is_multiple_of(2),
            "head": { "sha": format!("{number:040x}") },
            "updated_at": updated_at,
            "merged_at": merged_at,
            "user": { "login": "octocat" },
            "requested_reviewers": reviewers.iter().map(|r| json!({"login": r})).collect::<Vec<_>>(),
            "html_url": format!("https://github.com/acme/web/pull/{number}"),
        })
    }

    fn issue_payload(
        number: u64,
        updated_at: &str,
        state: &str,
        assignees: &[&str],
        is_pr: bool,
    ) -> Value {
        let mut v = json!({
            "number": number,
            "title": format!("Issue {number}"),
            "state": state,
            "updated_at": updated_at,
            "user": { "login": "contributor" },
            "assignees": assignees.iter().map(|a| json!({"login": a})).collect::<Vec<_>>(),
            "html_url": format!("https://github.com/acme/web/issues/{number}"),
        });
        if is_pr {
            v["pull_request"] =
                json!({"url": format!("https://api.github.com/repos/acme/web/pulls/{number}")});
        }
        v
    }

    #[tokio::test]
    async fn harvest_repo_activity_returns_sorted_typed_results_and_handles_etag_304() {
        let dir = tempfile::tempdir().unwrap();
        let reset_sec = (TEST_FIXED_NOW / 1000) + 3600;
        let exchanges = vec![
            Exchange::new(
                "GET",
                "/repos/acme/web/pulls?state=all&sort=updated&direction=desc&per_page=30&page=1",
                200,
            )
            .header("etag", "\"p-1\"")
            .header("x-ratelimit-resource", "core")
            .header("x-ratelimit-limit", "5000")
            .header("x-ratelimit-remaining", "4950")
            .header("x-ratelimit-reset", &reset_sec.to_string())
            .json(json!([
                pr_payload(15, "2026-12-10T12:00:00Z", "closed", Some("2026-12-10T11:55:00Z"), &[]),
                pr_payload(4, "2026-12-10T12:00:00Z", "open", None, &["octocat"]),
                pr_payload(3, "2026-12-10T11:00:00Z", "open", None, &[]),
                pr_payload(1, "2026-12-10T10:59:59Z", "open", None, &[]),
            ])),
            Exchange::new(
                "GET",
                "/repos/acme/web/issues?state=all&sort=updated&direction=asc&since=2026-12-10T11%3A00%3A00Z&per_page=30&page=1",
                200,
            )
            .header("etag", "\"i-1\"")
            .header("x-ratelimit-resource", "core")
            .header("x-ratelimit-limit", "5000")
            .header("x-ratelimit-remaining", "4949")
            .header("x-ratelimit-reset", &reset_sec.to_string())
            .json(json!([
                issue_payload(4, "2026-12-10T12:00:00Z", "open", &[], true),
                issue_payload(22, "2026-12-10T11:30:00Z", "closed", &["octocat"], false),
                issue_payload(9, "2026-12-10T11:30:00Z", "open", &[], false),
            ])),
            Exchange::new(
                "GET",
                "/repos/acme/web/pulls?state=all&sort=updated&direction=desc&per_page=30&page=1",
                304,
            )
            .expect_header("if-none-match", "\"p-1\""),
            Exchange::new(
                "GET",
                "/repos/acme/web/issues?state=all&sort=updated&direction=asc&since=2026-12-10T11%3A00%3A00Z&per_page=30&page=1",
                304,
            )
            .expect_header("if-none-match", "\"i-1\""),
        ];
        let server = ReplayServer::start(exchanges, TEST_TOKEN).await;
        let host = open_host_with_server(&dir, server.origin(), github_snapshot(Some("octocat")));

        let input = RepoActivityHarvestInput {
            cwd: None,
            host: "github.com".into(),
            repository: "acme/web".into(),
            watermark_iso: Some("2026-12-10T11:00:00Z".into()),
            limit: Some(30),
            ..Default::default()
        };
        let first = host.harvest_repo_activity(input.clone()).await.unwrap();
        let second = host.harvest_repo_activity(input).await.unwrap();
        server.finish().unwrap();

        assert_eq!(first, second);
        assert_eq!(first.viewer_login.as_deref(), Some("octocat"));
        assert!(!first.prs_truncated);
        assert!(!first.issues_truncated);
        assert_eq!(
            first
                .pull_requests
                .iter()
                .map(|p| (p.number, p.state.as_str()))
                .collect::<Vec<_>>(),
            vec![(3, "open"), (4, "open"), (15, "merged")]
        );
        assert_eq!(first.pull_requests[1].requested_reviewers, vec!["octocat"]);
        assert_eq!(
            first
                .issues
                .iter()
                .map(|i| (i.number, i.state.as_str()))
                .collect::<Vec<_>>(),
            vec![(9, "open"), (22, "closed")]
        );
        assert_eq!(first.issues[1].assignee_logins, vec!["octocat"]);
    }

    #[tokio::test]
    async fn harvest_repo_activity_and_watch_fingerprints_respect_background_reserve() {
        let dir = tempfile::tempdir().unwrap();
        let reset_sec = (TEST_FIXED_NOW / 1000) + 3600;
        let reset_ms = reset_sec * 1000;
        let exchanges = vec![
            Exchange::new(
                "GET",
                "/repos/acme/web/pulls?state=all&sort=updated&direction=desc&per_page=30&page=1",
                200,
            )
            .header("x-ratelimit-resource", "core")
            .header("x-ratelimit-limit", "5000")
            .header("x-ratelimit-remaining", "400")
            .header("x-ratelimit-reset", &reset_sec.to_string())
            .json(json!([])),
            Exchange::new("POST", "/graphql", 200)
                .header("x-ratelimit-resource", "graphql")
                .header("x-ratelimit-limit", "5000")
                .header("x-ratelimit-remaining", "400")
                .header("x-ratelimit-reset", &reset_sec.to_string())
                .json(json!({
                    "data": {
                        "goatRateLimit": { "cost": 1 },
                        "p0": {
                            "nameWithOwner": "acme/web",
                            "pullRequest": {
                                "number": 1,
                                "state": "OPEN",
                                "mergeable": "MERGEABLE",
                                "mergeStateStatus": "CLEAN",
                                "isDraft": false,
                                "headRefOid": "0000000000000000000000000000000000000001",
                                "updatedAt": "2026-12-10T10:00:00Z",
                                "comments": { "totalCount": 0, "nodes": [] },
                                "reviews": { "totalCount": 0, "nodes": [] },
                                "reviewThreads": { "totalCount": 0 },
                                "mergeQueueRemovals": { "filteredCount": 0 },
                                "commits": { "nodes": [{ "commit": { "statusCheckRollup": null } }] }
                            }
                        }
                    }
                })),
        ];
        let server = ReplayServer::start(exchanges, TEST_TOKEN).await;
        let host = open_host_with_server(&dir, server.origin(), github_snapshot(Some("octocat")));

        let err = host
            .harvest_repo_activity(RepoActivityHarvestInput {
                host: "github.com".into(),
                repository: "acme/web".into(),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(
            err,
            ForgeHostError::RateLimited {
                retry_at: Some(reset_ms)
            }
        );

        let target = (
            dir.path().to_path_buf(),
            goat2_contracts::PullRequestRef {
                host: "github.com".into(),
                repository: "acme/web".into(),
                number: NonZeroU32::new(1).unwrap(),
            },
        );
        let first_watch = host
            .pull_request_watch_fingerprints(std::slice::from_ref(&target))
            .await
            .unwrap();
        assert_eq!(first_watch.len(), 1);
        let second_watch = host
            .pull_request_watch_fingerprints(&[target])
            .await
            .unwrap_err();
        assert_eq!(
            second_watch,
            ForgeHostError::RateLimited {
                retry_at: Some(reset_ms)
            }
        );
        server.finish().unwrap();
    }
}
