//! The helper's wire contract on the host side, for native answers: request params built like
//! `HelperBackend` built its frames and answers checked like it checked the helper's replies, so a
//! native answer reaches `ForgeService` exactly as a helper answer did.
//!
//! Mirrors `src/forge/helper/scoped.rs` (`dispatch_list`, `dispatch_operation`),
//! `src/forge/helper_pr_reads.rs` (`input_for`, `decode`), `src/forge/helper_pr_search.rs` and
//! `src/forge/helper_repository.rs` @ 82fda87602; Forge Track B Step 6B removed the helper module
//! and kept this copy.

use std::collections::HashSet;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::forge::credentials::CredentialIdentity;
use crate::forge::protocol::validate_summary;
use crate::forge::protocol::{validate_activity, validate_detail, validate_providers};
use crate::forge::{
    ExecutionContext, ForgeError, ForgeOperation, ForgeRead, PrReadParams, PullRequestListRef,
    PullRequestRef, PullRequestSearchRef, RepositoryParent, RepositoryRef,
};

/// The write and candidate methods `HelperBackend::dispatch_pr_write` forwards.
pub(crate) const WRITE_METHODS: [&str; 29] = [
    "issue.capabilities",
    "issue.candidates",
    "issue.create",
    "issue.comment",
    "issue.update",
    "issue.state",
    "pr.capabilities",
    "pr.routing_identity",
    "pr.merge_hold",
    "pr.run_action",
    "pr.stack_action",
    "pr.update",
    "pr.comment",
    "pr.update_comment",
    "pr.submit_review",
    "pr.reply_thread",
    "pr.set_thread_resolution",
    "pr.set_reaction",
    "pr.set_file_viewed",
    "pr.reviewer_candidates",
    "pr.request_reviewers",
    "pr.label_candidates",
    "pr.base_candidates",
    "pr.set_labels",
    "pr.assignee_candidates",
    "pr.set_assignees",
    "pr.milestone_candidates",
    "pr.set_milestone",
    "pr.watch_fingerprints",
];

/// `isMutationMethod` (apps/forge-helper/src/pr-writes.ts): write methods that may change GitHub.
/// Any failure of one after it started is an unknown outcome, never a plain error or timeout.
pub(crate) fn is_mutation(method: &str) -> bool {
    WRITE_METHODS.contains(&method)
        && !matches!(
            method,
            "issue.capabilities"
                | "issue.candidates"
                | "pr.capabilities"
                | "pr.routing_identity"
                | "pr.merge_hold"
                | "pr.reviewer_candidates"
                | "pr.label_candidates"
                | "pr.base_candidates"
                | "pr.assignee_candidates"
                | "pr.milestone_candidates"
                | "pr.watch_fingerprints"
        )
}

pub(crate) fn cwd(path: &std::path::Path) -> Result<&str, ForgeError> {
    path.to_str()
        .filter(|s| !s.is_empty())
        .ok_or(ForgeError::Transport)
}

fn base_params(request: &PullRequestRef) -> Result<Value, ForgeError> {
    Ok(
        json!({"cwd": cwd(&request.cwd)?, "host": request.host, "repository": request.repository, "number": request.number.get()}),
    )
}

/// `dispatch_operation`: the helper method and params for a summary/detail/activity/providers read.
pub(crate) fn operation_input(
    request: &PullRequestRef,
    operation: ForgeOperation,
) -> Result<(&'static str, Value), ForgeError> {
    Ok(match operation {
        ForgeOperation::PullRequestSummary => ("pr.get", base_params(request)?),
        ForgeOperation::PullRequestDetail => ("pr.detail", base_params(request)?),
        ForgeOperation::PullRequestActivity => ("pr.activity", base_params(request)?),
        ForgeOperation::ProviderStatus => ("forge.providers", json!({"cwd": cwd(&request.cwd)?})),
        _ => return Err(ForgeError::Unavailable),
    })
}

