//! The code of one commit of a GitHub repository that only the account of this machine can read.

use std::time::Duration;

use crate::forge::credentials::CredentialSnapshot;
use crate::forge::native::{ForgeAuth, ForgeHttpClient, ForgeHttpConfig, ForgeRequest};

use super::*;

pub(super) const API: &str = "https://api.github.com";
/// Where GitHub's API sends a reader of an archive.
const ARCHIVES: &str = "https://codeload.github.com";

impl ForgeHost {
    /// The GitHub account of this machine that reads `owner/repo`.
    pub(super) async fn github_account(
        &self,
        repository: &str,
    ) -> Result<CredentialSnapshot, ForgeError> {
        let source = self.resolve_credential_source_typed(Some("github.com"), Some(repository));
        let (source, _) = source.await.map_err(|_| ForgeError::Unauthenticated)?;
        let account = source.snapshot().await;
        account.map_err(|_| ForgeError::Unauthenticated)
    }

    /// The zip archive of `owner/repo` at a full commit SHA, read with the GitHub account of this machine. A repository
    /// that account cannot read is NotFound, as GitHub says.
    pub async fn github_archive(
        &self,
        repository: &str,
        commit_sha: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>, ForgeError> {
        let account = self.github_account(repository).await?;
        let route = format!("/repos/{repository}/zipball/{commit_sha}");
        archive(API, ARCHIVES, &account, &route, max_bytes).await
    }
}

/// A request to the API in the name of `account`. A redirect comes back to the caller, without being followed.
pub(super) fn as_account(
    account: &CredentialSnapshot,
    url: url::Url,
    accept: &str,
) -> Result<ForgeRequest, ForgeError> {
    let identity = account.identity();
    if identity.provider() != "github" {
        return Err(ForgeError::Unauthenticated);
    }
    let token = account.value().ok_or(ForgeError::Unauthenticated)?;
    Ok(ForgeRequest::get(url)
        .auth(ForgeAuth::bearer(token))
        .credential(identity)
        .header("accept", accept)
        .manual_redirects())
}

/// The API answers with an address that is valid for five minutes and is a credential itself. It is asked for without the
/// token, only at `archives`, and appears in no error.
async fn archive(
    api: &str,
    archives: &str,
    account: &CredentialSnapshot,
    route: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, ForgeError> {
    let client = ForgeHttpClient::new(api, ForgeHttpConfig::default())?;
    let request = as_account(account, client.url(route)?, "application/vnd.github+json")?;
    let answer = client.send(request).await?;
    if answer.status() != 302 {
        // Also a success is no archive here: GitHub always sends the reader on.
        answer.error_for_status()?;
        return Err(ForgeError::Transport);
    }
    let address = answer.header("location");
    let address = address.and_then(|to| url::Url::parse(to).ok());
    let address = address.ok_or(ForgeError::Transport)?;

    let config = ForgeHttpConfig {
        timeout: Duration::from_secs(120),
        max_body_bytes: max_bytes,
        read_retries: 0,
        ..ForgeHttpConfig::default()
    };
    // The client refuses an address of any other origin.
    let client = ForgeHttpClient::new(archives, config)?;
    let archive = client.send(ForgeRequest::get(address)).await?;
    Ok(archive.error_for_status()?.into_body())
}

#[cfg(test)]
#[path = "archive_tests.rs"]
mod tests;
