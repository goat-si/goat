//! Structural reconciliation, keyed order diffing, op emission, and incremental Markdown sync for [super::RowProjector].

use super::RowProjector;
use super::types::{Segment, Shown, Stream, StreamKey, lane_op, longest_increasing};
use crate::cursor::Utf16Text;
use crate::projection::ids::live_row_id;
use crate::projection::row::{FeedRow, FeedRowKind, RowBody, RowOp, TextLane, TextLaneName};
use crate::scope::StreamLane;
use std::collections::{HashMap, HashSet};

impl RowProjector {
    // ----- reconcile -----

    fn desired_body(&self, id: &str) -> Option<(RowBody, Option<(TextLaneName, &Stream)>)> {
        if let Some(listed) = self.listed.get(id) {
            let mut body = listed.body.clone();
            let bound = self
                .bound_stream(id)
                .map(|(key, lane)| (lane, &self.streams[key]));
            let showing = self.showing_stream(id).map(|(s, lane)| (lane, s));
            let latched = self
                .finished_latch
                .get(id)
                .filter(|(_, binding)| binding == &listed.live)
                .map(|(seq, _)| *seq);
            let tool_finished = match bound {
                Some((_, stream)) => stream.finished || latched == Some(stream.seq),
                None => latched.is_some(),
            };
            match (&mut body, bound, showing) {
                (RowBody::Tool { finished, .. }, _, _) if tool_finished => *finished = Some(true),
                (RowBody::Assistant { streaming, .. }, _, Some((_, stream))) => {
                    *streaming = Some(!stream.settled)
                }
                _ => {}
            }
            return Some((body, showing));
        }
        let (_, stream) = self.unlisted_by_id(id)?;
        Some((
            RowBody::Assistant {
                streaming: Some(!stream.settled),
                model: None,
                meta: None,
                actions: None,
            },
            Some((TextLaneName::Text, stream)),
        ))
    }

    /// The kind a wanted row has (listed rows by their body, unlisted replies are assistant rows).
    fn desired_kind(&self, id: &str) -> FeedRowKind {
        self.listed
            .get(id)
            .map_or(FeedRowKind::Assistant, |listed| listed.body.kind())
    }

    fn unlisted_by_id(&self, id: &str) -> Option<(&StreamKey, &Stream)> {
        self.streams.iter().find(|(key, stream)| {
            key.1 == StreamLane::Text
                && live_row_id(&key.0) == id
                && self.unlisted_reply(key, stream)
        })
    }

    fn desired_lane(&self, id: &str, lane: TextLaneName) -> Option<(u64, &str)> {
        if let Some((stream, live)) = self.showing_stream(id)
            && live == lane
        {
            return Some((stream.text.base(), stream.text.as_str()));
        }
        if let Some(listed) = self.listed.get(id) {
            let committed = match lane {
                TextLaneName::Text => listed.text.as_ref(),
                TextLaneName::Output => listed.output.as_ref(),
            };
            return committed.map(|l| (l.base, l.value.as_str()));
        }
        let (_, stream) = self.unlisted_by_id(id)?;
        (lane == TextLaneName::Text).then(|| (stream.text.base(), stream.text.as_str()))
    }

    fn visible(&self, id: &str) -> bool {
        match self.listed.get(id) {
            Some(listed) if listed.hide_while_blank => match self.showing_stream(id) {
                Some((stream, TextLaneName::Text)) => stream.nonblank,
                _ => listed.committed_nonblank,
            },
            Some(_) => true,
            None => false,
        }
    }

    pub(super) fn desired_row(&self, id: &str) -> Option<FeedRow> {
        let (body, _) = self.desired_body(id)?;
        let lane = |name: TextLaneName| {
            body.kind()
                .has_lane(name)
                .then(|| self.desired_lane(id, name))
                .flatten()
                .map(|(base, text)| TextLane::new(base, text))
        };
        Some(FeedRow {
            id: id.to_owned(),
            text: lane(TextLaneName::Text),
            output: lane(TextLaneName::Output),
            body,
        })
    }

    pub(super) fn desired_order(&self) -> Vec<String> {
        let mut order = Vec::with_capacity(self.listed.len());
        for segment in &self.segments {
            match segment {
                Segment::Row(id) => {
                    if self.visible(id) {
                        order.push(id.clone());
                    }
                }
                Segment::Children { rows, .. } | Segment::Follows { rows, .. } => {
                    order.extend(rows.iter().cloned())
                }
                Segment::Card { id, held, .. } => {
                    if *held {
                        order.push(id.clone());
                    }
                }
            }
        }
        if self.options.show_unlisted_replies {
            let mut live: Vec<(u64, String)> = self
                .streams
                .iter()
                .filter(|(key, stream)| self.unlisted_reply(key, stream))
                .map(|(key, stream)| (stream.seq, live_row_id(&key.0)))
                .collect();
            live.sort();
            order.extend(live.into_iter().map(|(_, id)| id));
        }
        order
    }

