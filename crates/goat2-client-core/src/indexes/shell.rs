//! Incremental in-memory indexed shell cards (`ShellCardIndex`) held inside [super::CardIndexes].
//!
//! Keeps secondary ordered B-trees (`updated_at_ms DESC, thread_id ASC, machine_id ASC` and
//! `child_sort_rank ASC, updated_at_ms DESC, thread_id ASC, machine_id ASC` for launcher children)
//! for global order, roots, priority, per-machine, per-project, `needs_you`, `running`,
//! `parent_thread_id`, and `launcher_key`, plus O(machines + launchers + projects) materialized
//! counts for [ShellSummary]. Pure Rust, deterministic, no I/O or clocks.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Bound;

use crate::indexes::remote_id::encode_remote_machine_thread_id;
use crate::ingest::parser_cards::{
    build_resolved_card_metadata, is_better_card_candidate, normalize_thread_lookup_key,
    parse_card_metadata_bytes,
};

pub use crate::ingest::parser_cards::ResolvedCardMetadata;

/// Most shell cards one `query_cards` call returns.
pub const MAX_SHELL_CARDS_PAGE: u32 = 256;

pub const PRIORITY_FLAG_NEEDS_YOU: u32 = 1 << 0;
pub const PRIORITY_FLAG_RUNNING: u32 = 1 << 1;
pub const PRIORITY_FLAG_UNREAD: u32 = 1 << 2;
pub const PRIORITY_FLAG_PINNED: u32 = 1 << 3;
pub const PRIORITY_FLAG_ACTIVE_OVERRIDE: u32 = 1 << 4;
pub const PRIORITY_FLAG_PROVIDER_WAIT: u32 = 1 << 5;
pub const PRIORITY_FLAG_WOKE: u32 = 1 << 6;
pub const PRIORITY_FLAG_REMOTE_DELEGATED: u32 = 1 << 7;
pub const PRIORITY_RESCUE_MASK: u32 = 0x7F;

/// Computes effective priority flags by merging explicit `priority_flags` with `needs_you` and `running`.
pub const fn effective_priority_flags(priority_flags: u32, needs_you: bool, running: bool) -> u32 {
    priority_flags
        | if needs_you {
            PRIORITY_FLAG_NEEDS_YOU
        } else {
            0
        }
        | if running { PRIORITY_FLAG_RUNNING } else { 0 }
}

/// Returns whether a card belongs in the priority rescue slice (`!archived && (effective & PRIORITY_RESCUE_MASK) != 0`).
pub const fn card_is_priority(archived: bool, effective_flags: u32) -> bool {
    !archived && (effective_flags & PRIORITY_RESCUE_MASK) != 0
}

/// Computes deterministic active-first sort rank (`0..=3`) for folded launcher children.
pub const fn card_child_sort_rank(effective_flags: u32) -> u8 {
    if (effective_flags & PRIORITY_FLAG_NEEDS_YOU) != 0 {
        0
    } else if (effective_flags & (PRIORITY_FLAG_RUNNING | PRIORITY_FLAG_PROVIDER_WAIT)) != 0 {
        1
    } else if (effective_flags & (PRIORITY_FLAG_UNREAD | PRIORITY_FLAG_WOKE)) != 0 {
        2
    } else {
        3
    }
}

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
    pub launcher_key: Option<String>,
    pub is_root: bool,
    pub priority_flags: u32,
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
    pub root_only: Option<bool>,
    pub priority_only: Option<bool>,
    pub launcher_key: Option<String>,
}

/// Deterministic keyset cursor for `query_cards` (`updated_at_ms DESC, thread_id ASC, machine_id ASC`,
/// or `child_sort_rank ASC, updated_at_ms DESC, thread_id ASC, machine_id ASC` when `launcher_key` is set).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardQueryCursor {
    pub updated_at_ms: i64,
    pub thread_id: String,
    pub machine_id: String,
    pub sort_rank: Option<u8>,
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
    pub root_cards: u64,
}

/// Per-launcher folded child counts maintained incrementally in O(1) per delta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LauncherCardSummary {
    pub launcher_key: String,
    pub total_cards: u64,
    pub running_cards: u64,
    pub needs_you_cards: u64,
    pub unread_cards: u64,
    pub lift_running_cards: u64,
    pub latest_updated_at_ms: i64,
}