/// `dispatch_operation`'s answer checks.
pub(crate) fn decode_operation(
    operation: ForgeOperation,
    value: Value,
    request: &PullRequestRef,
) -> Result<ForgeRead, ForgeError> {
    match operation {
        ForgeOperation::PullRequestSummary => {
            validate_summary(value, request).map(ForgeRead::Summary)
        }
        ForgeOperation::PullRequestDetail => validate_detail(value, request).map(|detail| {
            if detail.assignees.is_some()
                || detail.milestone.is_some()
                || detail.required_contexts.is_some()
                || detail.required_policy.is_some()
            {
                ForgeRead::DetailWithAssignees(Box::new(detail))
            } else {
                ForgeRead::Detail(detail.detail)
            }
        }),
        ForgeOperation::PullRequestActivity => validate_activity(value).map(ForgeRead::Activity),
        ForgeOperation::ProviderStatus => validate_providers(value).map(ForgeRead::Providers),
        _ => Err(ForgeError::Transport),
    }
}

/// `input_for` (helper_pr_reads.rs).
pub(crate) fn pr_read_input(
    request: &PullRequestRef,
    params: &PrReadParams,
) -> Result<(&'static str, Value), ForgeError> {
    let mut input = base_params(request)?;
    let method = match params {
        PrReadParams::Issue => "issue.get",
        PrReadParams::IssueComments { page } => {
            input["page"] = json!(page);
            "issue.comments"
        }
        PrReadParams::IssueSearch { input: search } => {
            input["page"] = json!(search.page);
            if let Some(offset) = search.offset {
                input["offset"] = json!(offset);
            }
            if let Some(created_since) = &search.created_since {
                input["createdSince"] = json!(created_since);
            }
            if let Some(account_id) = &search.expected_account_id {
                input["expectedAccountId"] = json!(account_id);
            }
            input["state"] = json!(search.state);
            input["query"] = json!(search.query);
            input["labels"] = json!(search.labels);
            input["assignedToMe"] = json!(search.assigned_to_me);
            "issue.search"
        }
        PrReadParams::CheckoutInfo => "pr.checkout_info",
        PrReadParams::Timeline => "pr.timeline",
        PrReadParams::ViewedFiles => "pr.viewed_files",
        PrReadParams::CheckLog { check_url } => {
            input["checkUrl"] = json!(check_url);
            "pr.check_log"
        }
        PrReadParams::WorkflowRuns {
            run_id,
            include_workflows,
        } => {
            if let Some(id) = run_id {
                input["runId"] = json!(id);
            }
            if *include_workflows {
                input["includeWorkflows"] = json!(true);
            }
            "pr.workflow_runs"
        }
        PrReadParams::Deployments => "pr.deployments",
        PrReadParams::BuildArtifacts { query } => {
            input["query"] = json!(query);
            "pr.build_artifacts"
        }
        PrReadParams::DiffBatch { cursor, paths } => {
            if let Some(v) = cursor {
                input["cursor"] = json!(v);
            }
            if let Some(v) = paths {
                input["paths"] = json!(v);
            }
            "pr.diff_batch"
        }
        PrReadParams::Diff {
            cursor,
            commit,
            path,
            revision,
        } => {
            if let Some(v) = cursor {
                input["cursor"] = json!(v);
            }
            if let Some(v) = commit {
                input["commit"] = json!(v);
            }
            if let Some(v) = path {
                input["path"] = json!(v);
            }
            if let Some((base, head)) = revision {
                input["revision"] = json!({"baseSha": base, "headSha": head});
            }
            "pr.diff"
        }
        PrReadParams::Contents {
            commit,
            change_type,
            old_path,
            new_path,
        } => {
            if let Some(v) = commit {
                input["commit"] = json!(v);
            }
            input["changeType"] = json!(change_type);
            input["oldPath"] = json!(old_path);
            input["newPath"] = json!(new_path);
            "pr.diff_file_contents"
        }
    };
    Ok((method, input))
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `decode` (helper_pr_reads.rs): typed answer plus the helper's bounds.
pub(crate) fn decode_pr_read(
    operation: &PrReadParams,
    value: Value,
) -> Result<ForgeRead, ForgeError> {
    let decoded = match operation {
        PrReadParams::Issue => {
            serde_json::from_value(value).map(|issue| ForgeRead::Issue(Box::new(issue)))
        }
        PrReadParams::IssueComments { .. } => {
            serde_json::from_value(value).map(|page| ForgeRead::IssueComments(Box::new(page)))
        }
        PrReadParams::IssueSearch { .. } => {
            serde_json::from_value(value).map(|page| ForgeRead::IssueSearch(Box::new(page)))
        }
        PrReadParams::CheckoutInfo => serde_json::from_value(value).map(ForgeRead::CheckoutInfo),
        PrReadParams::Timeline => serde_json::from_value(value).map(ForgeRead::Timeline),
        PrReadParams::ViewedFiles => serde_json::from_value(value).map(ForgeRead::ViewedFiles),
        PrReadParams::CheckLog { .. } => serde_json::from_value(value).map(ForgeRead::CheckLog),
        PrReadParams::WorkflowRuns { .. } | PrReadParams::BuildArtifacts { .. } => {
            serde_json::from_value(value).map(ForgeRead::WorkflowRuns)
        }
        PrReadParams::Deployments => {
            serde_json::from_value(value).map(|v| ForgeRead::Deployments(Box::new(v)))
        }
        PrReadParams::Diff { .. } | PrReadParams::DiffBatch { .. } => {
            serde_json::from_value(value).map(ForgeRead::Diff)
        }
        PrReadParams::Contents { .. } => {
            serde_json::from_value(value).map(ForgeRead::DiffFileContents)
        }
    }
    .map_err(|_| ForgeError::Transport)?;
    if let ForgeRead::WorkflowRuns(result) = &decoded {
        let allows = matches!(
            operation,
            PrReadParams::WorkflowRuns {
                include_workflows: true,
                run_id: None
            }
        );
        match &result.workflows {
            Some(workflows) => {
                let bad = !allows
                    || workflows.len() > 30
                    || serde_json::to_vec(workflows).map_or(true, |body| body.len() > 128 * 1024)
                    || workflows.iter().any(|w| {
                        w.id == 0
                            || w.id > 9_007_199_254_740_991
                            || w.name.is_empty()
                            || utf16_len(&w.name) > 256
                            || w.name.chars().any(char::is_control)
                            || w.inputs.len() > 10
                            || w.inputs.iter().any(|input| {
                                input.name.is_empty()
                                    || input.name.len() > 100
                                    || !input.name.bytes().enumerate().all(|(i, c)| {
                                        c.is_ascii_alphabetic()
                                            || c == b'_'
                                            || (i > 0 && (c.is_ascii_digit() || c == b'-'))
                                    })
                                    || utf16_len(&input.description) > 512
                                    || input.description.chars().any(char::is_control)
                                    || match input.kind {
                                        goat2_contracts::WorkflowDispatchInputKind::Choice => {
                                            input.options.as_ref().is_none_or(Vec::is_empty)
                                        }
                                        _ => input.options.is_some(),
                                    }
                                    || input.default_value.as_ref().is_some_and(|v| {
                                        utf16_len(v) > 1024 || v.chars().any(char::is_control)
                                    })
                                    || input.options.as_ref().is_some_and(|v| {
                                        v.len() > 50
                                            || v.iter().any(|o| {
                                                utf16_len(o) > 256
                                                    || o.chars().any(char::is_control)
                                            })
                                    })
                            })
                    });
                if bad {
                    return Err(ForgeError::Transport);
                }
            }
            None if allows => return Err(ForgeError::Transport),
            None => {}
        }
    }
    if let ForgeRead::Deployments(value) = &decoded {
        let valid_id = |id: u64| id > 0 && id <= 9_007_199_254_740_991;
        let valid_text = |s: &str| {
            !s.is_empty() && s.trim() == s && s.len() <= 256 && !s.chars().any(char::is_control)
        };
        let unique = value
            .deployments
            .iter()
            .map(|d| d.id)
            .collect::<HashSet<_>>()
            .len()
            == value.deployments.len();
        let bad = !(40..=64).contains(&value.head_sha.len())
            || !value.head_sha.bytes().all(|b| b.is_ascii_hexdigit())
            || value.deployments.len() > 30
            || value.pending_reviews.len() > 30
            || !unique
            || !value.deployments.iter().all(|item| {
                valid_id(item.id)
                    && valid_text(&item.environment)
                    && item.state.as_deref().is_none_or(valid_text)
                    && item.environment_url.as_deref().is_none_or(|s| {
                        s.len() <= 2048
                            && url::Url::parse(s).ok().is_some_and(|u| {
                                u.scheme() == "https"
                                    && u.username().is_empty()
                                    && u.password().is_none()
                            })
                    })
            })
            || !value.pending_reviews.iter().all(|review| {
                valid_id(review.run_id)
                    && !review.environments.is_empty()
                    && review.environments.len() <= 30
                    && review
                        .environments
                        .iter()
                        .all(|env| valid_id(env.id) && valid_text(&env.name))
            });
        if bad {
            return Err(ForgeError::Transport);
        }
        let mut seen = HashSet::new();
        for review in &value.pending_reviews {
            for environment in &review.environments {
                if !seen.insert((review.run_id, environment.id)) {
                    return Err(ForgeError::Transport);
                }
            }
        }
    }
    if let ForgeRead::Timeline(activity) = &decoded {
        let comments = activity
            .review_threads
            .iter()
            .flat_map(|thread| &thread.comments)
            .chain(
                activity
                    .overview_threads
                    .iter()
                    .flatten()
                    .flat_map(|thread| &thread.comments),
            );
        let mut used = 0usize;
        for hunk in comments.filter_map(|comment| comment.diff_hunk.as_ref()) {
            let bytes = serde_json::to_string(hunk)
                .map_err(|_| ForgeError::Transport)?
                .len();
            used = used.checked_add(bytes + 96).ok_or(ForgeError::Transport)?;
            if used > 128 * 1024 {
                return Err(ForgeError::Transport);
            }
        }
    }
    Ok(decoded)
}

/// The `pr.list` scope id and scope hash `dispatch_list` computes; a cursor for another scope is
/// `BadRequest` before anything is sent.
pub(crate) fn list_scope(
    request: &PullRequestListRef,
    context: &ExecutionContext,
    identity: &CredentialIdentity,
) -> Result<(String, String), ForgeError> {
    let scope_bytes = serde_json::to_vec(&json!([
        context.execution,
        request.host.to_ascii_lowercase(),
        request.repository.to_ascii_lowercase(),
        identity.provider(),
        identity.origin(),
        identity.account(),
        identity.source_fingerprint(),
        identity
            .configured()
            .map(|(id, generation)| (id.as_str(), generation))
    ]))
    .map_err(|_| ForgeError::Transport)?;
    let scope_id = format!("{:x}", Sha256::digest(scope_bytes));
    let mut scope = vec![
        json!(&scope_id),
        json!(request.query.as_deref().unwrap_or("")),
        json!(request.state),
        json!(request.involvement),
    ];
    if request.author.is_some()
        || request.draft.is_some()
        || request.review.is_some()
        || request.checks.is_some()
        || request.labels.is_some()
    {
        scope.extend([json!(request.author), json!(request.draft)]);
    }
    if request.review.is_some() || request.checks.is_some() || request.labels.is_some() {
        scope.extend([
            json!(request.review),
            json!(request.checks),
            json!(request.labels),
        ]);
    }
    let scope_hash = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&scope).map_err(|_| ForgeError::Transport)?)
    );
    if request
        .cursor
        .as_ref()
        .is_some_and(|cursor| cursor.scope_hash != scope_hash)
    {
        return Err(ForgeError::BadRequest);
    }
    Ok((scope_id, scope_hash))
}

