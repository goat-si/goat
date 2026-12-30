mod reconcile;
mod streams;
mod types;

pub use types::{
    EntryRow, FeedEntry, FollowTitle, LiveBinding, OpCounts, ProjectionError, ProjectorOptions,
    ProjectorStats, card_work_status, child_card_body, follow_work_status, followed_thread_body,
};
use types::{ItemRef, Listed, Segment, Shown, Stream, StreamKey, nonblank};

use super::ids::{child_row_id, follow_row_id, named_row_id};
use super::queue::OpQueue;
use super::row::{DrainBoundsError, DrainLimits, FeedRow, RowBatch, RowOp, TextLaneName};
use crate::indexes::{
    CardIndexes, ChildCard, FollowedThreadKey, IndexNotifications, child_list_key,
};
use crate::scope::StreamScope;
use goat2_client_markdown::{MarkdownStream, PatchBatch};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Debug)]
pub struct RowProjector {
    scope: StreamScope,
    options: ProjectorOptions,
    segments: Vec<Segment>,
    listed: HashMap<String, Listed>,
    bindings: HashMap<ItemRef, Vec<String>>,
    placed_cards: HashSet<String>,
    streams: BTreeMap<StreamKey, Stream>,
    streams_by_item: HashMap<ItemRef, Vec<StreamKey>>,
    next_seq: u64,
    tick: u64,
    order: Vec<String>,
    shown: HashMap<String, Shown>,
    queue: OpQueue,
    group: u64,
    dirty: BTreeSet<String>,
    structure: bool,
    /// The core revision the next change batch must start from: 0 until seeded (a projector opened after the core
    /// delivered changes must seed first).
    change_revision: Option<u64>,
    inert: bool,
    markdown: HashMap<String, MarkdownStream>,
    mirrors: HashMap<(String, TextLaneName), u64>,
    finished_latch: HashMap<String, (u64, Option<LiveBinding>)>,
    counts: OpCounts,
    order_diffs: u64,
}

impl RowProjector {
    pub fn new(scope: StreamScope) -> Self {
        Self::with_options(scope, ProjectorOptions::default())
    }

    pub fn with_options(scope: StreamScope, options: ProjectorOptions) -> Self {
        Self {
            scope,
            options,
            segments: Vec::new(),
            listed: HashMap::new(),
            bindings: HashMap::new(),
            placed_cards: HashSet::new(),
            streams: BTreeMap::new(),
            streams_by_item: HashMap::new(),
            next_seq: 0,
            tick: 0,
            order: Vec::new(),
            shown: HashMap::new(),
            queue: OpQueue::default(),
            group: 0,
            dirty: BTreeSet::new(),
            structure: false,
            change_revision: Some(0),
            inert: false,
            markdown: HashMap::new(),
            mirrors: HashMap::new(),
            finished_latch: HashMap::new(),
            counts: OpCounts::default(),
            order_diffs: 0,
        }
    }

    /// facade): it starts with an empty `resetWindow` from `native_revision` (the revision the view holds) and never
    pub fn for_view(
        scope: StreamScope,
        options: ProjectorOptions,
        native_revision: u64,
        issued_floor: u64,
    ) -> Self {
        let mut projector = Self::with_options(scope, options);
        projector.queue.restart(native_revision);
        projector.queue.raise_issued(issued_floor);
        projector.group += 1;
        projector.emit(RowOp::ResetWindow { rows: Vec::new() });
        projector
    }

    pub fn issued_revision(&self) -> u64 {
        self.queue.issued()
    }

    pub fn scope(&self) -> &StreamScope {
        &self.scope
    }

    pub fn is_inert(&self) -> bool {
        self.inert
    }

    pub fn rows(&self) -> Vec<FeedRow> {
        self.order
            .iter()
            .map(|id| self.shown[id].to_row(id))
            .collect()
    }

    pub fn wanted_rows(&self) -> Vec<FeedRow> {
        self.desired_order()
            .iter()
            .filter_map(|id| self.desired_row(id))
            .collect()
    }

    pub fn row(&self, id: &str) -> Option<FeedRow> {
        self.shown.get(id).map(|shown| shown.to_row(id))
    }

