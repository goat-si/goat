//! The store's side of the group rollups: first cards, group pages, group reads and read marks
//! ([crate::rollups]). Nothing here walks the stored cards.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_contracts::{GroupPageFilter, GroupReadResult, GroupRollupSummary};
use tokio::sync::watch;

use super::*;
use crate::rollups::{GroupReadRefusal, Key, ReadState, RollupRows, is_news_for};

/// The file goat2-host-ports keeps read marks in; read here at open, never written.
const READ_MARKS_FILE: &str = "ui-state.json";
const READ_MARKS_KEY: &str = "lastReadSeq";
/// How far back a history scan looks for news: the rule the served `unread` has always used.
const SCAN_PAGE: u32 = 64;
const SCAN_PAGES: usize = 4;

/// A first answer without idle threads ([Rollups::first_cards]).
#[derive(Debug, Clone)]
pub struct FirstCards {
    pub cards: Vec<ThreadCard>,
    pub cursor: CardCursor,
    pub rows: RollupRows,
    /// How many of the outside threads took a place in the window.
    pub outside_taken: usize,
    /// Places left in the budget.
    pub left: usize,
}

/// What one step of the history scan settled ([Rollups::resolve_unread]).
#[derive(Debug, Clone, Default)]
pub struct Resolved {
    /// Threads looked through; 0 means none are left.
    pub settled: usize,
    /// Those that turned out to be unread: clients were shown them as read.
    pub unread: Vec<ThreadId>,
}

/// A page of one group ([Rollups::group_page]).
#[derive(Debug, Clone)]
pub struct GroupCards {
    /// The group's own row.
    pub group: GroupRollupSummary,
    pub cards: Vec<ThreadCard>,
    /// Update time and id the next page starts after; none at the end.
    pub next: Option<(i64, String)>,
    pub total: u32,
    /// Rows of the groups under these cards.
    pub rows: RollupRows,
}

/// The background passes over the rollups, at most one of each at a time.
#[derive(Default)]
pub(super) struct Passes {
    scan: Arc<AtomicBool>,
    sync: Arc<AtomicBool>,
}

/// The right to run one background pass; dropping it lets the next one start.
pub struct PassClaim(Arc<AtomicBool>);

impl PassClaim {
    fn take(flag: &Arc<AtomicBool>) -> Option<Self> {
        (!flag.swap(true, Ordering::AcqRel)).then(|| Self(flag.clone()))
    }
}

impl Drop for PassClaim {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Shared {
    /// The rollup rows that changed go into the next transaction of card rows.
    pub(super) fn stage_rollups(&mut self) {
        let writes = self.cards.rollups.take_writes();
        if !writes.is_empty() {
            self.index.stage(writes);
        }
    }

    fn cards_of(&self, ids: &[Key]) -> Vec<ThreadCard> {
        ids.iter()
            .filter_map(|id| self.cards.get(&ThreadId::new(&**id)).cloned())
            .collect()
    }
}

fn read_marks(root: &Path) -> HashMap<Key, u64> {
    let Ok(bytes) = fs::read(root.join(READ_MARKS_FILE)) else {
        return HashMap::new();
    };
    let Ok(doc) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return HashMap::new();
    };
    doc.get(READ_MARKS_KEY)
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(id, seq)| Some((Key::from(id.as_str()), seq.as_u64()?)))
        .collect()
}

impl Store {
    /// Before the cards load: the stored marks and those of ui-state.json.
    pub(super) fn seed_rollups(&self) {
        let file_reads = read_marks(&self.root);
        let mut shared = lock(&self.shared);
        if self.read_only.is_none() {
            // Derived rows: a failure leaves the old marks, and the next open tries again.
            let _ = shared.index.retire_bot_marks();
        }
        let marks = shared.index.load_marks();
        shared.cards.rollups.seed(marks, file_reads);
    }

    /// After the cards loaded: `group_rollups` is made equal to them.
    pub(super) fn finish_rollups(&self) {
        let mut shared = lock(&self.shared);
        shared.cards.rollups.seeded();
        let stored = shared.index.load_groups();
        shared.cards.rollups.reconcile(&stored);
        drop(shared);
        self.persist_rollups();
    }

