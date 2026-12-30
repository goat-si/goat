//! Streaming item text: widget coalescing, the stream set and its piece helpers.

use super::*;

/// Adaptive coalescing window for `ContentStreamKind::WidgetHtml` deltas (100–150ms band).
pub const WIDGET_COALESCE_EVERY: Duration = Duration::from_millis(120);
/// Adaptive byte threshold for `ContentStreamKind::WidgetHtml` deltas (8 KiB).
pub const WIDGET_COALESCE_BYTES: usize = 8 * 1024;
/// Flag appended once when a live `WidgetHtml` stream exceeds `WIDGET_STREAM_MAX_BYTES`.
pub const WIDGET_TRUNCATED_MARKER: &str = "[widget truncated at 256 KiB]";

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
/// (a `replace` append) instead of the appends (v1 CommandOutputHub.ts). A `widget_html` item uses
/// adaptive 120ms / 8 KiB coalescing and caps its live buffer at `WIDGET_STREAM_MAX_BYTES` (256 KiB).
#[derive(Default)]
pub(super) struct Streams {
    pub(super) texts: HashMap<ItemId, Stream>,
    /// Bot threads hold leading assistant text while it still matches a no-reply placeholder
    /// prefix (`NO_REPLY`, `No response.`, `[SILENT]`, etc.) so silent turns never flash on wire.
    pub(super) hold_bot_no_reply: bool,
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
    pub(super) pending_widget_bytes: usize,
}
pub(super) struct Stream {
    /// The host's stream id ([crate::api::StreamingItem::stream]).
    pub(super) stream: u64,
    pub(super) kind: goat2_contracts::ContentStreamKind,
    /// The stream from `base` on (a `command_output` item: its tail; a `widget_html` item: capped at 256 KiB).
    pub(super) text: String,
    /// UTF-16 code units of the whole stream (wire offsets count those).
    pub(super) units: u64,
    /// UTF-16 units dropped before `text`.
    pub(super) base: u64,
    /// Offset and text of the deltas not sent yet.
    pub(super) unsent: Option<(u64, String)>,
    /// Send the tail as a replace append at the next flush instead of `unsent`.
    pub(super) replace: bool,
    /// True once a `widget_html` stream hit `WIDGET_STREAM_MAX_BYTES` and emitted its truncation flag.
    pub(super) widget_truncated: bool,
    /// Active prefix hold for bot assistant text streams; `None` once diverged or unused.
    pub(super) hold: Option<goat2_host_kit::push::silence::BotNoReplyStreamHold>,
    /// Defense-in-depth GenUI fenced-block validator/sanitizer gate for markdown streams.
    pub(super) genui_gate: Option<goat2_host_kit::genui_sanitize::GenUiStreamGate>,
}
impl Stream {
    pub(super) fn is_widget(&self) -> bool {
        self.kind == goat2_contracts::ContentStreamKind::WidgetHtml
    }

    pub(super) fn is_holding(&self) -> bool {
        self.hold.as_ref().is_some_and(|h| h.is_holding())
    }

