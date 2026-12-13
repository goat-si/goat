//! `pull_request.action`: per-action argument rules and the mapping onto the host's existing PR
//! write methods (`docs/design/forge-pr-action.md`). Pure; the host resolves the target and calls
//! `ForgeHost::pull_request_*`, which runs the same permission check as the PR panel.

use goat2_contracts::{
    PullRequestActionMcpInput, PullRequestMcpAction, PullRequestMergeMethod,
    PullRequestReviewerKind,
};
use serde_json::{Value, json};

/// The `ForgeHost` write method a plan calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrWriteMethod {
    RunAction,
    StackAction,
    SubmitReview,
    SetLabels,
    RequestReviewers,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrActionPlan {
    pub method: PrWriteMethod,
    /// Forge input for the method (`PullRequestActionInput`, `PullRequestSubmitReviewInput`, ...
    /// without the project and target fields).
    pub input: Value,
}

const MAX_BODY_UTF16: usize = 65_536;
const MAX_ITEMS: usize = 25;
const MAX_KEY_UTF16: usize = 256;

fn full_sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn trimmed_nonempty(value: &str) -> bool {
    !value.is_empty() && value.trim() == value
}

/// Validate one call and map it. Errors are agent-facing `invalid_params` messages; nothing has
/// been reserved or asked for when they are returned.
pub fn plan_pull_request_action(input: &PullRequestActionMcpInput) -> Result<PrActionPlan, String> {
    use PullRequestMcpAction as A;
    let action = input.action;
    let name = action.as_str();
    if input.client_request_id.trim().is_empty()
        || input.client_request_id.encode_utf16().count() > MAX_KEY_UTF16
    {
        return Err("clientRequestId must be 1 to 256 characters.".into());
    }
    if input.url.is_some() && (input.repository.is_some() || input.number.is_some()) {
        return Err("Pass url, or repository and number, not both.".into());
    }
    // Per-call grants never act on whatever the thread happens to link at dispatch time: the
    // approval is bound to the target named in the call (review R2 P1).
    if action.is_destructive()
        && input.url.is_none()
        && !(input.repository.is_some() && input.number.is_some())
    {
        return Err(format!(
            "{name} needs the pull request named in the call: pass url, or repository and number."
        ));
    }

    let head_rule = match action {
        A::Restack
        | A::Fold
        | A::Retarget
        | A::Merge
        | A::Approve
        | A::RequestChanges
        | A::RerunFailedChecks => Some(true),
        A::Comment => Some(false),
        _ => None,
    };
    match (&input.head_sha, head_rule) {
        (None, Some(true)) => {
            return Err(format!(
                "{name} needs headSha: the full head commit SHA from pull_request.read."
            ));
        }
        (Some(_), None) => return Err(format!("headSha is not used by {name}.")),
        (Some(sha), Some(_)) if !full_sha(sha) => {
            return Err("headSha must be the full 40- or 64-character commit SHA.".into());
        }
        _ => {}
    }
    if input.merge_method.is_some() && action != A::Merge {
        return Err(format!("mergeMethod is not used by {name}."));
    }

    let body_rule = match action {
        A::RequestChanges | A::Comment => Some(true),
        A::Approve => Some(false),
        _ => None,
    };
    match (&input.body, body_rule) {
        (None, Some(true)) => return Err(format!("{name} needs a body.")),
        (Some(_), None) => return Err(format!("body is not used by {name}.")),
        (Some(body), Some(_))
            if body.trim().is_empty() || body.encode_utf16().count() > MAX_BODY_UTF16 =>
        {
            return Err("body must be 1 to 65536 characters and not blank.".into());
        }
        _ => {}
    }

    let wants_labels = matches!(action, A::AddLabels | A::RemoveLabels);
    match (&input.labels, wants_labels) {
        (None, true) => return Err(format!("{name} needs labels.")),
        (Some(_), false) => return Err(format!("labels are not used by {name}.")),
        (Some(labels), true)
            if labels.is_empty()
                || labels.len() > MAX_ITEMS
                || !labels.iter().all(|l| trimmed_nonempty(l)) =>
        {
            return Err("labels must hold 1 to 25 non-blank names.".into());
        }
        _ => {}
    }
    let wants_reviewers = matches!(action, A::RequestReviewers | A::RemoveReviewers);
    match (&input.reviewers, wants_reviewers) {
        (None, true) => return Err(format!("{name} needs reviewers.")),
        (Some(_), false) => return Err(format!("reviewers are not used by {name}.")),
        (Some(reviewers), true)
            if reviewers.is_empty()
                || reviewers.len() > MAX_ITEMS
                || !reviewers
                    .iter()
                    .all(|r| trimmed_nonempty(&r.id) && r.id.encode_utf16().count() <= 256) =>
        {
            return Err("reviewers must hold 1 to 25 entries with a non-blank id.".into());
        }
        _ => {}
    }

    if !action.is_stack()
        && (input.head_ref_name.is_some()
            || input.expected_base_ref_name.is_some()
            || input.parent_number.is_some()
            || input.parent_ref_name.is_some()
            || input.parent_head_sha.is_some())
    {
        return Err(format!("Stack arguments are not used by {name}."));
    }
    let head = input.head_sha.clone();
    let run = |forge_action: &str| {
        let mut value = json!({ "action": forge_action });
        if let Some(sha) = &head {
            value["headSha"] = json!(sha);
        }
        value
    };
    let review = |verdict: &str| {
        let mut value = json!({
            "verdict": verdict,
            "body": input.body.clone().unwrap_or_default(),
            "comments": [],
        });
        if let Some(sha) = &head {
            value["expectedHeadSha"] = json!(sha);
        }
        value
    };
    let plan = |method, input| PrActionPlan { method, input };
    Ok(match action {
        A::Restack | A::Fold | A::Retarget => {
            let (Some(repository), Some(child)) = (input.repository.as_deref(), input.number)
            else {
                return Err("Stack actions require the GitHub child repository and number.".into());
            };
            if repository.len() > 201
                || repository.split('/').count() != 2
                || !repository.split('/').all(|s| {
                    !matches!(s, "" | "." | "..")
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
                })
            {
                return Err("Use a GitHub owner/repository for stack actions.".into());
            }
            let invalid = || {
                format!(
                    "{name} needs distinct GitHub PRs, full SHAs, headRefName, expectedBaseRefName, parentNumber, parentHeadSha and parentRefName."
                )
            };
            let stack = goat2_contracts::PullRequestStackAction {
                action,
                head_sha: head.as_ref().ok_or_else(invalid)?.to_ascii_lowercase(),
                head_ref_name: input.head_ref_name.clone().ok_or_else(invalid)?,
                expected_base_ref_name: input.expected_base_ref_name.clone().ok_or_else(invalid)?,
                parent_number: input.parent_number.ok_or_else(invalid)?,
                parent_head_sha: input
                    .parent_head_sha
                    .as_ref()
                    .ok_or_else(invalid)?
                    .to_ascii_lowercase(),
                parent_ref_name: input.parent_ref_name.clone().ok_or_else(invalid)?,
            };
            if !stack.valid_for(child) {
                return Err(invalid());
            }
            plan(PrWriteMethod::StackAction, json!(stack))
        }
        A::Merge => {
            let mut value = run("merge");
            if let Some(method) = &input.merge_method {
                value["mergeMethod"] = serde_json::to_value(method).expect("merge method");
            }
            plan(PrWriteMethod::RunAction, value)
        }
        A::RerunFailedChecks => plan(PrWriteMethod::RunAction, run("rerun-failed-checks")),
        A::Ready => plan(PrWriteMethod::RunAction, run("ready")),
        A::Draft => plan(PrWriteMethod::RunAction, run("draft")),
        A::Close => plan(PrWriteMethod::RunAction, run("close")),
        A::Reopen => plan(PrWriteMethod::RunAction, run("reopen")),
        A::Approve => plan(PrWriteMethod::SubmitReview, review("approve")),
        A::RequestChanges => plan(PrWriteMethod::SubmitReview, review("request-changes")),
        A::Comment => plan(PrWriteMethod::SubmitReview, review("comment")),
        A::AddLabels | A::RemoveLabels => plan(
            PrWriteMethod::SetLabels,
            json!({ "labels": input.labels, "applied": action == A::AddLabels }),
        ),
        A::RequestReviewers | A::RemoveReviewers => {
            let reviewers: Vec<Value> = input
                .reviewers
                .iter()
                .flatten()
                .map(|r| {
                    json!({
                        "id": r.id,
                        "kind": r.kind.clone().unwrap_or(PullRequestReviewerKind::User),
                    })
                })
                .collect();
            plan(
                PrWriteMethod::RequestReviewers,
                json!({ "reviewers": reviewers, "requested": action == A::RequestReviewers }),
            )
        }
    })
}

