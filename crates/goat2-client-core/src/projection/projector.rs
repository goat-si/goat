//! [RowProjector]: core streaming state, child-card and follow indexes and the caller's structural row list, projected
//! into revisioned [RowBatch]es for the native thread feed. One projector per [StreamScope]: a thread and a GOAT Bot
//! conversation share every line of it.
//!
//! The caller owns the structure: [RowProjector::set_entries] takes the ordered rows it wants (its own keys, bodies and
//! committed text), plus child-card and followed-thread entries the projector fills from [CardIndexes]. A row opts into
//! live text with a [LiveBinding] (the streamed item it shows); core [Change]s then reach that row as lane ops without
//! another structural pass. See the module docs of [crate::projection] for the rules.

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
use super::row::{DrainBoundsError, DrainLimits, FeedRow, RowBatch, RowOp};
use crate::indexes::{
    CardIndexes, ChildCard, FollowedThreadKey, IndexNotifications, child_list_key,
};
use crate::scope::StreamScope;
use goat2_client_markdown::{MarkdownStream, PatchBatch};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// The projector. See the module docs.
#[derive(Debug)]
pub struct RowProjector {
    scope: StreamScope,
    options: ProjectorOptions,
    segments: Vec<Segment>,
    listed: HashMap<String, Listed>,
    /// Item -> rows that bind it, in list order.
    bindings: HashMap<ItemRef, Vec<String>>,
    /// Row ids of child cards placed one by one (left out of child sections).
    placed_cards: HashSet<String>,
    streams: BTreeMap<StreamKey, Stream>,
    streams_by_item: HashMap<ItemRef, Vec<StreamKey>>,
    next_seq: u64,
    tick: u64,
    /// What the native feed holds once every queued op is applied.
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
    /// Shown lanes that hold exactly a stream's text, by the stream's `seq` (the append fast path needs it).
    mirrors: HashMap<String, [Option<u64>; 2]>,
    /// Tool rows shown finished for the stream with this `seq` under this binding: they stay finished after the stream
    /// is forgotten, while the row keeps the binding.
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

    /// A projector that takes over a native feed view an earlier projector drove (a reopened scope, a rebuilt
    /// facade): it starts with an empty `resetWindow` from `native_revision` (the revision the view holds) and never
    /// hands out a revision at or below `issued_floor` (the earlier projector's [Self::issued_revision]), so a batch of
    /// the earlier projector still on its way is refused as a gap instead of applying to these rows.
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

    /// The highest batch revision handed out so far: keep it with the native view and pass it to [Self::for_view] when
    /// another projector takes the view over.
    pub fn issued_revision(&self) -> u64 {
        self.queue.issued()
    }

    pub fn scope(&self) -> &StreamScope {
        &self.scope
    }

    /// True after `ScopeRemoved`: the projector takes no more input.
    pub fn is_inert(&self) -> bool {
        self.inert
    }

    /// The rows the native feed holds once every queued op is applied, in order.
    pub fn rows(&self) -> Vec<FeedRow> {
        self.order
            .iter()
            .map(|id| self.shown[id].to_row(id))
            .collect()
    }

    /// The rows the inputs ask for, worked out from scratch (no queue, no incremental state). Once every input call
    /// has returned it equals [Self::rows]; tests and diagnostics compare the two.
    pub fn wanted_rows(&self) -> Vec<FeedRow> {
        self.desired_order()
            .iter()
            .filter_map(|id| self.desired_row(id))
            .collect()
    }

    /// One row as the native feed will hold it.
    pub fn row(&self, id: &str) -> Option<FeedRow> {
        self.shown.get(id).map(|shown| shown.to_row(id))
    }

    /// The revision of the last drained batch.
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

    /// The row's incremental Markdown (assistant and reasoning rows, with [ProjectorOptions::markdown]), following
    /// its shown `text` lane.
    pub fn markdown(&self, id: &str) -> Option<&MarkdownStream> {
        self.markdown.get(id)
    }

    /// The row's Markdown block patches since the last call.
    pub fn drain_markdown(&mut self, id: &str) -> Option<PatchBatch> {
        self.markdown.get_mut(id).map(MarkdownStream::drain)
    }

