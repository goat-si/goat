//! Pull request detail reads and actions.
//!
//! Split out of `extra_dispatch.rs` (PART_HOT W3 slice 5); items keep their `extra_dispatch::` paths.

use super::*;

#[derive(Clone, Copy)]
pub(super) enum PrDetailMode {
    Read,
    Checks,
    Activity,
}

pub(super) async fn handle_pr_detail(
    host: &Host,
    caller: &Caller,
    args: Value,
    mode: PrDetailMode,
) -> SurfaceResult {
    let (thread_id, url, number, repository) = match mode {
        PrDetailMode::Read => match serde_json::from_value::<PullRequestReadArgs>(args) {
            Ok(a) => (a.thread_id, a.url, a.number, a.repository),
            Err(err) => return invalid_params(err.to_string()),
        },
        PrDetailMode::Checks => match serde_json::from_value::<PullRequestChecksArgs>(args) {
            Ok(a) => (a.thread_id, a.url, a.number, a.repository),
            Err(err) => return invalid_params(err.to_string()),
        },
        PrDetailMode::Activity => match serde_json::from_value::<PullRequestActivityArgs>(args) {
            Ok(a) => (a.thread_id, a.url, a.number, a.repository),
            Err(err) => return invalid_params(err.to_string()),
        },
    };
    let card = match resolve_thread_target(host, caller, thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    let (cwd, pr_ref) = match resolve_pr_target(host, &card, url, number, repository).await {
        Ok(found) => found,
        Err(res) => return *res,
    };
    // A read names its pull request, so a thread folder that is not on this host (another
    // machine's or OS's path) reads through the host's own credential context instead.
    let cwd = host.forge().credential_context_cwd(&cwd).await;

    let activity = if matches!(mode, PrDetailMode::Activity) {
        match host
            .forge()
            .pull_request_activity(cwd.clone(), pr_ref.clone())
            .await
        {
            Ok(activity) => Some(activity),
            Err(err) => return forge_error_to_surface(err),
        }
    } else {
        None
    };
    match host
        .forge()
        .pull_request_get(cwd, pr_ref, true, false)
        .await
    {
        Ok((summary, detail)) => match mode {
            PrDetailMode::Read => SurfaceResult::ok(json!({
                "threadId": card.id,
                "pullRequest": summary,
                "detail": detail,
            })),
            PrDetailMode::Checks => {
                let checks = detail
                    .as_ref()
                    .and_then(|d| d.checks.clone())
                    .unwrap_or_default();
                SurfaceResult::ok(json!({
                    "threadId": card.id,
                    "url": summary.url,
                    "checksState": summary.checks_state,
                    "checks": checks,
                }))
            }
            PrDetailMode::Activity => {
                let activity = activity.expect("activity mode reads activity");
                let reviewers = detail
                    .as_ref()
                    .and_then(|d| d.reviewers.clone())
                    .unwrap_or_default();
                SurfaceResult::ok(json!({
                    "threadId": card.id,
                    "url": summary.url,
                    "state": summary.state,
                    "reviewDecision": summary.review_decision,
                    "updatedAt": summary.updated_at,
                    "syncedAt": summary.synced_at,
                    "reviewers": reviewers,
                    "activity": activity.comments,
                    "commentsTruncated": activity.comments_truncated,
                    "reviewThreadsTruncated": activity.review_threads_truncated,
                    "viewer": activity.viewer,
                    "checkRuns": activity.check_runs,
                    "checks": detail.as_ref().and_then(|d| d.checks.clone()).unwrap_or_default(),
                }))
            }
        },
        Err(err) => forge_error_to_surface(err),
    }
}

// ------------------------------------------------------------------ Pull Request Actions

/// Where a pull request tool acts: the checkout whose credential reaches the forge (the link's,
/// else the thread's worktree) and the pull request named by `url`, `repository` + `number`,
/// or the thread's link.
pub(super) async fn resolve_pr_target(
    host: &Host,
    card: &ThreadCard,
    url: Option<String>,
    number: Option<u64>,
    repository: Option<String>,
) -> Result<(PathBuf, goat2_contracts::PullRequestRef), Box<SurfaceResult>> {
    let linked = match lookup_linked_pr(host, &card.id).await {
        Ok(found) => found,
        Err(err) => {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to read linked pull request: {err}"),
                true,
            )));
        }
    };
    // A link stored before links checked their folder may hold a path that is not on this host.
    let linked_cwd = match linked.as_ref().map(|(c, _)| c.clone()) {
        Some(c) if crate::forge::host::is_local_folder(&c).await => Some(c),
        _ => None,
    };
    let cwd = match linked_cwd {
        Some(c) => c,
        None => match crate::worktree::wiring::resolve_thread_cwd(card).await {
            Ok(path) => PathBuf::from(path),
            Err(err) => {
                return Err(Box::new(SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "worktree_missing",
                    err.to_string(),
                    false,
                )));
            }
        },
    };

    let pr_ref = if let Some(raw_url) = url {
        match parse_pr_url(&raw_url) {
            Ok(parsed) => goat2_contracts::PullRequestRef {
                host: parsed.host,
                repository: parsed.repository,
                number: parsed.number,
            },
            Err(msg) => return Err(Box::new(invalid_params(msg))),
        }
    } else if let (Some(repo), Some(num)) = (repository.as_deref(), number) {
        match parse_repo_and_number(repo, num) {
            Ok((pr_ref, _)) => pr_ref,
            Err(msg) => return Err(Box::new(invalid_params(msg))),
        }
    } else if repository.is_some() || number.is_some() {
        let Some((_, summary)) = linked.as_ref() else {
            return Err(Box::new(invalid_params(
                "Pass both repository and number, pass url, or link a pull request to this thread first.",
            )));
        };
        let repo = repository.as_deref().unwrap_or(&summary.repository);
        let num = number.unwrap_or_else(|| u64::from(summary.number.get()));
        match parse_repo_and_number(repo, num) {
            Ok((mut pr_ref, _)) => {
                if repository.is_none() {
                    pr_ref.host = summary.host.clone();
                }
                pr_ref
            }
            Err(msg) => return Err(Box::new(invalid_params(msg))),
        }
    } else if let Some((_, summary)) = linked {
        goat2_contracts::PullRequestRef {
            host: summary.host,
            repository: summary.repository,
            number: summary.number,
        }
    } else {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::NotFound,
            "pull_request_not_found",
            "No pull request is linked to this thread; pass url or repository and number.",
            false,
        )));
    };

    Ok((cwd, pr_ref))
}

