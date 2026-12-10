//! Capabilities and permission policy for the Forgejo provider.

use super::json::{PullRequest, Repository};
use serde_json::{Value, json};

/// `CAPABILITIES`, `ForgejoPullRequestProvider.ts:42-65`.
pub(super) fn capabilities() -> Value {
    json!({
        "diff":true, "viewedFiles":"environment", "comment":true,
        "actions":["merge","close","reopen","update-branch"],
        "mergeMethods":["merge","squash","rebase","fast-forward"],
        "expectedHeadMergeMethods":["merge","squash","rebase","fast-forward"],
        "updateMethods":["merge","rebase"], "search":false, "reactions":true,
        "mentions":true, "labels":true,
        "review":{"inlineComment":true,"reply":false,"resolve":false,
            "verdicts":["comment","approve","request-changes"]},
        "reviewers":{"request":true,"listCandidates":true,"searchCandidates":false},
        "edit":{"changeRequest":true,"comment":true}
    })
}

/// `permissions`, `ForgejoPullRequestProvider.ts:224-251`.
pub(super) fn permissions(repo: &Repository, pr: &PullRequest, viewer: &str) -> Value {
    let can_write = repo
        .permissions
        .as_ref()
        .is_some_and(|permissions| permissions.push);
    let is_author = pr.user.as_ref().is_some_and(|user| user.login == viewer);
    let can_edit = can_write || is_author;
    let active = !repo.archived.unwrap_or(false);
    let actions: Vec<_> = ["merge", "close", "reopen", "update-branch"]
        .into_iter()
        .filter(|action| {
            active
                && if matches!(*action, "merge" | "update-branch") {
                    can_write
                } else {
                    can_edit
                }
        })
        .collect();
    let verdicts = if !active {
        vec![]
    } else if is_author {
        vec!["comment"]
    } else {
        vec!["comment", "approve", "request-changes"]
    };
    let updates = if !active || !can_write {
        vec![]
    } else if repo.allow_rebase_update.unwrap_or(false) {
        vec!["merge", "rebase"]
    } else {
        vec!["merge"]
    };
    json!({"actions":actions,"comment":active && (!pr.is_locked.unwrap_or(false) || can_write),
        "resolve":false,"verdicts":verdicts,"requestReviewers":active && can_edit,
        "labels":active && can_write,"updateMethods":updates})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn author_can_edit_but_cannot_merge_without_write_access() {
        let repo: Repository = serde_json::from_value(json!({"full_name":"o/r"})).unwrap();
        let pr: PullRequest = serde_json::from_value(json!({
            "number":1,"title":"x","body":null,"html_url":"https://example.test/o/r/pulls/1",
            "user":{"login":"alice"},"state":"open","merged":false,
            "head":{"ref":"x","sha":"a","repo":null},
            "base":{"ref":"main","sha":"b","repo":null},
            "created_at":"now","updated_at":"now","closed_at":null,"merged_at":null,"labels":null
        }))
        .unwrap();
        let value = permissions(&repo, &pr, "alice");
        assert_eq!(value["actions"], json!(["close", "reopen"]));
        assert_eq!(value["verdicts"], json!(["comment"]));
        assert_eq!(value["requestReviewers"], true);
        assert_eq!(value["labels"], false);
    }
}
