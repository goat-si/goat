//! The REST implementation of v1's `AzureDevOpsPullRequestCli` (`apps/forge-helper/src/drivers/azure-devops-pr-rest.ts`):
//! one [Scope] per helper `execute` call, which learns the viewer and the project id on the way and
//! records the rate-limit time of the last refusal.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::super::super::ForgeMethod;
use super::super::v1_wire::{Admitted, Check, HttpPool, Label};
use super::blobs::{blob_content, read_blob_zip};
use super::json::{
    self, Change, ChangePage, ItemContent, Iteration, Location, PullRequest, Viewer,
};
use super::repo_ref::{RepoRef, encode_segment};
use super::rest::{Call, Rest, RestError, Route};

const POLICY_EVALUATIONS_PER_PAGE: usize = 100;
const MAX_POLICY_EVALUATIONS: usize = 1000;
const CHANGE_ENTRIES_PER_PAGE: u64 = 2000;
const MAX_CHANGE_ENTRIES: u64 = 10_000;
const MAX_LIST_PAGES: usize = 20;
const BLOB_MAX_BYTES: u64 = 4 * 1024 * 1024;
const BLOB_BATCH_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// v1 `AzureDevOpsPullRequestCliError` kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CliError {
    Authentication,
    RateLimited,
    NotFound,
    /// `AzureDevOpsCommandFailedError`, with the REST failure behind it if any.
    Failed(Option<RestError>),
    /// `AzureDevOpsPullRequestReadError`: an answer that did not decode.
    Read,
    /// `AzureDevOpsPullRequestIncompleteError`.
    Incomplete,
}

pub(super) type CliResult<T> = Result<T, CliError>;

/// Everything one admitted `execute` needs.
pub(super) struct Scope<'a> {
    pub http: &'a HttpPool,
    pub rest: &'a Rest,
    pub repo: &'a RepoRef,
    pub credential: &'a Admitted,
    pub retry_at: Option<u64>,
    project_id: Option<String>,
    viewer: Option<Viewer>,
}

/// One page of v1 `listPullRequests`.
pub(super) struct ListPage {
    pub items: Vec<PullRequest>,
    pub truncated: bool,
    pub cursor_advance: u64,
}

/// v1 `AzureDevOpsIterationChanges`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct IterationChanges {
    pub changes: Vec<Change>,
    pub truncated: bool,
}

fn repository_path(repo: &RepoRef) -> String {
    format!(
        "/_apis/git/repositories/{}",
        encode_segment(&repo.repository)
    )
}

fn pull_request_path(repo: &RepoRef, number: i64) -> String {
    format!("{}/pullRequests/{number}", repository_path(repo))
}

/// `localeCompare(..., { sensitivity: "accent" }) === 0`: equal but for case.
fn same_name(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

fn parse(bytes: &[u8]) -> CliResult<Value> {
    serde_json::from_slice(bytes).map_err(|_| CliError::Read)
}

fn value_array(raw: &Value) -> CliResult<&Vec<Value>> {
    raw.get("value")
        .and_then(Value::as_array)
        .filter(|_| raw.is_object())
        .ok_or(CliError::Read)
}

fn list_status(state: &str) -> &'static str {
    match state {
        "open" => "active",
        "merged" => "completed",
        "closed" => "abandoned",
        _ => "all",
    }
}

/// v1 `sortChecks`: failures first, otherwise in order.
pub(super) fn sort_checks(mut checks: Vec<Check>) -> Vec<Check> {
    checks.sort_by_key(|check| !(check.status == "failure" || check.status == "cancelled"));
    checks
}

impl<'a> Scope<'a> {
    pub(super) fn new(
        http: &'a HttpPool,
        rest: &'a Rest,
        repo: &'a RepoRef,
        credential: &'a Admitted,
    ) -> Self {
        Self {
            http,
            rest,
            repo,
            credential,
            retry_at: None,
            project_id: None,
            viewer: None,
        }
    }

