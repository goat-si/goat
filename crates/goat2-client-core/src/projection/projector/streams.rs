//! Live stream ingestion, seeding, binding resolution, and fast-path appends for [super::RowProjector].

use super::types::{
    ItemRef, ItemRefBorrow, ItemRefLookup, Stream, StreamKey, StreamKeyBorrow, StreamKeyLookup,
    binding_matches, live_lane, nonblank, row_lane,
};
use super::{ProjectionError, RowProjector};
use crate::ClientCore;
use crate::changes::{Change, ChangeBatch};
use crate::cursor::{Utf16Text, utf16_len};
use crate::projection::ids::live_row_id;
use crate::projection::row::{MAX_SAFE_INTEGER, RowOp, TextLaneName};
use crate::scope::StreamLane;
use crate::stream::StreamKind;
use std::collections::HashSet;

impl RowProjector {
    /// Start live lanes from the core's held streams of this scope (`texts` with `base_utf16`, `tool_outputs`), for a
    /// feed opened while its scope streams, or after [ProjectionError::ChangeGap] / [ProjectionError::TextMismatch].
    /// The core must hold no queued changes (drain them first and hand them to every projector), so the next batch
    /// starts exactly at this cut and nothing older replays over the snapshot.
    pub fn seed_streams(&mut self, core: &ClientCore) -> Result<(), ProjectionError> {
        if self.inert {
            return Err(ProjectionError::ScopeRemoved);
        }
        let pending = core.pending_changes();
        if pending > 0 {
            return Err(ProjectionError::PendingChanges { pending });
        }
        let mut held: Vec<(StreamKey, StreamKind, Utf16Text, bool)> = Vec::new();
        for source in core.source_threads(&self.scope) {
            for text in core.texts(&self.scope, &source) {
                let text_len = utf16_len(&text.text);
                if text.base_utf16 > MAX_SAFE_INTEGER
                    || text
                        .base_utf16
                        .checked_add(text_len)
                        .is_none_or(|end| end > MAX_SAFE_INTEGER)
                {
                    return Err(ProjectionError::TextMismatch {
                        item_id: text.item.item_id,
                    });
                }
                let lane = Utf16Text::new(text.base_utf16, &text.text);
                held.push((
                    StreamKey(text.item, StreamLane::Text),
                    text.kind,
                    lane,
                    false,
                ));
            }
            for output in core.tool_outputs(&self.scope, &source) {
                let out_len = utf16_len(&output.text);
                if output.base > MAX_SAFE_INTEGER
                    || output
                        .base
                        .checked_add(out_len)
                        .is_none_or(|end| end > MAX_SAFE_INTEGER)
                {
                    return Err(ProjectionError::TextMismatch {
                        item_id: output.item.item_id,
                    });
                }
                let lane = Utf16Text::new(output.base, &output.text);
                let finished = output.finished_run_id.is_some();
                held.push((
                    StreamKey(output.item, StreamLane::ToolOutput),
                    output.kind,
                    lane,
                    finished,
                ));
            }
        }
        self.tick += 1;
        let tick = self.tick;
        // Streams the core no longer holds ended (completed, pruned or reset): keep their text as settled, as
        // ItemCleared and SourceReset do, so a row still showing it (an unlisted reply waiting for its row, a reply
        // waiting for its committed text) does not lose it.
        let in_core: HashSet<&StreamKey> = held.iter().map(|(key, ..)| key).collect();
        let ended: Vec<StreamKey> = self
            .streams
            .keys()
            .filter(|key| !in_core.contains(key))
            .cloned()
            .collect();
        for key in &ended {
            if let Some(stream) = self.streams.get_mut(key) {
                stream.settled = true;
            }
            self.touch_stream_rows(key);
        }
        for (key, kind, lane, finished) in held {
            let item = &key.0;
            let stream_lane = key.1;
            let lookup = StreamKeyBorrow(item, stream_lane);
            if let Some(stream) = self.streams.get_mut(&lookup as &dyn StreamKeyLookup) {
                if stream.settled
                    || stream.text.base() != lane.base()
                    || stream.text.as_str() != lane.as_str()
                {
                    // The core's text wins; a stream that had ended is a new generation.
                    if stream.settled {
                        self.next_seq += 1;
                        stream.seq = self.next_seq;
                    }
                    stream.nonblank = nonblank(lane.as_str());
                    stream.text = lane;
                    stream.tick = tick;
                    stream.settled = false;
                }
                stream.kind = kind;
                stream.finished = finished;
                self.touch_stream_rows(&key);
            } else {
                self.touch_stream_rows(&key);
                self.insert_stream(key, kind, lane, tick, finished);
            }
        }
        self.change_revision = Some(core.revision());
        self.structure = true;
        self.flush();
        Ok(())
    }

