//! Releases of a GitHub repository, and their files, that only the account of this machine can read.

use std::time::Duration;

use goat2_host_kit::pinned_fetch::https_allowed;

use super::archive::{API, as_account};
use super::*;
use crate::forge::credentials::CredentialSnapshot;
use crate::forge::native::{ForgeHttpClient, ForgeHttpConfig, ForgeRequest};

/// Where GitHub sends a reader of a release file.
pub const GITHUB_RELEASE_FILE_HOSTS: [&str; 3] = [
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
    "github-releases.githubusercontent.com",
];
const FILE_TIMEOUT: Duration = Duration::from_secs(120);

/// A release as GitHub's API shows it.
#[derive(Debug, Clone, Deserialize)]
pub struct GitHubRelease {
    pub tag_name: String,
    /// The branch or the commit its author named.
    #[serde(default)]
    pub target_commitish: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub assets: Vec<GitHubReleaseAsset>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GitHubReleaseAsset {
    pub id: u64,
    pub name: String,
    /// `sha256:<hex>`. Files of older releases have none.
    #[serde(default)]
    pub digest: Option<String>,
}

impl ForgeHost {
    /// The latest release of `owner/repo` that is neither a draft nor a pre-release.
    pub async fn github_release_latest(
        &self,
        repository: &str,
    ) -> Result<GitHubRelease, ForgeError> {
        let account = self.github_account(repository).await?;
        release(API, &account, repository, &["latest"]).await
    }

    pub async fn github_release_by_tag(
        &self,
        repository: &str,
        tag: &str,
    ) -> Result<GitHubRelease, ForgeError> {
        let account = self.github_account(repository).await?;
        release(API, &account, repository, &["tags", tag]).await
    }

    /// One file of a release, by the id the release names it with.
    pub async fn github_release_asset(
        &self,
        repository: &str,
        asset_id: u64,
        max_bytes: usize,
    ) -> Result<Vec<u8>, ForgeError> {
        let account = self.github_account(repository).await?;
        let is_file_host = |to: &url::Url| https_allowed(to, &GITHUB_RELEASE_FILE_HOSTS).is_ok();
        let route = format!("/repos/{repository}/releases/assets/{asset_id}");
        asset(API, is_file_host, &account, &route, max_bytes).await
    }
}

async fn release(
    api: &str,
    account: &CredentialSnapshot,
    repository: &str,
    which: &[&str],
) -> Result<GitHubRelease, ForgeError> {
    let client = ForgeHttpClient::new(api, ForgeHttpConfig::default())?;
    let mut url = client.url(&format!("/repos/{repository}/releases"))?;
    let mut path = url
        .path_segments_mut()
        .map_err(|()| ForgeError::Transport)?;
    path.extend(which);
    drop(path);
    let request = as_account(account, url, "application/vnd.github+json")?;
    let answer = client.send(request).await?;
    Ok(answer.error_for_status()?.json()?)
}

/// The API answers with the file, or with an address that is valid for a few minutes and is a credential itself. That one
/// is asked for once, without the token, only where `is_file_host` says so, and appears in no error.
async fn asset(
    api: &str,
    is_file_host: impl Fn(&url::Url) -> bool,
    account: &CredentialSnapshot,
    route: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, ForgeError> {
    let config = ForgeHttpConfig {
        timeout: FILE_TIMEOUT,
        max_body_bytes: max_bytes,
        read_retries: 0,
        ..ForgeHttpConfig::default()
    };
    let client = ForgeHttpClient::new(api, config.clone())?;
    let request = as_account(account, client.url(route)?, "application/octet-stream")?;
    let answer = client.send(request).await?;
    if answer.status() != 302 {
        return Ok(answer.error_for_status()?.into_body());
    }
    let address = answer.header("location");
    let address = address.and_then(|to| url::Url::parse(to).ok());
    let address = address.filter(is_file_host).ok_or(ForgeError::Transport)?;
    let client = ForgeHttpClient::new(&address.origin().ascii_serialization(), config)?;
    let file = client.send(ForgeRequest::get(address).manual_redirects());
    Ok(file.await?.error_for_status()?.into_body())
}

#[cfg(test)]
#[path = "release_tests.rs"]
mod tests;
