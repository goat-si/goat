//! Where the code of an app comes from.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::goat_app::{GoatAppSource, goat_app_release_tag_ok};
use goat2_host_forge::ForgeError;
use goat2_host_forge::host::{
    ForgeHost, GITHUB_RELEASE_FILE_HOSTS, GitHubRelease, GitHubReleaseAsset,
};
use goat2_host_kit::pinned_fetch::{
    Hop, https_allowed, pinned_fetch, pinned_fetch_https_allowed, pinned_hop_https_allowed,
};
use goat2_host_kit::primitives::{is_lower_hex, now_ms};
use reqwest::Response;
use reqwest::header::{HeaderMap, RETRY_AFTER};

use super::refusal;
use crate::api::{ErrorCode, SurfaceError};

/// The largest repository archive that is read. The app in it is held to its own, smaller limit.
pub(super) const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
/// The largest answer of the API about one release. It names up to a thousand files.
const MAX_RELEASE_BYTES: usize = 4 * 1024 * 1024;
/// The file of a release that names the SHA-256 of each other one.
pub(super) const SUMS: &str = "SHA256SUMS";
pub(super) const MAX_SUMS_BYTES: usize = 64 * 1024;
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

/// The latest stable release, and what it says about its files.
#[derive(Debug, Clone, Default)]
pub struct LatestRelease {
    pub tag: String,
    /// Its SHA256SUMS.
    pub sums: Option<Vec<u8>>,
    /// What the API listed. Nothing when the API was not asked.
    pub assets: Vec<GitHubReleaseAsset>,
    pub commit_sha: Option<String>,
    pub published_at: Option<String>,
}

/// Why there is no answer, and when GitHub wants to be asked again.
#[derive(Debug)]
pub struct NoLatest {
    pub refusal: Box<SurfaceError>,
    pub retry_at_ms: Option<u64>,
}

impl From<Box<SurfaceError>> for NoLatest {
    fn from(refusal: Box<SurfaceError>) -> Self {
        Self {
            refusal,
            retry_at_ms: None,
        }
    }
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