    /// Bring what is shown to what is wanted: a keyed diff of the order when the structure may have changed, then the
    /// fields and lanes of every row marked for a fresh look.
    pub(super) fn flush(&mut self) {
        if self.structure {
            self.structure = false;
            self.diff_order();
        }
        let dirty = std::mem::take(&mut self.dirty);
        for id in dirty {
            if self.shown.contains_key(&id) {
                self.sync_row(&id);
            }
        }
        self.group += 1;
    }

    fn sync_row(&mut self, id: &str) {
        let Some((body, _)) = self.desired_body(id) else {
            return;
        };
        let shown = &self.shown[id];
        if shown.body.kind() != body.kind() {
            // Kinds never change in place: the next structural pass moves it.
            self.structure = true;
            self.diff_order();
            return;
        }
        let mut ops = Vec::new();
        if shown.body != body {
            ops.push(RowOp::UpdateItem {
                row: FeedRow {
                    id: id.to_owned(),
                    body: body.clone(),
                    text: None,
                    output: None,
                },
            });
        }
        for &lane in body.kind().lanes() {
            if let Some(op) = lane_op(id, lane, shown.lane(lane), self.desired_lane(id, lane)) {
                ops.push(op);
            }
        }
        for op in ops {
            self.emit(op);
        }
        self.record_mirrors(id);
    }

    /// Note which stream each lane of a just-synced row mirrors.
    fn record_mirrors(&mut self, id: &str) {
        let showing = self
            .showing_stream(id)
            .map(|(stream, lane)| (stream.seq, lane));
        let unlisted = self.unlisted_by_id(id).map(|(_, stream)| stream.seq);
        for lane in [TextLaneName::Text, TextLaneName::Output] {
            let seq = match (showing, unlisted) {
                (Some((seq, l)), _) if l == lane => Some(seq),
                (None, Some(seq))
                    if lane == TextLaneName::Text && !self.listed.contains_key(id) =>
                {
                    Some(seq)
                }
                _ => None,
            };
            match seq {
                Some(seq) => self.mirrors.insert((id.to_owned(), lane), seq),
                None => self.mirrors.remove(&(id.to_owned(), lane)),
            };
        }
    }

