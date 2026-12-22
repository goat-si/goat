//! Pull request and issue links: the one reading of a pasted or tapped forge URL.
//!
//! The pull request half accepts and refuses the same URLs as the host's `pull_request.link`
//! (`goat2-host-mcp-dispatch` `mcp/extra_dispatch/pr_links.rs` `parse_pr_url`), so a link a client
//! recognizes is one the host can link.

use std::num::NonZeroU32;

use goat2_contracts::{IssueRef, PullRequestRef};
use thiserror::Error;

/// Why a string is not a pull request or issue link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ForgeUrlError {
    #[error("the link is empty")]
    Empty,
    #[error("the link is not a valid URL")]
    Malformed,
    #[error("the link must use http or https")]
    UnsupportedScheme,
    #[error("the link has no host")]
    MissingHost,
    #[error("the link does not point to a supported page")]
    UnsupportedPath,
    #[error("the link has an invalid repository path")]
    InvalidRepository,
    #[error("the link has an invalid number")]
    InvalidNumber,
}

/// A pull request link: its identity and the URL of its main page, without query or credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPullRequestUrl {
    pub reference: PullRequestRef,
    pub canonical_url: String,
}

/// An issue link: its identity and the URL of its main page, without query or credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedIssueUrl {
    pub reference: IssueRef,
    pub canonical_url: String,
}

struct ForgeLink {
    host: String,
    repository: String,
    number: NonZeroU32,
    canonical_url: String,
}

/// Read a GitHub, GitLab, Gitea/Forgejo or Bitbucket pull or merge request link.
pub fn parse_pull_request_url(raw: &str) -> Result<ParsedPullRequestUrl, ForgeUrlError> {
    let link = parse(
        raw,
        &["merge_requests"],
        &["pull", "pulls", "merge_requests", "pull-requests"],
    )?;
    Ok(ParsedPullRequestUrl {
        reference: PullRequestRef {
            host: link.host,
            repository: link.repository,
            number: link.number,
        },
        canonical_url: link.canonical_url,
    })
}

/// Read a GitHub, GitLab, Gitea/Forgejo or Bitbucket issue link.
pub fn parse_issue_url(raw: &str) -> Result<ParsedIssueUrl, ForgeUrlError> {
    let link = parse(raw, &["issues", "work_items"], &["issues"])?;
    Ok(ParsedIssueUrl {
        reference: IssueRef {
            host: link.host,
            repository: link.repository,
            number: link.number,
        },
        canonical_url: link.canonical_url,
    })
}

/// `scoped` pages follow GitLab's `/-/`, `plain` pages follow the repository directly.
fn parse(raw: &str, scoped: &[&str], plain: &[&str]) -> Result<ForgeLink, ForgeUrlError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ForgeUrlError::Empty);
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| ForgeUrlError::Malformed)?;
    let scheme = parsed.scheme();
    if scheme != "https" && scheme != "http" {
        return Err(ForgeUrlError::UnsupportedScheme);
    }
    let host = parsed
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or(ForgeUrlError::MissingHost)?;
    let host = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
    .to_ascii_lowercase();
    let segments: Vec<&str> = parsed
        .path_segments()
        .map(|segments| segments.filter(|segment| !segment.is_empty()).collect())
        .unwrap_or_default();

    let scoped_at = (2..segments.len().saturating_sub(2))
        .find(|at| segments[*at] == "-" && scoped.contains(&segments[at + 1]))
        .map(|at| (at, at + 1));
    let plain_at = || {
        (2..segments.len().saturating_sub(1))
            .find(|at| plain.contains(&segments[*at]))
            .map(|at| (at, at))
    };
    let (repository_end, page) = scoped_at
        .or_else(plain_at)
        .ok_or(ForgeUrlError::UnsupportedPath)?;
    let repository = &segments[..repository_end];
    if repository
        .iter()
        .any(|segment| matches!(*segment, "." | ".."))
    {
        return Err(ForgeUrlError::InvalidRepository);
    }
    let number = segments[page + 1]
        .parse::<u32>()
        .ok()
        .and_then(NonZeroU32::new)
        .ok_or(ForgeUrlError::InvalidNumber)?;
    let repository = repository.join("/");
    let kind = segments[repository_end..=page].join("/");
    Ok(ForgeLink {
        canonical_url: format!("{scheme}://{host}/{repository}/{kind}/{number}"),
        host,
        repository,
        number,
    })
}