    /// The latest stable release, for a look at what is new. Of a public repository it costs no request of the API.
    async fn latest(&self, _owner: &str, _repo: &str) -> Result<LatestRelease, NoLatest> {
        Err(no_releases().into())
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

/// Where a browser downloads a file of a release, which counts as no request to the API.
fn file_address(
    owner: &str,
    repo: &str,
    tag: &str,
    name: &str,
) -> Result<String, Box<SurfaceError>> {
    let path = [owner, repo, "releases", "download", tag, name];
    address("https://github.com", &path)
}

/// A file of a public release.
async fn public_asset(
    release: &AppRelease,
    name: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, Box<SurfaceError>> {
    let tag = &release.listed.tag_name;
    let url = file_address(&release.owner, &release.repo, tag, name)?;
    let response = pinned_fetch_https_allowed(&url, &RELEASE_HOSTS, &[], FILE_TIMEOUT).await;
    let response = response.map_err(|_| unreachable())?;
    match response.status().as_u16() {
        200 => body(response, name, max_bytes).await,
        401 | 403 | 404 => Err(release_not_found()),
        _ => Err(unreachable()),
    }
}

/// `Retry-After` in seconds or as a date.
fn retry_at_ms(headers: &HeaderMap, now_ms: u64) -> Option<u64> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(now_ms.saturating_add(seconds.saturating_mul(1000)));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    u64::try_from(date.timestamp_millis()).ok()
}

/// Whether GitHub shows everybody what was asked for.
fn is_shown(response: &Response) -> Result<bool, NoLatest> {
    let retry_at_ms = retry_at_ms(response.headers(), now_ms());
    match response.status().as_u16() {
        200 => Ok(true),
        status @ (403 | 429) if status == 429 || retry_at_ms.is_some() => Err(NoLatest {
            refusal: rate_limited("GitHub answers no more requests for now. Try again later."),
            retry_at_ms,
        }),
        401 | 403 | 404 => Ok(false),
        _ => Err(unreachable().into()),
    }
}

/// The tag in the address of the SHA256SUMS of a release of exactly this repository.
fn tag_in(location: &str, owner: &str, repo: &str) -> Option<String> {
    let url = url::Url::parse("https://github.com").ok()?;
    let url = url.join(location).ok()?;
    https_allowed(&url, &["github.com"]).ok()?;
    let path: Vec<_> = url.path_segments()?.collect();
    let [of, name, "releases", "download", tag, SUMS] = path[..] else {
        return None;
    };
    let is_same = of.eq_ignore_ascii_case(owner) && name.eq_ignore_ascii_case(repo);
    (is_same && goat_app_release_tag_ok(tag)).then(|| tag.to_owned())
}

/// What the account of this machine was told instead of a release.
fn no_latest(error: ForgeError) -> NoLatest {
    match error {
        ForgeError::RateLimited { retry_at } => NoLatest {
            refusal: account_limited(),
            retry_at_ms: retry_at,
        },
        ForgeError::Unauthenticated | ForgeError::Forbidden | ForgeError::NotFound => {
            release_not_found().into()
        }
        ForgeError::PayloadTooLarge => too_large(SUMS, MAX_SUMS_BYTES).into(),
        _ => unreachable().into(),
    }
}

/// None: GitHub does not show everybody a release with a SHA256SUMS there.
async fn public_latest(owner: &str, repo: &str) -> Result<Option<LatestRelease>, NoLatest> {
    let path = [owner, repo, "releases", "latest", "download", SUMS];
    let url = address("https://github.com", &path)?;
    let hop = pinned_hop_https_allowed(&url, &RELEASE_HOSTS, &[], API_TIMEOUT).await;
    let tag = match hop.map_err(|_| unreachable())? {
        Hop::Redirect(location) => tag_in(&location, owner, repo),
        Hop::Done(response) => is_shown(&response).map(|_| None)?,
    };
    let Some(tag) = tag else {
        return Ok(None);
    };
    // By its tag, so that the sums are of this release also when another one came out meanwhile.
    let url = file_address(owner, repo, &tag, SUMS)?;
    let response = pinned_fetch_https_allowed(&url, &RELEASE_HOSTS, &[], API_TIMEOUT).await;
    let response = response.map_err(|_| unreachable())?;
    if !is_shown(&response)? {
        return Ok(None);
    }
    let sums = Some(body(response, SUMS, MAX_SUMS_BYTES).await?);
    Ok(Some(LatestRelease {
        tag,
        sums,
        ..LatestRelease::default()
    }))
}

#[async_trait]
impl AppSource for GitHub {
    async fn latest(&self, owner: &str, repo: &str) -> Result<LatestRelease, NoLatest> {
        if let Some(latest) = public_latest(owner, repo).await? {
            return Ok(latest);
        }
        let repository = format!("{owner}/{repo}");
        let listed = self.0.github_release_latest(&repository).await;
        let listed = listed.map_err(no_latest)?;
        if listed.draft || listed.prerelease {
            return Err(release_not_found().into());
        }
        let mut assets = listed.assets.iter();
        let sums = match assets.find(|asset| asset.name == SUMS) {
            Some(sums) => {
                let read = (self.0).github_release_asset(&repository, sums.id, MAX_SUMS_BYTES);
                Some(read.await.map_err(no_latest)?)
            }
            None => None,
        };
        let is_commit = |target: &String| is_lower_hex(target, 40);
        Ok(LatestRelease {
            tag: listed.tag_name,
            sums,
            assets: listed.assets,
            commit_sha: Some(listed.target_commitish).filter(is_commit),
            published_at: listed.published_at,
        })
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_is_read_only_from_the_sums_of_the_repository_that_was_asked_for() {
        let of = |location: &str| tag_in(location, "goat-si", "Canvas");
        let good = "https://github.com/GOAT-SI/canvas/releases/download/v1.2.0/SHA256SUMS";
        assert_eq!(of(good).as_deref(), Some("v1.2.0"));
        let relative = "/goat-si/canvas/releases/download/v1.2.0-rc.1/SHA256SUMS";
        assert_eq!(of(relative).as_deref(), Some("v1.2.0-rc.1"));
        for other in [
            "http://github.com/goat-si/canvas/releases/download/v1.2.0/SHA256SUMS",
            "https://github.com.example.com/goat-si/canvas/releases/download/v1.2.0/SHA256SUMS",
            "https://github.com/somebody/canvas/releases/download/v1.2.0/SHA256SUMS",
            "https://github.com/goat-si/canvas/releases/download/v1.2.0/other",
            "https://github.com/goat-si/canvas/releases/download/main/SHA256SUMS",
            "https://github.com/goat-si/canvas/releases/tag/v1.2.0",
            "https://github.com/login?return_to=/goat-si/canvas",
        ] {
            assert_eq!(of(other), None, "{other}");
        }
    }

    #[test]
    fn github_says_when_it_wants_to_be_asked_again_in_seconds_or_as_a_date() {
        let at = |value: &str| {
            let headers = HeaderMap::from_iter([(RETRY_AFTER, value.parse().unwrap())]);
            retry_at_ms(&headers, 1_000)
        };
        assert_eq!(at("120"), Some(121_000));
        assert_eq!(at("Thu, 01 Jan 1970 00:10:00 GMT"), Some(600_000));
        assert_eq!(at("soon"), None);
        assert_eq!(retry_at_ms(&HeaderMap::new(), 1_000), None);
    }
}
