//! Reads the groups of the main list whole, in the background after the first answer. The order, the number of settled
//! threads and the project sections are then plain work on complete data.
//!
//! No timers, sockets or cards here. Every connection fills once: a group's `latestSeq` does not move for a new title or
//! a settled, snoozed or pinned thread, so it cannot say that a group needs no reading.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};

/// Threads one page asks for, the most a host allows (`GROUP_PAGE_MAX`).
pub const FILL_PAGE_SIZE: u32 = 100;
/// Threads read without anyone asking for more.
pub const FILL_LIMIT: u64 = 500;
/// Pages read at the same time, each of another group.
const PARALLEL_READS: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FillGroupId {
    /// The paired host to ask.
    pub host_id: String,
    /// The linked machine, None for the paired host itself.
    pub node_id: Option<String>,
    pub group_key: String,
}

/// A group as its row counts it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FillGroup {
    pub id: FillGroupId,
    /// The same for a machine that is paired and also linked to another host. Its first group is read, others are not.
    pub machine_id: String,
    pub total: u64,
    pub latest_activity_ms: Option<i64>,
    /// Threads whose launcher is archived or deleted. They are read after all others.
    pub is_owner_missing: bool,
    /// The machine is offline.
    pub is_stale: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillState {
    /// Not read to its end: more pages follow by themselves, or on [FillPlanner::load_more] past the limit.
    Open,
    Reading,
    Failed,
    Done,
}

#[derive(Clone, Debug)]
struct Entry {
    group: FillGroup,
    state: FillState,
    token: u64,
    before: Option<String>,
    oldest_ms: Option<i64>,
    thread_ids: Vec<String>,
    /// The person asked for the next page.
    is_wanted: bool,
}

impl Entry {
    fn new(group: FillGroup) -> Self {
        Self {
            group,
            state: FillState::Open,
            token: 0,
            before: None,
            oldest_ms: None,
            thread_ids: Vec::new(),
            is_wanted: false,
        }
    }

    fn restart(&mut self) {
        *self = Self::new(self.group.clone());
    }

    fn read(&self) -> u64 {
        self.thread_ids.len() as u64
    }

    /// How many threads the next page can bring.
    fn next_page(&self) -> u64 {
        self.group
            .total
            .saturating_sub(self.read())
            .clamp(1, u64::from(FILL_PAGE_SIZE))
    }

    fn can_read(&self) -> bool {
        self.state == FillState::Open && !self.group.is_stale
    }

    /// The group whose unread threads can be newest comes first, one of unknown age before it.
    fn place(&self) -> (bool, bool, Reverse<i64>) {
        let newest_unread = self.oldest_ms.or(self.group.latest_activity_ms);
        (
            self.group.is_owner_missing,
            newest_unread.is_some(),
            Reverse(newest_unread.unwrap_or_default()),
        )
    }
}

/// A page to ask for. Hand the token back with the answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FillRead {
    pub token: u64,
    pub id: FillGroupId,
    pub before: Option<String>,
}

/// A group that was read to its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilledGroup {
    pub id: FillGroupId,
    /// Every thread it holds. Others that the app still shows in this group are gone from it.
    pub thread_ids: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FillStatus {
    /// Every thread of the main list was read. Only then is a number made from it exact.
    pub is_complete: bool,
    pub is_loading: bool,
    pub has_failed: bool,
    /// Pages past the limit wait for [FillPlanner::load_more].
    pub can_load_more: bool,
}

/// The fill of one list, over all paired hosts.
#[derive(Clone, Debug, Default)]
pub struct FillPlanner {
    entries: BTreeMap<FillGroupId, Entry>,
    has_every_row: bool,
    last_token: u64,
}

impl FillPlanner {
    pub fn new() -> Self {
        Self::default()
    }

    /// The groups of the main list as they are now. A new one is read, one that is gone is forgotten.
    /// `has_every_row` is false while a machine has not reported its groups or did not report all of them.
    pub fn set_groups(&mut self, groups: Vec<FillGroup>, has_every_row: bool) {
        self.has_every_row = has_every_row;
        let mut seen = HashSet::new();
        let mut before = std::mem::take(&mut self.entries);
        for group in groups {
            if group.total == 0
                || !seen.insert((group.machine_id.clone(), group.id.group_key.clone()))
            {
                continue;
            }
            let entry = match before.remove(&group.id) {
                Some(held) => Entry { group, ..held },
                None => Entry::new(group),
            };
            self.entries.insert(entry.group.id.clone(), entry);
        }
    }

    /// Reads the groups of a paired host again, for a new connection to it and for a reset of all its cards.
    pub fn restart_host(&mut self, host_id: &str) {
        self.restart(|id| id.host_id == host_id);
    }

    /// Reads one machine's groups again, for a reset that names it.
    pub fn restart_machine(&mut self, host_id: &str, node_id: Option<&str>) {
        self.restart(|id| id.host_id == host_id && id.node_id.as_deref() == node_id);
    }

    fn restart(&mut self, is_meant: impl Fn(&FillGroupId) -> bool) {
        self.entries
            .values_mut()
            .filter(|entry| is_meant(&entry.group.id))
            .for_each(Entry::restart);
    }