/// The merge method shown on an approval card (`None` = the host's default).
pub fn merge_method_label(method: Option<&PullRequestMergeMethod>) -> &'static str {
    match method {
        None => "default method",
        Some(PullRequestMergeMethod::Merge) => "merge commit",
        Some(PullRequestMergeMethod::Squash) => "squash",
        Some(PullRequestMergeMethod::Rebase) => "rebase",
        Some(PullRequestMergeMethod::FastForward) => "fast-forward",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn input(value: Value) -> PullRequestActionMcpInput {
        let mut value = value;
        value["clientRequestId"] = json!("k1");
        serde_json::from_value(value).expect("valid shape")
    }
    fn plan(value: Value) -> Result<PrActionPlan, String> {
        plan_pull_request_action(&input(value))
    }
    const URL: &str = "https://github.com/acme/repo/pull/42";

    #[test]
    fn stack_actions_require_exact_named_layers() {
        for action in ["restack", "fold", "retarget"] {
            let args = json!({
                "action": action, "repository": "acme/repo", "number": 42,
                "headSha": SHA, "headRefName": "feature/top",
                "expectedBaseRefName": if action == "retarget" { "old" } else { "feature/base" },
                "parentNumber": 41, "parentHeadSha": "a".repeat(40),
                "parentRefName": "feature/base"
            });
            let planned = plan(args.clone()).unwrap();
            for key in [
                "action",
                "headSha",
                "headRefName",
                "expectedBaseRefName",
                "parentNumber",
                "parentHeadSha",
                "parentRefName",
            ] {
                assert_eq!(planned.input[key], args[key]);
            }
            for key in [
                "repository",
                "number",
                "headSha",
                "headRefName",
                "expectedBaseRefName",
                "parentNumber",
                "parentHeadSha",
                "parentRefName",
            ] {
                let mut missing = args.clone();
                missing.as_object_mut().unwrap().remove(key);
                assert!(plan(missing).is_err(), "{key}");
            }
            for (key, bad) in [
                ("parentNumber", json!(42)),
                ("parentHeadSha", json!("abc")),
                ("headRefName", json!("feature/base")),
                ("parentRefName", json!("bad..name")),
                ("expectedBaseRefName", json!("refs/heads/base")),
                ("mergeMethod", json!("squash")),
                ("action", json!("merge")),
            ] {
                let mut invalid = args.clone();
                invalid[key] = bad;
                assert!(plan(invalid).is_err(), "{key}");
            }
        }
    }

    #[test]
    fn each_action_maps_onto_the_existing_host_write() {
        let cases = [
            (
                json!({"url":URL,"action":"merge","headSha":SHA,"mergeMethod":"squash"}),
                PrWriteMethod::RunAction,
                json!({"action":"merge","headSha":SHA,"mergeMethod":"squash"}),
            ),
            (
                json!({"url":URL,"action":"merge","headSha":SHA}),
                PrWriteMethod::RunAction,
                json!({"action":"merge","headSha":SHA}),
            ),
            (
                json!({"action":"rerun_failed_checks","headSha":SHA}),
                PrWriteMethod::RunAction,
                json!({"action":"rerun-failed-checks","headSha":SHA}),
            ),
            (
                json!({"action":"ready"}),
                PrWriteMethod::RunAction,
                json!({"action":"ready"}),
            ),
            (
                json!({"action":"draft"}),
                PrWriteMethod::RunAction,
                json!({"action":"draft"}),
            ),
            (
                json!({"repository":"acme/repo","number":42,"action":"close"}),
                PrWriteMethod::RunAction,
                json!({"action":"close"}),
            ),
            (
                json!({"action":"reopen"}),
                PrWriteMethod::RunAction,
                json!({"action":"reopen"}),
            ),
            (
                json!({"action":"approve","headSha":SHA}),
                PrWriteMethod::SubmitReview,
                json!({"verdict":"approve","body":"","comments":[],"expectedHeadSha":SHA}),
            ),
            (
                json!({"action":"request_changes","headSha":SHA,"body":"fix it"}),
                PrWriteMethod::SubmitReview,
                json!({"verdict":"request-changes","body":"fix it","comments":[],"expectedHeadSha":SHA}),
            ),
            (
                json!({"action":"comment","body":"note"}),
                PrWriteMethod::SubmitReview,
                json!({"verdict":"comment","body":"note","comments":[]}),
            ),
            (
                json!({"action":"add_labels","labels":["bug"]}),
                PrWriteMethod::SetLabels,
                json!({"labels":["bug"],"applied":true}),
            ),
            (
                json!({"action":"remove_labels","labels":["bug"]}),
                PrWriteMethod::SetLabels,
                json!({"labels":["bug"],"applied":false}),
            ),
            (
                json!({"action":"request_reviewers","reviewers":[{"id":"octocat"},{"id":"core","kind":"team"}]}),
                PrWriteMethod::RequestReviewers,
                json!({"reviewers":[{"id":"octocat","kind":"user"},{"id":"core","kind":"team"}],"requested":true}),
            ),
            (
                json!({"action":"remove_reviewers","reviewers":[{"id":"octocat"}]}),
                PrWriteMethod::RequestReviewers,
                json!({"reviewers":[{"id":"octocat","kind":"user"}],"requested":false}),
            ),
        ];
        for (args, method, forge) in cases {
            let got = plan(args.clone()).unwrap_or_else(|e| panic!("{args}: {e}"));
            assert_eq!(got.method, method, "{args}");
            assert_eq!(got.input, forge, "{args}");
        }
    }

    #[test]
    fn field_rules_refuse_before_anything_runs() {
        for args in [
            // Merge: named target, full head.
            json!({"action":"merge","headSha":SHA}),
            json!({"repository":"acme/repo","action":"merge","headSha":SHA}),
            json!({"url":URL,"action":"merge"}),
            json!({"url":URL,"action":"merge","headSha":"0123456"}),
            json!({"url":URL,"action":"merge","headSha":"z".repeat(40)}),
            json!({"url":URL,"repository":"acme/repo","action":"merge","headSha":SHA}),
            json!({"url":URL,"action":"merge","headSha":SHA,"body":"x"}),
            // Close names its target and carries no head.
            json!({"action":"close"}),
            json!({"url":URL,"action":"close","headSha":SHA}),
            // Reviews.
            json!({"action":"approve"}),
            json!({"action":"request_changes","headSha":SHA}),
            json!({"action":"request_changes","headSha":SHA,"body":"  "}),
            json!({"action":"comment"}),
            json!({"action":"comment","body":"x".repeat(65_537)}),
            // Re-run is bound to a head.
            json!({"action":"rerun_failed_checks"}),
            // Field belongs to another action.
            json!({"action":"ready","mergeMethod":"squash"}),
            json!({"action":"ready","labels":["a"]}),
            json!({"action":"draft","reviewers":[{"id":"a"}]}),
            json!({"action":"reopen","body":"x"}),
            // Labels and reviewers.
            json!({"action":"add_labels"}),
            json!({"action":"add_labels","labels":[]}),
            json!({"action":"add_labels","labels":[" bug"]}),
            json!({"action":"add_labels","labels":vec!["a"; 26]}),
            json!({"action":"request_reviewers"}),
            json!({"action":"request_reviewers","reviewers":[{"id":""}]}),
        ] {
            assert!(plan(args.clone()).is_err(), "accepted {args}");
        }
        let mut blank_key = input(json!({"action":"ready"}));
        blank_key.client_request_id = " ".into();
        assert!(plan_pull_request_action(&blank_key).is_err());
    }

    #[test]
    fn unknown_fields_and_actions_are_refused_by_the_contract() {
        for args in [
            json!({"action":"ready","clientRequestId":"k","stackNumber":2}),
            json!({"action":"delete-branch","clientRequestId":"k"}),
            json!({"action":"ready"}),
        ] {
            assert!(
                serde_json::from_value::<PullRequestActionMcpInput>(args.clone()).is_err(),
                "{args}"
            );
        }
    }
}
