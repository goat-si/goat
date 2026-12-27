//! Exact thread counts per group, moved with every card change (no I/O here).
//!
//! [RollupIndex] holds, per thread, its group, what it adds to the counts and its read state, and per group the
//! counts and its threads in update order. The card set feeds it ([crate::store]), so a first thread list, a page of
//! one group and a group read cost what they return, never a walk over the stored threads.
//!
//! `seq` is the index's own sequence. It moves with every count change, every news line and every thread that joins a
//! group, also when the card's `cardSeq` does not. [RollupIndex::mark_group] compares it with what the person saw.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use goat2_contracts::{
    Epoch, GroupKind, GroupPageFilter, GroupRollupCounts, GroupRollupSummary, LogEvent, LogLine,
    ThreadCard, ThreadId, ThreadKind, TurnItemBody,
};
use tokio::sync::watch;

mod group;
use group::{Entry, GroupRef, Share};
pub use group::{card_is_top_level, card_is_urgent, local_owner, owner_group_key};

/// A thread id or group key, shared by the maps that hold it.
pub type Key = Arc<str>;
/// Newest update first, then by id.
pub type ActivityKey = (Reverse<i64>, Key);

/// How far up the owners of an active thread go into a first answer.
const MAX_CONTEXT_DEPTH: usize = 16;

/// A line the person did not write: what makes a thread unread.
pub fn is_news(line: &LogLine) -> bool {
    match &line.event {
        LogEvent::ItemCompleted(done) => {
            !matches!(done.item.body, TurnItemBody::UserMessage { .. })
        }
        LogEvent::UserNotified(_) | LogEvent::RequestOpened(_) => true,
        LogEvent::InputAccepted(input) => !input.from.is_human(),
        _ => false,
    }
}

/// Bot tools, internal wakes and working notes are not conversation messages.
pub fn is_news_for(line: &LogLine, bot: bool) -> bool {
    if !bot {
        return is_news(line);
    }
    let text = match &line.event {
        LogEvent::ItemCompleted(done) => match &done.item.body {
            TurnItemBody::AssistantMessage { text, phase, .. }
                if !crate::fold::is_working_note(phase.as_ref()) =>
            {
                text
            }
            _ => return false,
        },
        LogEvent::UserNotified(n) => &n.text,
        LogEvent::RequestOpened(_) => return true,
        _ => return false,
    };
    let text = goat2_contracts::leaf_directives::strip_leaf_directives(text, false);
    crate::fold::silence::visible_bot_reply(&goat2_contracts::inline_marks::strip_inline_marks(
        &text,
    ))
    .is_some()
}

/// Milliseconds since the Unix epoch of an RFC 3339 time (0 when unreadable, so it sorts oldest).
pub fn activity_ms(text: &str) -> i64 {
    time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339)
        .ok()
        .and_then(|t| i64::try_from(t.unix_timestamp_nanos() / 1_000_000).ok())
        .unwrap_or(0)
}

fn rfc3339(ms: i64) -> Option<String> {
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()?
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

/// What is known of a thread's reading, in its own log sequence.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadState {
    /// The person's read mark.
    pub read: u64,
    /// The newest news line known.
    pub news: u64,
    /// Every line up to here was looked at for news.
    pub through: u64,
}

// Wrapping: every share is added once and taken back once, so the counts stay exact and a slip can never panic the
// holder of the store's lock.
fn add(to: &mut GroupRollupCounts, c: GroupRollupCounts) {
    to.total = to.total.wrapping_add(c.total);
    to.running = to.running.wrapping_add(c.running);
    to.needs_you = to.needs_you.wrapping_add(c.needs_you);
    to.failed_unread = to.failed_unread.wrapping_add(c.failed_unread);
    to.unread = to.unread.wrapping_add(c.unread);
}

fn sub(from: &mut GroupRollupCounts, c: GroupRollupCounts) {
    from.total = from.total.wrapping_sub(c.total);
    from.running = from.running.wrapping_sub(c.running);
    from.needs_you = from.needs_you.wrapping_sub(c.needs_you);
    from.failed_unread = from.failed_unread.wrapping_sub(c.failed_unread);
    from.unread = from.unread.wrapping_sub(c.unread);
}

struct Group {
    of: Arc<GroupRef>,
    counts: GroupRollupCounts,
    active: BTreeSet<ActivityKey>,
    completed: BTreeSet<ActivityKey>,
    /// Unread and pending threads by stamp: what a group read may change.
    open: BTreeSet<(u64, Key)>,
    /// The sequence of the last change.
    seq: u64,
}

