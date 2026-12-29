//! The helper's wire contract on the host side, for native answers: request params built like
//! `HelperBackend` built its frames and answers checked like it checked the helper's replies, so a
//! native answer reaches `ForgeService` exactly as a helper answer did.
//!
//! Mirrors `src/forge/helper/scoped.rs` (`dispatch_list`, `dispatch_operation`),
//! `src/forge/helper_pr_reads.rs` (`input_for`, `decode`), `src/forge/helper_pr_search.rs` and
//! `src/forge/helper_repository.rs` @ 82fda87602; Forge Track B Step 6B removed the helper module
//! and kept this copy.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::super::shared;
use crate::forge::credentials::CredentialIdentity;
use crate::forge::protocol::validate_summary;
use crate::forge::protocol::{validate_activity, validate_detail, validate_providers};
use crate::forge::{
    ExecutionContext, ForgeError, ForgeOperation, ForgeRead, PrReadParams, PullRequestListRef,
    PullRequestRef, PullRequestSearchRef, RepositoryParent, RepositoryRef,
};

pub(crate) use shared::write_methods::GITHUB_WRITE_METHODS as WRITE_METHODS;

/// `isMutationMethod` (apps/forge-helper/src/pr-writes.ts): write methods that may change GitHub.
/// Any failure of one after it started is an unknown outcome, never a plain error or timeout.
pub(crate) fn is_mutation(method: &str) -> bool {
    shared::write_methods::is_mutation_method(method, true)
}

pub(crate) fn cwd(path: &std::path::Path) -> Result<&str, ForgeError> {
    shared::list_scope::cwd_str(path)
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
    shared::pr_read::pr_read_input(request, params)
}

/// The `pr.list` scope id and scope hash `dispatch_list` computes; a cursor for another scope is
/// `BadRequest` before anything is sent.
pub(crate) fn list_scope(
    request: &PullRequestListRef,
    context: &ExecutionContext,
    identity: &CredentialIdentity,
) -> Result<(String, String), ForgeError> {
    shared::list_scope::list_scope(request, context, identity)
}

/// `dispatch_list`'s params (without the credential).
pub(crate) fn list_params(
    request: &PullRequestListRef,
    scope_id: &str,
) -> Result<Value, ForgeError> {
    shared::list_scope::list_params(request, scope_id, true)
}

/// `dispatch_list`'s answer checks (GitHub may name server-filtered fields).
pub(crate) fn decode_list(
    value: Value,
    request: &PullRequestListRef,
    scope_id: &str,
    scope_hash: &str,
) -> Result<ForgeRead, ForgeError> {
    shared::list_scope::decode_list(value, request, scope_id, scope_hash, true).map(ForgeRead::List)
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