    pub fn revision(&self) -> u64 {
        self.queue.revision()
    }

    pub fn stats(&self) -> ProjectorStats {
        ProjectorStats {
            rows: self.order.len() as u64,
            streams: self.streams.len() as u64,
            queued_ops: self.queue.len() as u64,
            revision: self.queue.revision(),
            ops: self.counts,
            order_diffs: self.order_diffs,
        }
    }

    pub fn markdown(&self, id: &str) -> Option<&MarkdownStream> {
        self.markdown.get(id)
    }

    pub fn drain_markdown(&mut self, id: &str) -> Option<PatchBatch> {
        self.markdown.get_mut(id).map(MarkdownStream::drain)
    }

    pub fn drain(&mut self, byte_budget: u64) -> Option<RowBatch> {
        self.queue.drain(byte_budget)
    }

    /// Bounded, lossless drain: validates `byte_budget` and the planned batch against `limits`
    pub fn try_drain_bounded(
        &mut self,
        byte_budget: u64,
        limits: &DrainLimits,
    ) -> Result<Option<RowBatch>, DrainBoundsError> {
        self.queue.try_drain_bounded(byte_budget, limits)
    }

    pub fn reset_window(&mut self, native_revision: u64) {
        self.queue.restart(native_revision);
        self.group += 1;
        let rows = self.rows();
        self.emit(RowOp::ResetWindow { rows });
    }

    pub fn set_entries(
        &mut self,
        entries: Vec<FeedEntry>,
        indexes: &CardIndexes,
    ) -> Result<(), ProjectionError> {
        if self.inert {
            return Err(ProjectionError::ScopeRemoved);
        }
        self.tick += 1;
        let tick = self.tick;
        let mut ids: HashSet<String> = HashSet::new();
        let mut sections: HashSet<String> = HashSet::new();
        let mut placed: HashSet<String> = HashSet::new();
        for entry in &entries {
            if let FeedEntry::ChildCard {
                parent_thread_id,
                thread_id,
                node_id,
                ..
            } = entry
            {
                placed.insert(child_row_id(
                    &child_list_key(parent_thread_id),
                    node_id.as_deref(),
                    thread_id,
                ));
            }
        }
        let mut segments = Vec::with_capacity(entries.len());
        let mut listed: HashMap<String, Listed> = HashMap::with_capacity(self.listed.len());
        let claim = |id: &str, ids: &mut HashSet<String>| {
            if ids.insert(id.to_owned()) {
                Ok(())
            } else {
                Err(ProjectionError::DuplicateRow { id: id.to_owned() })
            }
        };
        for entry in entries {
            match entry {
                FeedEntry::Row(row) => {
                    let id = named_row_id(&row.key);
                    claim(&id, &mut ids)?;
                    FeedRow {
                        id: id.clone(),
                        body: row.body.clone(),
                        text: row.text.clone(),
                        output: row.output.clone(),
                    }
                    .validate()
                    .map_err(|row| ProjectionError::InvalidRow {
                        id: row.id,
                        reason: row.reason,
                    })?;
                    // text) never replaces streamed text; committed text, even empty, is newer than the stream.
                    let committed_tick = match self.listed.get(&id) {
                        Some(old) if old.text == row.text && old.output == row.output => {
                            old.committed_tick
                        }
                        _ if row.text.is_none() && row.output.is_none() => 0,
                        _ => tick,
                    };
                    let committed_nonblank = row.text.as_ref().is_some_and(|t| nonblank(&t.value));
                    listed.insert(
                        id.clone(),
                        Listed {
                            body: row.body,
                            text: row.text,
                            output: row.output,
                            live: row.live,
                            hide_while_blank: row.hide_while_blank,
                            committed_tick,
                            committed_nonblank,
                            card: None,
                        },
                    );
                    segments.push(Segment::Row(id));
                }
                FeedEntry::ChildCards {
                    parent_thread_id,
                    steer_label,
                } => {
                    let list = child_list_key(&parent_thread_id);
                    if !sections.insert(format!("children:{list}")) {
                        return Err(ProjectionError::DuplicateSection { key: list });
                    }
                    let rows = self.child_rows(
                        indexes,
                        &parent_thread_id,
                        steer_label.as_deref(),
                        &placed,
                        &mut listed,
                    );
                    for id in &rows {
                        claim(id, &mut ids)?;
                    }
                    segments.push(Segment::Children {
                        parent: parent_thread_id,
                        steer_label,
                        rows,
                    });
                }
                FeedEntry::ChildCard {
                    parent_thread_id,
                    thread_id,
                    node_id,
                    steer_label,
                } => {
                    let id = child_row_id(
                        &child_list_key(&parent_thread_id),
                        node_id.as_deref(),
                        &thread_id,
                    );
                    claim(&id, &mut ids)?;
                    let held = self.card_row(
                        indexes,
                        &id,
                        &thread_id,
                        node_id.as_deref(),
                        steer_label.as_deref(),
                        &mut listed,
                    );
                    segments.push(Segment::Card {
                        thread_id,
                        node_id,
                        steer_label,
                        id,
                        held,
                    });
                }
                FeedEntry::FollowedThreads {
                    bot_id,
                    titles,
                    fallback_title,
                } => {
                    if !sections.insert(format!("follows:{bot_id}")) {
                        return Err(ProjectionError::DuplicateSection { key: bot_id });
                    }
                    let titles: BTreeMap<FollowedThreadKey, String> = titles
                        .into_iter()
                        .map(|t| {
                            let key = FollowedThreadKey {
                                environment_id: t.environment_id,
                                thread_id: t.thread_id,
                            };
                            (key, t.title)
                        })
                        .collect();
                    let rows =
                        Self::follow_rows(indexes, &bot_id, &titles, &fallback_title, &mut listed);
                    for id in &rows {
                        claim(id, &mut ids)?;
                    }
                    segments.push(Segment::Follows {
                        bot_id,
                        titles,
                        fallback_title,
                        rows,
                    });
                }
            }
        }
        for (id, row) in &listed {
            let bound = row.live.is_some();
            if bound || self.listed.get(id) != Some(row) {
                self.dirty.insert(id.clone());
            }
        }
        let mut bindings: HashMap<ItemRef, Vec<String>> = HashMap::new();
        for segment in &segments {
            if let Segment::Row(id) = segment
                && let Some(live) = &listed[id].live
            {
                bindings
                    .entry((live.source_thread.clone(), live.item_id.clone()))
                    .or_default()
                    .push(id.clone());
            }
        }
        self.segments = segments;
        self.listed = listed;
        self.bindings = bindings;
        self.placed_cards = placed;
        let listed = &self.listed;
        self.finished_latch
            .retain(|id, (_, binding)| listed.get(id).is_some_and(|row| &row.live == binding));
        self.collect_settled();
        self.structure = true;
        self.flush();
        Ok(())
    }

