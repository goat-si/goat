//! Live thread text/output delta coalescing, UTF-16 offset deduplication, and cursor tracking.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use crate::api::{StreamingItem, WsHost};
use goat2_contracts::{AgentCursorPhase, AgentCursorSnapshot, HostFrame, ItemId, ThreadId};

use super::framing::{FLUSH_PIECE_BYTES, Tx, send};

/// Agent cursors a thread subscription may have drawn on its client: per target, the last
/// snapshot sent that did not hide it (hidden and yielded hide it, as in the cursor relay).
#[derive(Default)]
pub(super) struct Drawn(HashMap<String, AgentCursorSnapshot>);

/// Hidden and yielded take a target's cursor off the client's screen.
fn hides(snapshot: &AgentCursorSnapshot) -> bool {
    matches!(
        snapshot.phase,
        AgentCursorPhase::Hidden | AgentCursorPhase::Yielded
    )
}

impl Drawn {
    /// A replay burst's snapshot (never dropped): the target is drawn unless it hides.
    pub(super) fn note(&mut self, snapshot: &AgentCursorSnapshot) {
        let target = &snapshot.identity.target_id;
        if hides(snapshot) {
            self.0.remove(target);
        } else {
            self.0.insert(target.clone(), snapshot.clone());
        }
    }

    /// A live snapshot after its send, `behind` when the subscription is dropping (this frame
    /// may have been the one dropped). A drawing snapshot is kept either way (if it was dropped,
    /// the resume only sends a redundant hide). A hide forgets the target only if it was queued:
    /// a dropped hide keeps it, so the resume's replay hides it when it is no longer live (final
    /// review of 2930037 P2: forgetting it first left the client a stale cursor).
    pub(super) fn note_sent(&mut self, snapshot: &AgentCursorSnapshot, behind: bool) {
        if !(behind && hides(snapshot)) {
            self.note(snapshot);
        }
    }

    /// Part of a replay burst: a hiding snapshot for each target drawn but no longer live (its
    /// own hiding snapshot may have been dropped over the cap, and the relay forgets a target
    /// once it has hidden), then the latest snapshot of each live target. The hide repeats the
    /// last drawn snapshot one sequence later, hidden and without a point.
    pub(super) fn replay(
        &mut self,
        tx: &Tx,
        sub: &str,
        id: &ThreadId,
        live: Vec<AgentCursorSnapshot>,
    ) {
        let mut gone: Vec<AgentCursorSnapshot> = std::mem::take(&mut self.0)
            .into_values()
            .filter(|drawn| {
                !live
                    .iter()
                    .any(|s| s.identity.target_id == drawn.identity.target_id)
            })
            .collect();
        gone.sort_by(|a, b| a.identity.target_id.cmp(&b.identity.target_id));
        for mut snapshot in gone {
            snapshot.phase = AgentCursorPhase::Hidden;
            snapshot.point = None;
            snapshot.needs_you = None;
            snapshot.identity.sequence = snapshot.identity.sequence.saturating_add(1);
            send(
                tx,
                HostFrame::AgentCursor {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    snapshot,
                },
            );
        }
        for snapshot in live {
            self.note(&snapshot);
            send(
                tx,
                HostFrame::AgentCursor {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    snapshot,
                },
            );
        }
    }
}

/// How long and how much text deltas are held before they go out together.
#[derive(Clone, Copy)]
pub(super) struct Coalesce {
    pub(super) every: Duration,
    pub(super) bytes: usize,
}

