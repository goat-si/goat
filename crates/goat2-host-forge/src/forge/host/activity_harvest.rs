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
