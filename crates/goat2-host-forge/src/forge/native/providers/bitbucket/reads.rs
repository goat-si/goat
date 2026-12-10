//! v1 `BitbucketPullRequestApi` reads and `BitbucketPullRequestProvider` (`packages/v1/source-control-bitbucket/src/server/`).
//! Reads the provider ran concurrently run here one after another, in the order v1 listed them.

use serde_json::{Value, json};

use super::super::super::ForgeMethod;
use super::super::v1_wire::{Actor, ChangeRequest, Check, MergeCapabilities};
use super::api::{Api, ApiError, ApiResult, Bound, DEFAULT_MAX_RESPONSE_BYTES};
use super::json::{self, DiffStat, PullRequest, RawComment};

const MAX_PAGE_SIZE: u32 = 50;
const CONVERSATION_PAGE_SIZE: u32 = 50;
const CONVERSATION_PAGES: u32 = 10;
const DIFF_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Bitbucket's change request actions (v1 `definition.changeRequestActions`).
pub(super) const ACTIONS: [&str; 2] = ["merge", "close"];
const VERDICTS: [&str; 3] = ["comment", "approve", "request-changes"];

/// JavaScript's `encodeURIComponent`.
pub(super) fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// A `workspace/slug` repository's API path (v1 `repositorySegments`).
pub(super) struct Repo {
    pub path: String,
    pub workspace: String,
    pub slug: String,
}

pub(super) fn repo(repository: &str) -> ApiResult<Repo> {
    let segments: Vec<&str> = repository
        .split('/')
        .map(super::super::v1_wire::js_trim)
        .filter(|segment| !segment.is_empty())
        .collect();
    let [workspace, slug] = segments.as_slice() else {
        return Err(ApiError::Failed);
    };
    Ok(Repo {
        path: format!(
            "/repositories/{}/{}",
            encode_component(workspace),
            encode_component(slug)
        ),
        workspace: (*workspace).to_owned(),
        slug: (*slug).to_owned(),
    })
}

fn parsed(body: &str) -> ApiResult<Value> {
    serde_json::from_str(body).map_err(|_| ApiError::Failed)
}

/// v1 `bitbucketViewerPermissions`: only merging needs write access.
pub(super) fn viewer_permissions(can_write: bool) -> serde_json::Map<String, Value> {
    let actions: Vec<&str> = ACTIONS
        .iter()
        .copied()
        .filter(|action| *action != "merge" || can_write)
        .collect();
    let value = json!({"actions": actions, "comment": true, "resolve": true, "verdicts": VERDICTS, "requestReviewers": true});
    value.as_object().cloned().unwrap_or_default()
}

/// v1 `CAPABILITIES` of the Bitbucket provider.
pub(super) fn capabilities() -> Value {
    json!({
        "diff": true, "comment": true, "actions": ACTIONS, "mergeMethods": ["merge", "squash", "rebase"],
        "search": true, "reactions": false, "mentions": false,
        "review": {"inlineComment": true, "reply": true, "resolve": true, "verdicts": VERDICTS},
        "reviewers": {"request": true, "listCandidates": true, "searchCandidates": false},
        "edit": {"changeRequest": true, "comment": true},
        "viewedFiles": "environment",
    })
}

/// v1 `toChangeRequest`.
pub(super) fn change_request(pull_request: &PullRequest) -> ChangeRequest {
    ChangeRequest {
        number: u64::try_from(pull_request.number).unwrap_or(0),
        title: pull_request.title.clone(),
        url: pull_request.url.clone(),
        head_branch: pull_request.head_branch.clone(),
        base_branch: pull_request.base_branch.clone(),
        state: pull_request.state.to_owned(),
        is_draft: Some(pull_request.is_draft),
        updated_at: Some(pull_request.updated_at.clone()),
        author: pull_request.author.clone(),
        mergeability: Some("unknown".to_owned()),
        additions: Some(0),
        deletions: Some(0),
        labels: Some(Vec::new()),
        head_sha: pull_request.head_sha.clone(),
        ..ChangeRequest::default()
    }
}

/// The activity a timeline starts from.
pub(super) struct Activity {
    pub comments: Vec<Value>,
    pub comments_truncated: bool,
    pub review_threads: Vec<Value>,
    pub commits: Vec<Value>,
}

impl Api {
    async fn get(&self, bound: &Bound<'_>, url: &str) -> ApiResult<Value> {
        let response = self
            .request(
                bound,
                ForgeMethod::Get,
                url,
                None,
                DEFAULT_MAX_RESPONSE_BYTES,
            )
            .await?;
        parsed(&response.body)
    }

    pub(super) async fn viewer(&self, bound: &Bound<'_>) -> ApiResult<String> {
        let raw = self.get(bound, "/user").await?;
        json::viewer(&raw)
            .map_err(|_| ApiError::Failed)?
            .ok_or(ApiError::Failed)
    }