    async fn call(&mut self, call: Call<'_>) -> CliResult<Vec<u8>> {
        match self
            .rest
            .request(self.http, self.repo, self.credential, call)
            .await
        {
            Ok(body) => Ok(body),
            Err(RestError::Unauthenticated) => Err(CliError::Authentication),
            Err(RestError::NotFound) => Err(CliError::NotFound),
            Err(RestError::RateLimited(at)) => {
                if at.is_some() {
                    self.retry_at = at;
                }
                Err(CliError::RateLimited)
            }
            Err(other) => Err(CliError::Failed(Some(other))),
        }
    }

    async fn get_json(&mut self, call: Call<'_>) -> CliResult<Value> {
        let body = self.call(call).await?;
        parse(&body)
    }

    /// A location the provider recorded must still be this request's repository.
    fn checked(&self, location: &Location) -> CliResult<()> {
        if same_name(&location.project, &self.repo.project)
            && same_name(&location.repository, &self.repo.repository)
        {
            Ok(())
        } else {
            Err(CliError::Failed(None))
        }
    }

    /// `viewerOf`: the identity behind the token, once per scope.
    pub(super) async fn viewer(&mut self) -> CliResult<Viewer> {
        if let Some(viewer) = &self.viewer {
            return Ok(viewer.clone());
        }
        let raw = self.get_json(Call::get(Route::ConnectionData)).await?;
        let viewer = json::connection_data(&raw).ok_or(CliError::Authentication)?;
        self.viewer = Some(viewer.clone());
        Ok(viewer)
    }

    async fn project_id(&mut self) -> CliResult<String> {
        if let Some(id) = &self.project_id {
            return Ok(id.clone());
        }
        let path = repository_path(self.repo);
        let raw = self.get_json(Call::get(Route::Project(&path))).await?;
        let id = json::guid(raw.get("project").and_then(|project| project.get("id")))
            .ok_or(CliError::Read)?;
        self.project_id = Some(id.clone());
        Ok(id)
    }

    /// v1 `listPullRequests`: one row past the limit, raw rows counted so decoding cannot end
    /// paging early, the cursor advanced by raw rows consumed.
    pub(super) async fn list_pull_requests(
        &mut self,
        state: &str,
        involvement: &str,
        limit: u64,
        delivered: u64,
    ) -> CliResult<ListPage> {
        let viewer = if involvement == "all" {
            None
        } else {
            Some(self.viewer().await?)
        };
        let path = format!("{}/pullrequests", repository_path(self.repo));
        let mut items: Vec<PullRequest> = Vec::new();
        let mut skip = delivered;
        let mut cursor_advance = 0u64;
        for _ in 0..MAX_LIST_PAGES {
            let remaining = limit.saturating_sub(items.len() as u64);
            let top = remaining + 1;
            let mut query = vec![("searchCriteria.status", list_status(state).to_owned())];
            if let Some(viewer) = &viewer {
                if involvement == "authored" {
                    query.push(("searchCriteria.creatorId", viewer.id.clone()));
                }
                if involvement == "reviewing" {
                    query.push(("searchCriteria.reviewerId", viewer.id.clone()));
                }
            }
            query.push(("searchCriteria.includeLinks", "true".to_owned()));
            if skip != 0 {
                query.push(("$skip", skip.to_string()));
            }
            query.push(("$top", top.to_string()));
            let raw = self
                .get_json(Call::get(Route::Project(&path)).query(query))
                .await?;
            let rows = value_array(&raw)?;
            let batch = json::pull_request_list(rows);
            let raw_count = batch.raw_count as u64;
            let last = usize::try_from(remaining)
                .ok()
                .and_then(|remaining| remaining.checked_sub(1))
                .and_then(|index| batch.raw_indexes.get(index).copied());
            if let Some(last) = last {
                let consumed = last as u64 + 1;
                let keep = usize::try_from(remaining).unwrap_or(usize::MAX);
                items.extend(batch.items.into_iter().take(keep));
                return Ok(ListPage {
                    items,
                    truncated: consumed < raw_count || raw_count == top,
                    cursor_advance: cursor_advance + consumed,
                });
            }
            items.extend(batch.items);
            cursor_advance += raw_count;
            if raw_count < top {
                return Ok(ListPage {
                    items,
                    truncated: false,
                    cursor_advance,
                });
            }
            skip += raw_count;
        }
        Ok(ListPage {
            items,
            truncated: true,
            cursor_advance,
        })
    }