/// Rows to write beside the card rows that changed them.
#[derive(Debug, Default, Clone)]
pub struct RollupWrites {
    pub marks: HashMap<Key, (Epoch, ReadState)>,
    pub groups: HashMap<Key, Option<GroupRollupSummary>>,
}

impl RollupWrites {
    pub fn is_empty(&self) -> bool {
        self.marks.is_empty() && self.groups.is_empty()
    }
}

/// Some rows of the index with what they belong to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollupRows {
    pub epoch: Epoch,
    /// The sequence these rows are complete up to.
    pub seq: u64,
    pub rows: Vec<GroupRollupSummary>,
    pub totals: GroupRollupCounts,
    pub group_count: u32,
    pub unread_pending: u32,
}

/// Which threads a first answer holds ([RollupIndex::select]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub ids: Vec<Key>,
    /// How many of `outside` took a place in the window.
    pub outside_taken: usize,
    /// Places left in the budget.
    pub left: usize,
}

/// A page of one group ([RollupIndex::page]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupPageIds {
    pub ids: Vec<Key>,
    /// Where the next page starts; none at the end.
    pub next: Option<(i64, Key)>,
    /// Threads the filter matches.
    pub total: u32,
}

/// A thread [RollupIndex::mark_group] changed, as it was before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadBefore {
    id: Key,
    read: u64,
    /// An earlier mark of it was still waiting for ui-state.json.
    unsynced: bool,
}

/// Why [RollupIndex::mark_group] changed nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupReadRefusal {
    UnknownGroup,
    /// `untilSeq` is above the index's sequence.
    AheadOfIndex,
}

pub struct RollupIndex {
    seq: u64,
    entries: HashMap<Key, Entry>,
    groups: HashMap<Key, Group>,
    /// Last change -> group.
    changed: BTreeMap<u64, Key>,
    /// [RollupIndex::changed] without the groups that are empty now.
    newest: BTreeMap<u64, Key>,
    /// Groups that are under no thread, without the empty ones.
    top_groups: BTreeSet<Key>,
    urgent: BTreeSet<Key>,
    /// Top-level threads, newest update first.
    recent: BTreeSet<ActivityKey>,
    pending: BTreeSet<Key>,
    totals: GroupRollupCounts,
    group_count: u32,
    /// Stored marks waiting for their thread's card to load.
    seeds: HashMap<Key, (Epoch, ReadState)>,
    /// Read marks of ui-state.json at open, by thread.
    file_reads: HashMap<Key, u64>,
    /// Threads whose read mark here is above the one in ui-state.json.
    unsynced: BTreeSet<Key>,
    dirty_marks: HashSet<Key>,
    dirty_groups: HashSet<Key>,
    changes: watch::Sender<u64>,
}

impl Default for RollupIndex {
    fn default() -> Self {
        Self {
            seq: 0,
            entries: HashMap::new(),
            groups: HashMap::new(),
            changed: BTreeMap::new(),
            newest: BTreeMap::new(),
            top_groups: BTreeSet::new(),
            urgent: BTreeSet::new(),
            recent: BTreeSet::new(),
            pending: BTreeSet::new(),
            totals: GroupRollupCounts::default(),
            group_count: 0,
            seeds: HashMap::new(),
            file_reads: HashMap::new(),
            unsynced: BTreeSet::new(),
            dirty_marks: HashSet::new(),
            dirty_groups: HashSet::new(),
            changes: watch::channel(0).0,
        }
    }
}

impl RollupIndex {
    /// Stored marks and the marks of ui-state.json, taken up as each thread's card loads.
    pub fn seed(
        &mut self,
        marks: impl IntoIterator<Item = (Key, Epoch, ReadState)>,
        file_reads: HashMap<Key, u64>,
    ) {
        self.seeds = marks
            .into_iter()
            .map(|(id, epoch, state)| (id, (epoch, state)))
            .collect();
        self.file_reads = file_reads;
    }

    /// Drop what [RollupIndex::seed] left for threads that did not load.
    pub fn seeded(&mut self) {
        self.seeds = HashMap::new();
        self.file_reads = HashMap::new();
    }