/// Text a thread subscription has sent per streaming item, and appends not yet sent: deltas are
/// coalesced per item (flushed on a short timer, at a size, and before any other frame, so the
/// client sees them in order), and each item keeps its UTF-16 length as it grows. A
/// `command_output` item keeps only its tail, as the host does; a subscriber that falls more than
/// [goat2_contracts::limits::COMMAND_OUTPUT_BEHIND_UTF16] units behind on one gets the tail again
/// (a `replace` append) instead of the appends (v1 CommandOutputHub.ts).
#[derive(Default)]
pub(super) struct Streams {
    pub(super) texts: HashMap<ItemId, Stream>,
    /// A live line newer than the subscription's replay came (set after the flush that precedes
    /// it). Lines reach the feed in seq order, so every delta taken after it was sent after the
    /// replay's read, while its stream was live: a stream of such text that ended since ended
    /// with a line newer than the replay, which follows on the feed (the host ends a stream
    /// before it appends that line), so its text may go out first. Until then a flush sends only
    /// streams the host still has live ([WsHost::live_streams]): a delta queued before the
    /// replay's read may belong to a stream that ended in the replayed range.
    pub(super) past_replay: bool,
    /// Items with unsent text, in the order their first unsent delta came.
    pub(super) pending: Vec<ItemId>,
    pub(super) pending_bytes: usize,
}
pub(super) struct Stream {
    /// The host's stream id ([crate::api::StreamingItem::stream]).
    stream: u64,
    pub(super) kind: goat2_contracts::ContentStreamKind,
    /// The stream from `base` on (a `command_output` item: its tail).
    text: String,
    /// UTF-16 code units of the whole stream (wire offsets count those).
    units: u64,
    /// UTF-16 units dropped before `text`.
    base: u64,
    /// Offset and text of the deltas not sent yet.
    unsent: Option<(u64, String)>,
    /// Send the tail as a replace append at the next flush instead of `unsent`.
    replace: bool,
}
impl Stream {
    /// Cut a `command_output` tail back to the limit once it passed the limit plus the slack.
    fn keep_tail(&mut self) {
        if self.kind == goat2_contracts::ContentStreamKind::CommandOutput {
            let max = goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16 as u64;
            if self.units - self.base > max + crate::util::command_tail_slack() {
                self.base +=
                    crate::util::keep_utf16_tail(&mut self.text, self.units - self.base, max);
            }
        }
    }

    /// What a replace sends: at most the limit's tail, with its base.
    pub(super) fn sendable(&self) -> (u64, &str) {
        if self.kind != goat2_contracts::ContentStreamKind::CommandOutput {
            return (self.base, &self.text);
        }
        let max = goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16 as u64;
        let (cut, dropped) = crate::util::utf16_tail(&self.text, self.units - self.base, max);
        (self.base + dropped, &self.text[cut..])
    }
}
impl Streams {
    /// The item's stream if the host still has it live; an ended one is forgotten.
    pub(super) fn live(
        &mut self,
        host: &dyn WsHost,
        id: &ThreadId,
        item_id: &ItemId,
    ) -> Option<&Stream> {
        let stream = self.texts.get(item_id)?.stream;
        if host.live_streams(id, &[stream]).contains(&stream) {
            self.texts.get(item_id)
        } else {
            self.forget(item_id);
            None
        }
    }

    /// Drop an item's stream and its unsent text.
    pub(super) fn forget(&mut self, item_id: &ItemId) {
        if let Some(stream) = self.texts.remove(item_id) {
            if let Some((_, unsent)) = stream.unsent {
                self.pending_bytes = self.pending_bytes.saturating_sub(unsent.len());
            }
            self.pending.retain(|id| id != item_id);
        }
    }

