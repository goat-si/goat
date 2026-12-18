//! Incremental in-memory indexed shell cards (`ShellCardIndex`) held inside [super::CardIndexes].
//!
//! Keeps secondary ordered B-trees (`updated_at_ms DESC, thread_id ASC, machine_id ASC`) for global order,
//! per-machine, per-project, `needs_you`, `running`, and `parent_thread_id`, plus O(machines) materialized
//! counts for [ShellSummary]. Pure Rust, deterministic, no I/O or clocks.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;

/// Most shell cards one `query_cards` call returns.
pub const MAX_SHELL_CARDS_PAGE: u32 = 256;

/// Primary key of one shell card: `(machine_id, thread_id)`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ShellCardKey {
    pub machine_id: String,
    pub thread_id: String,
}

/// One indexed mobile shell card held in `CardIndexes`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellCardRecord {
    pub machine_id: String,
    pub thread_id: String,
    pub project_id: String,
    pub parent_thread_id: Option<String>,
    pub title: String,
    pub status: String,
    pub running: bool,
    pub needs_you: bool,
    pub archived: bool,
    pub updated_at_ms: i64,
    pub card_seq: u64,
    pub payload: Vec<u8>,
}

/// Filter predicates for `CardIndexes::query_cards`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CardQueryFilter {
    pub machine_id: Option<String>,
    pub project_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub needs_you: Option<bool>,
    pub running: Option<bool>,
    pub search_query: Option<String>,
    pub archived: Option<bool>,
}

/// Deterministic keyset cursor for `query_cards` (`updated_at_ms DESC, thread_id ASC, machine_id ASC`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardQueryCursor {
    pub updated_at_ms: i64,
    pub thread_id: String,
    pub machine_id: String,
}

/// One cursor-paged slice of shell cards.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellCardsPage {
    pub cards: Vec<ShellCardRecord>,
    pub next_cursor: Option<CardQueryCursor>,
    pub has_more: bool,
}

/// Per-machine summary counts maintained incrementally in O(1) per delta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineCardSummary {
    pub machine_id: String,
    pub total_cards: u64,
    pub archived_cards: u64,
    pub running_cards: u64,
    pub needs_you_cards: u64,
    pub latest_updated_at_ms: i64,
}

/// Global and per-machine shell card counts (`shell_summary`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellSummary {
    pub total_cards: u64,
    pub archived_cards: u64,
    pub total_running: u64,
    pub total_needs_you: u64,
    pub machines: Vec<MachineCardSummary>,
}

/// Deterministic sort key: `updated_at_ms DESC, thread_id ASC, machine_id ASC`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct OrderKey {
    updated_at_desc: Reverse<i64>,
    thread_id: String,
    machine_id: String,
}

impl OrderKey {
    fn of(card: &ShellCardRecord) -> Self {
        Self {
            updated_at_desc: Reverse(card.updated_at_ms),
            thread_id: card.thread_id.clone(),
            machine_id: card.machine_id.clone(),
        }
    }

    fn from_cursor(cursor: &CardQueryCursor) -> Self {
        Self {
            updated_at_desc: Reverse(cursor.updated_at_ms),
            thread_id: cursor.thread_id.clone(),
            machine_id: cursor.machine_id.clone(),
        }
    }
}

#[derive(Clone, Debug)]
struct StoredCard {
    card: ShellCardRecord,
    title_folded: String,
    order_key: OrderKey,
}

#[derive(Clone, Debug, Default)]
struct MachineCounts {
    total_cards: u64,
    archived_cards: u64,
    running_cards: u64,
    needs_you_cards: u64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ShellCardIndex {
    cards: BTreeMap<ShellCardKey, StoredCard>,
    by_order: BTreeSet<OrderKey>,
    by_machine: BTreeMap<String, BTreeSet<OrderKey>>,
    by_project: BTreeMap<String, BTreeSet<OrderKey>>,
    by_needs_you: BTreeSet<OrderKey>,
    by_running: BTreeSet<OrderKey>,
    by_parent: BTreeMap<(String, String), BTreeSet<OrderKey>>,
    machine_counts: BTreeMap<String, MachineCounts>,
}

impl ShellCardIndex {
    /// Delta-upserts shell cards; identical cards are skipped. Returns how many cards were inserted or modified.
    pub(crate) fn upsert_cards(&mut self, cards: Vec<ShellCardRecord>) -> u64 {
        let mut changed = 0u64;
        for card in cards {
            let key = ShellCardKey {
                machine_id: card.machine_id.clone(),
                thread_id: card.thread_id.clone(),
            };
            if let Some(prev) = self.cards.get(&key)
                && prev.card == card
            {
                continue;
            }
            if let Some(prev) = self.cards.remove(&key) {
                self.unindex(&prev);
            }
            let title_folded = card.title.to_lowercase();
            let order_key = OrderKey::of(&card);
            let stored = StoredCard {
                card,
                title_folded,
                order_key,
            };
            self.index(&stored);
            self.cards.insert(key, stored);
            changed += 1;
        }
        changed
    }