    fn child_rows(
        &self,
        indexes: &CardIndexes,
        parent: &str,
        steer_label: Option<&str>,
        placed: &HashSet<String>,
        listed: &mut HashMap<String, Listed>,
    ) -> Vec<String> {
        let list = child_list_key(parent);
        let mut rows = Vec::new();
        for held in indexes.child_cards(parent) {
            let id = child_row_id(&list, held.card.node_id.as_deref(), &held.card.id);
            if placed.contains(&id) {
                continue;
            }
            listed.insert(id.clone(), self.card_listed(&id, &held.card, steer_label));
            rows.push(id);
        }
        rows
    }

    fn card_listed(&self, id: &str, card: &ChildCard, steer_label: Option<&str>) -> Listed {
        let stamp = (card.clone(), steer_label.map(str::to_owned));
        if let Some(old) = self.listed.get(id)
            && old.card.as_deref() == Some(&stamp)
        {
            return old.clone();
        }
        Listed {
            body: child_card_body(card, steer_label),
            text: None,
            output: None,
            live: None,
            hide_while_blank: false,
            committed_tick: 0,
            committed_nonblank: false,
            card: Some(Box::new(stamp)),
        }
    }

    fn card_row(
        &self,
        indexes: &CardIndexes,
        id: &str,
        thread_id: &str,
        node_id: Option<&str>,
        steer_label: Option<&str>,
        listed: &mut HashMap<String, Listed>,
    ) -> bool {
        match indexes.card(thread_id, node_id) {
            Some(held) => {
                listed.insert(id.to_owned(), self.card_listed(id, &held.card, steer_label));
                true
            }
            None => false,
        }
    }