    /// `getPullRequest`: settlement needs `closed_on`, omitted by default.
    pub(super) async fn pull_request(
        &self,
        bound: &Bound<'_>,
        repo: &Repo,
        number: i64,
    ) -> ApiResult<PullRequest> {
        let raw = self
            .get(
                bound,
                &format!("{}/pullrequests/{number}?fields=%2Bclosed_on", repo.path),
            )
            .await?;
        json::pull_request(&raw).map_err(|_| ApiError::Failed)
    }

    async fn plain_pull_request(
        &self,
        bound: &Bound<'_>,
        repo: &Repo,
        number: i64,
    ) -> ApiResult<PullRequest> {
        let raw = self
            .get(bound, &format!("{}/pullrequests/{number}", repo.path))
            .await?;
        json::pull_request(&raw).map_err(|_| ApiError::Failed)
    }

    pub(super) async fn repository_permission(
        &self,
        bound: &Bound<'_>,
        repo: &Repo,
    ) -> ApiResult<bool> {
        let literal = format!("{}/{}", repo.workspace, repo.slug)
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        let url = format!(
            "/user/workspaces/{}/permissions/repositories?q={}",
            encode_component(&repo.workspace),
            encode_component(&format!("repository.full_name=\"{literal}\""))
        );
        let raw = self.get(bound, &url).await?;
        json::repository_permission(&raw).map_err(|_| ApiError::Failed)
    }

    /// One diffstat page added to `totals`; the next page's link, if any.
    async fn diff_stat_page(
        &self,
        bound: &Bound<'_>,
        url: &str,
        totals: &mut DiffStat,
    ) -> ApiResult<Option<String>> {
        let raw = self.get(bound, url).await?;
        let (page, next) = json::diffstat(&raw).map_err(|_| ApiError::Failed)?;
        totals.additions += page.additions;
        totals.deletions += page.deletions;
        totals.changed_files += page.changed_files;
        Ok(next)
    }

