//! A provider's `pr.list` page checked as the helper checked it: `server.ts` `pr.list` (closed
//! shape, identity, no server-side filters outside GitHub), the frame trim of `respond`, and the
//! host-side checks of `helper/scoped.rs` `dispatch_list`.

use goat2_contracts::{PullRequestListResult, serde_util::is_rfc3339};
use serde_json::Value;

use super::{Call, backend::exceeds_frame, credential_guard::contains_credential, list_cursor};
use crate::forge::{ForgeError, PullRequestListRef};

pub(super) fn validate(
    page: Value,
    request: &PullRequestListRef,
    scope_id: &str,
    scope_hash: &str,
    call: &Call,
) -> Result<PullRequestListResult, ForgeError> {
    if contains_credential(&page, call.token.expose()) {
        return Err(ForgeError::Transport);
    }
    let mut page: PullRequestListResult =
        serde_json::from_value(page).map_err(|_| ForgeError::Transport)?;
    if page.scope_id != scope_id
        || page.host != request.host
        || page.repository != request.repository
        || page.server_filtered_fields.is_some()
        || page
            .items
            .iter()
            .any(|item| item.host != request.host || item.repository != request.repository)
    {
        return Err(ForgeError::Transport);
    }
    // server.ts respond(): drop rows from the end until the answer fits one frame.
    while exceeds_frame(&serde_json::to_value(&page).map_err(|_| ForgeError::Transport)?)? {
        page.items.pop();
        if page.items.is_empty() {
            return Err(ForgeError::PayloadTooLarge);
        }
        let advance = u32::try_from(page.items.len()).map_err(|_| ForgeError::Transport)?;
        page.truncated = true;
        page.continues = true;
        page.next_cursor = Some(list_cursor::list_cursor_at(
            request,
            scope_id,
            &page.items,
            advance,
            None,
        )?);
    }
    if page.items.len() > usize::from(request.limit)
        || page.next_cursor.as_ref().is_some_and(|cursor| {
            cursor.scope_hash != scope_hash
                || !is_rfc3339(&cursor.updated_before)
                || cursor
                    .seen_at
                    .as_ref()
                    .is_some_and(|seen| seen.len() > 128 || seen.contains(&0))
                || cursor
                    .resume_after
                    .as_ref()
                    .is_some_and(|after| after.is_empty() || after.len() > 4096)
        })
    {
        return Err(ForgeError::Transport);
    }
    Ok(page)
}

