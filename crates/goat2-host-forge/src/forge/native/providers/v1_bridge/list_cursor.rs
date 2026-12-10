//! The helper's list cursor (`apps/forge-helper/src/list-cursor.ts`, adapted from v1
//! `pullRequestListCursor.ts:18-61`): an inclusive `updatedAt` boundary that keeps the numbers
//! already delivered at that instant, so equal-time rows spanning pages are neither lost nor
//! repeated.

use std::collections::HashSet;

use goat2_contracts::{PullRequestListCursor, PullRequestSummary};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::forge::{ForgeError, PullRequestListRef};

/// `listScopeHash`: the cursor's scope. `scope_id` is the host-computed list scope.
pub(crate) fn list_scope_hash(
    request: &PullRequestListRef,
    scope_id: &str,
) -> Result<String, ForgeError> {
    let mut scope = vec![
        json!(scope_id),
        json!(request.query.as_deref().map(str::trim).unwrap_or("")),
        json!(request.state),
        json!(request.involvement),
    ];
    let advanced = request.review.is_some() || request.checks.is_some() || request.labels.is_some();
    if advanced || request.author.is_some() || request.draft.is_some() {
        scope.extend([json!(request.author), json!(request.draft)]);
    }
    if advanced {
        scope.extend([
            json!(request.review),
            json!(request.checks),
            json!(request.labels),
        ]);
    }
    let bytes = serde_json::to_vec(&scope).map_err(|_| ForgeError::Transport)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// `excludeSeenAtBoundary`: drop rows the previous page delivered at its boundary instant, and
/// repeats within this page.
pub(crate) fn exclude_seen_at_boundary(
    cursor: Option<&PullRequestListCursor>,
    items: Vec<PullRequestSummary>,
) -> Vec<PullRequestSummary> {
    let seen: HashSet<u32> = cursor
        .and_then(|cursor| cursor.seen_at.clone())
        .unwrap_or_default()
        .into_iter()
        .collect();
    let mut delivered = HashSet::new();
    items
        .into_iter()
        .filter(|item| {
            let number = item.number.get();
            let at_boundary = cursor.is_some_and(|cursor| {
                item.updated_at.as_deref() == Some(cursor.updated_before.as_str())
                    && seen.contains(&number)
            });
            !at_boundary && delivered.insert(number)
        })
        .collect()
}

/// `listCursorAt`: the cursor after `items` (the rows this page fetched), advancing
/// `delivered` by `advance`.
pub(crate) fn list_cursor_at(
    request: &PullRequestListRef,
    scope_id: &str,
    items: &[PullRequestSummary],
    advance: u32,
    resume_after: Option<String>,
) -> Result<PullRequestListCursor, ForgeError> {
    let mut boundary: Option<&str> = None;
    for item in items {
        let updated = item
            .updated_at
            .as_deref()
            .ok_or(ForgeError::PayloadTooLarge)?;
        if boundary.is_none_or(|current| updated < current) {
            boundary = Some(updated);
        }
    }
    let boundary = boundary.ok_or(ForgeError::PayloadTooLarge)?.to_owned();
    let previous = request
        .cursor
        .as_ref()
        .filter(|cursor| cursor.updated_before == boundary)
        .and_then(|cursor| cursor.seen_at.clone())
        .unwrap_or_default();
    let mut seen_at: Vec<u32> = Vec::new();
    for number in previous.into_iter().chain(
        items
            .iter()
            .filter(|item| item.updated_at.as_deref() == Some(boundary.as_str()))
            .map(|item| item.number.get()),
    ) {
        if !seen_at.contains(&number) {
            seen_at.push(number);
        }
    }
    if seen_at.len() > 128 {
        return Err(ForgeError::PayloadTooLarge);
    }
    let delivered = request
        .cursor
        .as_ref()
        .map_or(0, |cursor| cursor.delivered)
        .saturating_add(advance);
    Ok(PullRequestListCursor {
        updated_before: boundary,
        delivered,
        seen_at: Some(seen_at),
        resume_after,
        scope_hash: list_scope_hash(request, scope_id)?,
    })
}
