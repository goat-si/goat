//! Thin adapter over `goat2_contracts::workspace::{HttpsRepoUrl, GithubRepoSlug}` validation
//! rules for `change_thread_workspace` (`PAR-07`).

use goat2_contracts::workspace::{GithubRepoSlug, HttpsRepoUrl};

use super::UsageQueueError;

/// Validates and normalizes an HTTPS-only Git repository URL via `HttpsRepoUrl::parse`.
pub(super) fn validate_https_repo_url(raw: &str, field: &str) -> Result<String, UsageQueueError> {
    HttpsRepoUrl::parse(raw)
        .map(HttpsRepoUrl::into_string)
        .ok_or_else(|| {
            UsageQueueError::invalid_input(field, "must be a valid public https:// repository URL")
        })
}

/// Validates and normalizes a GitHub `owner/repo` shorthand via `GithubRepoSlug::parse`.
pub(super) fn validate_github_repo_slug(raw: &str, field: &str) -> Result<String, UsageQueueError> {
    GithubRepoSlug::parse(raw)
        .map(GithubRepoSlug::into_string)
        .ok_or_else(|| {
            UsageQueueError::invalid_input(field, "must be a valid GitHub owner/repo slug")
        })
}
