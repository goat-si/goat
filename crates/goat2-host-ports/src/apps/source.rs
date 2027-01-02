//! Where the code of an app comes from.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::goat_app::GoatAppSource;
use goat2_host_forge::ForgeError;
use goat2_host_forge::host::{
    ForgeHost, GITHUB_RELEASE_FILE_HOSTS, GitHubRelease, GitHubReleaseAsset,
};
use goat2_host_kit::pinned_fetch::{pinned_fetch, pinned_fetch_https_allowed};
use reqwest::Response;

use super::refusal;
use crate::api::{ErrorCode, SurfaceError};

/// The largest repository archive that is read. The app in it is held to its own, smaller limit.
pub(super) const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
/// The largest answer of the API about one release. It names up to a thousand files.
const MAX_RELEASE_BYTES: usize = 4 * 1024 * 1024;
/// Every host a public release is read from, redirects included.
const RELEASE_HOSTS: [&str; 5] = {
    let [new, objects, old] = GITHUB_RELEASE_FILE_HOSTS;
    ["github.com", "api.github.com", new, objects, old]
};
const API_TIMEOUT: Duration = Duration::from_secs(30);
const FILE_TIMEOUT: Duration = Duration::from_secs(120);

/// A release as GitHub shows it, and who it was shown to.
#[derive(Debug, Clone)]
pub struct AppRelease {
    pub owner: String,
    pub repo: String,
    pub listed: GitHubRelease,
    /// Only the GitHub account of this machine sees it.
    pub is_private: bool,
}

#[async_trait]
pub trait AppSource: Send + Sync {
    /// The zip archive of the repository at the pinned commit.
    async fn archive(&self, source: &GoatAppSource) -> Result<Vec<u8>, Box<SurfaceError>>;

    /// The release with this tag, or the latest stable one.
    async fn release(
        &self,
        _owner: &str,
        _repo: &str,
        _tag: Option<&str>,
    ) -> Result<AppRelease, Box<SurfaceError>> {
        Err(no_releases())
    }

    /// One file of a release, of at most `max_bytes`.
    async fn release_asset(
        &self,
        _release: &AppRelease,
        _asset: &GitHubReleaseAsset,
        _max_bytes: usize,
    ) -> Result<Vec<u8>, Box<SurfaceError>> {
        Err(no_releases())
    }
}

fn no_releases() -> Box<SurfaceError> {
    let message = "This source of apps has no releases.";
    refusal(ErrorCode::Unavailable, "releases_not_supported", message)
}

/// GitHub repositories: a public one without any account, any other with the GitHub account of this machine.
pub struct GitHub(pub Arc<ForgeHost>);

fn unreachable() -> Box<SurfaceError> {
    let message = "GitHub could not be reached.";
    refusal(ErrorCode::Unavailable, "github_unreachable", message)
}

fn too_large(what: &str, max_bytes: usize) -> Box<SurfaceError> {
    const MIB: usize = 1024 * 1024;
    let limit = match max_bytes / MIB {
        0 => format!("{} KiB", max_bytes / 1024),
        mib => format!("{mib} MiB"),
    };
    let message = format!("{what} is larger than {limit}.");
    refusal(ErrorCode::InvalidRequest, "source_too_large", &message)
}

fn release_not_found() -> Box<SurfaceError> {
    let message = "GitHub has no such stable release or tag, or no such file in it, in a public repository of this name, nor in one the GitHub account of this machine can read.";
    refusal(ErrorCode::NotFound, "release_not_found", message)
}

fn rate_limited(message: &str) -> Box<SurfaceError> {
    refusal(ErrorCode::Unavailable, "github_rate_limited", message)
}

fn account_limited() -> Box<SurfaceError> {
    rate_limited(
        "GitHub answers no more requests of this machine's account for now. Try again later.",
    )
}