/// `dispatch_list`'s params (without the credential).
pub(crate) fn list_params(
    request: &PullRequestListRef,
    scope_id: &str,
) -> Result<Value, ForgeError> {
    let mut params = json!({"cwd": cwd(&request.cwd)?, "host": request.host, "repository": request.repository, "scopeId": scope_id,
        "state": request.state, "involvement": request.involvement, "limit": request.limit});
    if let Some(query) = &request.query {
        params["query"] = json!(query);
    }
    if let Some(author) = &request.author {
        params["author"] = json!(author);
    }
    if let Some(draft) = request.draft {
        params["draft"] = json!(draft);
    }
    if let Some(review) = &request.review {
        params["review"] = json!(review);
    }
    if let Some(checks) = &request.checks {
        params["checks"] = json!(checks);
    }
    if let Some(labels) = &request.labels {
        params["labels"] = json!(labels);
    }
    if let Some(cursor) = &request.cursor {
        params["cursor"] = json!(cursor);
    }
    if request.refresh {
        params["refresh"] = json!(true);
    }
    Ok(params)
}

/// `dispatch_list`'s answer checks (GitHub may name server-filtered fields).
pub(crate) fn decode_list(
    value: Value,
    request: &PullRequestListRef,
    scope_id: &str,
    scope_hash: &str,
) -> Result<ForgeRead, ForgeError> {
    let page: goat2_contracts::PullRequestListResult =
        serde_json::from_value(value.clone()).map_err(|_| ForgeError::Transport)?;
    let bad = page.scope_id != scope_id
        || page.host != request.host
        || page.repository != request.repository
        || page.items.len() > usize::from(request.limit)
        || page.server_filtered_fields.as_ref().is_some_and(|fields| {
            let mut seen = HashSet::new();
            fields.is_empty()
                || fields.len() > 3
                || fields.iter().any(|field| {
                    !seen.insert(field)
                        || match field.as_str() {
                            "review" => request.review.is_none(),
                            "checks" => request.checks.is_none(),
                            "labels" => request.labels.is_none(),
                            _ => true,
                        }
                })
        })
        || page.next_cursor.as_ref().is_some_and(|c| {
            c.scope_hash != scope_hash
                || !goat2_contracts::serde_util::is_rfc3339(&c.updated_before)
                || c.seen_at
                    .as_ref()
                    .is_some_and(|seen| seen.len() > 128 || seen.contains(&0))
                || c.resume_after
                    .as_ref()
                    .is_some_and(|s| s.is_empty() || s.len() > 4096)
        });
    if bad {
        return Err(ForgeError::Transport);
    }
    for item in value["items"].as_array().ok_or(ForgeError::Transport)? {
        let number = item["number"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .and_then(std::num::NonZeroU32::new)
            .ok_or(ForgeError::Transport)?;
        validate_summary(
            item.clone(),
            &PullRequestRef {
                cwd: request.cwd.clone(),
                host: request.host.clone(),
                repository: request.repository.clone(),
                number,
            },
        )?;
    }
    Ok(ForgeRead::List(page))
}

fn lower_sorted(values: Option<&Vec<String>>) -> Vec<String> {
    let mut out: Vec<String> = values
        .map(|values| values.iter().map(|v| v.to_ascii_lowercase()).collect())
        .unwrap_or_default();
    out.sort();
    out.dedup();
    out
}

/// The `pr.search` scope id and hash (helper_pr_search.rs; `searchScopeHash` in github-search.ts).
pub(crate) fn search_scope(
    request: &PullRequestSearchRef,
    context: &ExecutionContext,
    identity: &CredentialIdentity,
) -> Result<(String, String), ForgeError> {
    let scope_id = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&json!([
                "search",
                context.execution,
                request.host.to_ascii_lowercase(),
                identity.provider(),
                identity.origin(),
                identity.account(),
                identity.source_fingerprint(),
                identity
                    .configured()
                    .map(|(id, generation)| (id.as_str(), generation))
            ]))
            .map_err(|_| ForgeError::Transport)?
        )
    );
    let scope_hash = search_scope_hash(&scope_id, request)?;
    if request
        .cursor
        .as_ref()
        .is_some_and(|cursor| cursor.scope_hash != scope_hash)
    {
        return Err(ForgeError::BadRequest);
    }
    Ok((scope_id, scope_hash))
}