/// Approval policy for one `pull_request.action` call. Stack actions, merge and close are asked per call and
/// bound to the named target, head, method and key; every other action shares the `pr.write`
/// grant, which is not `pull_request.link`'s `pr.open` (docs/design/forge-pr-action.md, rule 4).
// discipline-allow: suppression-reason SurfaceResult is the MCP handlers' refusal type, as for the other handlers in this file.
#[allow(clippy::result_large_err)]
pub(super) fn pr_action_policy(
    input: &goat2_contracts::PullRequestActionMcpInput,
) -> Result<ExtraWritePolicy, SurfaceResult> {
    let action = input.action;
    if !action.is_destructive() {
        return Ok(ExtraWritePolicy {
            scope: "pr.write".to_owned(),
            allow_session: true,
            summary: "Allow this agent to change pull requests on their forge?".to_owned(),
            detail: format!(
                "The agent wants to run pull_request.action ({}) to change a pull request on its forge: reviews, labels, reviewers, ready or draft, reopen, or re-running failed checks.",
                action.as_str()
            ),
            handoff_title: "This needs a person's pr.write approval for pull_request.action. GOAT asked them on the needs-you card; call again with the same arguments once they answer."
                .to_owned(),
        });
    }
    let target = explicit_pr_target(input)?;
    let head = input.head_sha.as_deref().unwrap_or("");
    if action.is_stack() {
        use sha2::{Digest, Sha256};
        let encoded =
            serde_json::to_vec(input).map_err(|_| invalid_params("Invalid stack action."))?;
        let fingerprint = format!("{:x}", Sha256::digest(encoded));
        let verb = action.as_str();
        let parent = input
            .parent_number
            .ok_or_else(|| invalid_params("Missing parentNumber."))?;
        let name = format!("{}#{}", target.repository, target.number);
        let effect = match action {
            goat2_contracts::PullRequestMcpAction::Restack => {
                "Fast-forward the child to the checked merge commit."
            }
            goat2_contracts::PullRequestMcpAction::Fold => {
                "Write one squash commit to the parent branch. The child stays open."
            }
            _ => "Change the child base to the named parent branch.",
        };
        return Ok(ExtraWritePolicy {
            scope: format!("pr.merge:{fingerprint}"),
            allow_session: false,
            summary: format!("Allow {verb} for {name} with parent #{parent}?"),
            detail: format!(
                "{effect} Child {}/{name} on {} at {head}, currently targeting {}. Parent #{parent} on {} at {}.",
                target.host,
                input.head_ref_name.as_deref().unwrap_or_default(),
                input.expected_base_ref_name.as_deref().unwrap_or_default(),
                input.parent_ref_name.as_deref().unwrap_or_default(),
                input.parent_head_sha.as_deref().unwrap_or_default()
            ),
            handoff_title: format!(
                "This {verb} needs approval for {name} and parent #{parent}. Retry with the same arguments after approval."
            ),
        });
    }
    let method = input
        .merge_method
        .as_ref()
        .map(|m| {
            serde_json::to_value(m)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
        })
        .unwrap_or_default()
        .unwrap_or_default();
    let number = target.number.to_string();
    let host_lc = target.host.to_ascii_lowercase();
    let repo_lc = target.repository.to_ascii_lowercase();
    let fingerprint = crate::util::stable_id(&[
        &host_lc,
        &repo_lc,
        &number,
        action.as_str(),
        head,
        &method,
        input.client_request_id.as_str(),
    ]);
    let name = format!("{}#{}", target.repository, target.number);
    let (summary, detail) = if action == goat2_contracts::PullRequestMcpAction::Merge {
        let short = head.get(..12).unwrap_or(head);
        let label =
            goat2_host_ports::mcp::pr_action::merge_method_label(input.merge_method.as_ref());
        (
            format!("Allow this agent to merge {name} at {short} ({label})?"),
            format!(
                "The agent wants to run pull_request.action to merge {}/{name} at head {head} ({label}). The forge refuses if the head has moved. A merge cannot be undone from GOAT.",
                target.host
            ),
        )
    } else {
        (
            format!("Allow this agent to close {name}?"),
            format!(
                "The agent wants to run pull_request.action to close {}/{name} without merging it.",
                target.host
            ),
        )
    };
    Ok(ExtraWritePolicy {
        scope: format!("pr.merge:{fingerprint}"),
        allow_session: false,
        summary,
        detail,
        handoff_title: format!(
            "This needs a person's approval to {} {name}. GOAT asked them on the needs-you card; call again with the same arguments once they answer.",
            action.as_str()
        ),
    })
}

