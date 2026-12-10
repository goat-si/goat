//! Reads several GitLab operations share (v1 `GitLabPullRequestCli.ts` `mergeRequestDetail`,
//! `getDiffRefs`, `getCommitDiffRefs`, `gitLabViewer.ts`).

use super::Call;
use super::api::{GlError, project_path, query};
use super::model::{self, DiffRefs, MergeRequest};

/// `projects/<project>/merge_requests/<iid>`.
pub(crate) fn mr_path(call: &Call) -> String {
    format!(
        "projects/{}/merge_requests/{}",
        project_path(&call.key.repository),
        call.key.number
    )
}

/// `projects/<project>`.
pub(crate) fn project(call: &Call) -> String {
    format!("projects/{}", project_path(&call.key.repository))
}

/// v1 `mergeRequestDetail`: the REST merge request with its diverged commit count.
pub(crate) async fn merge_request(call: &Call) -> Result<MergeRequest, GlError> {
    let path = format!(
        "{}?{}",
        mr_path(call),
        query(&[("include_diverged_commits_count", "true")])
    );
    let value = call.api.get_json(&path).await?;
    model::decode_merge_request(&value).map_err(|_| GlError::Decode)
}

/// v1 `getDiffRefs`: a merge request without diff refs is a failure (`GitLabDiffRefsUnavailableError`).
pub(crate) async fn diff_refs(call: &Call) -> Result<DiffRefs, GlError> {
    let value = call.api.get_json(&mr_path(call)).await?;
    model::decode_diff_refs(&value)
        .map_err(|_| GlError::Decode)?
        .ok_or(GlError::Decode)
}

/// v1 `getCommitDiffRefs`: a commit against its first parent; a root commit is allowed only when
/// asked (empty base and start).
pub(crate) async fn commit_diff_refs(
    call: &Call,
    commit: &str,
    allow_root: bool,
) -> Result<DiffRefs, GlError> {
    let path = format!(
        "projects/{}/repository/commits/{commit}",
        project_path(&call.key.repository)
    );
    let value = call.api.get_json(&path).await?;
    match model::decode_commit_diff_refs(&value).map_err(|_| GlError::Decode)? {
        Some(refs) => Ok(refs),
        None if allow_root => Ok(DiffRefs {
            base_sha: String::new(),
            head_sha: commit.to_owned(),
            start_sha: String::new(),
        }),
        // GitLabDiffCommitParentUnavailableError
        None => Err(GlError::Decode),
    }
}

/// v1 `makeGitLabViewer`: the token's username (`GET user`).
pub(crate) async fn viewer_username(call: &Call) -> Result<String, GlError> {
    let value = call.api.get_json("user").await?;
    let object = model::object(&value).map_err(|_| GlError::Decode)?;
    let username = model::opt_string(object, "username").map_err(|_| GlError::Decode)?;
    model::trimmed(username.as_deref()).ok_or(GlError::Decode)
}