    fn diff_order(&mut self) {
        self.structure = false;
        self.order_diffs += 1;
        let next = self.desired_order();
        if next == self.order
            && next
                .iter()
                .all(|id| Some(self.desired_kind(id)) == self.shown.get(id).map(|s| s.body.kind()))
        {
            return;
        }
        let old_at: HashMap<&str, usize> = self
            .order
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), i))
            .collect();
        // Rows in both lists with the same kind can stay; of those, the longest run already in order does.
        let mut kept: Vec<(usize, usize)> = Vec::new();
        for (new_i, id) in next.iter().enumerate() {
            if let Some(&old_i) = old_at.get(id.as_str()) {
                let same_kind = self.desired_kind(id) == self.shown[id].body.kind();
                if same_kind {
                    kept.push((new_i, old_i));
                }
            }
        }
        let olds: Vec<usize> = kept.iter().map(|&(_, old)| old).collect();
        let stable: HashSet<usize> = longest_increasing(&olds)
            .into_iter()
            .map(|i| kept[i].0)
            .collect();
        let stable_ids: HashSet<&str> = stable.iter().map(|&i| next[i].as_str()).collect();
        let removed: Vec<String> = self
            .order
            .iter()
            .filter(|id| !stable_ids.contains(id.as_str()))
            .cloned()
            .collect();
        let mut ops = Vec::new();
        if !removed.is_empty() {
            ops.push(RowOp::Remove { ids: removed });
        }
        let mut after: Option<String> = None;
        let mut group: Vec<FeedRow> = Vec::new();
        let mut group_after: Option<String> = None;
        for (i, id) in next.iter().enumerate() {
            if stable.contains(&i) {
                if !group.is_empty() {
                    ops.push(RowOp::Insert {
                        after_id: group_after.take(),
                        rows: std::mem::take(&mut group),
                    });
                }
            } else {
                if group.is_empty() {
                    group_after = after.clone();
                }
                if let Some(row) = self.desired_row(id) {
                    group.push(row);
                }
                self.dirty.remove(id);
            }
            after = Some(id.clone());
        }
        if !group.is_empty() {
            ops.push(RowOp::Insert {
                after_id: group_after,
                rows: group,
            });
        }
        let inserted: Vec<String> = ops
            .iter()
            .filter_map(|op| match op {
                RowOp::Insert { rows, .. } => {
                    Some(rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>())
                }
                _ => None,
            })
            .flatten()
            .collect();
        for op in ops {
            self.emit(op);
        }
        for id in inserted {
            self.record_mirrors(&id);
        }
        debug_assert_eq!(self.order, next);
    }

    // ----- ops -----

    /// Queue an op and apply it to what the native feed will hold.
    pub(super) fn emit(&mut self, op: RowOp) {
        match &op {
            RowOp::Insert { after_id, rows } => {
                self.counts.insert += 1;
                let at = after_id
                    .as_ref()
                    .and_then(|after| self.order.iter().position(|id| id == after))
                    .map_or(0, |i| i + 1);
                let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
                self.order.splice(at..at, ids);
                for row in rows {
                    self.show_row(row);
                }
            }
            RowOp::ResetWindow { rows } => {
                self.counts.reset_window += 1;
                self.order = rows.iter().map(|row| row.id.clone()).collect();
                let keep: HashSet<&str> = rows.iter().map(|row| row.id.as_str()).collect();
                self.shown.retain(|id, _| keep.contains(id.as_str()));
                self.markdown.retain(|id, _| keep.contains(id.as_str()));
                self.mirrors.retain(|(id, _), _| keep.contains(id.as_str()));
                for row in rows {
                    self.show_row(row);
                }
            }
            RowOp::AppendText {
                id,
                lane,
                offset,
                text,
                base,
            } => {
                self.counts.append_text += 1;
                let mut pure_append_from = None;
                if let Some(shown) = self.shown.get_mut(id) {
                    let held = shown.lane_mut(*lane).get_or_insert_with(Utf16Text::default);
                    debug_assert_eq!(held.end(), *offset);
                    if held.base() == 0 && *base == 0 {
                        pure_append_from = Some(held.as_str().len());
                    }
                    held.push_str(text);
                    if *base > held.base() {
                        let keep = held.end() - base;
                        held.keep_tail(keep);
                    }
                }
                if *lane == TextLaneName::Text {
                    // A pure append from base 0 feeds Markdown just the new text (no whole-text compare per token).
                    match (pure_append_from, self.markdown.get_mut(id.as_str())) {
                        (Some(before), Some(md)) if md.source().len() == before => md.push(text),
                        _ => self.follow_markdown(id),
                    }
                }
            }
            RowOp::ReplaceText {
                id,
                lane,
                base,
                text,
            } => {
                self.counts.replace_text += 1;
                if let Some(shown) = self.shown.get_mut(id) {
                    *shown.lane_mut(*lane) = Some(Utf16Text::new(*base, text));
                }
                if *lane == TextLaneName::Text {
                    self.follow_markdown(id);
                }
            }
            RowOp::UpdateItem { row } => {
                self.counts.update_item += 1;
                if let Some(shown) = self.shown.get_mut(&row.id) {
                    shown.body = row.body.clone();
                }
            }
            RowOp::Remove { ids } => {
                self.counts.remove += 1;
                let gone: HashSet<&str> = ids.iter().map(String::as_str).collect();
                self.order.retain(|id| !gone.contains(id.as_str()));
                for id in ids {
                    self.shown.remove(id);
                    self.markdown.remove(id);
                    for lane in [TextLaneName::Text, TextLaneName::Output] {
                        self.mirrors.remove(&(id.clone(), lane));
                    }
                }
            }
        }
        self.queue.push(op, self.group);
    }

    fn show_row(&mut self, row: &FeedRow) {
        let lane = |l: &Option<TextLane>| l.as_ref().map(|l| Utf16Text::new(l.base, &l.value));
        self.shown.insert(
            row.id.clone(),
            Shown {
                body: row.body.clone(),
                text: lane(&row.text),
                output: lane(&row.output),
            },
        );
        self.follow_markdown(&row.id);
    }

    /// Keep the row's Markdown equal to its shown `text` lane: a pure append is pushed, anything else replaces it.
    fn follow_markdown(&mut self, id: &str) {
        if !self.options.markdown {
            return;
        }
        let Some(shown) = self.shown.get(id) else {
            return;
        };
        if !matches!(
            shown.body.kind(),
            FeedRowKind::Assistant | FeedRowKind::Reasoning
        ) {
            return;
        }
        let text = shown.text.as_ref().map_or("", Utf16Text::as_str);
        let md = self.markdown.entry(id.to_owned()).or_default();
        if md.source() == text {
            return;
        }
        if text.starts_with(md.source()) {
            let from = md.source().len();
            md.push(&text[from..]);
        } else {
            let _ = md.set_text(text);
        }
    }
}
