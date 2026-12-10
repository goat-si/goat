//! Branch discovery from `apps/forge-helper/src/drivers/gitea-branch.ts`.

use std::{collections::HashSet, future::Future};

use super::json::PullRequest;
use crate::forge::ForgeError;

const PAGE_LIMIT: usize = 50;
const MAX_PAGES: usize = 5;

/// `headQueryBranch`, `gitea-branch.ts:30-37`.
pub(super) fn head_query_branch(query: Option<&str>) -> Result<Option<&str>, ForgeError> {
    let Some(branch) = query.and_then(|query| query.strip_prefix("head:")) else {
        return Ok(None);
    };
    if branch.is_empty()
        || branch.encode_utf16().count() > 195
        || branch.chars().any(char::is_whitespace)
    {
        return Ok(None);
    }
    if branch.starts_with('-')
        || branch.contains("..")
        || branch
            .chars()
            .any(|c| c.is_control() || "~^:?*[\\".contains(c))
    {
        return Err(ForgeError::BadRequest);
    }
    Ok(Some(branch))
}

/// `matchesBranch`, `gitea-branch.ts:40-44`.
pub(super) fn matches_branch(pull: &PullRequest, branch: &str) -> bool {
    if pull.head.reference == branch {
        return true;
    }
    pull.head
        .label
        .as_deref()
        .map(str::trim)
        .is_some_and(|label| {
            label == branch
                || label
                    .strip_suffix(branch)
                    .is_some_and(|prefix| prefix.ends_with(':'))
        })
}

/// `headInRepository`, `gitea-branch.ts:47-52`.
pub(super) fn head_in_repository(pull: &PullRequest, repository: &str) -> bool {
    pull.head
        .repo
        .as_ref()
        .is_some_and(|repo| repo.full_name.eq_ignore_ascii_case(repository))
        && pull
            .base
            .repo
            .as_ref()
            .is_none_or(|repo| repo.full_name.eq_ignore_ascii_case(repository))
        && pull.flow != Some(1)
}

/// JavaScript's `encodeURIComponent` for API path segments and head filters.
pub(super) fn encode_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write;
            // Writing to a String cannot fail.
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// `findBranchPullRequests`, `gitea-branch.ts:71-99`. The reader must validate and decode a
/// complete page; `more` follows `readPage`'s link-header rule at lines 56-64.
pub(super) async fn find_branch_pull_requests<F, Fut>(
    repository: &str,
    branch: &str,
    mut get: F,
) -> Result<(Vec<PullRequest>, bool), ForgeError>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<(Vec<PullRequest>, bool), ForgeError>>,
{
    let parts: Vec<_> = repository.split('/').collect();
    if parts.len() != 2
        || parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return Err(ForgeError::BadRequest);
    }
    let base = format!(
        "repos/{}/{}/pulls?state=open&sort=recentupdate&limit={PAGE_LIMIT}",
        encode_component(parts[0]),
        encode_component(parts[1])
    );
    let mut seen = HashSet::new();
    let mut kept = Vec::new();
    for filtered in [true, false] {
        seen.clear();
        kept.clear();
        let mut retry_unfiltered = false;
        for page in 1..=MAX_PAGES {
            let path = if filtered {
                format!("{base}&head={}&page={page}", encode_component(branch))
            } else {
                format!("{base}&page={page}")
            };
            let (rows, more) = get(path).await?;
            if filtered && rows.iter().any(|row| !matches_branch(row, branch)) {
                retry_unfiltered = true;
                break;
            }
            for row in rows {
                if matches_branch(&row, branch) && seen.insert(row.number) {
                    kept.push(row);
                }
            }
            if !more {
                kept.retain(|row| {
                    row.state == "open" && !row.merged && head_in_repository(row, repository)
                });
                return Ok((kept, false));
            }
        }
        if !retry_unfiltered {
            kept.retain(|row| {
                row.state == "open" && !row.merged && head_in_repository(row, repository)
            });
            return Ok((kept, true));
        }
    }
    Err(ForgeError::Transport)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    fn pull(number: u32, branch: &str, repo: &str) -> PullRequest {
        serde_json::from_value(json!({
            "number":number,"title":"work","body":null,"html_url":"https://example.test/pulls/1",
            "user":null,"state":"open","merged":false,
            "head":{"ref":branch,"sha":"abc","repo":{"full_name":repo}},
            "base":{"ref":"main","sha":"def","repo":{"full_name":"o/r"}},
            "created_at":"date","updated_at":"date","closed_at":null,"merged_at":null,"labels":null
        }))
        .unwrap()
    }

    #[test]
    fn head_query_validation() {
        assert_eq!(
            head_query_branch(Some("head:topic/one")).unwrap(),
            Some("topic/one")
        );
        assert_eq!(head_query_branch(Some("head:two words")).unwrap(), None);
        assert!(head_query_branch(Some("head:bad..ref")).is_err());
    }

    #[tokio::test]
    async fn filtered_branch_lookup_matches_ownership() {
        let rows = vec![pull(1, "topic", "o/r"), pull(2, "topic", "fork/r")];
        let (found, truncated) = find_branch_pull_requests("o/r", "topic", move |path| {
            assert_eq!(
                path,
                "repos/o/r/pulls?state=open&sort=recentupdate&limit=50&head=topic&page=1"
            );
            let rows = rows.clone();
            async move { Ok((rows, false)) }
        })
        .await
        .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].number, 1);
        assert!(!truncated);
    }

    #[tokio::test]
    async fn ignored_filter_falls_back_and_reports_truncation() {
        let paths = Arc::new(Mutex::new(Vec::new()));
        let paths_copy = paths.clone();
        let (found, truncated) = find_branch_pull_requests("o/r", "topic", move |path| {
            paths_copy.lock().unwrap().push(path.clone());
            async move {
                if path.contains("&head=") {
                    Ok((vec![pull(3, "other", "o/r")], true))
                } else {
                    Ok((vec![pull(1, "topic", "o/r")], true))
                }
            }
        })
        .await
        .unwrap();
        assert!(truncated);
        assert_eq!(found.len(), 1);
        let paths = paths.lock().unwrap();
        assert_eq!(paths.len(), 6);
        assert!(paths[1].ends_with("&page=1"));
        assert!(paths[5].ends_with("&page=5"));
    }
}
