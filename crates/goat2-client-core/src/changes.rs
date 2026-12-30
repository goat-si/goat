//! Revisioned change batches: what changed since the last drain, small enough for one UI frame.
//!
//! Every state change the core makes is queued as a [Change] with the next revision. Text changes for
//! the same `(scope, item, lane)` coalesce into one queued change until a barrier for that item is
//! queued after it (a resync, clear or finish of the item, or a reset or removal of its source thread
//! or scope), so a completion is never reordered ahead of the text it ends. Text of another item may
//! still fold into an earlier change across such a barrier: items are independent. [ChangeQueue::drain]
//! hands out changes in queue order within a byte budget.
//!
//! A consumer that applies every batch in order rebuilds the core's snapshot exactly:
//! - `TextReplaced`: the item's lane holds `{ base, text }` and `rev`.
//! - `TextAppended`: `offset` is the held end; append `text`, then drop front units up to `base`
//!   (`base <= offset` always holds, so only previously held text is dropped).
//! - `ItemCleared` / `SourceReset` / `ScopeRemoved`: forget the item lane, the source thread, the scope.
//! - `ToolOutputFinished`: the tool output is finished under `finished_run_id`.
//! - `ResyncNeeded`: no state change; the transport sends `resync_item` for the item.

use crate::cursor::{byte_at_unit, utf16_len};
use crate::scope::{ItemKey, StreamLane, StreamScope};
use crate::stream::StreamKind;
use std::collections::{HashMap, VecDeque};

/// Budget units each change costs besides its text bytes.
pub const CHANGE_OVERHEAD_BYTES: u64 = 64;

/// One state change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    TextAppended {
        scope: StreamScope,
        item: ItemKey,
        lane: StreamLane,
        kind: StreamKind,
        offset: u64,
        text: String,
        base: u64,
        rev: u64,
    },
    TextReplaced {
        scope: StreamScope,
        item: ItemKey,
        lane: StreamLane,
        kind: StreamKind,
        base: u64,
        text: String,
        rev: u64,
    },
    ResyncNeeded {
        scope: StreamScope,
        item: ItemKey,
        lane: StreamLane,
    },
    ItemCleared {
        scope: StreamScope,
        item: ItemKey,
        lane: StreamLane,
    },
    ToolOutputFinished {
        scope: StreamScope,
        item: ItemKey,
        finished_run_id: String,
    },
    SourceReset {
        scope: StreamScope,
        source_thread: String,
    },
    ScopeRemoved {
        scope: StreamScope,
    },
}

impl Change {
    /// Budget cost: UTF-8 bytes of the text plus [CHANGE_OVERHEAD_BYTES].
    pub fn cost(&self) -> u64 {
        let text = match self {
            Self::TextAppended { text, .. } | Self::TextReplaced { text, .. } => text.len() as u64,
            _ => 0,
        };
        text + CHANGE_OVERHEAD_BYTES
    }

    /// The scope the change belongs to.
    pub fn scope(&self) -> &StreamScope {
        match self {
            Self::TextAppended { scope, .. }
            | Self::TextReplaced { scope, .. }
            | Self::ResyncNeeded { scope, .. }
            | Self::ItemCleared { scope, .. }
            | Self::ToolOutputFinished { scope, .. }
            | Self::SourceReset { scope, .. }
            | Self::ScopeRemoved { scope } => scope,
        }
    }

    fn text_key(&self) -> Option<TextKey> {
        match self {
            Self::TextAppended {
                scope, item, lane, ..
            }
            | Self::TextReplaced {
                scope, item, lane, ..
            } => Some((scope.clone(), item.clone(), *lane)),
            _ => None,
        }
    }

    /// The stream offset just past the change's text (text changes only).
    fn text_end(&self) -> u64 {
        match self {
            Self::TextAppended { offset, text, .. } => offset + utf16_len(text),
            Self::TextReplaced { base, text, .. } => base + utf16_len(text),
            _ => 0,
        }
    }
}

type TextKey = (StreamScope, ItemKey, StreamLane);

/// Changes drained at once. `revision`: every change at or below it has been delivered (later
/// changes may be partly visible already: coalescing moves newer text of an item forward).
/// `from_revision`: the previous batch's `revision` (0 before the first). `has_more`: changes are
/// still queued.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<Change>,
    pub has_more: bool,
}

