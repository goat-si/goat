//! Pull request discovery for a Gitea or Forgejo branch (docs/design/forge-gitea.md).
//!
//! The branch's upstream remote (else origin) decides the forge. A remote the provider recognizer
//! calls Forgejo (codeberg.org, a gitea/forgejo host label) or a host the user's tea config or
//! Gitea environment names is read through the helper's `pr.list` with `head:<branch>`, which runs
//! the admitted branch lookup (apps/forge-helper/src/drivers/gitea-branch.ts). Any other remote
//! keeps the gh path. A Gitea remote never falls back to gh.

use std::path::Path;

use goat2_contracts::{
    PullRequestInvolvement, PullRequestListState, PullRequestState, PullRequestSummary,
};

use super::super::cli_credentials::normalize_host;
use super::super::git_actions::GitActionError;
use super::super::git_actions::provider::recognize_remote_url;
use super::super::gitea_credentials::{GiteaCredentialConfig, is_configured_host};
use super::{ForgeHost, PullRequestListInput};

/// Rows per discovery read; the helper's limit is 50.
const DISCOVERY_LIMIT: u8 = 50;

/// Switch for hosts known as Gitea only from the user's tea config or Gitea environment (lane split,
/// AGENTS.md "ship behind a switch until the last piece lands"). Their reads need
/// `gitea_credentials::GiteaCredentials` in `resolve_credential_source_typed`, which lane F wires; until
/// then such a host keeps the gh path it had before. Recognized Gitea/Forgejo names (and their stored
/// credential) are routed regardless.
const AMBIENT_GITEA_HOSTS: bool = false;

/// (`name[:port]`, `owner/repo`) named by a remote URL. HTTP(S) remotes keep their port; SSH remotes
/// carry only the host name. Remotes under a URL subpath are not supported and answer None.
pub(super) fn gitea_remote(remote_url: &str) -> Option<(String, String)> {
    let remote = remote_url.trim();
    let (host, path) = if remote.contains("://") {
        let url = url::Url::parse(remote).ok()?;
        let name = url.host_str()?.to_ascii_lowercase();
        let host = match (url.scheme(), url.port()) {
            ("http" | "https", Some(port)) => format!("{name}:{port}"),
            ("http" | "https" | "ssh" | "git+ssh", _) => name,
            _ => return None,
        };
        (host, url.path().to_owned())
    } else {
        let (authority, path) = remote.split_once(':')?;
        let name = authority.rsplit('@').next()?;
        if name.len() < 2 || name.contains('/') || path.starts_with("//") {
            return None;
        }
        (name.to_ascii_lowercase(), path.to_owned())
    };
    let host = normalize_host(&host)?;
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() != 2
        || parts
            .iter()
            .any(|p| p.is_empty() || *p == "." || *p == ".." || p.starts_with('-'))
    {
        return None;
    }
    Some((host, parts.join("/")))
}

impl ForgeHost {
    /// Open pull requests from `branch` when its remote is Gitea/Forgejo; None for any other forge.
    pub(super) async fn gitea_branch_prs(
        &self,
        cwd: &Path,
        branch: &str,
    ) -> Option<Result<Vec<PullRequestSummary>, GitActionError>> {
        let remote = self
            .git
            .stdout(
                "gitea branch remote",
                cwd,
                &[
                    "config",
                    "--local",
                    "--get",
                    &format!("branch.{branch}.remote"),
                ],
            )
            .await
            .ok()
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty() && name != ".")
            .unwrap_or_else(|| "origin".to_owned());
        let url = self
            .git
            .stdout(
                "gitea remote url",
                cwd,
                &[
                    "config",
                    "--local",
                    "--get",
                    &format!("remote.{remote}.url"),
                ],
            )
            .await
            .ok()?;
        let (host, repository) = gitea_remote(&url)?;
        let recognized = recognize_remote_url(url.trim()).is_some_and(|p| p.kind == "forgejo");
        // Self-hosted names come from the user's own Gitea configuration, read only where ambient
        // logins are allowed (production; test configs opt in like the gh login).
        if !recognized
            && (!AMBIENT_GITEA_HOSTS
                || self.cli_credentials.is_none()
                || !is_configured_host(&GiteaCredentialConfig::default(), &host).await)
        {
            return None;
        }
        let input = PullRequestListInput {
            cwd: cwd.to_path_buf(),
            host: Some(host),
            repository: Some(repository),
            query: Some(format!("head:{branch}")),
            state: PullRequestListState::Open,
            involvement: PullRequestInvolvement::All,
            limit: DISCOVERY_LIMIT,
            cursor: None,
        };
        let page = match self.pull_request_list(input).await {
            Ok(page) => page,
            Err(error) => {
                return Some(Err(GitActionError::Unavailable(format!(
                    "Gitea pull request lookup failed: {error}"
                ))));
            }
        };
        let found: Vec<PullRequestSummary> = page
            .items
            .into_iter()
            .filter(|pr| pr.head_branch == branch && pr.state == PullRequestState::Open)
            .collect();
        if found.is_empty() && page.truncated {
            // A capped scan is no proof that the branch has no pull request: do not cache a miss.
            return Some(Err(GitActionError::Unavailable(
                "The Gitea pull request scan stopped before the last page.".into(),
            )));
        }
        Some(Ok(found))
    }
}

#[cfg(test)]
#[path = "gitea_tests.rs"]
mod tests;