    /// Cut a `command_output` tail back to the limit once it passed the limit plus the slack.
    pub(super) fn keep_tail(&mut self) {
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

pub(super) fn cap_widget_text(text: &str) -> (String, bool) {
    let cap = goat2_contracts::limits::WIDGET_STREAM_MAX_BYTES;
    if text.len() <= cap {
        return (text.to_owned(), false);
    }
    let mut end = cap.saturating_sub(WIDGET_TRUNCATED_MARKER.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + WIDGET_TRUNCATED_MARKER.len());
    out.push_str(&text[..end]);
    out.push_str(WIDGET_TRUNCATED_MARKER);
    (out, true)
}

impl Streams {
    pub(super) fn new(hold_bot_no_reply: bool) -> Self {
        Self {
            hold_bot_no_reply,
            ..Self::default()
        }
    }

    pub(super) fn has_pending_non_widget(&self) -> bool {
        self.pending
            .iter()
            .any(|id| self.texts.get(id).is_some_and(|s| !s.is_widget()))
    }

    pub(super) fn has_pending_widget(&self) -> bool {
        self.pending
            .iter()
            .any(|id| self.texts.get(id).is_some_and(Stream::is_widget))
    }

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
            let is_widget = stream.is_widget();
            if let Some((_, unsent)) = stream.unsent {
                if is_widget {
                    self.pending_widget_bytes =
                        self.pending_widget_bytes.saturating_sub(unsent.len());
                } else {
                    self.pending_bytes = self.pending_bytes.saturating_sub(unsent.len());
                }
            }
            self.pending.retain(|id| id != item_id);
            if self.texts.is_empty() {
                self.texts.shrink_to_fit();
                self.pending.shrink_to_fit();
            }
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
            let raw_units = utf16_len(&item.text);
            let (text, widget_truncated) =
                if item.stream_kind == goat2_contracts::ContentStreamKind::WidgetHtml {
                    cap_widget_text(&item.text)
                } else {
                    (item.text, false)
                };
            let hold = if self.hold_bot_no_reply
                && item.stream_kind == goat2_contracts::ContentStreamKind::AssistantText
                && item.base == 0
            {
                let mut candidate = goat2_host_kit::push::silence::BotNoReplyStreamHold::new();
                match candidate.push(&text) {
                    goat2_host_kit::push::silence::StreamHoldAction::Holding => Some(candidate),
                    goat2_host_kit::push::silence::StreamHoldAction::Emit(_) => None,
                }
            } else {
                None
            };
            let mut genui_gate =
                goat2_host_kit::genui_sanitize::GenUiStreamGate::for_kind(item.stream_kind);
            let text = if hold.is_none() {
                match genui_gate.as_mut() {
                    Some(gate) => gate.push(&text),
                    None => text,
                }
            } else {
                String::new()
            };
            if hold.is_none() && (!text.is_empty() || item.base > 0) {
                send(
                    tx,
                    HostFrame::TextAppend {
                        machine: None,
                        sub_id: sub.into(),
                        thread_id: id.clone(),
                        item_id: item.item_id.clone(),
                        offset: item.base,
                        stream_kind: wire_kind(item.stream_kind),
                        text: text.clone(),
                        replace: true,
                    },
                );
            }
            let units = item.base + raw_units;
            self.texts.insert(
                item.item_id,
                Stream {
                    stream: item.stream,
                    kind: item.stream_kind,
                    text,
                    units,
                    base: item.base,
                    unsent: None,
                    replace: false,
                    widget_truncated,
                    hold,
                    genui_gate,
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
        let hold_new = self.hold_bot_no_reply
            && kind == goat2_contracts::ContentStreamKind::AssistantText
            && offset == 0;
        let stream = self.texts.entry(item_id.clone()).or_insert_with(|| Stream {
            stream: stream_id,
            kind,
            text: String::new(),
            units: 0,
            base: 0,
            unsent: None,
            replace: false,
            widget_truncated: false,
            hold: hold_new.then(goat2_host_kit::push::silence::BotNoReplyStreamHold::new),
            genui_gate: goat2_host_kit::genui_sanitize::GenUiStreamGate::for_kind(kind),
        });
        if offset == stream.units {
            let units = utf16_len(&text);
            if let Some(hold) = stream.hold.as_mut() {
                stream.units += units;
                match hold.push(&text) {
                    goat2_host_kit::push::silence::StreamHoldAction::Holding => return true,
                    goat2_host_kit::push::silence::StreamHoldAction::Emit(emitted) => {
                        stream.hold = None;
                        if let Some(safe) =
                            goat2_host_kit::genui_sanitize::GenUiStreamGate::push_opt(
                                &mut stream.genui_gate,
                                &emitted,
                            )
                        {
                            let wire_offset = stream.base + utf16_len(&stream.text);
                            stream.text.push_str(&safe);
                            if stream.unsent.is_none() {
                                self.pending.push(item_id);
                            }
                            self.pending_bytes += safe.len();
                            stream.unsent = Some((wire_offset, safe));
                        }
                        return true;
                    }
                }
            }
            if stream.is_widget() {
                stream.units += units;
                if stream.widget_truncated {
                    return true;
                }
                let cap = goat2_contracts::limits::WIDGET_STREAM_MAX_BYTES;
                if stream.text.len() + text.len() > cap {
                    let max_content = cap.saturating_sub(WIDGET_TRUNCATED_MARKER.len());
                    stream.widget_truncated = true;
                    if stream.text.len() <= max_content {
                        let mut cut = text.len().min(max_content - stream.text.len());
                        while cut > 0 && !text.is_char_boundary(cut) {
                            cut -= 1;
                        }
                        let mut emitted =
                            String::with_capacity(cut + WIDGET_TRUNCATED_MARKER.len());
                        emitted.push_str(&text[..cut]);
                        emitted.push_str(WIDGET_TRUNCATED_MARKER);
                        let wire_offset = utf16_len(&stream.text);
                        stream.text.push_str(&emitted);
                        if !stream.replace && stream.unsent.is_none() {
                            self.pending.push(item_id);
                        }
                        if !stream.replace {
                            self.pending_widget_bytes += emitted.len();
                            match &mut stream.unsent {
                                Some((_, unsent)) => unsent.push_str(&emitted),
                                None => stream.unsent = Some((wire_offset, emitted)),
                            }
                        }
                    } else {
                        let mut cut = max_content.min(stream.text.len());
                        while cut > 0 && !stream.text.is_char_boundary(cut) {
                            cut -= 1;
                        }
                        stream.text.truncate(cut);
                        stream.text.push_str(WIDGET_TRUNCATED_MARKER);
                        if let Some((_, dropped)) = stream.unsent.take() {
                            self.pending_widget_bytes =
                                self.pending_widget_bytes.saturating_sub(dropped.len());
                        }
                        if !stream.replace {
                            self.pending.push(item_id);
                        }
                        stream.replace = true;
                    }
                    return true;
                }
                let wire_offset = utf16_len(&stream.text);
                stream.text.push_str(&text);
                if !stream.replace && stream.unsent.is_none() {
                    self.pending.push(item_id);
                }
                if !stream.replace {
                    self.pending_widget_bytes += text.len();
                    match &mut stream.unsent {
                        Some((_, unsent)) => unsent.push_str(&text),
                        None => stream.unsent = Some((wire_offset, text)),
                    }
                }
                return true;
            }
            stream.units += units;
            let Some(emitted) = goat2_host_kit::genui_sanitize::GenUiStreamGate::push_opt(
                &mut stream.genui_gate,
                &text,
            ) else {
                return true;
            };
            let wire_offset = stream.base + utf16_len(&stream.text);
            stream.text.push_str(&emitted);
            stream.keep_tail();
            if !stream.replace && stream.unsent.is_none() {
                self.pending.push(item_id);
            }
            if stream.replace {
                // The tail goes out whole at the next flush.
            } else {
                self.pending_bytes += emitted.len();
                match &mut stream.unsent {
                    Some((_, unsent)) => unsent.push_str(&emitted),
                    None => stream.unsent = Some((wire_offset, emitted)),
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
            offset < stream.units
                && (stream.widget_truncated
                    || (stream.genui_gate.is_some() && offset + utf16_len(&text) <= stream.units)
                    || text_matches_at(&stream.text, offset - stream.base, &text))
        }
    }

    /// Finalize a completed stream (`ThreadLive::TextDone`): silently discard a held no-reply
    /// placeholder, release a genuine short prefix reply (e.g. `"No"`) through `flush_matching`
    /// (preserving the `past_replay` / `live_streams` guard without touching other held items),
    /// and clean up pending state via `forget`.
    pub(super) fn finish(
        &mut self,
        host: &dyn WsHost,
        tx: &Tx,
        full: &Tx,
        sub: &str,
        id: &ThreadId,
        item_id: &ItemId,
    ) {
        let Some(stream) = self.texts.get_mut(item_id) else {
            return;
        };
        let target_stream = stream.stream;
        let mut tail = String::new();
        if let Some(hold) = stream.hold.take() {
            match hold.finish() {
                None => {
                    self.forget(item_id);
                    return;
                }
                Some(remaining) if !remaining.is_empty() => {
                    if let Some(safe) = goat2_host_kit::genui_sanitize::GenUiStreamGate::push_opt(
                        &mut stream.genui_gate,
                        &remaining,
                    ) {
                        tail.push_str(&safe);
                    }
                }
                Some(_) => {}
            }
        }
        if let Some(flushed) =
            goat2_host_kit::genui_sanitize::GenUiStreamGate::finish_opt(&mut stream.genui_gate)
        {
            tail.push_str(&flushed);
        }
        if !tail.is_empty() {
            let wire_offset = stream.base + utf16_len(&stream.text);
            stream.text.push_str(&tail);
            if !stream.replace && stream.unsent.is_none() {
                self.pending.push(item_id.clone());
            }
            if !stream.replace {
                self.pending_bytes += tail.len();
                match &mut stream.unsent {
                    Some((_, unsent)) => unsent.push_str(&tail),
                    None => stream.unsent = Some((wire_offset, tail)),
                }
            }
        }
        self.flush_matching(host, tx, full, sub, id, |s| s.stream == target_stream);
        self.forget(item_id);
    }

    pub(super) fn flush(
        &mut self,
        host: &dyn WsHost,
        tx: &Tx,
        full: &Tx,
        sub: &str,
        id: &ThreadId,
    ) {
        self.flush_matching(host, tx, full, sub, id, |_| true);
    }

    pub(super) fn flush_non_widget(
        &mut self,
        host: &dyn WsHost,
        tx: &Tx,
        full: &Tx,
        sub: &str,
        id: &ThreadId,
    ) {
        self.flush_matching(host, tx, full, sub, id, |s| !s.is_widget());
    }

    pub(super) fn flush_widget(
        &mut self,
        host: &dyn WsHost,
        tx: &Tx,
        full: &Tx,
        sub: &str,
        id: &ThreadId,
    ) {
        self.flush_matching(host, tx, full, sub, id, Stream::is_widget);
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
    pub(super) fn flush_matching(
        &mut self,
        host: &dyn WsHost,
        tx: &Tx,
        full: &Tx,
        sub: &str,
        id: &ThreadId,
        mut include: impl FnMut(&Stream) -> bool,
    ) {
        let mut to_flush = Vec::new();
        let mut remaining = Vec::new();
        for item_id in std::mem::take(&mut self.pending) {
            if self.texts.get(&item_id).is_some_and(&mut include) {
                to_flush.push(item_id);
            } else if self.texts.contains_key(&item_id) {
                remaining.push(item_id);
            }
        }
        self.pending = remaining;
        if to_flush.is_empty() {
            return;
        }
        let mut burst = false;
        let ids: Vec<u64> = to_flush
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
        for item_id in to_flush {
            if self
                .texts
                .get(&item_id)
                .is_some_and(|stream| !live.contains(&stream.stream))
            {
                if let Some(removed) = self.texts.remove(&item_id)
                    && let Some((_, ref unsent)) = removed.unsent
                {
                    if removed.is_widget() {
                        self.pending_widget_bytes =
                            self.pending_widget_bytes.saturating_sub(unsent.len());
                    } else {
                        self.pending_bytes = self.pending_bytes.saturating_sub(unsent.len());
                    }
                }
                continue;
            }
            let Some(stream) = self.texts.get_mut(&item_id) else {
                continue;
            };
            let is_widget = stream.is_widget();
            let (mut offset, text, mut replace) = if std::mem::take(&mut stream.replace) {
                let (base, text) = stream.sendable();
                (base, text.to_owned(), true)
            } else if let Some((offset, text)) = stream.unsent.take() {
                if is_widget {
                    self.pending_widget_bytes =
                        self.pending_widget_bytes.saturating_sub(text.len());
                } else {
                    self.pending_bytes = self.pending_bytes.saturating_sub(text.len());
                }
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
        if burst {
            tx.burst_done();
        }
    }
}

/// Largest text_append piece a flush sends.
pub(super) const FLUSH_PIECE_BYTES: usize = 16 * 1024;

/// `text` cut at char boundaries into pieces of at most `max` bytes (a char longer than
/// `max` stays whole).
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
    let Ok(start) = usize::try_from(offset) else {
        return false;
    };
    let mut buf_units = buffer.encode_utf16();
    // Advance exactly `start` UTF-16 code units without allocating.
    for _ in 0..start {
        if buf_units.next().is_none() {
            return false;
        }
    }
    for unit in text.encode_utf16() {
        if buf_units.next() != Some(unit) {
            return false;
        }
    }
    true
}