pub(crate) fn search_scope_hash(
    scope_id: &str,
    request: &PullRequestSearchRef,
) -> Result<String, ForgeError> {
    let bytes = serde_json::to_vec(&json!([
        scope_id,
        request.relation,
        request.state,
        lower_sorted(request.repositories.as_ref()),
        lower_sorted(request.organizations.as_ref()),
        request.query.as_deref().map(str::trim).unwrap_or(""),
    ]))
    .map_err(|_| ForgeError::Transport)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

pub(crate) fn search_params(
    request: &PullRequestSearchRef,
    scope_id: &str,
) -> Result<Value, ForgeError> {
    let mut params = json!({"cwd": cwd(&request.cwd)?, "host": request.host, "scopeId": scope_id, "relation": request.relation,
        "state": request.state, "limit": request.limit});
    if let Some(repositories) = &request.repositories {
        params["repositories"] = json!(repositories);
    }
    if let Some(organizations) = &request.organizations {
        params["organizations"] = json!(organizations);
    }
    if let Some(query) = &request.query {
        params["query"] = json!(query);
    }
    if let Some(cursor) = &request.cursor {
        params["cursor"] = json!(cursor);
    }
    Ok(params)
}

pub(crate) fn decode_search(
    value: Value,
    request: &PullRequestSearchRef,
    scope_id: &str,
    scope_hash: &str,
) -> Result<ForgeRead, ForgeError> {
    let page: goat2_contracts::PullRequestSearchResult =
        serde_json::from_value(value.clone()).map_err(|_| ForgeError::Transport)?;
    let requested = lower_sorted(request.repositories.as_ref());
    let bad = page.scope_id != scope_id
        || page.host != request.host
        || page.query.len() > 4096
        || page.items.len() > usize::from(request.limit)
        || page.unresolved.as_ref().is_some_and(|unresolved| {
            unresolved
                .iter()
                .any(|repo| !requested.contains(&repo.to_ascii_lowercase()))
        })
        || page.next_cursor.as_ref().is_some_and(|cursor| {
            cursor.scope_hash != scope_hash
                || !goat2_contracts::valid_pull_request_search_cursor(cursor)
        });
    if bad {
        return Err(ForgeError::Transport);
    }
    for (item, raw) in page
        .items
        .iter()
        .zip(value["items"].as_array().ok_or(ForgeError::Transport)?)
    {
        if item.repository.split('/').count() != 2 {
            return Err(ForgeError::Transport);
        }
        validate_summary(
            raw.clone(),
            &PullRequestRef {
                cwd: request.cwd.clone(),
                host: request.host.clone(),
                repository: item.repository.clone(),
                number: item.number,
            },
        )?;
    }
    Ok(ForgeRead::Search(Box::new(page)))
}

fn github_repository(value: &str) -> bool {
    let parts: Vec<_> = value.split('/').collect();
    parts.len() == 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 100
                && *part != "."
                && *part != ".."
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
        })
}