    /// Removes shell cards by key. Returns how many cards were actually removed.
    pub(crate) fn remove_cards(&mut self, keys: &[ShellCardKey]) -> u64 {
        let mut removed = 0u64;
        for key in keys {
            if let Some(prev) = self.cards.remove(key) {
                self.unindex(&prev);
                removed += 1;
            }
        }
        removed
    }

    /// Removes every shell card.
    pub(crate) fn clear(&mut self) {
        self.cards.clear();
        self.by_order.clear();
        self.by_machine.clear();
        self.by_project.clear();
        self.by_needs_you.clear();
        self.by_running.clear();
        self.by_parent.clear();
        self.machine_counts.clear();
    }

    /// Compacts owned string/payload buffers without changing any held card.
    pub(crate) fn shrink_to_fit(&mut self) {
        for stored in self.cards.values_mut() {
            stored.card.machine_id.shrink_to_fit();
            stored.card.thread_id.shrink_to_fit();
            stored.card.project_id.shrink_to_fit();
            if let Some(parent) = stored.card.parent_thread_id.as_mut() {
                parent.shrink_to_fit();
            }
            stored.card.title.shrink_to_fit();
            stored.card.status.shrink_to_fit();
            stored.card.payload.shrink_to_fit();
            stored.title_folded.shrink_to_fit();
        }
    }

    /// Cursor-paged indexed query over held shell cards.
    pub(crate) fn query_cards(
        &self,
        filter: &CardQueryFilter,
        cursor: Option<&CardQueryCursor>,
        limit: u32,
    ) -> ShellCardsPage {
        let capped = limit.clamp(1, MAX_SHELL_CARDS_PAGE) as usize;
        let search_terms: Vec<String> = filter
            .search_query
            .as_deref()
            .map(|q| {
                let sanitized: String = q.chars().filter(|&c| c != '\0').take(512).collect();
                sanitized
                    .split_whitespace()
                    .filter(|t| !t.is_empty())
                    .take(16)
                    .map(str::to_lowercase)
                    .collect()
            })
            .unwrap_or_default();

        let source = match self.pick_index(filter) {
            Some(set) => set,
            None => return ShellCardsPage::default(),
        };

        let start = cursor.map(OrderKey::from_cursor);
        let range = match &start {
            Some(cur) => source.range((Bound::Excluded(cur), Bound::Unbounded)),
            None => source.range(..),
        };

        let mut cards = Vec::with_capacity(capped.min(source.len()));
        let mut has_more = false;
        for order_key in range {
            let key = ShellCardKey {
                machine_id: order_key.machine_id.clone(),
                thread_id: order_key.thread_id.clone(),
            };
            let Some(stored) = self.cards.get(&key) else {
                continue;
            };
            if !matches_filter(stored, filter, &search_terms) {
                continue;
            }
            if cards.len() == capped {
                has_more = true;
                break;
            }
            cards.push(stored.card.clone());
        }

        let next_cursor = if has_more {
            cards.last().map(|last| CardQueryCursor {
                updated_at_ms: last.updated_at_ms,
                thread_id: last.thread_id.clone(),
                machine_id: last.machine_id.clone(),
            })
        } else {
            None
        };

        ShellCardsPage {
            cards,
            next_cursor,
            has_more,
        }
    }

    /// Global and per-machine counts in O(machines), independent of card count.
    pub(crate) fn shell_summary(&self) -> ShellSummary {
        let mut summary = ShellSummary {
            total_cards: 0,
            archived_cards: 0,
            total_running: 0,
            total_needs_you: 0,
            machines: Vec::with_capacity(self.machine_counts.len()),
        };
        for (machine_id, counts) in &self.machine_counts {
            let latest_updated_at_ms = self
                .by_machine
                .get(machine_id)
                .and_then(|set| set.first())
                .map_or(0, |first| first.updated_at_desc.0);
            summary.total_cards += counts.total_cards;
            summary.archived_cards += counts.archived_cards;
            summary.total_running += counts.running_cards;
            summary.total_needs_you += counts.needs_you_cards;
            summary.machines.push(MachineCardSummary {
                machine_id: machine_id.clone(),
                total_cards: counts.total_cards,
                archived_cards: counts.archived_cards,
                running_cards: counts.running_cards,
                needs_you_cards: counts.needs_you_cards,
                latest_updated_at_ms,
            });
        }
        summary
    }

