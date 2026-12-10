//! Forgejo provider operations.
use super::super::v1_bridge::{Call, ClientPool, DiffInput, Failure, FailureReason, V1Result};
use super::{
    ForgejoProvider, api,
    branch::encode_component,
    http,
    json::{self, PullRequest, User},
};
use crate::forge::native::ForgeMethod;
use serde_json::{Value, json};

impl ForgejoProvider {
    pub(crate) fn new(pool: ClientPool) -> Self {
        Self { pool }
    }

    /// `repoPath`, `ForgejoPullRequestProvider.ts:76-77`.
    pub(super) fn repo_path(call: &Call) -> String {
        format!(
            "repos/{}",
            call.repository
                .split('/')
                .map(encode_component)
                .collect::<Vec<_>>()
                .join("/")
        )
    }

    /// `pullPath`, `ForgejoPullRequestProvider.ts:78-79`.
    pub(super) fn pull_path(call: &Call, number: u32) -> String {
        format!("{}/pulls/{number}", Self::repo_path(call))
    }

    /// `issuePath`, `ForgejoPullRequestProvider.ts:80-81`.
    pub(super) fn issue_path(call: &Call, number: u32) -> String {
        format!("{}/issues/{number}", Self::repo_path(call))
    }

    /// `getPull`, `ForgejoPullRequestProvider.ts:202-211`.
    pub(super) async fn get_pull(&self, call: &Call, number: u32) -> V1Result<PullRequest> {
        api::read(&self.pool, call, &Self::pull_path(call, number)).await
    }

    /// `getViewer`, `ForgejoPullRequestProvider.ts:214-219`.
    pub(super) async fn get_viewer(&self, call: &Call) -> V1Result<String> {
        let user: User = api::read(&self.pool, call, "user").await?;
        Ok(user.login)
    }

    /// `getChangeRequestSummary`, `ForgejoPullRequestProvider.ts:370`.
    pub(super) async fn get_summary(&self, call: &Call, number: u32) -> V1Result<Value> {
        Ok(json::change_request(&self.get_pull(call, number).await?))
    }

    /// `getDiff`, `ForgejoPullRequestProvider.ts:481-493`.
    pub(super) async fn get_diff(&self, call: &Call, input: &DiffInput) -> V1Result<Value> {
        let path = match &input.commit {
            Some(commit) if !commit.is_empty() => format!(
                "{}/git/commits/{}.diff",
                Self::repo_path(call),
                encode_component(commit)
            ),
            _ => format!("{}.diff", Self::pull_path(call, input.number)),
        };
        let response = http::request(&self.pool, call, ForgeMethod::Get, &path, None).await?;
        let patch = std::str::from_utf8(response.body())
            .map_err(|_| Failure::new(FailureReason::Failed))?;
        Ok(json!({"patch":patch,"truncated":false,"nextCursor":null}))
    }
}