    /// A card was put in the card set.
    pub fn put(&mut self, card: &ThreadCard) {
        let id: Key = card.id.as_str().into();
        let old = self.entries.remove(&id);
        let held = old.as_ref().map(|e| {
            let mut marks = e.marks;
            if e.epoch != card.epoch {
                // The log was rewritten in place, with its sequences: what was read stays read, and what is left is
                // looked through again. A new thread under a deleted id has no entry here.
                marks = ReadState {
                    read: marks.read,
                    ..ReadState::default()
                };
                self.dirty_marks.insert(id.clone());
            }
            (marks, e.group.clone())
        });
        let (mut marks, group) = held.unwrap_or_else(|| {
            let mut marks = self
                .seeds
                .remove(&id)
                .filter(|(epoch, _)| *epoch == card.epoch)
                .map(|(_, state)| state)
                .unwrap_or_default();
            let stored = marks.read;
            // a file mark above the thread's own head belongs to an earlier thread with this id
            let file = self
                .file_reads
                .remove(&id)
                .filter(|seq| *seq <= card.applied_seq)
                .unwrap_or(0);
            marks.read = stored.max(file);
            if stored > file {
                self.unsynced.insert(id.clone());
            }
            (marks, Arc::new(GroupRef::of(card)))
        });
        marks.read = marks.read.min(card.applied_seq);
        if marks.news > card.applied_seq {
            // the log lost its end: what is left is looked through again
            marks.news = 0;
            marks.through = 0;
        }
        marks.through = marks.through.min(card.applied_seq);
        if card.applied_seq <= 1 {
            // thread.created alone is no news
            marks.through = marks.through.max(card.applied_seq);
        }
        let now = GroupRef::of(card);
        let group = if *group == now { group } else { Arc::new(now) };
        // A thread that was not counted in this group a moment ago (new, moved, unarchived, restored) joins it later than
        // any row a person has seen.
        let stamp = old
            .as_ref()
            .filter(|o| o.share.live && o.group.key == group.key && o.epoch == card.epoch)
            .map_or(self.seq + 1, |o| o.stamp);
        let entry = Entry {
            group,
            share: Share::of(card),
            updated: if card.kind == ThreadKind::Bot {
                activity_ms(
                    card.last_activity_at
                        .as_deref()
                        .or_else(|| card.created_at.as_ref().map(|at| at.0.as_str()))
                        .unwrap_or(&card.updated_at),
                )
            } else {
                activity_ms(&card.updated_at)
            },
            bot: card.kind == ThreadKind::Bot,
            applied: card.applied_seq,
            epoch: card.epoch.clone(),
            marks,
            stamp,
        };
        self.replace(id, old, Some(entry));
        self.announce();
    }

    /// A card another machine served: its `unread` is taken as it is.
    pub fn put_served(&mut self, card: &ThreadCard) {
        self.put(card);
        let id: Key = card.id.as_str().into();
        self.change(&id, |e| {
            e.marks = ReadState {
                read: 0,
                news: u64::from(card.unread),
                through: e.applied,
            }
        });
    }

    /// The thread left the card set.
    pub fn remove(&mut self, id: &str) {
        let Some((id, old)) = self.entries.remove_entry(id) else {
            return;
        };
        self.dirty_marks.remove(&id);
        self.unsynced.remove(&id);
        self.replace(id, Some(old), None);
        self.announce();
    }

    pub fn clear(&mut self) {
        let changes = self.changes.clone();
        let seeds = std::mem::take(&mut self.seeds);
        let file_reads = std::mem::take(&mut self.file_reads);
        *self = Self {
            seeds,
            file_reads,
            changes,
            ..Self::default()
        };
    }