/// The body of `response`. What it says about its own size is not believed.
async fn body(
    mut response: Response,
    what: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, Box<SurfaceError>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| unreachable())? {
        if body.len() + chunk.len() > max_bytes {
            return Err(too_large(what, max_bytes));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// The archive of a public repository, or none when GitHub shows nobody such a commit.
async fn public_archive(source: &GoatAppSource) -> Result<Option<Vec<u8>>, Box<SurfaceError>> {
    let GoatAppSource {
        owner,
        repo,
        commit_sha,
    } = source;
    let url = format!("https://codeload.github.com/{owner}/{repo}/zip/{commit_sha}");
    let response = (pinned_fetch(&url, &[]).await).map_err(|_| unreachable())?;
    match response.status().as_u16() {
        200..300 => {}
        401 | 403 | 404 => return Ok(None),
        _ => return Err(unreachable()),
    }
    let archive = body(response, "The repository", MAX_ARCHIVE_BYTES).await?;
    Ok(Some(archive))
}

/// The address of something on GitHub, with every part of it escaped.
fn address(host: &str, path: &[&str]) -> Result<String, Box<SurfaceError>> {
    let mut url = url::Url::parse(host).map_err(|_| unreachable())?;
    url.path_segments_mut()
        .map_err(|()| unreachable())?
        .extend(path);
    Ok(url.into())
}

/// A release that GitHub shows to everybody.
enum PublicRelease {
    Found(GitHubRelease),
    /// GitHub shows nobody such a release.
    Hidden,
    /// GitHub answers no more requests without an account for now.
    Limited,
}

async fn public_release(
    owner: &str,
    repo: &str,
    tag: Option<&str>,
) -> Result<PublicRelease, Box<SurfaceError>> {
    let mut path = vec!["repos", owner, repo, "releases"];
    path.extend(tag.map_or(vec!["latest"], |tag| vec!["tags", tag]));
    let url = address("https://api.github.com", &path)?;
    let accept = [("accept", "application/vnd.github+json")];
    let response = pinned_fetch_https_allowed(&url, &RELEASE_HOSTS, &accept, API_TIMEOUT).await;
    let response = response.map_err(|_| unreachable())?;
    match response.status().as_u16() {
        200 => {}
        401 | 404 => return Ok(PublicRelease::Hidden),
        403 | 429 => return Ok(PublicRelease::Limited),
        _ => return Err(unreachable()),
    }
    let release = body(
        response,
        "The list of the release's files",
        MAX_RELEASE_BYTES,
    )
    .await?;
    let release = serde_json::from_slice(&release).map_err(|_| unreachable())?;
    Ok(PublicRelease::Found(release))
}

/// A file of a public release, from where a browser downloads it, which counts as no request to the API.
async fn public_asset(
    release: &AppRelease,
    name: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, Box<SurfaceError>> {
    let (owner, repo) = (&release.owner, &release.repo);
    let tag = &release.listed.tag_name;
    let path = [owner, repo, "releases", "download", tag, name];
    let url = address("https://github.com", &path)?;
    let response = pinned_fetch_https_allowed(&url, &RELEASE_HOSTS, &[], FILE_TIMEOUT).await;
    let response = response.map_err(|_| unreachable())?;
    match response.status().as_u16() {
        200 => body(response, name, max_bytes).await,
        401 | 403 | 404 => Err(release_not_found()),
        _ => Err(unreachable()),
    }
}

#[async_trait]
impl AppSource for GitHub {
    async fn archive(&self, source: &GoatAppSource) -> Result<Vec<u8>, Box<SurfaceError>> {
        if let Some(archive) = public_archive(source).await? {
            return Ok(archive);
        }
        let repository = format!("{}/{}", source.owner, source.repo);
        let read = self
            .0
            .github_archive(&repository, &source.commit_sha, MAX_ARCHIVE_BYTES);
        read.await.map_err(|error| match error {
            ForgeError::PayloadTooLarge => too_large("The repository", MAX_ARCHIVE_BYTES),
            ForgeError::Unauthenticated | ForgeError::Forbidden | ForgeError::NotFound => refusal(
                ErrorCode::NotFound,
                "source_not_found",
                "GitHub has no such commit in a public repository of this name, nor in one the GitHub account of this machine can read.",
            ),
            _ => unreachable(),
        })
    }

    async fn release(
        &self,
        owner: &str,
        repo: &str,
        tag: Option<&str>,
    ) -> Result<AppRelease, Box<SurfaceError>> {
        let is_limited = match public_release(owner, repo, tag).await? {
            PublicRelease::Found(listed) => {
                return Ok(AppRelease {
                    owner: owner.into(),
                    repo: repo.into(),
                    listed,
                    is_private: false,
                });
            }
            PublicRelease::Hidden => false,
            PublicRelease::Limited => true,
        };
        let repository = format!("{owner}/{repo}");
        let listed = match tag {
            Some(tag) => self.0.github_release_by_tag(&repository, tag).await,
            None => self.0.github_release_latest(&repository).await,
        };
        let listed = listed.map_err(|error| match error {
            ForgeError::Unauthenticated if is_limited => rate_limited(
                "GitHub answers no more requests without an account for now. Try again later, or sign in to GitHub on this machine.",
            ),
            ForgeError::RateLimited { .. } => account_limited(),
            ForgeError::Unauthenticated | ForgeError::Forbidden | ForgeError::NotFound => {
                release_not_found()
            }
            _ => unreachable(),
        })?;
        Ok(AppRelease {
            owner: owner.into(),
            repo: repo.into(),
            listed,
            is_private: true,
        })
    }

    async fn release_asset(
        &self,
        release: &AppRelease,
        asset: &GitHubReleaseAsset,
        max_bytes: usize,
    ) -> Result<Vec<u8>, Box<SurfaceError>> {
        if !release.is_private {
            return public_asset(release, &asset.name, max_bytes).await;
        }
        let repository = format!("{}/{}", release.owner, release.repo);
        let read = (self.0).github_release_asset(&repository, asset.id, max_bytes);
        read.await.map_err(|error| match error {
            ForgeError::PayloadTooLarge => too_large(&asset.name, max_bytes),
            ForgeError::RateLimited { .. } => account_limited(),
            ForgeError::Unauthenticated | ForgeError::Forbidden | ForgeError::NotFound => {
                release_not_found()
            }
            _ => unreachable(),
        })
    }
}