    fn insert_stream(
        &mut self,
        key: StreamKey,
        kind: StreamKind,
        text: Utf16Text,
        tick: u64,
        finished: bool,
    ) {
        self.next_seq += 1;
        let item = ItemRef(key.0.source_thread.clone(), key.0.item_id.clone());
        let stream = Stream {
            kind,
            nonblank: nonblank(text.as_str()),
            text,
            seq: self.next_seq,
            tick,
            settled: false,
            finished,
        };
        self.streams_by_item
            .entry(item)
            .or_default()
            .push(key.clone());
        self.streams.insert(key, stream);
    }

    fn drop_stream_ref(&mut self, item: &crate::scope::ItemKey, lane: StreamLane) {
        self.touch_stream_rows_parts(item, lane);
        let lookup = StreamKeyBorrow(item, lane);
        if self
            .streams
            .remove(&lookup as &dyn StreamKeyLookup)
            .is_none()
        {
            return;
        }
        let item_ref = ItemRefBorrow(&item.source_thread, &item.item_id);
        let mut empty = false;
        if let Some(keys) = self
            .streams_by_item
            .get_mut(&item_ref as &dyn ItemRefLookup)
        {
            keys.retain(|k| k.0 != *item || k.1 != lane);
            empty = keys.is_empty();
        }
        if empty {
            self.streams_by_item.remove(&item_ref as &dyn ItemRefLookup);
        }
    }

    fn drop_stream(&mut self, key: &StreamKey) {
        self.drop_stream_ref(&key.0, key.1);
    }

    /// Mark the rows a stream may show in for a fresh look (and the structure, for unlisted replies).
    fn touch_stream_rows(&mut self, key: &StreamKey) {
        self.touch_stream_rows_parts(&key.0, key.1);
    }

    fn touch_stream_rows_parts(&mut self, item: &crate::scope::ItemKey, lane: StreamLane) {
        let item_ref = ItemRefBorrow(&item.source_thread, &item.item_id);
        if let Some(rows) = self.bindings.get(&item_ref as &dyn ItemRefLookup) {
            for id in rows {
                self.dirty.insert(id.clone());
            }
            self.structure |= rows
                .iter()
                .any(|id| self.listed.get(id).is_some_and(|l| l.hide_while_blank));
        }
        if self.options.show_unlisted_replies && lane == StreamLane::Text {
            self.structure = true;
            self.dirty.insert(live_row_id(item));
        }
    }

    /// Forget settled streams nothing shows any more: unbound ones (an unlisted reply stays until a row adopts it), and
    /// bound ones whose rows' committed text is newer.
    pub(super) fn collect_settled(&mut self) {
        let settled: Vec<StreamKey> = self
            .streams
            .iter()
            .filter(|(_, s)| s.settled)
            .map(|(k, _)| k.clone())
            .collect();
        for key in settled {
            let rows = self.rows_showing(&key);
            let stream = &self.streams[&key];
            let wanted = rows
                .iter()
                .any(|id| self.listed[id].committed_tick < stream.tick)
                || self.unlisted_reply(&key, stream);
            if !wanted {
                self.drop_stream(&key);
            }
        }
    }

    /// The listed rows whose binding picks this stream.
    fn rows_showing(&self, key: &StreamKey) -> Vec<String> {
        self.rows_showing_parts(&key.0, key.1)
    }