    /// Write rollup rows no card row carried. A failure is not one of the caller's: the rows are derived, stay
    /// staged for the next write and are checked at the next open.
    pub(super) fn persist_rollups(&self) {
        if self.read_only.is_some() || self.faults().fail_cache_writes {
            return;
        }
        let mut shared = lock(&self.shared);
        shared.stage_rollups();
        let _ = shared.index.write_staged(false);
    }

    /// The group rollups of this store.
    pub fn rollups(&self) -> Rollups<'_> {
        Rollups(self)
    }

    fn newest_news(&self, id: &ThreadId, head: u64) -> u64 {
        let (bot, read) = {
            let shared = lock(&self.shared);
            let rollups = &shared.cards.rollups;
            let read = rollups.read_state(id.as_str()).map_or(0, |s| s.read);
            (rollups.is_bot(id.as_str()), read)
        };
        let mut before = head + 1;
        for _ in 0..SCAN_PAGES {
            let Ok(page) = self.read_page(id, before, SCAN_PAGE) else {
                return 0;
            };
            if let Some(line) = page.lines.iter().rev().find(|line| is_news_for(line, bot)) {
                return line.seq;
            }
            match page.first_seq {
                Some(first) if page.has_more && first < before => before = first,
                _ => return 0,
            }
        }
        if bot && before > read + 1 {
            return self.newest_bot_news(id, read).unwrap_or(0);
        }
        0
    }

    /// Quiet bot runs are no news and can fill any number of pages, so a bot's log is looked through down to what was
    /// read. Newest part first, and each part is read once and off the thread's lock: a page out of a sealed segment
    /// decompresses all of it up to that page.
    fn newest_bot_news(&self, id: &ThreadId, read: u64) -> Result<u64> {
        let slot = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        #[cfg(windows)]
        let snapshots;
        #[cfg(windows)]
        let _snapshot;
        let (file, start, end, segments) = {
            let mut slot = lock(&slot);
            self.ensure_ready(&mut slot)?;
            #[cfg(windows)]
            {
                snapshots = slot.log_snapshots.clone();
                _snapshot = snapshots.read().unwrap_or_else(|p| p.into_inner());
            }
            let file = self.open_log_read(&slot.log_path())?;
            let (hot_first, start, _) = self.hot_lines_in(&file, id, None)?;
            (
                file,
                start,
                slot.len,
                self.segments_for_read(&slot, hot_first)?,
            )
        };
        let news = Cell::new(0);
        let note = |raw: &[u8]| -> Result<()> {
            let parsed = line::decode(raw).map_err(|detail| StoreError::CorruptLog {
                thread: id.to_string(),
                detail,
            })?;
            if let Parsed::Event(line) = parsed
                && is_news_for(&line, true)
            {
                news.set(line.seq);
            }
            Ok(())
        };
        log::scan_forward(&file, start, end, |_, raw| note(raw).map(|()| true))?;
        for segment in segments.iter().rev() {
            if news.get() > 0 || segment.last <= read {
                break;
            }
            self.each_segment_line(id, segment, note)?;
        }
        Ok(news.get())
    }
}

/// The group rollups of a [Store]: first cards, group pages, group reads and read marks, and nothing else of it.
#[derive(Clone, Copy)]
pub struct Rollups<'a>(&'a Store);