/// Per-(machine, project) non-archived root counts maintained incrementally in O(1) per delta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectRootSummary {
    pub machine_id: String,
    pub project_id: String,
    pub root_cards: u64,
}

/// Global, per-machine, per-launcher, and per-project shell card counts (`shell_summary`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellSummary {
    pub total_cards: u64,
    pub archived_cards: u64,
    pub total_running: u64,
    pub total_needs_you: u64,
    pub machines: Vec<MachineCardSummary>,
    pub total_roots: u64,
    pub launchers: Vec<LauncherCardSummary>,
    pub projects: Vec<ProjectRootSummary>,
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

/// Deterministic active-first sort key for launcher children:
/// `child_sort_rank ASC, updated_at_ms DESC, thread_id ASC, machine_id ASC`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ChildOrderKey {
    sort_rank: u8,
    updated_at_desc: Reverse<i64>,
    thread_id: String,
    machine_id: String,
}

impl ChildOrderKey {
    fn of(card: &ShellCardRecord, sort_rank: u8) -> Self {
        Self {
            sort_rank,
            updated_at_desc: Reverse(card.updated_at_ms),
            thread_id: card.thread_id.clone(),
            machine_id: card.machine_id.clone(),
        }
    }

    fn from_cursor(cursor: &CardQueryCursor) -> Self {
        Self {
            sort_rank: cursor.sort_rank.unwrap_or(0),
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
    child_order_key: ChildOrderKey,
    eff_flags: u32,
    is_priority: bool,
    child_sort_rank: u8,
}

#[derive(Clone, Debug, Default)]
struct MachineCounts {
    total_cards: u64,
    archived_cards: u64,
    running_cards: u64,
    needs_you_cards: u64,
    root_cards: u64,
}

#[derive(Clone, Debug, Default)]
struct LauncherCounts {
    total_cards: u64,
    running_cards: u64,
    needs_you_cards: u64,
    unread_cards: u64,
    lift_running_cards: u64,
}

fn launcher_counter_flags(eff_flags: u32) -> (bool, bool, bool, bool) {
    let needs_you = (eff_flags & PRIORITY_FLAG_NEEDS_YOU) != 0;
    let running =
        !needs_you && (eff_flags & (PRIORITY_FLAG_RUNNING | PRIORITY_FLAG_PROVIDER_WAIT)) != 0;
    let remote_delegated = (eff_flags & PRIORITY_FLAG_REMOTE_DELEGATED) != 0;
    let unread =
        (eff_flags & (PRIORITY_FLAG_UNREAD | PRIORITY_FLAG_WOKE)) != 0 && !remote_delegated;
    let lift_running = running && !remote_delegated;
    (running, needs_you, unread, lift_running)
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ShellCardIndex {
    cards: BTreeMap<ShellCardKey, StoredCard>,
    by_order: BTreeSet<OrderKey>,
    by_root: BTreeSet<OrderKey>,
    by_priority: BTreeSet<OrderKey>,
    by_root_priority: BTreeSet<OrderKey>,
    by_machine: BTreeMap<String, BTreeSet<OrderKey>>,
    by_machine_root: BTreeMap<String, BTreeSet<OrderKey>>,
    by_machine_priority: BTreeMap<String, BTreeSet<OrderKey>>,
    by_machine_root_priority: BTreeMap<String, BTreeSet<OrderKey>>,
    by_project: BTreeMap<String, BTreeSet<OrderKey>>,
    by_needs_you: BTreeSet<OrderKey>,
    by_running: BTreeSet<OrderKey>,
    by_parent: BTreeMap<(String, String), BTreeSet<OrderKey>>,
    by_launcher: BTreeMap<String, BTreeSet<ChildOrderKey>>,
    by_launcher_active_ts: BTreeMap<String, BTreeSet<OrderKey>>,
    machine_counts: BTreeMap<String, MachineCounts>,
    launcher_counts: BTreeMap<String, LauncherCounts>,
    project_counts: BTreeMap<(String, String), u64>,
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
            let eff_flags =
                effective_priority_flags(card.priority_flags, card.needs_you, card.running);
            let is_priority = card_is_priority(card.archived, eff_flags);
            let child_sort_rank = card_child_sort_rank(eff_flags);
            let child_order_key = ChildOrderKey::of(&card, child_sort_rank);
            let stored = StoredCard {
                card,
                title_folded,
                order_key,
                child_order_key,
                eff_flags,
                is_priority,
                child_sort_rank,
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

    /// Batched primary-key lookup of held shell cards in O(K log N), preserving first-seen order.
    pub(crate) fn get_cards(&self, keys: &[ShellCardKey]) -> Vec<ShellCardRecord> {
        let mut out = Vec::with_capacity(keys.len());
        let mut seen: HashSet<(&str, &str)> = HashSet::with_capacity(keys.len());
        for key in keys {
            if !seen.insert((key.machine_id.as_str(), key.thread_id.as_str())) {
                continue;
            }
            if let Some(stored) = self.cards.get(key) {
                out.push(stored.card.clone());
            }
        }
        out
    }

    /// Canonical `(node_id, raw_thread_id)` card metadata lookup across direct and Hub-relayed
    /// cards in O(M log N) where M is the number of indexed machines (never scanning all cards).
    pub(crate) fn lookup_card_metadata(
        &self,
        node_id: Option<&str>,
        raw_thread_id: &str,
        transport_env_id: Option<&str>,
        machine_names: &BTreeMap<String, String>,
    ) -> Option<ResolvedCardMetadata> {
        let norm = normalize_thread_lookup_key(node_id, raw_thread_id)?;
        let raw_tid = norm.raw_thread_id.as_str();
        let mut best: Option<ResolvedCardMetadata> = None;
        let mut consider = |card: &ShellCardRecord, expected_node: Option<&str>| {
            let parsed = parse_card_metadata_bytes(&card.payload).unwrap_or_default();
            let resolved_node = parsed
                .machine_node_id
                .clone()
                .or_else(|| expected_node.map(str::to_owned))
                .unwrap_or_else(|| card.machine_id.clone());
            if let Some(exp) = expected_node
                && card.machine_id != exp
                && parsed.machine_node_id.as_deref() != Some(exp)
                && card.thread_id == raw_tid
            {
                return;
            }
            let cand =
                build_resolved_card_metadata(card, parsed, resolved_node, raw_tid, machine_names);
            if best
                .as_ref()
                .is_none_or(|prev| is_better_card_candidate(&cand, prev))
            {
                best = Some(cand);
            }
        };

        if let Some(target_node) = norm.node_id.as_deref() {
            if let Some(stored) = self.cards.get(&ShellCardKey {
                machine_id: target_node.to_owned(),
                thread_id: raw_tid.to_owned(),
            }) {
                consider(&stored.card, Some(target_node));
            }
            let encoded = encode_remote_machine_thread_id(target_node, raw_tid);
            let mut hubs: BTreeSet<&str> = self.machine_counts.keys().map(String::as_str).collect();
            if let Some(t) = transport_env_id {
                hubs.insert(t);
            }
            for hub in hubs {
                if let Some(stored) = self.cards.get(&ShellCardKey {
                    machine_id: hub.to_owned(),
                    thread_id: encoded.clone(),
                }) {
                    consider(&stored.card, Some(target_node));
                }
                if hub != target_node
                    && let Some(stored) = self.cards.get(&ShellCardKey {
                        machine_id: hub.to_owned(),
                        thread_id: raw_tid.to_owned(),
                    })
                {
                    consider(&stored.card, Some(target_node));
                }
            }
        } else {
            let mut machines: BTreeSet<&str> =
                self.machine_counts.keys().map(String::as_str).collect();
            if let Some(t) = transport_env_id {
                machines.insert(t);
            }
            for m in machines {
                if let Some(stored) = self.cards.get(&ShellCardKey {
                    machine_id: m.to_owned(),
                    thread_id: raw_tid.to_owned(),
                }) {
                    consider(&stored.card, None);
                }
            }
        }
        best
    }

    /// Removes every shell card.
    pub(crate) fn clear(&mut self) {
        self.cards.clear();
        self.by_order.clear();
        self.by_root.clear();
        self.by_priority.clear();
        self.by_root_priority.clear();
        self.by_machine.clear();
        self.by_machine_root.clear();
        self.by_machine_priority.clear();
        self.by_machine_root_priority.clear();
        self.by_project.clear();
        self.by_needs_you.clear();
        self.by_running.clear();
        self.by_parent.clear();
        self.by_launcher.clear();
        self.by_launcher_active_ts.clear();
        self.machine_counts.clear();
        self.launcher_counts.clear();
        self.project_counts.clear();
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
            if let Some(launcher) = stored.card.launcher_key.as_mut() {
                launcher.shrink_to_fit();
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

        if let Some(launcher_key) = filter.launcher_key.as_deref() {
            let Some(source) = self.by_launcher.get(launcher_key) else {
                return ShellCardsPage::default();
            };
            let start = cursor.map(ChildOrderKey::from_cursor);
            let range = match &start {
                Some(cur) => source.range((Bound::Excluded(cur), Bound::Unbounded)),
                None => source.range(..),
            };
            let mut cards = Vec::with_capacity(capped.min(source.len()));
            let mut last_rank = 0u8;
            let mut has_more = false;
            for child_key in range {
                let key = ShellCardKey {
                    machine_id: child_key.machine_id.clone(),
                    thread_id: child_key.thread_id.clone(),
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
                last_rank = stored.child_sort_rank;
                cards.push(stored.card.clone());
            }
            let next_cursor = if has_more {
                cards.last().map(|last| CardQueryCursor {
                    updated_at_ms: last.updated_at_ms,
                    thread_id: last.thread_id.clone(),
                    machine_id: last.machine_id.clone(),
                    sort_rank: Some(last_rank),
                })
            } else {
                None
            };
            return ShellCardsPage {
                cards,
                next_cursor,
                has_more,
            };
        }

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
                sort_rank: None,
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

    /// Global, per-machine, per-launcher, and per-project counts in O(machines + launchers + projects),
    /// independent of card count.
    pub(crate) fn shell_summary(&self) -> ShellSummary {
        let mut summary = ShellSummary {
            total_cards: 0,
            archived_cards: 0,
            total_running: 0,
            total_needs_you: 0,
            machines: Vec::with_capacity(self.machine_counts.len()),
            total_roots: 0,
            launchers: Vec::with_capacity(self.launcher_counts.len()),
            projects: Vec::with_capacity(self.project_counts.len()),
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
            summary.total_roots += counts.root_cards;
            summary.machines.push(MachineCardSummary {
                machine_id: machine_id.clone(),
                total_cards: counts.total_cards,
                archived_cards: counts.archived_cards,
                running_cards: counts.running_cards,
                needs_you_cards: counts.needs_you_cards,
                latest_updated_at_ms,
                root_cards: counts.root_cards,
            });
        }
        for (launcher_key, counts) in &self.launcher_counts {
            let latest_updated_at_ms = self
                .by_launcher_active_ts
                .get(launcher_key)
                .and_then(|set| set.first())
                .map_or(0, |first| first.updated_at_desc.0);
            summary.launchers.push(LauncherCardSummary {
                launcher_key: launcher_key.clone(),
                total_cards: counts.total_cards,
                running_cards: counts.running_cards,
                needs_you_cards: counts.needs_you_cards,
                unread_cards: counts.unread_cards,
                lift_running_cards: counts.lift_running_cards,
                latest_updated_at_ms,
            });
        }
        for ((machine_id, project_id), &root_cards) in &self.project_counts {
            summary.projects.push(ProjectRootSummary {
                machine_id: machine_id.clone(),
                project_id: project_id.clone(),
                root_cards,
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
            if filter.root_only == Some(true) && filter.priority_only == Some(true) {
                let set = self.by_machine_root_priority.get(machine_id)?;
                consider(set);
            } else if filter.priority_only == Some(true) {
                let set = self.by_machine_priority.get(machine_id)?;
                consider(set);
            } else if filter.root_only == Some(true) {
                let set = self.by_machine_root.get(machine_id)?;
                consider(set);
            } else {
                let set = self.by_machine.get(machine_id)?;
                consider(set);
            }
        }
        if let Some(project_id) = filter.project_id.as_deref() {
            let set = self.by_project.get(project_id)?;
            consider(set);
        }
        if filter.root_only == Some(true) && filter.priority_only == Some(true) {
            consider(&self.by_root_priority);
        } else {
            if filter.root_only == Some(true) {
                consider(&self.by_root);
            }
            if filter.priority_only == Some(true) {
                consider(&self.by_priority);
            }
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
        if card.is_root {
            self.by_root.insert(stored.order_key.clone());
            self.by_machine_root
                .entry(card.machine_id.clone())
                .or_default()
                .insert(stored.order_key.clone());
        }
        if stored.is_priority {
            self.by_priority.insert(stored.order_key.clone());
            self.by_machine_priority
                .entry(card.machine_id.clone())
                .or_default()
                .insert(stored.order_key.clone());
            if card.is_root {
                self.by_root_priority.insert(stored.order_key.clone());
                self.by_machine_root_priority
                    .entry(card.machine_id.clone())
                    .or_default()
                    .insert(stored.order_key.clone());
            }
        }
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
        if let Some(lk) = &card.launcher_key {
            self.by_launcher
                .entry(lk.clone())
                .or_default()
                .insert(stored.child_order_key.clone());
            if !card.archived {
                self.by_launcher_active_ts
                    .entry(lk.clone())
                    .or_default()
                    .insert(stored.order_key.clone());
                let lc = self.launcher_counts.entry(lk.clone()).or_default();
                lc.total_cards += 1;
                let (running, needs_you, unread, lift_running) =
                    launcher_counter_flags(stored.eff_flags);
                if running {
                    lc.running_cards += 1;
                }
                if needs_you {
                    lc.needs_you_cards += 1;
                }
                if unread {
                    lc.unread_cards += 1;
                }
                if lift_running {
                    lc.lift_running_cards += 1;
                }
            }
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
            if card.is_root {
                counts.root_cards += 1;
                *self
                    .project_counts
                    .entry((card.machine_id.clone(), card.project_id.clone()))
                    .or_default() += 1;
            }
        }
    }

    fn unindex(&mut self, stored: &StoredCard) {
        let card = &stored.card;
        self.by_order.remove(&stored.order_key);
        remove_from_set_map(&mut self.by_machine, &card.machine_id, &stored.order_key);
        remove_from_set_map(&mut self.by_project, &card.project_id, &stored.order_key);
        if card.is_root {
            self.by_root.remove(&stored.order_key);
            remove_from_set_map(
                &mut self.by_machine_root,
                &card.machine_id,
                &stored.order_key,
            );
        }
        if stored.is_priority {
            self.by_priority.remove(&stored.order_key);
            remove_from_set_map(
                &mut self.by_machine_priority,
                &card.machine_id,
                &stored.order_key,
            );
            if card.is_root {
                self.by_root_priority.remove(&stored.order_key);
                remove_from_set_map(
                    &mut self.by_machine_root_priority,
                    &card.machine_id,
                    &stored.order_key,
                );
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
        if let Some(lk) = &card.launcher_key {
            if let Some(set) = self.by_launcher.get_mut(lk) {
                set.remove(&stored.child_order_key);
                if set.is_empty() {
                    self.by_launcher.remove(lk);
                }
            }
            if !card.archived {
                remove_from_set_map(&mut self.by_launcher_active_ts, lk, &stored.order_key);
                if let Some(lc) = self.launcher_counts.get_mut(lk) {
                    lc.total_cards = lc.total_cards.saturating_sub(1);
                    let (running, needs_you, unread, lift_running) =
                        launcher_counter_flags(stored.eff_flags);
                    if running {
                        lc.running_cards = lc.running_cards.saturating_sub(1);
                    }
                    if needs_you {
                        lc.needs_you_cards = lc.needs_you_cards.saturating_sub(1);
                    }
                    if unread {
                        lc.unread_cards = lc.unread_cards.saturating_sub(1);
                    }
                    if lift_running {
                        lc.lift_running_cards = lc.lift_running_cards.saturating_sub(1);
                    }
                    if lc.total_cards == 0 {
                        self.launcher_counts.remove(lk);
                    }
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
                if card.is_root {
                    counts.root_cards = counts.root_cards.saturating_sub(1);
                    let pk = (card.machine_id.clone(), card.project_id.clone());
                    if let Some(rc) = self.project_counts.get_mut(&pk) {
                        *rc = rc.saturating_sub(1);
                        if *rc == 0 {
                            self.project_counts.remove(&pk);
                        }
                    }
                }
            }
            if counts.total_cards == 0 && counts.archived_cards == 0 {
                self.machine_counts.remove(&card.machine_id);
            }
        }
    }
}

fn remove_from_set_map<T: Ord>(map: &mut BTreeMap<String, BTreeSet<T>>, key: &str, value: &T) {
    if let Some(set) = map.get_mut(key) {
        set.remove(value);
        if set.is_empty() {
            map.remove(key);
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
    if let Some(launcher_key) = filter.launcher_key.as_deref()
        && card.launcher_key.as_deref() != Some(launcher_key)
    {
        return false;
    }
    if let Some(root_only) = filter.root_only
        && card.is_root != root_only
    {
        return false;
    }
    if let Some(priority_only) = filter.priority_only
        && stored.is_priority != priority_only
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
