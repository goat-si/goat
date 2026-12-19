//! Pure `base: u64` revision-gated UTF-16 streaming delta application logic for `ThreadSessionStore`.

use crate::cursor::{byte_at_unit, utf16_len};
use crate::workspace::session_types::{
    ConversationItem, StreamApplyOutcome, StreamApplyStatus, StreamingDelta,
};

/// Applied text slice emitted when a streaming delta appends new content or finalizes an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedTextDelta {
    pub item_id: String,
    pub base: u64,
    pub offset_utf16: u64,
    pub text: String,
    pub is_final: bool,
}

/// Apply one `StreamingDelta` to a held item after the caller has verified `delta.base == session.base_revision`.
pub(crate) fn apply_delta_to_item(
    item: &mut ConversationItem,
    last_delta_seq: &mut u64,
    delta: &StreamingDelta,
) -> (StreamApplyOutcome, Option<AppliedTextDelta>) {
    let current_len = item.text_utf16_len;
    let same_seq = delta.seq > 0 && *last_delta_seq > 0 && delta.seq == *last_delta_seq;
    if delta.seq > 0 && *last_delta_seq > 0 && delta.seq < *last_delta_seq {
        return (
            StreamApplyOutcome {
                status: StreamApplyStatus::OutOfOrderSeq {
                    last_seq: *last_delta_seq,
                    got_seq: delta.seq,
                },
                revision: 0,
                current_text_utf16_len: current_len,
                needs_resync: false,
            },
            None,
        );
    }

    if delta.offset_utf16 > current_len {
        return (
            StreamApplyOutcome {
                status: StreamApplyStatus::OffsetGap {
                    expected_offset: current_len,
                    got_offset: delta.offset_utf16,
                },
                revision: 0,
                current_text_utf16_len: current_len,
                needs_resync: true,
            },
            None,
        );
    }

    let append_slice = match resolve_append_slice(item, current_len, delta) {
        Ok(Some(slice)) => {
            // A same-seq frame carrying new unapplied text disagrees with the previously applied
            // frame of that sequence number; reject as mismatch instead of mutating or silently ignoring.
            if same_seq && (!slice.is_empty() || (delta.is_final && item.streaming)) {
                return (
                    StreamApplyOutcome {
                        status: StreamApplyStatus::OffsetMismatch {
                            expected_offset: current_len,
                            got_offset: delta.offset_utf16,
                        },
                        revision: 0,
                        current_text_utf16_len: current_len,
                        needs_resync: true,
                    },
                    None,
                );
            }
            slice
        }
        Ok(None) => {
            if delta.seq > *last_delta_seq {
                *last_delta_seq = delta.seq;
            }
            return (
                StreamApplyOutcome {
                    status: StreamApplyStatus::Duplicate,
                    revision: 0,
                    current_text_utf16_len: current_len,
                    needs_resync: false,
                },
                None,
            );
        }
        Err(status) => {
            return (
                StreamApplyOutcome {
                    status,
                    revision: 0,
                    current_text_utf16_len: current_len,
                    needs_resync: true,
                },
                None,
            );
        }
    };

    if append_slice.is_empty() && !(delta.is_final && item.streaming) {
        if delta.seq > *last_delta_seq {
            *last_delta_seq = delta.seq;
        }
        return (
            StreamApplyOutcome {
                status: StreamApplyStatus::Duplicate,
                revision: 0,
                current_text_utf16_len: current_len,
                needs_resync: false,
            },
            None,
        );
    }

    let appended_units = utf16_len(append_slice);
    item.text.push_str(append_slice);
    item.text_utf16_len = current_len.saturating_add(appended_units);
    item.streaming = !delta.is_final;
    item.updated_at_ms = item.updated_at_ms.max(delta.updated_at_ms);
    if delta.seq > *last_delta_seq {
        *last_delta_seq = delta.seq;
    }

    let applied = AppliedTextDelta {
        item_id: delta.item_id.clone(),
        base: delta.base,
        offset_utf16: current_len,
        text: append_slice.to_owned(),
        is_final: delta.is_final,
    };
    (
        StreamApplyOutcome {
            status: StreamApplyStatus::Applied,
            revision: 0,
            current_text_utf16_len: item.text_utf16_len,
            needs_resync: false,
        },
        Some(applied),
    )
}

/// Returns `Ok(Some(slice_to_append))`, `Ok(None)` for an exact idempotent duplicate, or
/// `Err(StreamApplyStatus::OffsetMismatch)` when an overlapping slice disagrees or splits a surrogate pair.
fn resolve_append_slice<'a>(
    item: &ConversationItem,
    current_len: u64,
    delta: &'a StreamingDelta,
) -> Result<Option<&'a str>, StreamApplyStatus> {
    if delta.offset_utf16 == current_len {
        return Ok(Some(delta.text.as_str()));
    }
    let mismatch = StreamApplyStatus::OffsetMismatch {
        expected_offset: current_len,
        got_offset: delta.offset_utf16,
    };
    let overlap_units = current_len - delta.offset_utf16;
    let delta_units = utf16_len(&delta.text);
    let existing_start = byte_at_unit(&item.text, delta.offset_utf16).ok_or(mismatch.clone())?;

    if delta_units <= overlap_units {
        let existing_end = byte_at_unit(&item.text, delta.offset_utf16.saturating_add(delta_units))
            .ok_or(mismatch.clone())?;
        if &item.text[existing_start..existing_end] == delta.text.as_str() {
            return Ok((delta.is_final && item.streaming).then_some(""));
        }
        return Err(mismatch);
    }

    let delta_cut = byte_at_unit(&delta.text, overlap_units).ok_or(mismatch.clone())?;
    if item.text[existing_start..] != delta.text[..delta_cut] {
        return Err(mismatch);
    }
    Ok(Some(&delta.text[delta_cut..]))
}