#[derive(Debug)]
struct Pending {
    /// The oldest revision folded into this change; it never changes, so queue order is ascending.
    first: u64,
    change: Change,
    /// Text changes: stream offset just past the queued text.
    end: u64,
}

/// The queue behind [crate::ClientCore::drain_changes].
#[derive(Debug, Default)]
pub(crate) struct ChangeQueue {
    pending: VecDeque<Pending>,
    /// Position of `pending[0]` among every change ever queued.
    head: u64,
    revision: u64,
    delivered: u64,
    /// The queued text change each key may still coalesce into (closed by a barrier for that key).
    open_text: HashMap<TextKey, u64>,
}

impl ChangeQueue {
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn len(&self) -> usize {
        self.pending.len()
    }

    /// Releases the capacity a burst left behind; the queued changes stay as they are.
    pub(crate) fn shrink_to_fit(&mut self) {
        self.pending.shrink_to_fit();
        self.open_text.shrink_to_fit();
    }

    /// Queue a change under the next revision.
    pub(crate) fn push(&mut self, change: Change) {
        self.revision += 1;
        let revision = self.revision;
        let Some(key) = change.text_key() else {
            self.close_text(&change);
            self.pending.push_back(Pending {
                first: revision,
                change,
                end: 0,
            });
            return;
        };
        let mut change = change;
        if let Some(&at) = self.open_text.get(&key)
            && let Some(slot) = at
                .checked_sub(self.head)
                .and_then(|i| self.pending.get_mut(i as usize))
        {
            match coalesce(slot, change) {
                None => return,
                Some(unmerged) => change = unmerged,
            }
        }
        let at = self.head + self.pending.len() as u64;
        self.open_text.insert(key, at);
        let end = change.text_end();
        self.pending.push_back(Pending {
            first: revision,
            change,
            end,
        });
    }

    /// Stop text of the items a barrier names from folding into changes queued before it.
    fn close_text(&mut self, barrier: &Change) {
        match barrier {
            Change::ResyncNeeded { scope, item, lane }
            | Change::ItemCleared { scope, item, lane } => {
                self.open_text.remove(&(scope.clone(), item.clone(), *lane));
            }
            Change::ToolOutputFinished { scope, item, .. } => {
                self.open_text
                    .remove(&(scope.clone(), item.clone(), StreamLane::ToolOutput));
            }
            Change::SourceReset {
                scope,
                source_thread,
            } => self
                .open_text
                .retain(|(s, item, _), _| !(s == scope && &item.source_thread == source_thread)),
            Change::ScopeRemoved { scope } => self.open_text.retain(|(s, _, _), _| s != scope),
            Change::TextAppended { .. } | Change::TextReplaced { .. } => {}
        }
    }

    /// Take queued changes in order while their cost fits `byte_budget`. The first change always goes
    /// out; a text change too large for the budget is split at a character boundary, the rest staying
    /// queued as an append at the UTF-16 offset where the piece ended.
    pub(crate) fn drain(&mut self, byte_budget: u64) -> ChangeBatch {
        let from_revision = self.delivered;
        let mut changes = Vec::new();
        let mut used = 0u64;
        while let Some(front) = self.pending.front_mut() {
            let cost = front.change.cost();
            if used.saturating_add(cost) <= byte_budget {
                used += cost;
                let Some(change) = self.pop() else {
                    break;
                };
                changes.push(change);
                continue;
            }
            if changes.is_empty() {
                let room = byte_budget.saturating_sub(CHANGE_OVERHEAD_BYTES);
                match split_front(&mut front.change, room) {
                    Some(piece) => changes.push(piece),
                    None => {
                        if let Some(change) = self.pop() {
                            changes.push(change);
                        }
                    }
                }
            }
            break;
        }
        let revision = self
            .pending
            .front()
            .map_or(self.revision, |oldest| oldest.first - 1);
        self.delivered = revision;
        ChangeBatch {
            from_revision,
            revision,
            changes,
            has_more: !self.pending.is_empty(),
        }
    }

    fn pop(&mut self) -> Option<Change> {
        let front = self.pending.pop_front()?;
        if let Some(key) = front.change.text_key()
            && self.open_text.get(&key) == Some(&self.head)
        {
            self.open_text.remove(&key);
        }
        self.head += 1;
        Some(front.change)
    }
}