pub(crate) fn repository_params(request: &RepositoryRef) -> Result<Value, ForgeError> {
    Ok(json!({"cwd": cwd(&request.cwd)?, "host": request.host, "repository": request.repository}))
}

/// helper_repository.rs `decode`.
pub(crate) fn decode_repository(
    value: Value,
    request: &RepositoryRef,
) -> Result<ForgeRead, ForgeError> {
    let result: RepositoryParent =
        serde_json::from_value(value).map_err(|_| ForgeError::Transport)?;
    if !github_repository(&result.repository)
        || !result.repository.eq_ignore_ascii_case(&request.repository)
        || result
            .parent
            .as_ref()
            .is_some_and(|p| !github_repository(p) || p.eq_ignore_ascii_case(&request.repository))
    {
        return Err(ForgeError::Transport);
    }
    Ok(ForgeRead::RepositoryParent(result))
}

/// `dispatch_pr_write`'s params: the caller's input plus the request identity, which the input
/// must not already name.
pub(crate) fn write_params(
    request: &PullRequestRef,
    method: &str,
    input: &Value,
) -> Result<Value, ForgeError> {
    if !WRITE_METHODS.contains(&method) {
        return Err(ForgeError::BadRequest);
    }
    let mut params = input.as_object().cloned().ok_or(ForgeError::BadRequest)?;
    for key in [
        "cwd",
        "host",
        "repository",
        "number",
        "credential",
        "pauses",
    ] {
        if params.contains_key(key) {
            return Err(ForgeError::BadRequest);
        }
    }
    params.insert("cwd".into(), json!(cwd(&request.cwd)?));
    params.insert("host".into(), json!(request.host));
    params.insert("repository".into(), json!(request.repository));
    params.insert("number".into(), json!(request.number.get()));
    Ok(Value::Object(params))
}

/// `dispatch_repo_activity_feed`'s params: caller input plus repository identity.
pub(crate) fn repo_activity_feed_params(
    request: &RepositoryRef,
    input: &Value,
) -> Result<Value, ForgeError> {
    let mut params = input.as_object().cloned().ok_or(ForgeError::BadRequest)?;
    for key in ["cwd", "host", "repository", "credential", "pauses"] {
        if params.contains_key(key) {
            return Err(ForgeError::BadRequest);
        }
    }
    params.insert("cwd".into(), json!(cwd(&request.cwd)?));
    params.insert("host".into(), json!(request.host));
    params.insert("repository".into(), json!(request.repository));
    Ok(Value::Object(params))
}