    /// Lines appended to a thread, in the same lock hold as the card they fold into and before it is put.
    pub fn note_lines(&mut self, id: &str, lines: &[LogLine]) {
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            return;
        };
        let bot = self.is_bot(id);
        let news = lines
            .iter()
            .rev()
            .find(|l| is_news_for(l, bot))
            .map(|l| l.seq);
        let (first, last, stamp) = (first.seq, last.seq, self.seq + 1);
        self.change(id, |e| {
            if first <= e.marks.through + 1 {
                e.marks.through = e.marks.through.max(last);
            }
            if let Some(news) = news {
                e.marks.news = e.marks.news.max(news);
                e.stamp = stamp;
            }
        });
        self.announce();
    }

    /// The person read the thread up to `seq`. `synced`: ui-state.json holds the mark, or will.
    pub fn note_read(&mut self, id: &str, seq: u64, synced: bool) -> bool {
        let moved = self.change(id, |e| {
            e.marks.read = e.marks.read.max(seq.min(e.applied));
        });
        if let Some((key, entry)) = self.entries.get_key_value(id) {
            if synced && seq >= entry.marks.read {
                self.unsynced.remove(id);
            } else if !synced && moved {
                self.unsynced.insert(key.clone());
            }
        }
        self.announce();
        moved
    }

    pub(crate) fn is_bot(&self, id: &str) -> bool {
        self.entries.get(id).is_some_and(|entry| entry.bot)
    }

    /// At initial load only, a complete replay can disprove a cached news sequence.
    pub(crate) fn replace_news(&mut self, id: &str, news: u64, through: u64) {
        self.change(id, |e| {
            e.marks.news = news;
            e.marks.through = through;
        });
    }

    /// The history up to `through` was scanned and its newest news line is `news` (0: none).
    pub fn note_scan(&mut self, id: &str, news: u64, through: u64) {
        self.change(id, |e| {
            e.marks.news = e.marks.news.max(news);
            e.marks.through = e.marks.through.max(through);
        });
        self.announce();
    }

    /// Mark the threads of `key` read whose newest news came at or before `until`. Answers each changed thread with
    /// its mark before, for [RollupIndex::restore_reads].
    pub fn mark_group(
        &mut self,
        key: &str,
        until: u64,
    ) -> Result<Vec<ReadBefore>, GroupReadRefusal> {
        if until > self.seq {
            return Err(GroupReadRefusal::AheadOfIndex);
        }
        let group = self
            .groups
            .get(key)
            .filter(|g| g.counts.total > 0)
            .ok_or(GroupReadRefusal::UnknownGroup)?;
        let open: Vec<Key> = group
            .open
            .iter()
            .take_while(|(stamp, _)| *stamp <= until)
            .map(|(_, id)| id.clone())
            .collect();
        let mut before = Vec::with_capacity(open.len());
        for id in open {
            let Some(old) = self.entries.get(&id).map(|e| e.marks.read) else {
                continue;
            };
            self.change(&id, |e| {
                // Its newest news was there to see, and what follows it is none. The phone's alert of a finished run is
                // placed at the run's end, after the news.
                e.marks.read = e.applied;
            });
            let unsynced = !self.unsynced.insert(id.clone());
            before.push(ReadBefore {
                id,
                read: old,
                unsynced,
            });
        }
        self.announce();
        Ok(before)
    }

    /// Take a [RollupIndex::mark_group] back whose rows could not be written.
    pub fn restore_reads(&mut self, before: Vec<ReadBefore>) {
        for ReadBefore { id, read, unsynced } in before {
            self.change(&id, |e| e.marks.read = read);
            if !unsynced {
                self.unsynced.remove(&id);
            }
        }
        self.announce();
    }

    /// Change one entry in place, moving every count and set it is in.
    fn change(&mut self, id: &str, edit: impl FnOnce(&mut Entry)) -> bool {
        let Some((id, old)) = self.entries.remove_entry(id) else {
            return false;
        };
        let mut new = old.clone();
        edit(&mut new);
        let moved = new.marks != old.marks;
        if moved {
            self.dirty_marks.insert(id.clone());
        }
        self.replace(id, Some(old), Some(new));
        moved
    }

    fn replace(&mut self, id: Key, old: Option<Entry>, new: Option<Entry>) {
        let live = |e: &Option<Entry>| e.as_ref().is_some_and(|e| e.share.live);
        let (was_live, is_live) = (live(&old), live(&new));
        let seen = |e: &Entry| (e.group.key.clone(), e.counts(), e.pending(), e.stamp);
        let differs = old.as_ref().map(seen) != new.as_ref().map(seen);
        let left = old.as_ref().map(|e| e.group.key.clone());
        let joined = new.as_ref().map(|e| e.group.key.clone());
        if let Some(old) = old.filter(|e| e.share.live) {
            self.detach(&id, &old);
        }
        if let Some(new) = new {
            if new.share.live {
                self.attach(&id, &new);
            }
            self.entries.insert(id.clone(), new);
        }
        if differs && (was_live || is_live) {
            if let Some(left) = left.filter(|key| Some(key) != joined.as_ref()) {
                self.bump(&left);
            }
            if let Some(joined) = joined {
                self.bump(&joined);
            }
        }
        if was_live != is_live {
            // the row of the threads under it says whether their owner is here
            self.bump(&owner_group_key(&id));
        }
    }

    fn attach(&mut self, id: &Key, e: &Entry) {
        let counts = e.counts();
        let at = (Reverse(e.updated), id.clone());
        let group = self
            .groups
            .entry(e.group.key.clone())
            .or_insert_with(|| Group {
                of: e.group.clone(),
                counts: GroupRollupCounts::default(),
                active: BTreeSet::new(),
                completed: BTreeSet::new(),
                open: BTreeSet::new(),
                seq: 0,
            });
        if group.counts.total == 0 {
            self.group_count += 1;
        }
        add(&mut group.counts, counts);
        if e.share.active() {
            group.active.insert(at.clone());
        } else {
            group.completed.insert(at.clone());
        }
        if e.unread() || e.pending() {
            group.open.insert((e.stamp, id.clone()));
        }
        add(&mut self.totals, counts);
        if e.pending() {
            self.pending.insert(id.clone());
        }
        if e.urgent() {
            self.urgent.insert(id.clone());
        }
        if e.group.kind != GroupKind::Thread {
            self.recent.insert(at);
            self.top_groups.insert(e.group.key.clone());
        }
    }

    fn detach(&mut self, id: &Key, e: &Entry) {
        let counts = e.counts();
        let at = (Reverse(e.updated), id.clone());
        if let Some(group) = self.groups.get_mut(&e.group.key) {
            sub(&mut group.counts, counts);
            if e.share.active() {
                group.active.remove(&at);
            } else {
                group.completed.remove(&at);
            }
            group.open.remove(&(e.stamp, id.clone()));
            if group.counts.total == 0 {
                self.group_count = self.group_count.wrapping_sub(1);
                self.top_groups.remove(&e.group.key);
            }
        }
        sub(&mut self.totals, counts);
        self.pending.remove(id);
        self.urgent.remove(id);
        self.recent.remove(&at);
    }

    fn bump(&mut self, key: &str) {
        let Some((key, group)) = self
            .groups
            .get_key_value(key)
            .map(|(k, _)| k.clone())
            .and_then(|k| self.groups.get_mut(&k).map(|g| (k, g)))
        else {
            return;
        };
        self.seq += 1;
        self.changed.remove(&group.seq);
        self.newest.remove(&group.seq);
        group.seq = self.seq;
        self.changed.insert(self.seq, key.clone());
        if group.counts.total > 0 {
            self.newest.insert(self.seq, key.clone());
        }
        self.dirty_groups.insert(key);
    }

    fn announce(&self) {
        let seq = self.seq;
        self.changes.send_if_modified(|held| {
            let moved = *held != seq;
            *held = seq;
            moved
        });
    }

    /// The index's sequence, now and on every change.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn read_state(&self, id: &str) -> Option<ReadState> {
        self.entries.get(id).map(|e| e.marks)
    }

    pub fn unread(&self, id: &str) -> Option<bool> {
        self.entries.get(id).map(Entry::unread)
    }

    /// Running, queued, needing the person, failed and unread, or pinned.
    pub fn urgent(&self, id: &str) -> bool {
        self.urgent.contains(id)
    }

    /// Up to `max` threads whose history was not looked at yet, with their head.
    pub fn pending(&self, max: usize) -> Vec<(Key, u64)> {
        self.pending
            .iter()
            .take(max)
            .filter_map(|id| self.entries.get(id).map(|e| (id.clone(), e.applied)))
            .collect()
    }

    /// Up to `max` threads whose read mark ui-state.json does not hold yet, with that mark.
    pub fn unsynced(&self, max: usize) -> Vec<(Key, u64)> {
        self.unsynced
            .iter()
            .take(max)
            .filter_map(|id| self.entries.get(id).map(|e| (id.clone(), e.marks.read)))
            .collect()
    }

    /// Whether this mark still waits for ui-state.json: not once its thread was deleted or read further.
    pub fn is_unsynced(&self, id: &str, read: u64) -> bool {
        self.unsynced.contains(id) && self.entries.get(id).is_some_and(|e| e.marks.read == read)
    }

    fn row(&self, key: &str) -> Option<GroupRollupSummary> {
        let group = self.groups.get(key)?;
        let of = &group.of;
        let newest = [group.active.first(), group.completed.first()]
            .into_iter()
            .flatten()
            .map(|(Reverse(ms), _)| *ms)
            .max();
        Some(GroupRollupSummary {
            group_key: of.key.to_string(),
            kind: of.kind,
            owner_thread_id: of.owner.clone(),
            owner_node_id: of.owner_node.clone(),
            owner_missing: of.owner_node.is_none()
                && of.owner.as_ref().is_some_and(|owner| {
                    self.entries
                        .get(owner.as_str())
                        .is_none_or(|e| !e.share.live)
                }),
            bot_id: of.bot.clone(),
            project_id: of.project.clone(),
            total: group.counts.total,
            running: group.counts.running,
            needs_you: group.counts.needs_you,
            failed_unread: group.counts.failed_unread,
            unread: group.counts.unread,
            latest_activity_at: newest.and_then(rfc3339),
            latest_seq: group.seq,
        })
    }

    fn answer(&self, epoch: &Epoch, seq: u64, rows: Vec<GroupRollupSummary>) -> RollupRows {
        RollupRows {
            epoch: epoch.clone(),
            seq,
            rows,
            totals: self.totals,
            group_count: self.group_count,
            unread_pending: u32::try_from(self.pending.len()).unwrap_or(u32::MAX),
        }
    }

    /// Rows of the groups under `owners`, then every group under no thread, then the last changed, at most `max`.
    pub fn first_rows<'a>(
        &self,
        epoch: &Epoch,
        owners: impl IntoIterator<Item = &'a str>,
        max: usize,
    ) -> RollupRows {
        let mut seen: HashSet<Key> = HashSet::new();
        let mut rows = Vec::new();
        let owned: Vec<Key> = owners
            .into_iter()
            .map(|id| owner_group_key(id).into())
            .collect();
        for key in owned
            .iter()
            .chain(&self.top_groups)
            .chain(self.newest.values().rev())
        {
            if rows.len() >= max {
                break;
            }
            if self.groups.get(key).is_some_and(|g| g.counts.total > 0) && seen.insert(key.clone())
            {
                rows.extend(self.row(key));
            }
        }
        self.answer(epoch, self.seq, rows)
    }

    /// Rows of the groups under `owners` only.
    pub fn owner_rows<'a>(
        &self,
        epoch: &Epoch,
        owners: impl IntoIterator<Item = &'a str>,
    ) -> RollupRows {
        let rows = owners
            .into_iter()
            .map(owner_group_key)
            .filter(|key| {
                self.groups
                    .get(key.as_str())
                    .is_some_and(|g| g.counts.total > 0)
            })
            .filter_map(|key| self.row(&key))
            .collect();
        self.answer(epoch, self.seq, rows)
    }

    /// Up to `max` rows that changed after `since`, oldest change first. `seq` is where the next call goes on.
    pub fn rows_since(&self, epoch: &Epoch, since: u64, max: usize) -> RollupRows {
        let mut rows = Vec::new();
        let mut seq = self.seq;
        for (at, key) in self.changed.range(since.saturating_add(1)..) {
            if rows.len() >= max {
                break;
            }
            rows.extend(self.row(key));
            seq = *at;
        }
        if rows.len() < max {
            seq = self.seq;
        }
        self.answer(epoch, seq, rows)
    }

    /// Where a reader starts to get the `max` groups that changed last.
    pub fn seq_of_newest(&self, max: usize) -> u64 {
        self.newest
            .keys()
            .rev()
            .nth(max)
            .copied()
            .unwrap_or_default()
    }

    /// The row of one group, also when it is empty now.
    pub fn group_row(&self, key: &str) -> Option<GroupRollupSummary> {
        self.row(key)
    }

    /// The threads of a first answer: every urgent one and `always`, then up to `budget` others. The live owners of
    /// urgent threads come first, then the newest top-level threads. `outside` holds the update times, newest first,
    /// of other machines' top-level threads that compete for the same places.
    pub fn select(&self, budget: usize, always: &[ThreadId], outside: &[i64]) -> Selection {
        let mut chosen: HashSet<Key> = HashSet::new();
        let mut out = Selection::default();
        for id in always {
            if let Some((id, _)) = self.entries.get_key_value(id.as_str())
                && chosen.insert(id.clone())
            {
                out.ids.push(id.clone());
            }
        }
        for id in &self.urgent {
            if chosen.insert(id.clone()) {
                out.ids.push(id.clone());
            }
        }
        let mut owners: BTreeSet<ActivityKey> = BTreeSet::new();
        for id in &self.urgent {
            let mut at = id.clone();
            for _ in 0..MAX_CONTEXT_DEPTH {
                let Some((owner, entry)) = self
                    .entries
                    .get(&at)
                    .filter(|e| e.group.owner_node.is_none())
                    .and_then(|e| e.group.owner.as_ref())
                    .and_then(|owner| self.entries.get_key_value(owner.as_str()))
                    .filter(|(_, e)| e.share.live)
                else {
                    break;
                };
                if !chosen.contains(owner)
                    && !owners.insert((Reverse(entry.updated), owner.clone()))
                {
                    break;
                }
                at = owner.clone();
            }
        }
        out.left = budget;
        for (_, id) in owners.into_iter().take(budget) {
            chosen.insert(id.clone());
            out.ids.push(id);
            out.left -= 1;
        }
        let mut own = self
            .recent
            .iter()
            .filter(|(_, id)| !chosen.contains(id))
            .peekable();
        while out.left > 0 {
            let theirs = outside.get(out.outside_taken);
            match (own.peek(), theirs) {
                (Some((Reverse(mine), _)), Some(theirs)) if theirs > mine => {
                    out.outside_taken += 1;
                }
                (Some((_, id)), _) => {
                    out.ids.push(id.clone());
                    own.next();
                }
                (None, Some(_)) => out.outside_taken += 1,
                (None, None) => break,
            }
            out.left -= 1;
        }
        out
    }

    /// One page of a group, newest update first, after `after`.
    pub fn page(
        &self,
        key: &str,
        filter: GroupPageFilter,
        after: Option<(i64, &str)>,
        limit: usize,
    ) -> Option<GroupPageIds> {
        use std::ops::Bound::{Excluded, Unbounded};
        let group = self.groups.get(key)?;
        let from = after.map(|(ms, id)| (Reverse(ms), Key::from(id)));
        let range = |set: &BTreeSet<ActivityKey>| -> Vec<ActivityKey> {
            let start = from.as_ref().map_or(Unbounded, Excluded);
            set.range::<ActivityKey, _>((start, Unbounded))
                .take(limit + 1)
                .cloned()
                .collect()
        };
        let mut found = Vec::new();
        if filter != GroupPageFilter::Completed {
            found.extend(range(&group.active));
        }
        if filter != GroupPageFilter::Active {
            found.extend(range(&group.completed));
        }
        found.sort_unstable();
        let more = found.len() > limit;
        found.truncate(limit);
        let active = group.active.len();
        let total = match filter {
            GroupPageFilter::All => active + group.completed.len(),
            GroupPageFilter::Active => active,
            GroupPageFilter::Completed => group.completed.len(),
        };
        let next = found
            .last()
            .filter(|_| more)
            .map(|(Reverse(ms), id)| (*ms, id.clone()));
        Some(GroupPageIds {
            ids: found.into_iter().map(|(_, id)| id).collect(),
            next,
            total: u32::try_from(total).unwrap_or(u32::MAX),
        })
    }

    /// Everything that changed since the last call, to write beside the card rows.
    pub fn take_writes(&mut self) -> RollupWrites {
        let marks = std::mem::take(&mut self.dirty_marks)
            .into_iter()
            .filter_map(|id| {
                let e = self.entries.get(&id)?;
                Some((id, (e.epoch.clone(), e.marks)))
            })
            .collect();
        let groups = std::mem::take(&mut self.dirty_groups)
            .into_iter()
            .map(|key| {
                let row = self.row(&key).filter(|row| row.total > 0);
                (key, row)
            })
            .collect();
        RollupWrites { marks, groups }
    }

    /// What must change in the stored rows for them to equal this index: the check at open.
    pub fn reconcile(&mut self, stored: &HashMap<Key, GroupRollupCounts>) -> usize {
        self.dirty_groups = self
            .groups
            .iter()
            .filter(|(key, g)| stored.get(*key).copied().unwrap_or_default() != g.counts)
            .map(|(key, _)| key.clone())
            .chain(
                stored
                    .keys()
                    .filter(|key| !self.groups.contains_key(*key))
                    .cloned(),
            )
            .collect();
        self.dirty_groups.len()
    }
}

#[cfg(test)]
#[path = "rollups_tests.rs"]
mod tests;
