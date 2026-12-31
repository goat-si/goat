//! Where the code of an app comes from.

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::goat_app::GoatAppSource;
use goat2_host_forge::ForgeError;
use goat2_host_forge::host::ForgeHost;
use goat2_host_kit::pinned_fetch::pinned_fetch;

use super::refusal;
use crate::api::{ErrorCode, SurfaceError};

/// The largest repository archive that is read. The app in it is held to its own, smaller limit.
const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;

#[async_trait]
pub trait AppSource: Send + Sync {
    /// The zip archive of the repository at the pinned commit.
    async fn archive(&self, source: &GoatAppSource) -> Result<Vec<u8>, Box<SurfaceError>>;
}

/// GitHub repositories: a public one without any account, any other with the GitHub account of this machine.
pub struct GitHub(pub Arc<ForgeHost>);

fn unreachable() -> Box<SurfaceError> {
    let message = "GitHub could not be reached.";
    refusal(ErrorCode::Unavailable, "github_unreachable", message)
}

fn too_large() -> Box<SurfaceError> {
    let message = "The repository is larger than 64 MiB.";
    refusal(ErrorCode::InvalidRequest, "source_too_large", message)
}

/// The archive of a public repository, or none when GitHub shows nobody such a commit.
async fn public_archive(source: &GoatAppSource) -> Result<Option<Vec<u8>>, Box<SurfaceError>> {
    let GoatAppSource {
        owner,
        repo,
        commit_sha,
    } = source;
    let url = format!("https://codeload.github.com/{owner}/{repo}/zip/{commit_sha}");
    let mut response = (pinned_fetch(&url, &[]).await).map_err(|_| unreachable())?;
    match response.status().as_u16() {
        200..300 => {}
        401 | 403 | 404 => return Ok(None),
        _ => return Err(unreachable()),
    }
    let mut archive = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| unreachable())? {
        if archive.len() + chunk.len() > MAX_ARCHIVE_BYTES {
            return Err(too_large());
        }
        archive.extend_from_slice(&chunk);
    }
    Ok(Some(archive))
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
            ForgeError::PayloadTooLarge => too_large(),
            ForgeError::Unauthenticated | ForgeError::Forbidden | ForgeError::NotFound => refusal(
                ErrorCode::NotFound,
                "source_not_found",
                "GitHub has no such commit in a public repository of this name, nor in one the GitHub account of this machine can read.",
            ),
            _ => unreachable(),
        })
    }
}