/// The pull request a per-call grant names in its own arguments (never the thread's link).
// discipline-allow: suppression-reason SurfaceResult is the MCP handlers' refusal type, as for the other handlers in this file.
#[allow(clippy::result_large_err)]
pub(super) fn explicit_pr_target(
    input: &goat2_contracts::PullRequestActionMcpInput,
) -> Result<goat2_contracts::PullRequestRef, SurfaceResult> {
    if let Some(raw) = input.url.as_deref() {
        let parsed = parse_pr_url(raw).map_err(invalid_params)?;
        return Ok(goat2_contracts::PullRequestRef {
            host: parsed.host,
            repository: parsed.repository,
            number: parsed.number,
        });
    }
    match (input.repository.as_deref(), input.number) {
        (Some(repo), Some(number)) => parse_repo_and_number(repo, u64::from(number.get()))
            .map(|(target, _)| target)
            .map_err(invalid_params),
        _ => Err(invalid_params(format!(
            "{} needs the pull request named in the call: pass url, or repository and number.",
            input.action.as_str()
        ))),
    }
}

/// Shape, per-action rules, target thread and (for per-call grants) the named target, checked
/// before any key is reserved or any approval card opens.
// discipline-allow: suppression-reason SurfaceResult is the MCP handlers' refusal type, as for the other handlers in this file.
#[allow(clippy::result_large_err)]
pub(super) fn validate_pr_action(
    host: &Host,
    caller: &Caller,
    args: &Value,
) -> Result<
    (
        goat2_contracts::PullRequestActionMcpInput,
        ThreadCard,
        ExtraWritePolicy,
    ),
    SurfaceResult,
> {
    let input: goat2_contracts::PullRequestActionMcpInput =
        serde_json::from_value(args.clone()).map_err(|err| invalid_params(err.to_string()))?;
    goat2_host_ports::mcp::pr_action::plan_pull_request_action(&input).map_err(invalid_params)?;
    if let Some(raw) = input.url.as_deref() {
        parse_pr_url(raw).map_err(invalid_params)?;
    }
    if let (Some(repo), Some(number)) = (input.repository.as_deref(), input.number) {
        parse_repo_and_number(repo, u64::from(number.get())).map_err(invalid_params)?;
    }
    let card = resolve_thread_target(host, caller, input.thread_id.as_ref())
        .map_err(|err| SurfaceResult::from(*err))?;
    let policy = pr_action_policy(&input)?;
    Ok((input, card, policy))
}

