//! Live stream ingestion, seeding, binding resolution, and fast-path appends for [super::RowProjector].

use super::types::{Stream, StreamKey, binding_matches, live_lane, nonblank, row_lane};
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
    // ----- streams -----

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
                held.push(((text.item, StreamLane::Text), text.kind, lane, false));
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
                    (output.item, StreamLane::ToolOutput),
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
            match self.streams.get_mut(&key) {
                Some(stream) => {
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
                }
                None => self.insert_stream(key.clone(), kind, lane, tick, finished),
            }
            self.touch_stream_rows(&key);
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
        let item = (key.0.source_thread.clone(), key.0.item_id.clone());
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

    fn drop_stream(&mut self, key: &StreamKey) {
        self.touch_stream_rows(key);
        if self.streams.remove(key).is_none() {
            return;
        }
        let item = (key.0.source_thread.clone(), key.0.item_id.clone());
        if let Some(keys) = self.streams_by_item.get_mut(&item) {
            keys.retain(|k| k != key);
            if keys.is_empty() {
                self.streams_by_item.remove(&item);
            }
        }
    }

    /// Mark the rows a stream may show in for a fresh look (and the structure, for unlisted replies).
    fn touch_stream_rows(&mut self, key: &StreamKey) {
        let item = (key.0.source_thread.clone(), key.0.item_id.clone());
        if let Some(rows) = self.bindings.get(&item) {
            for id in rows {
                self.dirty.insert(id.clone());
            }
            self.structure |= rows
                .iter()
                .any(|id| self.listed.get(id).is_some_and(|l| l.hide_while_blank));
        }
        if self.options.show_unlisted_replies && key.1 == StreamLane::Text {
            self.structure = true;
            self.dirty.insert(live_row_id(&key.0));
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

    fn rows_showing_bound(&self, key: &StreamKey) -> Vec<String> {
        self.rows_showing(key)
    }

    /// The listed rows whose binding picks this stream.
    fn rows_showing(&self, key: &StreamKey) -> Vec<String> {
        let item = (key.0.source_thread.clone(), key.0.item_id.clone());
        let Some(rows) = self.bindings.get(&item) else {
            return Vec::new();
        };
        rows.iter()
            .filter(|id| self.bound_stream(id).is_some_and(|(k, _)| k == key))
            .cloned()
            .collect()
    }

    /// The stream a listed row binds (the newest matching one) and its row lane.
    pub(super) fn bound_stream(&self, id: &str) -> Option<(&StreamKey, TextLaneName)> {
        let listed = self.listed.get(id)?;
        let binding = listed.live.as_ref()?;
        let (lane, stream_lane) = live_lane(listed.body.kind())?;
        let keys = self
            .streams_by_item
            .get(&(binding.source_thread.clone(), binding.item_id.clone()))?;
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
    fn unbound(&self, key: &StreamKey) -> bool {
        let item = (key.0.source_thread.clone(), key.0.item_id.clone());
        !self.bindings.get(&item).is_some_and(|rows| {
            rows.iter().any(|id| {
                let listed = &self.listed[id];
                listed.live.as_ref().is_some_and(|b| {
                    live_lane(listed.body.kind())
                        .is_some_and(|(_, lane)| binding_matches(b, key, lane))
                })
            })
        })
    }

    /// A stream shown as its own row (`show_unlisted_replies`).
    pub(super) fn unlisted_reply(&self, key: &StreamKey, stream: &Stream) -> bool {
        self.options.show_unlisted_replies
            && key.1 == StreamLane::Text
            && stream.kind == StreamKind::AssistantText
            && stream.nonblank
            && !self.listed.contains_key(&live_row_id(&key.0))
            && self.unbound(key)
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
                let key = (item.clone(), *lane);
                let text_len = utf16_len(text);
                if *base > MAX_SAFE_INTEGER
                    || base
                        .checked_add(text_len)
                        .is_none_or(|end| end > MAX_SAFE_INTEGER)
                {
                    self.drop_stream(&key);
                    return Err(ProjectionError::TextMismatch {
                        item_id: item.item_id.clone(),
                    });
                }
                match self.streams.get_mut(&key) {
                    Some(stream) => {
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
                    }
                    None => self.insert_stream(
                        key.clone(),
                        kind.clone(),
                        Utf16Text::new(*base, text),
                        tick,
                        false,
                    ),
                }
                self.stream_text_changed(&key, None);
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
                let key = (item.clone(), *lane);
                let next_end = offset.checked_add(utf16_len(text));
                let continues = *offset <= MAX_SAFE_INTEGER
                    && *base <= MAX_SAFE_INTEGER
                    && next_end.is_some_and(|end| {
                        end <= MAX_SAFE_INTEGER
                            && self.streams.get(&key).is_some_and(|stream| {
                                stream.text.checked_end() == Some(*offset)
                                    && *base >= stream.text.base()
                                    && *base <= end
                            })
                    });
                if !continues {
                    self.drop_stream(&key);
                    return Err(ProjectionError::TextMismatch {
                        item_id: item.item_id.clone(),
                    });
                }
                let resumed = self.streams.get(&key).is_some_and(|stream| stream.settled);
                if resumed {
                    // A settled stream goes on: its rows' fields (streaming) and sources change, not just the text.
                    self.touch_stream_rows(&key);
                }
                let Some(stream) = self.streams.get_mut(&key) else {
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
                self.stream_text_changed(&key, Some((*offset, text.as_str(), *base)));
            }
            Change::ItemCleared { item, lane, .. } => {
                let key = (item.clone(), *lane);
                if let Some(stream) = self.streams.get_mut(&key) {
                    stream.settled = true;
                }
                if self.streams.contains_key(&key) {
                    self.touch_stream_rows(&key);
                    let shown_anywhere = !self.rows_showing(&key).is_empty()
                        || self.shown.contains_key(&live_row_id(item))
                        || self.unlisted_reply(&key, &self.streams[&key]);
                    if !shown_anywhere {
                        self.drop_stream(&key);
                    }
                }
            }
            Change::ToolOutputFinished { item, .. } => {
                let key = (item.clone(), StreamLane::ToolOutput);
                if let Some(stream) = self.streams.get_mut(&key) {
                    stream.finished = true;
                    let seq = stream.seq;
                    for id in self.rows_showing_bound(&key) {
                        let binding = self.listed.get(&id).and_then(|row| row.live.clone());
                        self.finished_latch.insert(id, (seq, binding));
                    }
                    self.touch_stream_rows(&key);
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
    fn stream_text_changed(&mut self, key: &StreamKey, append: Option<(u64, &str, u64)>) {
        let item = (key.0.source_thread.clone(), key.0.item_id.clone());
        let mut targets: Vec<String> = Vec::new();
        if let Some(rows) = self.bindings.get(&item) {
            for id in rows {
                if self.bound_stream(id).is_some_and(|(k, _)| k == key) {
                    targets.push(id.clone());
                } else {
                    self.dirty.insert(id.clone());
                }
            }
        }
        let stream = &self.streams[key];
        let live_id = live_row_id(&key.0);
        if self.unlisted_reply(key, stream) || self.shown.contains_key(&live_id) {
            targets.push(live_id);
        }
        for id in targets {
            let lane = row_lane(key.1);
            let hidden_rule = self.listed.get(&id).is_some_and(|l| l.hide_while_blank)
                || !self.listed.contains_key(&id);
            let Some(shown) = self.shown.get(&id) else {
                self.structure = true;
                continue;
            };
            if hidden_rule && !self.streams[key].nonblank {
                // Went blank: hidden rows leave.
                self.structure = true;
                continue;
            }
            let stream = &self.streams[key];
            let mirrored = self.mirrors.get(&(id.clone(), lane)) == Some(&stream.seq);
            let op = match append {
                Some((offset, text, base))
                    if mirrored
                        && shown
                            .lane(lane)
                            .is_some_and(|l| l.end() == offset && l.base() <= base) =>
                {
                    Some(RowOp::AppendText {
                        id: id.clone(),
                        lane,
                        offset,
                        text: text.to_owned(),
                        base,
                    })
                }
                Some(_) => {
                    self.dirty.insert(id.clone());
                    None
                }
                None => {
                    // A replace (a new stream, or a restart): the body may change too (`streaming`, kind).
                    self.dirty.insert(id.clone());
                    if self.listed.contains_key(&id) {
                        Some(RowOp::ReplaceText {
                            id: id.clone(),
                            lane,
                            base: stream.text.base(),
                            text: stream.text.as_str().to_owned(),
                        })
                    } else {
                        self.structure = true;
                        None
                    }
                }
            };
            let seq = stream.seq;
            if let Some(op) = op {
                self.emit(op);
                self.mirrors.insert((id, lane), seq);
            }
        }
    }
}