    /// The captured snapshot, only the streams still live now ([WsHost::live_streams]): a stream
    /// that ended since it was captured (its ending line may be in the replay just sent) is
    /// never sent as text still being written.
    pub(super) fn load(
        &mut self,
        host: &dyn WsHost,
        tx: &Tx,
        sub: &str,
        id: &ThreadId,
        items: Vec<StreamingItem>,
    ) {
        let ids: Vec<u64> = items.iter().map(|item| item.stream).collect();
        let live = host.live_streams(id, &ids);
        for item in items.into_iter().filter(|item| live.contains(&item.stream)) {
            send(
                tx,
                HostFrame::TextAppend {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    item_id: item.item_id.clone(),
                    offset: item.base,
                    stream_kind: wire_kind(item.stream_kind),
                    text: item.text.clone(),
                    replace: true,
                },
            );
            let units = item.base + utf16_len(&item.text);
            self.texts.insert(
                item.item_id,
                Stream {
                    stream: item.stream,
                    kind: item.stream_kind,
                    text: item.text,
                    units,
                    base: item.base,
                    unsent: None,
                    replace: false,
                },
            );
        }
    }

    /// Takes a delta: false when it neither continues nor repeats the item's text.
    pub(super) fn append(
        &mut self,
        item_id: ItemId,
        stream_id: u64,
        offset: u64,
        kind: goat2_contracts::ContentStreamKind,
        text: String,
    ) -> bool {
        // Another stream under the same item id (an earlier one ended): start over with it.
        if self
            .texts
            .get(&item_id)
            .is_some_and(|stream| stream.stream != stream_id)
        {
            self.forget(&item_id);
        }
        let stream = self.texts.entry(item_id.clone()).or_insert_with(|| Stream {
            stream: stream_id,
            kind,
            text: String::new(),
            units: 0,
            base: 0,
            unsent: None,
            replace: false,
        });
        if offset == stream.units {
            let units = utf16_len(&text);
            stream.text.push_str(&text);
            stream.units += units;
            stream.keep_tail();
            if !stream.replace && stream.unsent.is_none() {
                self.pending.push(item_id);
            }
            if stream.replace {
                // The tail goes out whole at the next flush.
            } else {
                self.pending_bytes += text.len();
                match &mut stream.unsent {
                    Some((_, unsent)) => unsent.push_str(&text),
                    None => stream.unsent = Some((offset, text)),
                }
                let behind = stream
                    .unsent
                    .as_ref()
                    .map_or(0, |(at, _)| stream.units - at);
                if stream.kind == goat2_contracts::ContentStreamKind::CommandOutput
                    && behind > goat2_contracts::limits::COMMAND_OUTPUT_BEHIND_UTF16 as u64
                {
                    if let Some((_, dropped)) = stream.unsent.take() {
                        self.pending_bytes = self.pending_bytes.saturating_sub(dropped.len());
                    }
                    stream.replace = true;
                }
            }
            true
        } else if offset < stream.base {
            // Older than the kept tail: already sent or dropped, if it ends within the stream;
            // the part that overlaps the kept tail must match it.
            let end = offset + utf16_len(&text);
            if end > stream.units {
                return false;
            }
            if end <= stream.base {
                return true;
            }
            let skip = stream.base - offset;
            let Some(overlap) = utf16_suffix(&text, skip) else {
                return false;
            };
            text_matches_at(&stream.text, 0, overlap)
        } else {
            // Already included in the snapshot.
            offset < stream.units && text_matches_at(&stream.text, offset - stream.base, &text)
        }
    }