    fn follow_rows(
        indexes: &CardIndexes,
        bot_id: &str,
        titles: &BTreeMap<FollowedThreadKey, String>,
        fallback_title: &str,
        listed: &mut HashMap<String, Listed>,
    ) -> Vec<String> {
        let mut rows = Vec::new();
        for row in indexes.followed_threads(bot_id) {
            let id = follow_row_id(bot_id, &row.environment_id, &row.thread_id, &row.task_id);
            if listed.contains_key(&id) {
                continue;
            }
            let title = titles
                .get(&row.key())
                .map_or(fallback_title, String::as_str);
            listed.insert(
                id.clone(),
                Listed {
                    body: followed_thread_body(&row, title),
                    text: None,
                    output: None,
                    live: None,
                    hide_while_blank: false,
                    committed_tick: 0,
                    committed_nonblank: false,
                    card: None,
                },
            );
            rows.push(id);
        }
        rows
    }

    pub fn apply_index_notifications(&mut self, indexes: &CardIndexes, told: &IndexNotifications) {
        if self.inert {
            return;
        }
        let told_lists: HashSet<&str> = told.child_lists.iter().map(String::as_str).collect();
        let told_bots: HashSet<&str> = told.bots.iter().map(String::as_str).collect();
        let mut segments = std::mem::take(&mut self.segments);
        let mut changed_rows: Vec<(Vec<String>, Vec<String>)> = Vec::new();
        for segment in &mut segments {
            match segment {
                Segment::Children {
                    parent,
                    steer_label,
                    rows,
                } if told_lists.contains(child_list_key(parent).as_str()) => {
                    let mut listed = HashMap::new();
                    let next = self.child_rows(
                        indexes,
                        parent,
                        steer_label.as_deref(),
                        &self.placed_cards,
                        &mut listed,
                    );
                    self.absorb(listed);
                    changed_rows.push((std::mem::replace(rows, next.clone()), next));
                }
                Segment::Card {
                    thread_id,
                    node_id,
                    steer_label,
                    id,
                    held,
                    ..
                } => {
                    let mut listed = HashMap::new();
                    let now = self.card_row(
                        indexes,
                        id,
                        thread_id,
                        node_id.as_deref(),
                        steer_label.as_deref(),
                        &mut listed,
                    );
                    self.absorb(listed);
                    if now != *held {
                        *held = now;
                        self.structure = true;
                    }
                    if !now {
                        self.listed.remove(id.as_str());
                    }
                }
                Segment::Follows {
                    bot_id,
                    titles,
                    fallback_title,
                    rows,
                } if told_bots.contains(bot_id.as_str()) => {
                    let mut listed = HashMap::new();
                    let next =
                        Self::follow_rows(indexes, bot_id, titles, fallback_title, &mut listed);
                    self.absorb(listed);
                    changed_rows.push((std::mem::replace(rows, next.clone()), next));
                }
                _ => {}
            }
        }
        self.segments = segments;
        for (before, after) in changed_rows {
            if before != after {
                self.structure = true;
                let keep: HashSet<&String> = after.iter().collect();
                for id in before.iter().filter(|id| !keep.contains(id)) {
                    self.listed.remove(id);
                }
            }
        }
        self.flush();
    }

    pub fn refresh_cards(&mut self, indexes: &CardIndexes) {
        let mut every = IndexNotifications::default();
        for segment in &self.segments {
            match segment {
                Segment::Children { parent, .. } => every.child_lists.push(child_list_key(parent)),
                Segment::Follows { bot_id, .. } => every.bots.push(bot_id.clone()),
                Segment::Row(_) | Segment::Card { .. } => {}
            }
        }
        self.apply_index_notifications(indexes, &every);
    }

    fn absorb(&mut self, rows: HashMap<String, Listed>) {
        for (id, row) in rows {
            if self.listed.get(&id) != Some(&row) {
                self.dirty.insert(id.clone());
                self.listed.insert(id, row);
            }
        }
    }
}