    /// The pages to ask for now.
    pub fn next_reads(&mut self) -> Vec<FillRead> {
        let mut reads = Vec::new();
        while let Some(id) = self.next_group() {
            self.last_token += 1;
            let token = self.last_token;
            let Some(entry) = self.entries.get_mut(&id) else {
                break;
            };
            entry.state = FillState::Reading;
            entry.token = token;
            entry.is_wanted = false;
            reads.push(FillRead {
                token,
                id,
                before: entry.before.clone(),
            });
        }
        reads
    }

    fn next_group(&self) -> Option<FillGroupId> {
        let reading = self
            .entries
            .values()
            .filter(|e| e.state == FillState::Reading);
        if reading.count() >= PARALLEL_READS {
            return None;
        }
        self.next_by_itself()
            .or_else(|| {
                let wanted = self
                    .entries
                    .values()
                    .filter(|e| e.can_read() && e.is_wanted);
                wanted.min_by_key(|e| e.place())
            })
            .map(|entry| entry.group.id.clone())
    }

    /// The next group that is read without being asked for.
    fn next_by_itself(&self) -> Option<&Entry> {
        let is_reading = |e: &Entry| e.state == FillState::Reading;
        // A host can send any total, so the sums stop at the largest number, which is over the limit.
        let asked = |e: &Entry| {
            e.read()
                .saturating_add(if is_reading(e) { e.next_page() } else { 0 })
        };
        let taken = self
            .entries
            .values()
            .fold(0u64, |sum, e| sum.saturating_add(asked(e)));
        // reads run side by side, so what the other groups still need is kept free for them
        let kept_free = self
            .entries
            .values()
            .filter(|e| !e.group.is_owner_missing && (e.can_read() || is_reading(e)))
            .fold(0u64, |sum, e| {
                sum.saturating_add(e.group.total.saturating_sub(asked(e)))
            });
        self.entries
            .values()
            .filter(|e| e.can_read())
            .min_by_key(|e| e.place())
            .filter(|e| {
                let others = if e.group.is_owner_missing {
                    kept_free
                } else {
                    0
                };
                taken.saturating_add(others).saturating_add(e.next_page()) <= FILL_LIMIT
            })
    }

    /// Takes the end of a page: its threads, its cursor and the oldest update time among them. Returns the group when
    /// this was its last page. A page nobody waits for any more changes nothing.
    pub fn finish_read(
        &mut self,
        token: u64,
        thread_ids: Vec<String>,
        next_cursor: Option<String>,
        oldest_ms: Option<i64>,
    ) -> Option<FilledGroup> {
        let entry = self.reading(token)?;
        // a cursor that does not move would ask for the same page for ever
        if next_cursor.is_some() && (thread_ids.is_empty() || next_cursor == entry.before) {
            entry.state = FillState::Failed;
            return None;
        }
        let held: HashSet<String> = entry.thread_ids.iter().cloned().collect();
        entry
            .thread_ids
            .extend(thread_ids.into_iter().filter(|id| !held.contains(id)));
        entry.oldest_ms = oldest_ms.or(entry.oldest_ms);
        entry.before = next_cursor;
        if entry.before.is_some() {
            entry.state = FillState::Open;
            return None;
        }
        entry.state = FillState::Done;
        Some(FilledGroup {
            id: entry.group.id.clone(),
            thread_ids: entry.thread_ids.clone(),
        })
    }

    /// The page did not come. What was read stays, and [Self::retry] asks for the same page.
    pub fn fail_read(&mut self, token: u64) {
        if let Some(entry) = self.reading(token) {
            entry.state = FillState::Failed;
        }
    }

    fn reading(&mut self, token: u64) -> Option<&mut Entry> {
        self.entries
            .values_mut()
            .find(|e| e.state == FillState::Reading && e.token == token)
    }

    /// Asks for the next page of these groups, or of the group with the newest unread threads when there are none given.
    pub fn load_more(&mut self, only: &[FillGroupId]) {
        if only.is_empty() {
            let waiting = self.entries.values_mut().filter(|e| e.can_read());
            if let Some(entry) = waiting.min_by_key(|e| e.place()) {
                entry.is_wanted = true;
            }
            return;
        }
        for id in only {
            if let Some(entry) = self.entries.get_mut(id).filter(|e| e.can_read()) {
                entry.is_wanted = true;
            }
        }
    }

    /// Asks again for every page that failed.
    pub fn retry(&mut self) {
        for entry in self.entries.values_mut() {
            if entry.state == FillState::Failed {
                entry.state = FillState::Open;
                entry.is_wanted = true;
            }
        }
    }

    pub fn status(&self) -> FillStatus {
        let has = |state| self.entries.values().any(|e| e.state == state);
        let is_loading = has(FillState::Reading) || self.next_group().is_some();
        FillStatus {
            is_complete: self.has_every_row
                && self
                    .entries
                    .values()
                    .all(|e| e.state == FillState::Done && !e.group.is_stale),
            is_loading,
            has_failed: has(FillState::Failed),
            can_load_more: !is_loading && self.entries.values().any(Entry::can_read),
        }
    }

    /// Each group with how far it was read, for a list that shows them one by one.
    pub fn groups(&self) -> impl Iterator<Item = (&FillGroup, FillState)> {
        self.entries.values().map(|e| (&e.group, e.state))
    }
}