// Fold `next` into the queued text change `slot` of the same key (`None`), or hand it back. A replace wins
/// outright; an append that continues the queued text is added to it, and when the tail cut moved past
/// where the queued text starts, the result becomes a replace of exactly the kept slice.
fn coalesce(slot: &mut Pending, next: Change) -> Option<Change> {
    if matches!(next, Change::TextReplaced { .. }) {
        slot.end = next.text_end();
        slot.change = next;
        return None;
    }
    let Change::TextAppended {
        offset,
        text: suffix,
        base,
        rev,
        kind,
        ..
    } = &next
    else {
        return Some(next);
    };
    if *offset != slot.end {
        return Some(next);
    }
    let held_end = slot.end;
    let suffix_end = offset + utf16_len(suffix);
    match &mut slot.change {
        Change::TextAppended {
            offset: start,
            text,
            base: held_base,
            rev: held_rev,
            kind: held_kind,
            ..
        } if *base <= *start => {
            text.push_str(suffix);
            *held_base = *base;
            *held_rev = *rev;
            *held_kind = kind.clone();
        }
        Change::TextReplaced {
            base: start,
            text,
            rev: held_rev,
            kind: held_kind,
            ..
        } if *base <= *start => {
            text.push_str(suffix);
            *held_rev = *rev;
            *held_kind = kind.clone();
        }
        Change::TextAppended {
            scope,
            item,
            lane,
            offset: start,
            text,
            ..
        }
        | Change::TextReplaced {
            scope,
            item,
            lane,
            base: start,
            text,
            ..
        } => {
            // The kept slice starts at `base`, inside the queued text or inside the suffix.
            let kept = if *base <= held_end {
                let Some(cut) = byte_at_unit(text, *base - *start) else {
                    return Some(next);
                };
                let mut kept = String::with_capacity(text.len() - cut + suffix.len());
                kept.push_str(&text[cut..]);
                kept.push_str(suffix);
                kept
            } else {
                let Some(cut) = byte_at_unit(suffix, *base - held_end) else {
                    return Some(next);
                };
                suffix[cut..].to_owned()
            };
            let replaced = Change::TextReplaced {
                scope: scope.clone(),
                item: item.clone(),
                lane: *lane,
                kind: kind.clone(),
                base: *base,
                text: kept,
                rev: *rev,
            };
            slot.change = replaced;
        }
        _ => return Some(next),
    }
    slot.end = suffix_end;
    None
}

/// The byte where the first `room` bytes of `text` end (at least one character), or `None` when
/// all of it fits.
fn split_point(text: &str, room: u64) -> Option<usize> {
    let mut cut = (room as usize).min(text.len());
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    if cut == 0 {
        cut = text.chars().next().map_or(0, char::len_utf8);
    }
    (cut > 0 && cut < text.len()).then_some(cut)
}

/// Split the first `room` bytes (at least one character) off a text change, leaving the rest queued
/// as an append at the UTF-16 offset where the piece ends; `None` when the whole change fits.
fn split_front(change: &mut Change, room: u64) -> Option<Change> {
    match change {
        Change::TextAppended {
            scope,
            item,
            lane,
            kind,
            offset,
            text,
            base,
            rev,
        } => {
            let cut = split_point(text, room)?;
            let head: String = text.drain(..cut).collect();
            let head_units = utf16_len(&head);
            let piece = Change::TextAppended {
                scope: scope.clone(),
                item: item.clone(),
                lane: *lane,
                kind: kind.clone(),
                offset: *offset,
                text: head,
                base: *base,
                rev: *rev,
            };
            *offset += head_units;
            Some(piece)
        }
        Change::TextReplaced {
            scope,
            item,
            lane,
            kind,
            base,
            text,
            rev,
        } => {
            let cut = split_point(text, room)?;
            let rest = text.split_off(cut);
            let head = std::mem::take(text);
            let remainder = Change::TextAppended {
                scope: scope.clone(),
                item: item.clone(),
                lane: *lane,
                kind: kind.clone(),
                offset: *base + utf16_len(&head),
                text: rest,
                base: *base,
                rev: *rev,
            };
            let piece = Change::TextReplaced {
                scope: scope.clone(),
                item: item.clone(),
                lane: *lane,
                kind: kind.clone(),
                base: *base,
                text: head,
                rev: *rev,
            };
            *change = remainder;
            Some(piece)
        }
        _ => None,
    }
}