    /// v1 `getPullRequest`: the repository-scoped route binds the answer.
    pub(super) async fn get_pull_request(&mut self, number: i64) -> CliResult<PullRequest> {
        let path = pull_request_path(self.repo, number);
        let raw = self.get_json(Call::get(Route::Project(&path))).await?;
        let pull_request = json::pull_request(&raw)
            .map_err(|_| CliError::Read)?
            .ok_or(CliError::Incomplete)?;
        let Some(location) = pull_request.location.clone() else {
            return Err(CliError::Failed(None));
        };
        if pull_request.number != number {
            return Err(CliError::Failed(None));
        }
        self.checked(&location)?;
        if let Some(id) = json::guid(
            raw.get("repository")
                .and_then(|repository| repository.get("project"))
                .and_then(|project| project.get("id")),
        ) {
            self.project_id = Some(id);
        }
        Ok(pull_request)
    }

    /// v1 `listPolicyChecks`: the policy evaluations of the pull request's code review.
    pub(super) async fn list_policy_checks(
        &mut self,
        number: i64,
        is_draft: bool,
    ) -> CliResult<Vec<Check>> {
        let project = self.project_id().await?;
        let mut checks = Vec::new();
        let mut skip = 0;
        while skip < MAX_POLICY_EVALUATIONS {
            let query = vec![
                (
                    "artifactId",
                    format!("vstfs:///CodeReview/CodeReviewId/{project}/{number}"),
                ),
                ("$top", POLICY_EVALUATIONS_PER_PAGE.to_string()),
                ("$skip", skip.to_string()),
            ];
            let raw = self
                .get_json(
                    Call::get(Route::Project("/_apis/policy/evaluations"))
                        .query(query)
                        .preview(),
                )
                .await?;
            let rows = value_array(&raw)?;
            let page = json::policy_checks(rows, is_draft).map_err(|_| CliError::Read)?;
            checks.extend(page.checks);
            if page.raw_count < POLICY_EVALUATIONS_PER_PAGE {
                return Ok(sort_checks(checks));
            }
            skip += POLICY_EVALUATIONS_PER_PAGE;
        }
        Err(CliError::Read)
    }

    pub(super) async fn list_threads(
        &mut self,
        location: &Location,
        number: i64,
    ) -> CliResult<Vec<Value>> {
        self.checked(location)?;
        let path = format!("{}/threads", pull_request_path(self.repo, number));
        let raw = self.get_json(Call::get(Route::Project(&path))).await?;
        json::threads(&raw).map_err(|_| CliError::Read)
    }

    pub(super) async fn list_labels(
        &mut self,
        location: &Location,
        number: i64,
    ) -> CliResult<Vec<Label>> {
        self.checked(location)?;
        let path = format!("{}/labels", pull_request_path(self.repo, number));
        let raw = self.get_json(Call::get(Route::Project(&path))).await?;
        json::labels(&raw).map_err(|_| CliError::Read)
    }

    pub(super) async fn list_iterations(
        &mut self,
        location: &Location,
        number: i64,
    ) -> CliResult<Vec<Iteration>> {
        self.checked(location)?;
        let path = format!("{}/iterations", pull_request_path(self.repo, number));
        let raw = self.get_json(Call::get(Route::Project(&path))).await?;
        json::iterations(&raw).map_err(|_| CliError::Read)
    }