    /// Take the queued ops that fit `byte_budget` as the next batch (`None` when nothing is queued). The first op always
    /// goes, a too-large `insert` or `resetWindow` is split by rows from the tail, and the ops of a move (a `remove`
    /// and what follows it in the same pass) always go together.
    pub fn drain(&mut self, byte_budget: u64) -> Option<RowBatch> {
        self.queue.drain(byte_budget)
    }

    /// Bounded, lossless drain: validates `byte_budget` and the planned batch against `limits`
    /// before popping from the queue or advancing `issued_revision`.
    pub fn try_drain_bounded(
        &mut self,
        byte_budget: u64,
        limits: &DrainLimits,
    ) -> Result<Option<RowBatch>, DrainBoundsError> {
        self.queue.try_drain_bounded(byte_budget, limits)
    }

    /// After the native feed refused a batch: forget the queue (and every batch drained after the refused one) and send
    /// the whole window as one `resetWindow` from `native_revision`, the revision the refusal reported.
    pub fn reset_window(&mut self, native_revision: u64) {
        self.queue.restart(native_revision);
        self.group += 1;
        let rows = self.rows();
        self.emit(RowOp::ResetWindow { rows });
    }

    // ----- structural list -----

    /// Set the structural list. Rows are diffed by id against what is shown: rows gone or moved are removed, new or
    /// moved rows inserted, changed fields updated, changed lanes appended or replaced; an unchanged list makes no op.
    /// On error nothing changes.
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
                    FeedRow::validate_parts(
                        &id,
                        &row.body,
                        row.text.as_ref(),
                        row.output.as_ref(),
                        true,
                    )
                    .map_err(|row| ProjectionError::InvalidRow {
                        id: row.id,
                        reason: row.reason,
                    })?;
                    // A row without committed text (None: not known yet, say a row that adopts a reply before its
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
                    .entry(ItemRef(live.source_thread.clone(), live.item_id.clone()))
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

    /// The child rows of `parent` (cards placed one by one left out), recording their [Listed]; reuses a held row whose
    /// card instance and Steer title are unchanged.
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
        if let Some(old) = self.listed.get(id)
            && old.card.as_deref().is_some_and(|(old_card, old_steer)| {
                old_card == card && old_steer.as_deref() == steer_label
            })
        {
            return old.clone();
        }
        let stamp = (card.clone(), steer_label.map(str::to_owned));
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
            // The host's list is kept whole; a repeated (thread, task) row shows once, at its first place.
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

    /// Re-read the child lists and bots `told` names that this projector shows (P12-7 notifications), and every card
    /// placed one by one ([FeedEntry::ChildCard]: a card outside any child list changes without telling a list, so call
    /// this after every index change, even one that told nothing). Only rows whose card instance changed are rebuilt,
    /// and only rows whose fields changed are updated.
    pub fn apply_index_notifications(&mut self, indexes: &CardIndexes, told: &IndexNotifications) {
        if self.inert {
            return;
        }
        let told_lists: HashSet<&str> = told.child_lists.iter().map(String::as_str).collect();
        let told_bots: HashSet<&str> = told.bots.iter().map(String::as_str).collect();
        let mut segments = std::mem::take(&mut self.segments);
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
                    if *rows != next {
                        self.structure = true;
                        let before = std::mem::replace(rows, next);
                        let keep: HashSet<&str> = rows.iter().map(String::as_str).collect();
                        for id in before {
                            if !keep.contains(id.as_str()) {
                                self.listed.remove(&id);
                            }
                        }
                    }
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
                    if *rows != next {
                        self.structure = true;
                        let before = std::mem::replace(rows, next);
                        let keep: HashSet<&str> = rows.iter().map(String::as_str).collect();
                        for id in before {
                            if !keep.contains(id.as_str()) {
                                self.listed.remove(&id);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        self.segments = segments;
        self.flush();
    }

    /// Re-read every child section, placed card and followed-thread section from `indexes`. Call it after replacing
    /// the indexes (a reconnect or an account switch: a fresh [CardIndexes] tells no list about the cards it no longer
    /// holds).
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

    /// Take rebuilt rows into [Self::listed], marking the ones whose fields changed.
    fn absorb(&mut self, rows: HashMap<String, Listed>) {
        for (id, row) in rows {
            if self.listed.get(&id) != Some(&row) {
                self.dirty.insert(id.clone());
                self.listed.insert(id, row);
            }
        }
    }
}
