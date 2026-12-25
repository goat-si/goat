//! Arguments of goat2 pr.

use std::num::NonZeroU32;

use goat2_contracts::{PULL_REQUEST_DIFF_PATHS_MAX, PullRequestRef};

use super::offline::{flag_value, is_flag};
use super::{CliCommand, ParseError};

const USAGE: &str = "usage: goat2 pr files <url|owner/repo#number> [--cursor <cursor>] [--patch <path>]... | goat2 pr artifacts <url|owner/repo#number> [--id <artifact_id> [--entry <path>]]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrCommand {
    /// The changed files, or with patches the patches of some of them (cursor names their page).
    Files {
        pull_request: PullRequestRef,
        cursor: Option<String>,
        patches: Vec<String>,
    },
    /// The build artifacts, one archive's contents, or one text file in it.
    Artifacts {
        pull_request: PullRequestRef,
        artifact_id: Option<u64>,
        entry: Option<String>,
    },
}

/// owner/repo#12 on github.com, or the https address of a pull request.
fn parse_reference(text: &str) -> Option<PullRequestRef> {
    let number = |text: &str| text.parse::<NonZeroU32>().ok();
    let short = (!text.starts_with("https://"))
        .then(|| text.split_once('#'))
        .flatten();
    let (host, repository, number) = if let Some((repository, id)) = short {
        ("github.com".to_owned(), repository.to_owned(), number(id)?)
    } else {
        let url = url::Url::parse(text).ok()?;
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let host = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str()?),
            None => url.host_str()?.to_owned(),
        };
        let parts: Vec<&str> = url.path_segments()?.collect();
        let kind = parts
            .iter()
            .position(|part| matches!(*part, "pull" | "pulls" | "merge_requests"))?;
        let id = number(parts.get(kind + 1)?)?;
        let mut repository = &parts[..kind];
        if let [rest @ .., "-"] = repository {
            repository = rest;
        }
        (host, repository.join("/"), id)
    };
    let plain = repository.split('/').count() >= 2
        && repository.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        });
    plain.then_some(PullRequestRef {
        host,
        repository,
        number,
    })
}

pub(super) fn parse_pr(args: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let invalid = || ParseError::new("invalid_arguments", USAGE, json);
    let [kind, reference, rest @ ..] = args else {
        return Err(invalid());
    };
    let pull_request = parse_reference(reference).ok_or_else(invalid)?;
    let (mut cursor, mut id, mut entry) = (None, None, None);
    let mut patches: Vec<String> = Vec::new();
    let files = match kind.as_str() {
        "files" => true,
        "artifacts" => false,
        _ => return Err(invalid()),
    };
    let mut at = 0;
    while at < rest.len() {
        let arg = rest[at].as_str();
        let known = if files {
            ["--cursor", "--patch"]
        } else {
            ["--id", "--entry"]
        };
        let flag = (known.into_iter().find(|flag| is_flag(arg, flag))).ok_or_else(invalid)?;
        let value = flag_value(rest, &mut at, flag)
            .filter(|value| !value.is_empty())
            .ok_or_else(invalid)?;
        match flag {
            "--patch" => patches.push(value.to_owned()),
            "--cursor" if cursor.is_none() => cursor = Some(value.to_owned()),
            "--entry" if entry.is_none() => entry = Some(value.to_owned()),
            "--id" if id.is_none() => {
                id = Some(
                    value
                        .parse::<u64>()
                        .ok()
                        .filter(|id| *id > 0)
                        .ok_or_else(invalid)?,
                );
            }
            _ => return Err(invalid()),
        }
        at += 1;
    }
    if patches.len() > PULL_REQUEST_DIFF_PATHS_MAX
        || (!patches.is_empty() && cursor.is_none())
        || (entry.is_some() && id.is_none())
    {
        return Err(invalid());
    }
    Ok(CliCommand::Pr(if files {
        PrCommand::Files {
            pull_request,
            cursor,
            patches,
        }
    } else {
        PrCommand::Artifacts {
            pull_request,
            artifact_id: id,
            entry,
        }
    }))
}