    /// `full` is the subscription's whole-burst sender: an item whose unsent text is larger
    /// than one piece goes out through it (like a snapshot; that text is in memory anyway) while
    /// the queue is under half the cap, so a single large delta never resets a client that keeps
    /// up. Over half the cap it goes through the capped sender like any frame, and a client that
    /// stopped reading gets the normal reset (review round 4 P1: large deltas grew the queue
    /// without bound). A replace sends the item's tail, its first piece marked `replace`.
    ///
    /// Until [Streams::past_replay], only streams still live now are sent ([WsHost::live_streams],
    /// one lookup per flush, no frame sent while the host's lock is held): the others are
    /// forgotten with their unsent text, whatever was queued before the subscription's replay.
    pub(super) fn flush(
        &mut self,
        host: &dyn WsHost,
        tx: &Tx,
        full: &Tx,
        sub: &str,
        id: &ThreadId,
    ) {
        let mut burst = false;
        let ids: Vec<u64> = self
            .pending
            .iter()
            .filter_map(|item_id| self.texts.get(item_id).map(|stream| stream.stream))
            .collect();
        let live = if self.past_replay {
            ids.iter().copied().collect()
        } else if ids.is_empty() {
            HashSet::new()
        } else {
            host.live_streams(id, &ids)
        };
        for item_id in std::mem::take(&mut self.pending) {
            if self
                .texts
                .get(&item_id)
                .is_some_and(|stream| !live.contains(&stream.stream))
            {
                self.texts.remove(&item_id);
                continue;
            }
            let Some(stream) = self.texts.get_mut(&item_id) else {
                continue;
            };
            let (mut offset, text, mut replace) = if std::mem::take(&mut stream.replace) {
                let (base, text) = stream.sendable();
                (base, text.to_owned(), true)
            } else if let Some((offset, text)) = stream.unsent.take() {
                (offset, text, false)
            } else {
                continue;
            };
            // In pieces of at most FLUSH_PIECE_BYTES, so no frame is huge.
            let large = text.len() > FLUSH_PIECE_BYTES && !tx.behind() && tx.has_burst_room();
            burst |= large;
            let out = if large { full } else { tx };
            for piece in pieces(&text, FLUSH_PIECE_BYTES) {
                send(
                    out,
                    HostFrame::TextAppend {
                        machine: None,
                        sub_id: sub.into(),
                        thread_id: id.clone(),
                        item_id: item_id.clone(),
                        offset,
                        stream_kind: wire_kind(stream.kind),
                        text: piece.to_owned(),
                        replace: std::mem::take(&mut replace),
                    },
                );
                offset += utf16_len(piece);
            }
            if replace {
                // An empty tail (the host dropped it): still tell the client where it starts.
                send(
                    out,
                    HostFrame::TextAppend {
                        machine: None,
                        sub_id: sub.into(),
                        thread_id: id.clone(),
                        item_id: item_id.clone(),
                        offset,
                        stream_kind: wire_kind(stream.kind),
                        text: String::new(),
                        replace: true,
                    },
                );
            }
        }
        self.pending_bytes = 0;
        if burst {
            tx.burst_done();
        }
    }
}

/// Largest text_append piece a flush sends.
pub(super) fn pieces(text: &str, max: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while rest.len() > max {
        let mut cut = max;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        if cut == 0 {
            cut = rest.chars().next().map_or(rest.len(), char::len_utf8);
        }
        out.push(&rest[..cut]);
        rest = &rest[cut..];
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// `text` without its first `skip` UTF-16 units, if that falls between characters.
pub(super) fn utf16_suffix(text: &str, skip: u64) -> Option<&str> {
    let mut units = 0u64;
    for (at, c) in text.char_indices() {
        if units == skip {
            return Some(&text[at..]);
        }
        if units > skip {
            return None;
        }
        units += c.len_utf16() as u64;
    }
    (units == skip).then_some("")
}

pub(super) fn utf16_len(text: &str) -> u64 {
    text.encode_utf16().count() as u64
}

pub(super) fn wire_kind(
    kind: goat2_contracts::ContentStreamKind,
) -> Option<goat2_contracts::ContentStreamKind> {
    (kind != goat2_contracts::ContentStreamKind::AssistantText).then_some(kind)
}

// Offsets on the wire count UTF-16 code units; an already snapshotted chunk is suppressed.
pub(super) fn text_matches_at(buffer: &str, offset: u64, text: &str) -> bool {
    let units: Vec<u16> = buffer.encode_utf16().collect();
    let chunk: Vec<u16> = text.encode_utf16().collect();
    let Ok(start) = usize::try_from(offset) else {
        return false;
    };
    units
        .get(start..)
        .is_some_and(|tail| tail.starts_with(&chunk))
}
