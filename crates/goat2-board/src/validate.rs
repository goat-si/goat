//! Input checks that run before anything is written: text size, request id, kind, recipients and
//! attachment handles (pre-admitted ids only, never paths).

use crate::{BoardError, BoardResult, limits::*};
use goat2_contracts::{BoardAttachmentId, BoardPlanUpdateInput, BoardPostInput};
use std::collections::HashSet;
pub struct AdmittedAttachment {
    pub size_bytes: u64,
    pub regular_file: bool,
    pub secret_like: bool,
}
pub trait AttachmentAdmission: Send + Sync {
    fn admitted(&self, id: &BoardAttachmentId) -> Option<AdmittedAttachment>;
}
pub struct NoAttachments;
impl AttachmentAdmission for NoAttachments {
    fn admitted(&self, _: &BoardAttachmentId) -> Option<AdmittedAttachment> {
        None
    }
}
pub fn validate_post(
    input: &BoardPostInput,
    admission: &dyn AttachmentAdmission,
) -> BoardResult<()> {
    if input.text.trim().is_empty() {
        return Err(BoardError::InvalidInput("text is empty".into()));
    }
    if input.text.len() > BOARD_TEXT_MAX_BYTES {
        return Err(BoardError::PayloadTooLarge {
            actual: input.text.len(),
            max: BOARD_TEXT_MAX_BYTES,
        });
    }
    if input.client_request_id.is_empty()
        || input.client_request_id.len() > BOARD_CLIENT_REQUEST_ID_MAX_BYTES
        || input.client_request_id.chars().any(char::is_control)
    {
        return Err(BoardError::InvalidInput("invalid client request id".into()));
    }
    if !input.kind.is_member_postable() {
        return Err(BoardError::Forbidden(
            "event kind is host-only or unknown".into(),
        ));
    }
    if input.outcome_id.as_deref().is_some_and(|id| {
        id.trim().is_empty() || id.chars().count() > 64 || id.chars().any(char::is_control)
    }) {
        return Err(BoardError::InvalidInput("invalid outcome id".into()));
    }
    if (input.broadcast && !input.to.is_empty())
        || input.to.iter().collect::<HashSet<_>>().len() != input.to.len()
    {
        return Err(BoardError::InvalidInput("invalid recipients".into()));
    }
    if input.attachment_ids.len() > BOARD_ATTACHMENTS_MAX
        || input.attachment_ids.iter().collect::<HashSet<_>>().len() != input.attachment_ids.len()
    {
        return Err(BoardError::AttachmentRejected(
            "invalid attachment list".into(),
        ));
    }
    let mut total = 0u64;
    for id in &input.attachment_ids {
        let valid = id.as_str().strip_prefix("att_").is_some_and(|s| {
            !s.is_empty()
                && s.len() <= 96
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        });
        if !valid {
            return Err(BoardError::AttachmentRejected("invalid handle".into()));
        }
        let a = admission
            .admitted(id)
            .ok_or_else(|| BoardError::AttachmentRejected("unknown handle".into()))?;
        if !a.regular_file || a.secret_like {
            return Err(BoardError::AttachmentRejected(
                "attachment is not allowed".into(),
            ));
        }
        total = total.saturating_add(a.size_bytes);
        if total > BOARD_ATTACHMENTS_MAX_TOTAL_BYTES {
            return Err(BoardError::AttachmentRejected(
                "attachments exceed size limit".into(),
            ));
        }
    }
    Ok(())
}
pub fn validate_plan(input: &BoardPlanUpdateInput) -> BoardResult<()> {
    let valid = |s: &str, max| !s.trim().is_empty() && s.chars().count() <= max;
    if let Some(g) = &input.goal
        && (!valid(&g.title, 200) || !valid(&g.line, 500))
    {
        return Err(BoardError::InvalidInput("invalid goal".into()));
    }
    let mut ids = HashSet::new();
    if input.outcomes.len() > BOARD_PLAN_MAX_OUTCOMES
        || input.outcomes.iter().any(|o| {
            !valid(&o.id, 64)
                || o.text.chars().count() > 500
                || !ids.insert(&o.id)
                || o.channel
                    .as_deref()
                    .is_some_and(|ch| channel_name(ch).is_err())
                || o.members.len() > 32
                || o.members
                    .iter()
                    .any(|m| !valid(m, 128) || m.chars().any(char::is_control))
        })
    {
        return Err(BoardError::InvalidInput("invalid outcomes".into()));
    }
    Ok(())
}

#[cfg(test)]
#[path = "validate_tests.rs"]
mod tests;

fn slug(raw: &str) -> BoardResult<String> {
    if raw.len() > 32
        || !raw.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(BoardError::InvalidInput("invalid channel or alias".into()));
    }
    Ok(raw.to_ascii_lowercase())
}

pub(crate) fn channel_name(raw: &str) -> BoardResult<String> {
    let name = slug(
        raw.strip_prefix("@#")
            .or_else(|| raw.strip_prefix('#'))
            .unwrap_or(raw),
    )?;
    if name == "all" {
        return Err(BoardError::InvalidInput("reserved channel".into()));
    }
    Ok(name)
}

pub(crate) fn alias_name(raw: &str) -> BoardResult<String> {
    let name = slug(raw.strip_prefix('@').unwrap_or(raw))?;
    if matches!(
        name.as_str(),
        "owner" | "all" | "main" | "person" | "system"
    ) {
        return Err(BoardError::InvalidInput("reserved alias".into()));
    }
    Ok(name)
}

/// Pre-validates a `board.join` payload before auto-creating a missing owner board, matching
/// `ops_admin::join` so a refused join never leaves an unused board on disk.
pub fn validate_new_board_join_input(
    input: &goat2_contracts::BoardJoinInput,
    partition: goat2_contracts::BoardTrustPartition,
) -> BoardResult<()> {
    if let Some(raw) = input.alias.as_deref() {
        alias_name(raw)?;
        if partition == goat2_contracts::BoardTrustPartition::External {
            return Err(BoardError::Forbidden(
                "external aliases are disabled".into(),
            ));
        }
    }
    let mut names = std::collections::BTreeSet::new();
    for raw in &input.channels {
        let name = channel_name(raw)?;
        if name != goat2_contracts::BOARD_DEFAULT_CHANNEL {
            names.insert(name);
        }
    }
    if names.len() + 1 > goat2_contracts::BOARD_MAX_CHANNELS {
        return Err(BoardError::InvalidInput("channel limit reached".into()));
    }
    Ok(())
}
