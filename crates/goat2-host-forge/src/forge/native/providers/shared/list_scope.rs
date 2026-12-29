//! Shared `pr.list` scope hashing, cursor validation, and page decoding.

use std::collections::HashSet;

use goat2_contracts::{PullRequestListCursor, PullRequestListResult, serde_util::is_rfc3339};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::forge::credentials::CredentialIdentity;
use crate::forge::protocol::validate_summary;
use crate::forge::{ExecutionContext, ForgeError, PullRequestListRef, PullRequestRef};

pub(crate) fn cwd_str(path: &std::path::Path) -> Result<&str, ForgeError> {
    path.to_str()
        .filter(|s| !s.is_empty())
        .ok_or(ForgeError::Transport)
}

/// Compute the byte-identical `pr.list` `(scope_id, scope_hash)` pair and validate any supplied
/// cursor's `scope_hash`.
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

/// Build the `pr.list` wire params (GitHub includes `refresh`; `v1_wire` omits it).
pub(crate) fn list_params(
    request: &PullRequestListRef,
    scope_id: &str,
    include_refresh: bool,
) -> Result<Value, ForgeError> {
    let mut params = json!({
        "cwd": cwd_str(&request.cwd)?,
        "host": request.host,
        "repository": request.repository,
        "scopeId": scope_id,
        "state": request.state,
        "involvement": request.involvement,
        "limit": request.limit,
    });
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
    if include_refresh && request.refresh {
        params["refresh"] = json!(true);
    }
    Ok(params)
}

pub(crate) fn valid_list_cursor(cursor: &PullRequestListCursor, scope_hash: &str) -> bool {
    cursor.scope_hash == scope_hash
        && is_rfc3339(&cursor.updated_before)
        && cursor
            .seen_at
            .as_ref()
            .is_none_or(|seen| seen.len() <= 128 && !seen.contains(&0))
        && cursor
            .resume_after
            .as_ref()
            .is_none_or(|after| !after.is_empty() && after.len() <= 4096)
}

/// Validate a decoded `pr.list` page (`allow_server_filtered_fields` is `true` for GitHub only).
pub(crate) fn decode_list(
    value: Value,
    request: &PullRequestListRef,
    scope_id: &str,
    scope_hash: &str,
    allow_server_filtered_fields: bool,
) -> Result<PullRequestListResult, ForgeError> {
    let page: PullRequestListResult =
        serde_json::from_value(value.clone()).map_err(|_| ForgeError::Transport)?;
    let bad_server_filters = if allow_server_filtered_fields {
        page.server_filtered_fields.as_ref().is_some_and(|fields| {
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
    } else {
        page.server_filtered_fields.is_some()
    };
    let bad = page.scope_id != scope_id
        || page.host != request.host
        || page.repository != request.repository
        || page.items.len() > usize::from(request.limit)
        || bad_server_filters
        || page
            .next_cursor
            .as_ref()
            .is_some_and(|cursor| !valid_list_cursor(cursor, scope_hash));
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
    Ok(page)
}