    fn rows_showing_parts(&self, item: &crate::scope::ItemKey, lane: StreamLane) -> Vec<String> {
        let item_ref = ItemRefBorrow(&item.source_thread, &item.item_id);
        let Some(rows) = self.bindings.get(&item_ref as &dyn ItemRefLookup) else {
            return Vec::new();
        };
        rows.iter()
            .filter(|id| {
                self.bound_stream(id)
                    .is_some_and(|(k, _)| k.0 == *item && k.1 == lane)
            })
            .cloned()
            .collect()
    }

    /// The stream a listed row binds (the newest matching one) and its row lane.
    pub(super) fn bound_stream(&self, id: &str) -> Option<(&StreamKey, TextLaneName)> {
        let listed = self.listed.get(id)?;
        let binding = listed.live.as_ref()?;
        let (lane, stream_lane) = live_lane(listed.body.kind())?;
        let item_ref = ItemRefBorrow(&binding.source_thread, &binding.item_id);
        let keys = self.streams_by_item.get(&item_ref as &dyn ItemRefLookup)?;
        keys.iter()
            .filter(|key| binding_matches(binding, key, stream_lane))
            .max_by_key(|key| self.streams[*key].seq)
            .map(|key| (key, lane))
    }

    /// The stream a listed row shows right now: its bound stream while it streams, or after it settled while the
    /// committed text is older than its last text.
    pub(super) fn showing_stream(&self, id: &str) -> Option<(&Stream, TextLaneName)> {
        let (key, lane) = self.bound_stream(id)?;
        let stream = &self.streams[key];
        let listed = &self.listed[id];
        (!stream.settled || stream.tick > listed.committed_tick).then_some((stream, lane))
    }

    /// True when no listed row binds this stream.
    fn unbound_parts(&self, item: &crate::scope::ItemKey, lane: StreamLane) -> bool {
        let item_ref = ItemRefBorrow(&item.source_thread, &item.item_id);
        !self
            .bindings
            .get(&item_ref as &dyn ItemRefLookup)
            .is_some_and(|rows| {
                rows.iter().any(|id| {
                    let listed = &self.listed[id];
                    listed.live.as_ref().is_some_and(|b| {
                        live_lane(listed.body.kind()).is_some_and(|(_, want_lane)| {
                            lane == want_lane
                                && item.source_thread == b.source_thread
                                && item.item_id == b.item_id
                                && match (&b.run_id, &item.run_id) {
                                    (None, _) | (_, None) => true,
                                    (Some(want), Some(have)) => want == have,
                                }
                        })
                    })
                })
            })
    }

    /// A stream shown as its own row (`show_unlisted_replies`).
    pub(super) fn unlisted_reply(&self, key: &StreamKey, stream: &Stream) -> bool {
        self.unlisted_reply_parts(&key.0, key.1, stream)
    }

    fn unlisted_reply_parts(
        &self,
        item: &crate::scope::ItemKey,
        lane: StreamLane,
        stream: &Stream,
    ) -> bool {
        self.options.show_unlisted_replies
            && lane == StreamLane::Text
            && stream.kind == StreamKind::AssistantText
            && stream.nonblank
            && !self.listed.contains_key(&live_row_id(item))
            && self.unbound_parts(item, lane)
    }

    /// Apply one drained core batch (hand every batch to every projector: changes of other scopes are skipped).
    pub fn apply_change_batch(&mut self, batch: &ChangeBatch) -> Result<(), ProjectionError> {
        if self.inert {
            return Ok(());
        }
        if let Some(expected) = self.change_revision
            && batch.from_revision != expected
        {
            return Err(ProjectionError::ChangeGap {
                expected,
                got: batch.from_revision,
            });
        }
        self.change_revision = Some(batch.revision);
        self.group += 1;
        let mut error = None;
        for change in &batch.changes {
            if change.scope() != &self.scope {
                continue;
            }
            if let Err(e) = self.apply_change(change)
                && error.is_none()
            {
                error = Some(e);
            }
            if self.inert {
                break;
            }
        }
        self.flush();
        error.map_or(Ok(()), Err)
    }

