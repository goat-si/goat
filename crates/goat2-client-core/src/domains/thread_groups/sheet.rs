//! The threads behind one group while its sheet is open. Nothing here is saved, and closing frees it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use crate::indexes::{
    PRIORITY_FLAG_UNREAD, PRIORITY_FLAG_WOKE, ShellCardKey, ShellCardRecord, card_child_sort_rank,
    effective_priority_flags,
};

/// Threads asked for with each page.
pub const GROUP_PAGE_SIZE: u32 = 25;

/// The highest [card_child_sort_rank] of a thread that still works or waits for the person.
const LAST_ACTIVE_RANK: u8 = 1;

/// Which threads the sheet lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupFilter {
    /// Threads that work, wait for a provider or wait for the person.
    Running,
    Unread,
    #[default]
    All,
}

impl GroupFilter {
    fn matches(self, card: &ShellCardRecord) -> bool {
        let flags = flags(card);
        match self {
            Self::Running => card_child_sort_rank(flags) <= LAST_ACTIVE_RANK,
            Self::Unread => flags & (PRIORITY_FLAG_UNREAD | PRIORITY_FLAG_WOKE) != 0,
            Self::All => true,
        }
    }
}

/// A page to ask the host for. Hand [GroupLoad::token] back with the answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupLoad {
    pub token: u64,
    pub cursor: Option<String>,
    pub limit: u32,
}

/// The host's answer to a [GroupLoad].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GroupPage {
    pub cards: Vec<ShellCardRecord>,
    /// None at the end of the list.
    pub next_cursor: Option<String>,
    pub remaining: u32,
}

/// Shown order: what needs the person, running, unread, the rest, each with the newest first.
type RowOrder = (u8, Reverse<i64>, ShellCardKey);

/// State of one open sheet.
#[derive(Clone, Debug, Default)]
pub struct GroupSheet {
    cards: BTreeMap<ShellCardKey, ShellCardRecord>,
    order: BTreeSet<RowOrder>,
    filter: GroupFilter,
    cursor: Option<String>,
    at_end: bool,
    remaining: u32,
    next_token: u64,
    in_flight: Option<u64>,
    /// Threads removed while a page is on its way. That page may still list them.
    removed_in_flight: BTreeSet<ShellCardKey>,
    failed: bool,
    closed: bool,
}

impl GroupSheet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn filter(&self) -> GroupFilter {
        self.filter
    }

    pub fn set_filter(&mut self, filter: GroupFilter) {
        self.filter = filter;
    }

    /// The loaded threads the filter lets through, in shown order.
    pub fn visible(&self) -> impl Iterator<Item = &ShellCardRecord> {
        self.order
            .iter()
            .filter_map(|(_, _, key)| self.cards.get(key))
            .filter(|card| self.filter.matches(card))
    }

    pub fn loaded_count(&self) -> usize {
        self.cards.len()
    }

    /// Threads the host still holds back, from its last answer.
    pub fn remaining(&self) -> u32 {
        self.remaining
    }

    /// Whether another page can be asked for. A filtered list may be incomplete until this is false.
    pub fn has_more(&self) -> bool {
        !self.closed && !self.at_end
    }

    pub fn is_loading(&self) -> bool {
        self.in_flight.is_some()
    }

    pub fn load_failed(&self) -> bool {
        self.failed
    }

    /// Starts the next page. None while one is on its way, at the end, and after closing.
    pub fn begin_load(&mut self) -> Option<GroupLoad> {
        if !self.has_more() || self.in_flight.is_some() {
            return None;
        }
        self.next_token += 1;
        self.in_flight = Some(self.next_token);
        self.failed = false;
        Some(GroupLoad {
            token: self.next_token,
            cursor: self.cursor.clone(),
            limit: GROUP_PAGE_SIZE,
        })
    }

    /// Adds a page. Returns false, and changes nothing, when it is not the page being waited for.
    pub fn finish_load(&mut self, token: u64, page: GroupPage) -> bool {
        if !self.take_in_flight(token) {
            return false;
        }
        let removed = std::mem::take(&mut self.removed_in_flight);
        for card in page.cards {
            if !removed.contains(&key_of(&card)) {
                self.put(card);
            }
        }
        self.at_end = page.next_cursor.is_none();
        self.cursor = page.next_cursor;
        self.remaining = page.remaining;
        true
    }

    /// Ends a page that failed. The next [GroupSheet::begin_load] asks for it again.
    pub fn fail_load(&mut self, token: u64) -> bool {
        if !self.take_in_flight(token) {
            return false;
        }
        self.removed_in_flight.clear();
        self.failed = true;
        true
    }

    /// Applies live cards of this group.
    pub fn upsert(&mut self, cards: Vec<ShellCardRecord>) {
        if self.closed {
            return;
        }
        for card in cards {
            self.removed_in_flight.remove(&key_of(&card));
            self.put(card);
        }
    }

    /// Takes a thread out after the host removed it or it left the group.
    pub fn remove(&mut self, key: &ShellCardKey) {
        if self.in_flight.is_some() {
            self.removed_in_flight.insert(key.clone());
        }
        self.take(key);
    }

    /// Frees every thread. The sheet takes no more cards or pages.
    pub fn close(&mut self) {
        *self = Self {
            next_token: self.next_token,
            filter: self.filter,
            closed: true,
            ..Self::default()
        };
    }

    fn take_in_flight(&mut self, token: u64) -> bool {
        if self.in_flight != Some(token) {
            return false;
        }
        self.in_flight = None;
        true
    }

    /// Keeps the newer of the held and the given card. Archived threads leave the list.
    fn put(&mut self, card: ShellCardRecord) {
        let key = key_of(&card);
        if self
            .cards
            .get(&key)
            .is_some_and(|held| held.card_seq > card.card_seq)
        {
            return;
        }
        self.take(&key);
        if !card.archived {
            self.order.insert(order_of(&card));
            self.cards.insert(key, card);
        }
    }

    fn take(&mut self, key: &ShellCardKey) {
        if let Some(held) = self.cards.remove(key) {
            self.order.remove(&order_of(&held));
        }
    }
}

fn flags(card: &ShellCardRecord) -> u32 {
    effective_priority_flags(card.priority_flags, card.needs_you, card.running)
}

fn key_of(card: &ShellCardRecord) -> ShellCardKey {
    ShellCardKey {
        machine_id: card.machine_id.clone(),
        thread_id: card.thread_id.clone(),
    }
}

fn order_of(card: &ShellCardRecord) -> RowOrder {
    (
        card_child_sort_rank(flags(card)),
        Reverse(card.updated_at_ms),
        key_of(card),
    )
}