impl Rollups<'_> {
    /// The first answer of a client that takes no idle threads ([crate::rollups::RollupIndex::select]), with at most
    /// `max_rows` group rows, read in one lock hold with the cursor it is complete up to.
    pub fn first_cards(
        &self,
        budget: usize,
        always: &[ThreadId],
        outside: &[i64],
        max_rows: usize,
    ) -> FirstCards {
        let shared = lock(&self.0.shared);
        let chosen = shared.cards.rollups.select(budget, always, outside);
        let mut cards = shared.cards_of(&chosen.ids);
        cards.sort_by_key(|card| card.card_seq);
        let rows = shared.cards.rollups.first_rows(
            &shared.epoch,
            chosen.ids.iter().map(|id| &**id),
            max_rows,
        );
        FirstCards {
            cards,
            cursor: CardCursor {
                remotes: Vec::new(),
                epoch: shared.epoch.clone(),
                card_seq: shared.max_card_seq(),
            },
            rows,
            outside_taken: chosen.outside_taken,
            left: chosen.left,
        }
    }

    /// Rows that changed after `since` ([crate::rollups::RollupIndex::rows_since]).
    pub fn rows_since(&self, since: u64, max: usize) -> RollupRows {
        let shared = lock(&self.0.shared);
        shared.cards.rollups.rows_since(&shared.epoch, since, max)
    }

    /// Up to `max` rows for a reader that starts over: the groups under no thread, then the last changed.
    pub fn rows(&self, max: usize) -> RollupRows {
        let shared = lock(&self.0.shared);
        shared
            .cards
            .rollups
            .first_rows(&shared.epoch, std::iter::empty(), max)
    }

    /// Rows of the groups under these threads.
    pub fn owner_rows(&self, owners: &[ThreadId]) -> RollupRows {
        let shared = lock(&self.0.shared);
        shared
            .cards
            .rollups
            .owner_rows(&shared.epoch, owners.iter().map(ThreadId::as_str))
    }

    /// The rollup sequence now.
    pub fn seq(&self) -> u64 {
        lock(&self.0.shared).cards.rollups.seq()
    }

    /// Where a reader of [Rollups::rows_since] starts to get the `max` groups that changed last.
    pub fn seq_of_newest(&self, max: usize) -> u64 {
        lock(&self.0.shared).cards.rollups.seq_of_newest(max)
    }

    /// The pass that calls [Rollups::resolve_unread] until nothing is left.
    pub fn claim_scan(&self) -> Option<PassClaim> {
        PassClaim::take(&self.0.passes.scan)
    }

    /// The pass that brings [Rollups::unsynced_reads] to ui-state.json.
    pub fn claim_sync(&self) -> Option<PassClaim> {
        PassClaim::take(&self.0.passes.sync)
    }

    /// The rollup sequence, now and on every change.
    pub fn watch(&self) -> watch::Receiver<u64> {
        lock(&self.0.shared).cards.rollups.watch()
    }

    /// One page of a group, newest update first; none when the group is unknown.
    pub fn group_page(
        &self,
        key: &str,
        filter: GroupPageFilter,
        after: Option<(i64, &str)>,
        limit: usize,
    ) -> Option<GroupCards> {
        let shared = lock(&self.0.shared);
        let page = shared.cards.rollups.page(key, filter, after, limit)?;
        Some(GroupCards {
            group: shared.cards.rollups.group_row(key)?,
            cards: shared.cards_of(&page.ids),
            next: page.next.map(|(ms, id)| (ms, id.to_string())),
            total: page.total,
            rows: shared
                .cards
                .rollups
                .owner_rows(&shared.epoch, page.ids.iter().map(|id| &**id)),
        })
    }

    /// These threads' cards from the index in memory: no log is checked or read.
    pub fn indexed_cards(&self, ids: &[ThreadId]) -> Vec<ThreadCard> {
        let shared = lock(&self.0.shared);
        ids.iter()
            .filter_map(|id| shared.cards.get(id).cloned())
            .collect()
    }

    /// Mark a group's threads read whose newest news came at or before `until`, in one transaction with the group's
    /// row. A refusal and a failed write change nothing. `epoch` is the store epoch `until` belongs to.
    pub fn mark_group_read(&self, key: &str, until: u64, epoch: &Epoch) -> Result<GroupReadResult> {
        if let Some(problem) = &self.0.read_only {
            return Err(StoreError::InvalidEvent(problem.message.clone()));
        }
        let mut shared = lock(&self.0.shared);
        if *epoch != shared.epoch {
            return Err(StoreError::InvalidEvent(
                "the group changed since it was shown: its machine restarted".into(),
            ));
        }
        // what earlier changes left must not be taken back with this one
        shared.stage_rollups();
        let before = shared
            .cards
            .rollups
            .mark_group(key, until)
            .map_err(|refusal| {
                StoreError::InvalidEvent(match refusal {
                    GroupReadRefusal::UnknownGroup => "there is no such group".into(),
                    GroupReadRefusal::AheadOfIndex => {
                        "untilSeq is above the group sequence of this machine".into()
                    }
                })
            })?;
        let marked = u32::try_from(before.len()).unwrap_or(u32::MAX);
        shared.stage_rollups();
        let written = if self.0.faults().fail_cache_writes {
            Err(StoreError::Io(injected("group read")))
        } else {
            shared.index.write_staged(true)
        };
        if let Err(err) = written {
            // The staged rows stay: the marks taken back here are staged after them and win.
            shared.cards.rollups.restore_reads(before);
            return Err(err);
        }
        let row = shared
            .cards
            .rollups
            .group_row(key)
            .ok_or_else(|| StoreError::InvalidEvent("there is no such group".into()))?;
        Ok(GroupReadResult {
            group_key: row.group_key,
            marked,
            unread: row.unread,
            latest_seq: row.latest_seq,
        })
    }

    /// The person's read mark moved in ui-state.json: the counts follow.
    pub fn note_read(&self, id: &ThreadId, seq: u64) {
        lock(&self.0.shared)
            .cards
            .rollups
            .note_read(id.as_str(), seq, true);
    }

    /// What the store knows of a thread's reading.
    pub fn read_state(&self, id: &ThreadId) -> Option<ReadState> {
        lock(&self.0.shared).cards.rollups.read_state(id.as_str())
    }

    /// Whether these threads are unread, in one lock hold.
    pub fn unread_of(&self, ids: &[ThreadId]) -> Vec<bool> {
        let shared = lock(&self.0.shared);
        ids.iter()
            .map(|id| shared.cards.rollups.unread(id.as_str()) == Some(true))
            .collect()
    }

    /// Whether a thread belongs in every first answer (running, needs the person, failed and unread, pinned).
    pub fn is_urgent(&self, id: &ThreadId) -> bool {
        lock(&self.0.shared).cards.rollups.urgent(id.as_str())
    }

    /// Up to `max` read marks ui-state.json does not hold yet.
    pub fn unsynced_reads(&self, max: usize) -> Vec<(ThreadId, u64)> {
        lock(&self.0.shared)
            .cards
            .rollups
            .unsynced(max)
            .into_iter()
            .map(|(id, seq)| (ThreadId::new(&*id), seq))
            .collect()
    }

    /// Whether a mark of [Rollups::unsynced_reads] still waits: asked right before it is carried over, since its thread
    /// may be gone and another one may have its id.
    pub fn is_unsynced_read(&self, id: &ThreadId, seq: u64) -> bool {
        lock(&self.0.shared)
            .cards
            .rollups
            .is_unsynced(id.as_str(), seq)
    }

    /// Whether histories are left to look through.
    pub fn has_pending(&self) -> bool {
        !lock(&self.0.shared).cards.rollups.pending(1).is_empty()
    }

    /// Look for the newest news line of up to `max` threads whose history nobody looked at, and keep the answers.
    /// Blocking file reads.
    pub fn resolve_unread(&self, max: usize) -> Resolved {
        let pending = lock(&self.0.shared).cards.rollups.pending(max);
        let settled = pending.len();
        let mut unread = Vec::new();
        for (id, head) in pending {
            let id = ThreadId::new(&*id);
            if self.settle(&id, head) {
                unread.push(id);
            }
        }
        if settled > 0 {
            self.0.persist_rollups();
        }
        Resolved { settled, unread }
    }

    /// [Rollups::resolve_unread] for one thread. Blocking file reads.
    pub fn resolve_thread(&self, id: &ThreadId) {
        let head = {
            let shared = lock(&self.0.shared);
            let through = shared.cards.rollups.read_state(id.as_str());
            shared
                .cards
                .get(id)
                .map(|card| card.applied_seq)
                .filter(|head| through.is_some_and(|state| state.through < *head))
        };
        if let Some(head) = head {
            self.settle(id, head);
            self.0.persist_rollups();
        }
    }

    /// Keep the newest news line of a history up to `head`, and answer whether the thread is unread.
    fn settle(&self, id: &ThreadId, head: u64) -> bool {
        let news = self.0.newest_news(id, head);
        // an unreadable history counts as looked at, as the served `unread` always took it
        let mut shared = lock(&self.0.shared);
        shared.cards.rollups.note_scan(id.as_str(), news, head);
        shared.cards.rollups.unread(id.as_str()) == Some(true)
    }
}