    fn apply_change(&mut self, change: &Change) -> Result<(), ProjectionError> {
        self.tick += 1;
        let tick = self.tick;
        match change {
            Change::TextReplaced {
                item,
                lane,
                kind,
                base,
                text,
                ..
            } => {
                let text_len = utf16_len(text);
                if *base > MAX_SAFE_INTEGER
                    || base
                        .checked_add(text_len)
                        .is_none_or(|end| end > MAX_SAFE_INTEGER)
                {
                    self.drop_stream_ref(item, *lane);
                    return Err(ProjectionError::TextMismatch {
                        item_id: item.item_id.clone(),
                    });
                }
                let lookup = StreamKeyBorrow(item, *lane);
                if let Some(stream) = self.streams.get_mut(&lookup as &dyn StreamKeyLookup) {
                    if stream.settled {
                        // A new stream for the same key (a re-stream after a reset): a new generation, not finished.
                        self.next_seq += 1;
                        stream.seq = self.next_seq;
                        stream.finished = false;
                    }
                    stream.text = Utf16Text::new(*base, text);
                    stream.kind = kind.clone();
                    stream.tick = tick;
                    stream.settled = false;
                    stream.nonblank = nonblank(text);
                } else {
                    self.insert_stream(
                        StreamKey(item.clone(), *lane),
                        kind.clone(),
                        Utf16Text::new(*base, text),
                        tick,
                        false,
                    );
                }
                self.stream_text_changed(item, *lane, None);
            }
            Change::TextAppended {
                item,
                lane,
                kind,
                offset,
                text,
                base,
                ..
            } => {
                let lookup = StreamKeyBorrow(item, *lane);
                let next_end = offset.checked_add(utf16_len(text));
                let continues = *offset <= MAX_SAFE_INTEGER
                    && *base <= MAX_SAFE_INTEGER
                    && next_end.is_some_and(|end| {
                        end <= MAX_SAFE_INTEGER
                            && self
                                .streams
                                .get(&lookup as &dyn StreamKeyLookup)
                                .is_some_and(|stream| {
                                    stream.text.checked_end() == Some(*offset)
                                        && *base >= stream.text.base()
                                        && *base <= end
                                })
                    });
                if !continues {
                    self.drop_stream_ref(item, *lane);
                    return Err(ProjectionError::TextMismatch {
                        item_id: item.item_id.clone(),
                    });
                }
                let resumed = self
                    .streams
                    .get(&lookup as &dyn StreamKeyLookup)
                    .is_some_and(|stream| stream.settled);
                if resumed {
                    // A settled stream goes on: its rows' fields (streaming) and sources change, not just the text.
                    self.touch_stream_rows_parts(item, *lane);
                }
                let Some(stream) = self.streams.get_mut(&lookup as &dyn StreamKeyLookup) else {
                    return Ok(());
                };
                stream.text.push_str(text);
                let cut = *base > stream.text.base();
                if cut {
                    let keep = stream.text.end().saturating_sub(*base);
                    stream.text.keep_tail(keep);
                }
                stream.kind = kind.clone();
                stream.tick = tick;
                stream.settled = false;
                if cut {
                    stream.nonblank = nonblank(stream.text.as_str());
                } else if !stream.nonblank {
                    stream.nonblank = nonblank(text);
                }
                self.stream_text_changed(item, *lane, Some((*offset, text.as_str(), *base)));
            }
            Change::ItemCleared { item, lane, .. } => {
                let lookup = StreamKeyBorrow(item, *lane);
                if let Some(stream) = self.streams.get_mut(&lookup as &dyn StreamKeyLookup) {
                    stream.settled = true;
                }
                if self.streams.contains_key(&lookup as &dyn StreamKeyLookup) {
                    self.touch_stream_rows_parts(item, *lane);
                    let stream = &self.streams[&lookup as &dyn StreamKeyLookup];
                    let shown_anywhere = !self.rows_showing_parts(item, *lane).is_empty()
                        || self.shown.contains_key(&live_row_id(item))
                        || self.unlisted_reply_parts(item, *lane, stream);
                    if !shown_anywhere {
                        self.drop_stream_ref(item, *lane);
                    }
                }
            }
            Change::ToolOutputFinished { item, .. } => {
                let lookup = StreamKeyBorrow(item, StreamLane::ToolOutput);
                if let Some(stream) = self.streams.get_mut(&lookup as &dyn StreamKeyLookup) {
                    stream.finished = true;
                    let seq = stream.seq;
                    for id in self.rows_showing_parts(item, StreamLane::ToolOutput) {
                        let binding = self.listed.get(&id).and_then(|row| row.live.clone());
                        self.finished_latch.insert(id, (seq, binding));
                    }
                    self.touch_stream_rows_parts(item, StreamLane::ToolOutput);
                }
            }
            Change::SourceReset { source_thread, .. } => {
                // Detach: keep what is shown until a new stream or newer committed text replaces it.
                let keys: Vec<StreamKey> = self
                    .streams
                    .keys()
                    .filter(|key| &key.0.source_thread == source_thread)
                    .cloned()
                    .collect();
                for key in keys {
                    if let Some(stream) = self.streams.get_mut(&key) {
                        stream.settled = true;
                    }
                    self.touch_stream_rows(&key);
                }
            }
            Change::ScopeRemoved { .. } => {
                self.inert = true;
            }
            Change::ResyncNeeded { .. } => {}
        }
        Ok(())
    }