    async fn mergeability(
        &self,
        bound: &Bound<'_>,
        repo: &Repo,
        number: i64,
    ) -> ApiResult<&'static str> {
        let raw = self
            .get(
                bound,
                &format!("{}/pullrequests/{number}/conflicts", repo.path),
            )
            .await?;
        json::conflicts(&raw).map_err(|_| ApiError::Failed)
    }

    /// One statuses page appended to `checks`; the next page's link, if any.
    async fn checks_page(
        &self,
        bound: &Bound<'_>,
        url: &str,
        checks: &mut Vec<Check>,
    ) -> ApiResult<Option<String>> {
        let raw = self.get(bound, url).await?;
        let page = json::statuses(&raw).map_err(|_| ApiError::Failed)?;
        checks.extend(page.items);
        Ok(page.next)
    }

    async fn comments(
        &self,
        bound: &Bound<'_>,
        repo: &Repo,
        number: i64,
    ) -> ApiResult<(Vec<Value>, Vec<Value>, bool)> {
        let mut url = format!(
            "{}/pullrequests/{number}/comments?pagelen={CONVERSATION_PAGE_SIZE}",
            repo.path
        );
        let mut comments = Vec::new();
        let mut entries: Vec<RawComment> = Vec::new();
        let mut page = 1;
        loop {
            let raw = self.get(bound, &url).await?;
            let (more, kept, next) = json::comments(&raw).map_err(|_| ApiError::Failed)?;
            comments.extend(more);
            entries.extend(kept);
            match next {
                Some(next) if page < CONVERSATION_PAGES => {
                    url = next;
                    page += 1;
                }
                next => return Ok((comments, json::review_threads(&entries), next.is_some())),
            }
        }
    }

    async fn commits(&self, bound: &Bound<'_>, repo: &Repo, number: i64) -> ApiResult<Vec<Value>> {
        let mut url = format!(
            "{}/pullrequests/{number}/commits?pagelen={CONVERSATION_PAGE_SIZE}",
            repo.path
        );
        let mut commits = Vec::new();
        loop {
            let raw = self.get(bound, &url).await?;
            let mut page = json::commits(&raw).map_err(|_| ApiError::Failed)?;
            // Each page is oldest first; later pages hold older commits.
            page.items.extend(commits);
            commits = page.items;
            match page.next {
                Some(next) => url = next,
                None => return Ok(commits),
            }
        }
    }

    /// `getPullRequestDiff`: the whole patch, cut at 8 MB.
    pub(super) async fn diff(
        &self,
        bound: &Bound<'_>,
        repo: &Repo,
        number: i64,
        commit: Option<&str>,
    ) -> ApiResult<(String, bool)> {
        if let Some(commit) = commit {
            if !(7..=64).contains(&commit.len()) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(ApiError::Failed);
            }
        }
        let url = match commit {
            None => format!("{}/pullrequests/{number}/diff", repo.path),
            Some(commit) => format!("{}/diff/{commit}", repo.path),
        };
        let response = self
            .request(bound, ForgeMethod::Get, &url, None, DIFF_MAX_BYTES)
            .await?;
        Ok((response.body, response.truncated))
    }

    /// v1 provider `getChangeRequest`. v1 read its five parts concurrently: every first page went
    /// out in this order, and continuation pages followed their own first page's answer. Reading
    /// the first pages in order and the continuations after keeps that request order.
    pub(super) async fn detail(
        &self,
        bound: &Bound<'_>,
        repo: &Repo,
        number: i64,
    ) -> ApiResult<ChangeRequest> {
        let pull_request = self.pull_request(bound, repo, number).await?;
        let mut stat = DiffStat {
            additions: 0,
            deletions: 0,
            changed_files: 0,
        };
        let mut stat_next = self
            .diff_stat_page(
                bound,
                &format!(
                    "{}/pullrequests/{number}/diffstat?pagelen={MAX_PAGE_SIZE}",
                    repo.path
                ),
                &mut stat,
            )
            .await?;
        let mergeability = self.mergeability(bound, repo, number).await?;
        let mut checks = Vec::new();
        let mut checks_next = self
            .checks_page(
                bound,
                &format!(
                    "{}/pullrequests/{number}/statuses?pagelen={CONVERSATION_PAGE_SIZE}",
                    repo.path
                ),
                &mut checks,
            )
            .await?;
        self.repository_permission(bound, repo).await?;
        while let Some(next) = stat_next {
            stat_next = self.diff_stat_page(bound, &next, &mut stat).await?;
        }
        while let Some(next) = checks_next {
            checks_next = self.checks_page(bound, &next, &mut checks).await?;
        }
        let mut detail = change_request(&pull_request);
        detail.mergeability = Some(mergeability.to_owned());
        detail.additions = Some(stat.additions);
        detail.deletions = Some(stat.deletions);
        detail.changed_files = Some(stat.changed_files);
        detail.body = pull_request.body.clone();
        detail.reviewers = pull_request.reviewers.clone();
        detail.checks = json::sort_checks(checks);
        // Bitbucket exposes no strategy permissions; unsupported strategies fail at merge.
        detail.merge_capabilities = MergeCapabilities {
            merge: true,
            squash: true,
            rebase: true,
            fast_forward: None,
        };
        Ok(detail)
    }

    /// v1 provider `getChangeRequestActivity`: comments and commits that cannot be read are left out.
    pub(super) async fn activity(
        &self,
        bound: &Bound<'_>,
        repo: &Repo,
        number: i64,
    ) -> ApiResult<Activity> {
        let pull_request = self.pull_request(bound, repo, number).await?;
        let (comments, threads, truncated) = match self.comments(bound, repo, number).await {
            Ok(read) => read,
            Err(error) if error.recoverable() => (Vec::new(), Vec::new(), true),
            Err(error) => return Err(error),
        };
        let commits = match self.commits(bound, repo, number).await {
            Ok(commits) => commits,
            Err(error) if error.recoverable() => Vec::new(),
            Err(error) => return Err(error),
        };
        let mut all = comments;
        all.extend(pull_request.reviews.clone());
        all.sort_by(|left, right| {
            left["createdAt"]
                .as_str()
                .unwrap_or("")
                .cmp(right["createdAt"].as_str().unwrap_or(""))
        });
        Ok(Activity {
            comments: all,
            comments_truncated: truncated,
            review_threads: threads,
            commits,
        })
    }

    /// v1 `listReviewerCandidates`: workspace members, without the author.
    pub(super) async fn reviewer_candidates(
        &self,
        bound: &Bound<'_>,
        repo: &Repo,
        number: i64,
    ) -> ApiResult<Value> {
        let pull_request = self.plain_pull_request(bound, repo, number).await?;
        let url = format!(
            "/workspaces/{}/members?pagelen={MAX_PAGE_SIZE}",
            encode_component(&repo.workspace)
        );
        let raw = self.get(bound, &url).await?;
        let members = json::workspace_members(&raw).map_err(|_| ApiError::Failed)?;
        let author = pull_request
            .author
            .as_ref()
            .map(|author: &Actor| author.login.clone());
        let candidates: Vec<Value> = members
            .items
            .into_iter()
            .filter(|candidate| candidate["login"].as_str() != author.as_deref())
            .map(|mut candidate| {
                let requested = candidate["id"]
                    .as_str()
                    .is_some_and(|id| pull_request.reviewer_ids.iter().any(|held| held == id));
                candidate["isRequested"] = json!(requested);
                candidate
            })
            .collect();
        Ok(json!({"candidates": candidates, "truncated": members.next.is_some()}))
    }
}