    pub(super) async fn list_iteration_changes(
        &mut self,
        location: &Location,
        number: i64,
        iteration: i64,
    ) -> CliResult<IterationChanges> {
        self.checked(location)?;
        let path = format!(
            "{}/iterations/{iteration}/changes",
            pull_request_path(self.repo, number)
        );
        let mut changes = Vec::new();
        let mut skip = 0u64;
        loop {
            let query = vec![
                ("$top", CHANGE_ENTRIES_PER_PAGE.to_string()),
                ("$skip", skip.to_string()),
            ];
            let raw = self
                .get_json(Call::get(Route::Project(&path)).query(query))
                .await?;
            let ChangePage {
                changes: page,
                next_skip,
            } = json::iteration_changes(&raw).map_err(|_| CliError::Read)?;
            changes.extend(page);
            match next_skip {
                None => {
                    return Ok(IterationChanges {
                        changes,
                        truncated: false,
                    });
                }
                Some(next) if next <= skip || next >= MAX_CHANGE_ENTRIES => {
                    return Ok(IterationChanges {
                        changes,
                        truncated: true,
                    });
                }
                Some(next) => skip = next,
            }
        }
    }

    pub(super) async fn read_item_content(
        &mut self,
        location: &Location,
        path: &str,
        commit: &str,
    ) -> CliResult<ItemContent> {
        self.checked(location)?;
        if !(40..=64).contains(&commit.len()) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(CliError::Failed(None));
        }
        let route = format!("{}/items", repository_path(self.repo));
        let item = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("/{path}")
        };
        let query = vec![
            ("path", item),
            ("versionDescriptor.versionType", "commit".to_owned()),
            ("versionDescriptor.version", commit.to_owned()),
            ("includeContent", "true".to_owned()),
            ("includeContentMetadata", "true".to_owned()),
            ("$format", "json".to_owned()),
        ];
        let raw = self
            .get_json(Call::get(Route::Project(&route)).query(query))
            .await?;
        json::item_content(&raw).map_err(|_| CliError::Read)
    }

    /// v1 `readBlobs`: one blobs POST answers a zip; anything it cannot carry is left to per-file reads.
    pub(super) async fn read_blobs(
        &mut self,
        location: &Location,
        object_ids: &[String],
    ) -> CliResult<HashMap<String, ItemContent>> {
        self.checked(location)?;
        let mut requested: Vec<(String, String)> = Vec::new();
        for id in object_ids {
            let key = id.to_lowercase();
            if id.len() == 40
                && id.bytes().all(|b| b.is_ascii_hexdigit())
                && !requested.iter().any(|(held, _)| *held == key)
            {
                requested.push((key, id.clone()));
            }
        }
        let mut contents = HashMap::new();
        if requested.is_empty() {
            return Ok(contents);
        }
        let route = format!("{}/blobs", repository_path(self.repo));
        let body = json!(requested.iter().map(|(_, id)| id).collect::<Vec<_>>());
        let call = Call {
            route: Route::Project(&route),
            query: Vec::new(),
            method: ForgeMethod::Post,
            body: Some(serde_json::to_vec(&body).map_err(|_| CliError::Failed(None))?),
            zip: true,
            preview: false,
            mutation: false,
        };
        let zip = match self.call(call).await {
            Ok(zip) => zip,
            // A batch larger than the archive bound is left to per-file reads.
            Err(CliError::Failed(Some(RestError::TooLarge))) => return Ok(contents),
            Err(other) => return Err(other),
        };
        let entries =
            read_blob_zip(&zip, BLOB_MAX_BYTES, BLOB_BATCH_MAX_BYTES).ok_or(CliError::Read)?;
        for (id, bytes) in entries {
            if requested.iter().any(|(held, _)| *held == id) {
                if let Some(content) = blob_content(&bytes) {
                    contents.insert(id, content);
                }
            }
        }
        Ok(contents)
    }
}