    /// Show a stream's new text: a direct lane op on every shown row that shows it and holds exactly the text before
    /// this change (the streaming fast path: no structural pass), a fresh look for anything else.
    fn stream_text_changed(
        &mut self,
        item: &crate::scope::ItemKey,
        stream_lane: StreamLane,
        append: Option<(u64, &str, u64)>,
    ) {
        let item_ref = ItemRefBorrow(&item.source_thread, &item.item_id);
        let mut targets: Vec<String> = Vec::new();
        if let Some(rows) = self.bindings.get(&item_ref as &dyn ItemRefLookup) {
            for id in rows {
                if self
                    .bound_stream(id)
                    .is_some_and(|(k, _)| k.0 == *item && k.1 == stream_lane)
                {
                    targets.push(id.clone());
                } else {
                    self.dirty.insert(id.clone());
                }
            }
        }
        let lookup = StreamKeyBorrow(item, stream_lane);
        let stream = &self.streams[&lookup as &dyn StreamKeyLookup];
        let live_id = live_row_id(item);
        if self.unlisted_reply_parts(item, stream_lane, stream) || self.shown.contains_key(&live_id)
        {
            targets.push(live_id);
        }
        for id in targets {
            let lane = row_lane(stream_lane);
            let hidden_rule = self.listed.get(&id).is_some_and(|l| l.hide_while_blank)
                || !self.listed.contains_key(&id);
            let Some(shown) = self.shown.get(&id) else {
                self.structure = true;
                continue;
            };
            let stream = &self.streams[&lookup as &dyn StreamKeyLookup];
            if hidden_rule && !stream.nonblank {
                // Went blank: hidden rows leave.
                self.structure = true;
                continue;
            }
            let seq = stream.seq;
            let mirrored = self
                .mirrors
                .get(id.as_str())
                .and_then(|lanes| lanes[lane.index()])
                == Some(seq);
            match append {
                Some((offset, text, base))
                    if mirrored
                        && shown
                            .lane(lane)
                            .is_some_and(|l| l.end() == offset && l.base() <= base) =>
                {
                    // `mirrors` already holds `Some(seq)` for `(id, lane)` and `emit(AppendText)` preserves it.
                    self.emit(RowOp::AppendText {
                        id,
                        lane,
                        offset,
                        text: text.to_owned(),
                        base,
                    });
                }
                Some(_) => {
                    self.dirty.insert(id);
                }
                None => {
                    // A replace (a new stream, or a restart): the body may change too (`streaming`, kind).
                    self.dirty.insert(id.clone());
                    if self.listed.contains_key(&id) {
                        let base = stream.text.base();
                        let text = stream.text.as_str().to_owned();
                        self.emit(RowOp::ReplaceText {
                            id: id.clone(),
                            lane,
                            base,
                            text,
                        });
                        self.mirrors.entry(id).or_default()[lane.index()] = Some(seq);
                    } else {
                        self.structure = true;
                    }
                }
            }
        }
    }
}