/// The error an agent sees for a refused or uncertain pull request write.
pub(super) fn pr_action_error(err: ForgeHostError) -> SurfaceResult {
    use crate::forge::host::ForgeHost;
    if matches!(err, ForgeHostError::PartialRerunUnknown { .. }) {
        return forge_error_to_surface(err);
    }
    if ForgeHost::is_pull_request_write_outcome_unknown(&err) {
        return SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "The change may have been applied. Read the pull request first (pull_request.read; pull_request.activity for reviews); do not resend with a new clientRequestId, and tell the user if the outcome cannot be confirmed.",
            false,
        );
    }
    if ForgeHost::is_pull_request_head_changed(&err) {
        return SurfaceResult::err(
            ErrorCode::Conflict,
            "head_changed",
            "The pull request head moved since the headSha you passed; nothing was written. Read it again and decide on the new head.",
            false,
        );
    }
    if ForgeHost::is_pull_request_write_not_permitted(&err) {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "This forge or the signed-in account may not do this to the pull request; nothing was written.",
            false,
        );
    }
    forge_error_to_surface(err)
}

pub(super) async fn handle_pr_action(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let (input, card, policy) = match validate_pr_action(host, caller, &args) {
        Ok(found) => found,
        Err(res) => return res,
    };
    let plan = match goat2_host_ports::mcp::pr_action::plan_pull_request_action(&input) {
        Ok(plan) => plan,
        Err(msg) => return invalid_params(msg),
    };
    // The router asked before reserving the key; this finds that standing (or refuses a direct
    // call that skipped the router).
    if let Err(res) = enforce_extra_write_policy(host, caller, "pull_request.action", policy).await
    {
        return res;
    }
    let (cwd, pr_ref) = match resolve_pr_target(
        host,
        &card,
        input.url.clone(),
        input.number.map(|n| u64::from(n.get())),
        input.repository.clone(),
    )
    .await
    {
        Ok(found) => found,
        Err(res) => return *res,
    };
    // Per-call grants resolve the target from their own arguments, so the PR the card named is
    // the PR written (review R2 P1).
    if input.action.is_destructive() {
        match explicit_pr_target(&input) {
            Ok(named) if named == pr_ref => {}
            Ok(_) | Err(_) => {
                return SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "precondition_failed",
                    "The pull request to change could not be pinned to the one named in the call; nothing was written.",
                    false,
                );
            }
        }
    }
    use goat2_host_ports::mcp::pr_action::PrWriteMethod;
    let forge = host.forge();
    let result = match plan.method {
        PrWriteMethod::StackAction => {
            forge
                .pull_request_stack_action(cwd, pr_ref.clone(), plan.input)
                .await
        }
        PrWriteMethod::RunAction => {
            forge
                .pull_request_run_action(cwd, pr_ref.clone(), plan.input)
                .await
        }
        PrWriteMethod::SubmitReview => {
            forge
                .pull_request_submit_review(cwd, pr_ref.clone(), plan.input)
                .await
        }
        PrWriteMethod::SetLabels => {
            forge
                .pull_request_set_labels(cwd, pr_ref.clone(), plan.input)
                .await
        }
        PrWriteMethod::RequestReviewers => {
            forge
                .pull_request_request_reviewers(cwd, pr_ref.clone(), plan.input)
                .await
        }
    };
    let value = match result {
        Ok(value) => value,
        Err(err) => return pr_action_error(err),
    };
    let summary = value
        .get("summary")
        .cloned()
        .and_then(|s| serde_json::from_value::<PullRequestSummary>(s).ok());
    let out = goat2_contracts::PullRequestActionMcpResult {
        thread_id: card.id,
        pull_request: pr_ref,
        action: input.action,
        status: goat2_contracts::PullRequestMcpActionStatus::Accepted,
        head_sha: input.head_sha,
        summary,
    };
    match serde_json::to_value(out) {
        Ok(value) => SurfaceResult::ok(value),
        Err(_) => SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "The forge accepted the change but its answer could not be recorded; read the pull request.",
            false,
        ),
    }
}

#[cfg(test)]
mod partial_rerun_tests {
    use super::*;

    #[test]
    fn partial_rerun_surface_reports_accepted_runs_without_retry() {
        let SurfaceResult::Error { error } =
            pr_action_error(ForgeHostError::PartialRerunUnknown { accepted_runs: 2 })
        else {
            panic!("expected an unknown outcome");
        };
        assert_eq!(error.code, ErrorCode::UnknownOutcome);
        assert!(!error.retryable);
        assert!(error.message.contains('2'));
    }
}