    /// Picks the smallest secondary B-tree index that covers a selective equality predicate.
    fn pick_index<'a>(&'a self, filter: &CardQueryFilter) -> Option<&'a BTreeSet<OrderKey>> {
        let mut best: Option<&'a BTreeSet<OrderKey>> = None;
        let mut consider = |set: &'a BTreeSet<OrderKey>| {
            if best.is_none_or(|prev| set.len() < prev.len()) {
                best = Some(set);
            }
        };

        if let (Some(machine_id), Some(parent_id)) = (
            filter.machine_id.as_deref(),
            filter.parent_thread_id.as_deref(),
        ) {
            let set = self
                .by_parent
                .get(&(machine_id.to_owned(), parent_id.to_owned()))?;
            consider(set);
        }
        if let Some(machine_id) = filter.machine_id.as_deref() {
            let set = self.by_machine.get(machine_id)?;
            consider(set);
        }
        if let Some(project_id) = filter.project_id.as_deref() {
            let set = self.by_project.get(project_id)?;
            consider(set);
        }
        if filter.needs_you == Some(true) {
            consider(&self.by_needs_you);
        }
        if filter.running == Some(true) {
            consider(&self.by_running);
        }
        Some(best.unwrap_or(&self.by_order))
    }

    fn index(&mut self, stored: &StoredCard) {
        let card = &stored.card;
        self.by_order.insert(stored.order_key.clone());
        self.by_machine
            .entry(card.machine_id.clone())
            .or_default()
            .insert(stored.order_key.clone());
        self.by_project
            .entry(card.project_id.clone())
            .or_default()
            .insert(stored.order_key.clone());
        if card.needs_you {
            self.by_needs_you.insert(stored.order_key.clone());
        }
        if card.running {
            self.by_running.insert(stored.order_key.clone());
        }
        if let Some(parent) = &card.parent_thread_id {
            self.by_parent
                .entry((card.machine_id.clone(), parent.clone()))
                .or_default()
                .insert(stored.order_key.clone());
        }
        let counts = self
            .machine_counts
            .entry(card.machine_id.clone())
            .or_default();
        if card.archived {
            counts.archived_cards += 1;
        } else {
            counts.total_cards += 1;
            if card.running {
                counts.running_cards += 1;
            }
            if card.needs_you {
                counts.needs_you_cards += 1;
            }
        }
    }

    fn unindex(&mut self, stored: &StoredCard) {
        let card = &stored.card;
        self.by_order.remove(&stored.order_key);
        if let Some(set) = self.by_machine.get_mut(&card.machine_id) {
            set.remove(&stored.order_key);
            if set.is_empty() {
                self.by_machine.remove(&card.machine_id);
            }
        }
        if let Some(set) = self.by_project.get_mut(&card.project_id) {
            set.remove(&stored.order_key);
            if set.is_empty() {
                self.by_project.remove(&card.project_id);
            }
        }
        if card.needs_you {
            self.by_needs_you.remove(&stored.order_key);
        }
        if card.running {
            self.by_running.remove(&stored.order_key);
        }
        if let Some(parent) = &card.parent_thread_id {
            let parent_key = (card.machine_id.clone(), parent.clone());
            if let Some(set) = self.by_parent.get_mut(&parent_key) {
                set.remove(&stored.order_key);
                if set.is_empty() {
                    self.by_parent.remove(&parent_key);
                }
            }
        }
        if let Some(counts) = self.machine_counts.get_mut(&card.machine_id) {
            if card.archived {
                counts.archived_cards = counts.archived_cards.saturating_sub(1);
            } else {
                counts.total_cards = counts.total_cards.saturating_sub(1);
                if card.running {
                    counts.running_cards = counts.running_cards.saturating_sub(1);
                }
                if card.needs_you {
                    counts.needs_you_cards = counts.needs_you_cards.saturating_sub(1);
                }
            }
            if counts.total_cards == 0 && counts.archived_cards == 0 {
                self.machine_counts.remove(&card.machine_id);
            }
        }
    }
}

fn matches_filter(stored: &StoredCard, filter: &CardQueryFilter, search_terms: &[String]) -> bool {
    let card = &stored.card;
    if let Some(machine_id) = filter.machine_id.as_deref()
        && card.machine_id != machine_id
    {
        return false;
    }
    if let Some(project_id) = filter.project_id.as_deref()
        && card.project_id != project_id
    {
        return false;
    }
    if let Some(parent_id) = filter.parent_thread_id.as_deref()
        && card.parent_thread_id.as_deref() != Some(parent_id)
    {
        return false;
    }
    if let Some(needs_you) = filter.needs_you
        && card.needs_you != needs_you
    {
        return false;
    }
    if let Some(running) = filter.running
        && card.running != running
    {
        return false;
    }
    if let Some(archived) = filter.archived
        && card.archived != archived
    {
        return false;
    }
    for term in search_terms {
        if !stored.title_folded.contains(term.as_str()) {
            return false;
        }
    }
    true
}
