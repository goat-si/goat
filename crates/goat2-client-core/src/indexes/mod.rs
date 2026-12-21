//! Incremental card indexes: each parent's child-card list, kept card by card, and which bots follow which threads.
//!
//! A port of the child-card indexes in `packages/client-runtime/src/goat2/threadRegistry.ts` (P12-4, #5461), kept equal by
//! shared golden vectors (`tests/fixtures/card-indexes.json`, written and checked by
//! `packages/client-runtime/src/goat2/threadRegistryGolden.test.ts` and replayed by `tests/indexes_parity.rs`):
//!
//! | index | maps |
//! |---|---|
//! | cardsByKey | [CardKey] -> held card, its arrival ordinal and instance revision |
//! | parentsByChild | [CardKey] -> the canonical child-list key it is listed under (at most one) |
//! | childrenByParent | child-list key -> members in arrival order |
//! | launcherOwners | where launcher threads live (`makeLauncherOwnerIndex`) |
//! | nodeCardCounts | remote node id -> held cards (a machine's first or last card changes who owns its launches) |
//! | delegatedChildrenByLauncher | launcher thread id -> delegated cards that name a launcher machine |
//! | delegatedChildrenByEnv | trimmed launcher machine -> the same cards |
//! | followedByBot / followersByThread | bot id -> followed threads; followed thread -> bot ids ([FollowedThread]) |
//!
//! A card is listed under its parent (`parent.threadId` on the card's machine) or, for a parentless `delegate_task`
//! launch, under its launcher on the machine that owns the launcher (unknown owner: listed nowhere; the owner machine's
//! card with the launcher's own id is never its own child). Child-list keys are canonical: a reader names a list with
//! [child_list_key], so every encoding of a remote id reads and is told as one list.
//!
//! Every change touches only the cards it concerns: a card update re-places that card; an arrival or removal also
//! re-places the delegated cards naming its thread id and, when it is a machine's first or last card, those naming
//! that machine; an environment id change re-places every delegated card that names a launcher machine.
//!
//! Each mutating call returns the keys it told, exactly the keys TypeScript tells (before listener filtering): a list
//! whose members moved, or whose member's row view changed (`childCardViewEqual`; a running child's excerpt-only tick
//! is silent, though the list then holds the newer card). A list that ends the call with the members it started with
//! is not told. JavaScript compares members by object identity; here every recorded card gets a new instance
//! revision ([HeldCard::rev]) and members are compared by revision, which matches a client that decodes a new object
//! for every card it records. The told keys also collect into a pending set that [CardIndexes::drain_notifications]
//! hands out once per UI frame, so a burst of child ticks costs one parent notification.
//!
//! Plain data and pure functions: ordered maps only, no clocks, I/O, threads or async.

mod card;
mod follows;
mod launcher;
mod remote_id;
mod shell;

pub use card::{CardKey, ChildCard, LaunchedBy};
pub use follows::{FollowedThread, FollowedThreadKey};
pub use launcher::LOCAL_LAUNCHER_ENVIRONMENT_ID;
pub use remote_id::{
    REMOTE_MACHINE_ID_PREFIX, RemoteThreadId, child_list_key, decode_remote_machine_thread_id,
    decode_uri_component, encode_remote_machine_thread_id, encode_uri_component, js_trim,
};
pub use shell::{
    CardQueryCursor, CardQueryFilter, LauncherCardSummary, MAX_SHELL_CARDS_PAGE,
    MachineCardSummary, PRIORITY_FLAG_ACTIVE_OVERRIDE, PRIORITY_FLAG_NEEDS_YOU,
    PRIORITY_FLAG_PINNED, PRIORITY_FLAG_PROVIDER_WAIT, PRIORITY_FLAG_REMOTE_DELEGATED,
    PRIORITY_FLAG_RUNNING, PRIORITY_FLAG_UNREAD, PRIORITY_FLAG_WOKE, PRIORITY_RESCUE_MASK,
    ProjectRootSummary, ResolvedCardMetadata, ShellCardKey, ShellCardRecord, ShellCardsPage,
    ShellSummary, card_child_sort_rank, card_is_priority, effective_priority_flags,
};

use card::{delegated_launch, launcher_dependency, view_equal};
use follows::{FollowTold, Follows};
use launcher::{LauncherOwners, Owner, normalize_environment_id};
use remote_id::{child_list_key_of, trimmed_non_empty};
use shell::ShellCardIndex;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;

/// Most cards one `child_cards_page` call returns.
pub const MAX_CHILD_CARDS_PAGE: u32 = 256;

/// A parent's child list at a glance, counted without copying a card (`CardIndexes::child_cards_summary`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChildCardsSummary {
    /// Children listed under the parent.
    pub total: u64,
    /// Children by work status, as their rows show it (`card_work_status`).
    pub running: u64,
    pub waiting: u64,
    pub failed: u64,
    pub done: u64,
    /// The newest `active_run_started_at` or `latest_run_completed_at` among the children, as the host wrote it.
    /// Both are RFC 3339 UTC timestamps; they are compared by time (`2026-12-18T10:00:00Z` is older than
    /// `2026-12-18T10:00:00.5Z`, which a plain string comparison gets wrong).
    pub latest_activity_at: Option<String>,
}

/// The order key of an RFC 3339 UTC timestamp: the whole seconds and the fraction padded to nanoseconds, so
/// timestamps with and without a fraction compare by time.
fn utc_order_key(at: &str) -> (&str, u32) {
    let trimmed = at.strip_suffix('Z').unwrap_or(at);
    match trimmed.split_once('.') {
        Some((seconds, fraction))
            if !fraction.is_empty() && fraction.bytes().all(|b| b.is_ascii_digit()) =>
        {
            let digits = &fraction[..fraction.len().min(9)];
            let nanos = digits.parse::<u32>().unwrap_or(0) * 10u32.pow(9 - digits.len() as u32);
            (seconds, nanos)
        }
        _ => (trimmed, 0),
    }
}

/// One page of a parent's children, in the same order as `child_cards` (`CardIndexes::child_cards_page`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChildCardsPage {
    pub cards: Vec<HeldCard>,
    /// Pass it back as `after` for the next page; `None` once this page reached the end of the list. It is the
    /// list position of the last card returned, so cards removed between two calls never shift a page (they are
    /// simply not returned) and a new card arrives after it. A card moved into the list keeps the position it had in
    /// the card map, which may be before the cursor: when `IndexNotifications::child_lists` names the list, read it
    /// again from the start.
    pub next_cursor: Option<u64>,
    /// Children listed under the parent now.
    pub total: u64,
}

/// A held card with the instance revision it was recorded under (a new one for every recorded card).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldCard {
    pub rev: u64,
    pub card: ChildCard,
}

/// The keys a change told, each sorted and listed once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexNotifications {
    /// Canonical child-list keys ([child_list_key]).
    pub child_lists: Vec<String>,
    /// Bots whose followed threads changed.
    pub bots: Vec<String>,
    /// Threads whose followers changed.
    pub followed_threads: Vec<FollowedThreadKey>,
}

impl IndexNotifications {
    pub fn is_empty(&self) -> bool {
        self.child_lists.is_empty() && self.bots.is_empty() && self.followed_threads.is_empty()
    }
}

/// Held cards of one remote machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeCardCount {
    pub node_id: String,
    pub cards: u64,
}

/// Index sizes, for tests that compare an incrementally kept index with one rebuilt from its cards
/// (`inspectGoat2ChildCardIndex`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexSizes {
    pub cards: u64,
    pub placed: u64,
    pub parents: u64,
    pub members: u64,
    pub node_card_counts: Vec<NodeCardCount>,
    pub delegated_by_launcher: u64,
    pub delegated_by_env: u64,
    pub following_bots: u64,
    pub followed_rows: u64,
    pub followed_threads: u64,
    pub followers: u64,
}

#[derive(Clone, Debug)]
struct Held {
    card: ChildCard,
    rev: u64,
    order: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Member {
    key: CardKey,
    rev: u64,
}

/// One child list's members by arrival ordinal.
type Members = BTreeMap<u64, Member>;

/// The lists one call told, and each one's members before the call first touched it (`ChildListChanges`).
#[derive(Debug, Default)]
struct ChildListChanges {
    told: BTreeSet<String>,
    before: BTreeMap<String, Option<Members>>,
}

/// What the card being placed was before this placement. Every recorded card has a new revision, so a replaced card
/// is never the one it replaces (TypeScript also skips a caller recording the very same object again; a client that
/// decodes each card it records never does).
#[derive(Clone, Copy)]
enum Previous<'a> {
    /// A new key.
    Arrival,
    /// The same card object, placed again because other cards changed who owns its launcher.
    Unchanged,
    /// The card it replaces.
    Card(&'a ChildCard),
}

/// Two member snapshots hold the same cards (`sameMembers`): the same revisions under the same keys; none and an
/// empty list are the same.
fn same_members(a: Option<&Members>, b: Option<&Members>) -> bool {
    let empty = |m: Option<&Members>| m.is_none_or(BTreeMap::is_empty);
    a == b || (empty(a) && empty(b))
}

/// The machine holding a delegated card's launcher (`delegatedLauncherOwner`): a launch without a launcher machine is this
/// host's, as older hosts leave it out for their own launches.
fn delegated_owner(owners: &LauncherOwners, launcher: &LaunchedBy) -> Owner {
    if trimmed_non_empty(launcher.environment_id.as_deref()).is_none() {
        return Owner::Host;
    }
    owners.owner_of(
        &launcher.thread_id,
        launcher.environment_id.as_deref(),
        None,
    )
}

/// The child list a held card belongs in (`childListOf`), or `None` when it is in none.
fn child_list_of(owners: &LauncherOwners, card: &ChildCard) -> Option<String> {
    let node = card.node_id.as_deref();
    if let Some(parent) = &card.parent_thread_id {
        return child_list_key_of(node, parent);
    }
    let launcher = delegated_launch(card)?;
    let owner = delegated_owner(owners, launcher);
    let owner_node = owner.node()?;
    // The launcher's own card on its machine is never its own child.
    if node == owner_node && card.id == launcher.thread_id {
        return None;
    }
    child_list_key_of(owner_node, &launcher.thread_id)
}

/// The children of `parent_thread_id` among `cards` (held under distinct keys, in card-map order), by a full scan
/// (`selectGoat2ChildCards`): the reference [CardIndexes::child_cards] answers incrementally, and the read for a one-off card
/// set. `environment_id` is compared as given, like the TypeScript function.
pub fn select_child_cards<'a>(
    cards: &'a [ChildCard],
    parent_thread_id: &str,
    host_node_id: Option<&str>,
    environment_id: Option<&str>,
) -> Vec<&'a ChildCard> {
    let remote = decode_remote_machine_thread_id(parent_thread_id);
    let (raw_parent_id, parent_node) = match &remote {
        Some(remote) => (remote.thread_id.as_str(), Some(remote.node_id.as_str())),
        None => (parent_thread_id, None),
    };
    let keys: Vec<CardKey> = cards.iter().map(CardKey::of).collect();
    let owners = LauncherOwners::over(
        host_node_id.map(str::to_owned),
        environment_id.map(str::to_owned),
        &keys,
    );
    let mut result = Vec::new();
    for card in cards {
        let node = card.node_id.as_deref();
        if card.parent_thread_id.as_deref() == Some(raw_parent_id) && node == parent_node {
            result.push(card);
            continue;
        }
        if let Some(launcher) = delegated_launch(card) {
            let owned_by_parent = delegated_owner(&owners, launcher).node() == Some(parent_node);
            let is_launcher = node == parent_node && card.id == raw_parent_id;
            if launcher.thread_id == raw_parent_id && owned_by_parent && !is_launcher {
                result.push(card);
            }
        }
    }
    result
}

/// The child-card and follower indexes of one connection.
#[derive(Clone, Debug)]
pub struct CardIndexes {
    host_node_id: Option<String>,
    environment_id: Option<String>,
    cards: BTreeMap<CardKey, Held>,
    next_order: u64,
    next_rev: u64,
    owners: LauncherOwners,
    parents_by_child: BTreeMap<CardKey, (String, u64)>,
    children_by_parent: BTreeMap<String, Members>,
    node_card_counts: BTreeMap<String, u64>,
    delegated_by_launcher: BTreeMap<String, BTreeSet<CardKey>>,
    delegated_by_env: BTreeMap<String, BTreeSet<CardKey>>,
    follows: Follows,
    shell_cards: ShellCardIndex,
    pending_child_lists: BTreeSet<String>,
    /// Each list's members when the frame (the calls since the last drain) first touched it.
    frame_before: BTreeMap<String, Option<Members>>,
    pending_bots: BTreeSet<String>,
    pending_threads: BTreeSet<FollowedThreadKey>,
    placements: u64,
}

impl Default for CardIndexes {
    fn default() -> Self {
        Self::new(None)
    }
}

impl CardIndexes {
    /// Empty indexes for a connection to the host with node id `host_node_id` (when known).
    pub fn new(host_node_id: Option<&str>) -> Self {
        let host_node_id = host_node_id.map(str::to_owned);
        Self {
            owners: LauncherOwners::new(host_node_id.clone(), None),
            host_node_id,
            environment_id: None,
            cards: BTreeMap::new(),
            next_order: 0,
            next_rev: 0,
            parents_by_child: BTreeMap::new(),
            children_by_parent: BTreeMap::new(),
            node_card_counts: BTreeMap::new(),
            delegated_by_launcher: BTreeMap::new(),
            delegated_by_env: BTreeMap::new(),
            follows: Follows::default(),
            shell_cards: ShellCardIndex::default(),
            pending_child_lists: BTreeSet::new(),
            frame_before: BTreeMap::new(),
            pending_bots: BTreeSet::new(),
            pending_threads: BTreeSet::new(),
            placements: 0,
        }
    }

    /// The host's environment id (trimmed), as last set.
    pub fn environment_id(&self) -> Option<&str> {
        self.environment_id.as_deref()
    }

    /// Records the host's environment id from `phone_hello` (`recordGoat2EnvironmentId`): which launches are this host's own
    /// depends on it, so every delegated card that names a launcher machine is placed again.
    pub fn set_environment_id(&mut self, environment_id: Option<&str>) -> IndexNotifications {
        let normalized = normalize_environment_id(environment_id);
        if normalized == self.environment_id {
            return IndexNotifications::default();
        }
        self.environment_id = normalized.clone();
        self.owners.set_environment_id(normalized);
        let delegated: BTreeSet<CardKey> = self
            .delegated_by_launcher
            .values()
            .flat_map(|keys| keys.iter().cloned())
            .collect();
        let mut changes = ChildListChanges::default();
        for key in &delegated {
            self.place_again(key, &mut changes);
        }
        self.finish(changes)
    }

    /// Records cards in order (`recordGoat2ThreadCards`): a held key is replaced, a new key goes to the end.
    pub fn record_cards(&mut self, cards: Vec<ChildCard>) -> IndexNotifications {
        let mut changes = ChildListChanges::default();
        for card in cards {
            let key = CardKey::of(&card);
            self.next_rev += 1;
            let rev = self.next_rev;
            let order = match self.cards.get(&key) {
                Some(held) => held.order,
                None => {
                    self.next_order += 1;
                    self.next_order - 1
                }
            };
            let dependency = launcher_dependency(&card).map(|(l, e)| (l.to_owned(), e.to_owned()));
            let previous = self.cards.insert(key.clone(), Held { card, rev, order });
            let mut flipped_node = None;
            match &previous {
                None => {
                    // Index the arrival before anything asks who owns a launcher.
                    self.owners.add(&key);
                    if let Some(node) = &key.node_id {
                        let held = self.node_card_counts.entry(node.clone()).or_default();
                        *held += 1;
                        if *held == 1 {
                            flipped_node = Some(node.clone());
                        }
                    }
                }
                Some(previous) => self.unindex_dependency(&key, &previous.card),
            }
            if let Some((launcher_id, env)) = dependency {
                Self::add_to(&mut self.delegated_by_launcher, launcher_id, &key);
                Self::add_to(&mut self.delegated_by_env, env, &key);
            }
            let placed_as = match &previous {
                None => Previous::Arrival,
                Some(previous) => Previous::Card(&previous.card),
            };
            self.place(&key, placed_as, &mut changes);
            // The same key keeps its id and machine, so only an arrival changes who owns other cards' launchers.
            if previous.is_none() {
                self.place_launches_again(&key.thread_id, flipped_node.as_deref(), &mut changes);
            }
        }
        self.finish(changes)
    }

    /// Forgets the card `thread_id` on machine `node_id` (`removeGoat2ThreadCard`).
    pub fn remove_card(&mut self, thread_id: &str, node_id: Option<&str>) -> IndexNotifications {
        let key = CardKey::new(thread_id, node_id);
        let Some(previous) = self.cards.remove(&key) else {
            return IndexNotifications::default();
        };
        self.owners.remove(&key);
        let mut flipped_node = None;
        if let Some(node) = &key.node_id
            && let Some(held) = self.node_card_counts.get_mut(node)
        {
            *held -= 1;
            if *held == 0 {
                self.node_card_counts.remove(node);
                flipped_node = Some(node.clone());
            }
        }
        self.unindex_dependency(&key, &previous.card);
        let mut changes = ChildListChanges::default();
        if let Some((from, _)) = self.parents_by_child.get(&key).cloned() {
            self.detach(&from, &key, &mut changes);
        }
        self.place_launches_again(&previous.card.id, flipped_node.as_deref(), &mut changes);
        self.finish(changes)
    }

    /// Forgets every child-card entry (`clearGoat2ThreadCards`): every non-empty child list is told.
    /// Does not clear the separate shell-card query index (use `clear_shell_cards` for that).
    pub fn clear_cards(&mut self) -> IndexNotifications {
        if self.cards.is_empty() {
            return IndexNotifications::default();
        }
        for (list, members) in &self.children_by_parent {
            self.frame_before
                .entry(list.clone())
                .or_insert_with(|| Some(members.clone()));
        }
        let told: BTreeSet<String> = std::mem::take(&mut self.children_by_parent)
            .into_keys()
            .collect();
        self.cards.clear();
        self.parents_by_child.clear();
        self.node_card_counts.clear();
        self.delegated_by_launcher.clear();
        self.delegated_by_env.clear();
        self.owners = LauncherOwners::new(self.host_node_id.clone(), self.environment_id.clone());
        self.pending_child_lists.extend(told.iter().cloned());
        IndexNotifications {
            child_lists: told.into_iter().collect(),
            ..IndexNotifications::default()
        }
    }

    /// The children listed under `parent_thread_id` (any encoding of a remote id), in card-map order
    /// (`getGoat2ChildCards`). Costs the list's own members only.
    pub fn child_cards(&self, parent_thread_id: &str) -> Vec<HeldCard> {
        let key = child_list_key(parent_thread_id);
        let Some(members) = self.children_by_parent.get(&key) else {
            return Vec::new();
        };
        members
            .values()
            .filter_map(|member| self.held(&member.key))
            .collect()
    }

    /// Counts of the children listed under `parent_thread_id` (any encoding of a remote id) and their newest
    /// activity, read in place: no card is copied, whatever the list's size.
    pub fn child_cards_summary(&self, parent_thread_id: &str) -> ChildCardsSummary {
        let mut summary = ChildCardsSummary::default();
        let key = child_list_key(parent_thread_id);
        let Some(members) = self.children_by_parent.get(&key) else {
            return summary;
        };
        let mut latest: Option<&str> = None;
        for held in members.values().filter_map(|m| self.cards.get(&m.key)) {
            let card = &held.card;
            summary.total += 1;
            match crate::projection::card_work_status(card) {
                crate::projection::WorkStatus::Running => summary.running += 1,
                crate::projection::WorkStatus::Waiting => summary.waiting += 1,
                crate::projection::WorkStatus::Failed => summary.failed += 1,
                crate::projection::WorkStatus::Done => summary.done += 1,
            }
            for at in [&card.active_run_started_at, &card.latest_run_completed_at]
                .into_iter()
                .flatten()
            {
                if latest.is_none_or(|newest| utc_order_key(at) > utc_order_key(newest)) {
                    latest = Some(at);
                }
            }
        }
        summary.latest_activity_at = latest.map(str::to_owned);
        summary
    }

    /// Up to `limit` (1..=[MAX_CHILD_CARDS_PAGE]) children listed under `parent_thread_id` after the cursor `after`
    /// (`None`: from the start), in `child_cards` order. Copies only the cards it returns.
    pub fn child_cards_page(
        &self,
        parent_thread_id: &str,
        after: Option<u64>,
        limit: u32,
    ) -> ChildCardsPage {
        let key = child_list_key(parent_thread_id);
        let Some(members) = self.children_by_parent.get(&key) else {
            return ChildCardsPage::default();
        };
        let limit = limit.clamp(1, MAX_CHILD_CARDS_PAGE) as usize;
        let from = after.map_or(Bound::Unbounded, Bound::Excluded);
        let mut range = members.range((from, Bound::Unbounded));
        let mut cards = Vec::with_capacity(limit.min(members.len()));
        let mut last = None;
        for (order, member) in range.by_ref() {
            last = Some(*order);
            if let Some(held) = self.held(&member.key) {
                cards.push(held);
                if cards.len() == limit {
                    break;
                }
            }
        }
        let more = range.next().is_some();
        ChildCardsPage {
            cards,
            next_cursor: if more { last } else { None },
            total: members.len() as u64,
        }
    }

    /// Memory pressure: releases the spare capacity of the follow lists and shell card index. The child-list
    /// indexes are ordered maps, which hold no spare capacity. Nothing held or pending changes.
    pub fn shrink_to_fit(&mut self) {
        self.follows.shrink_to_fit();
        self.shell_cards.shrink_to_fit();
    }

    /// Delta-upserts shell cards into the secondary indexed view; identical cards are skipped.
    /// Returns how many cards were inserted or modified.
    pub fn upsert_shell_cards(&mut self, cards: Vec<ShellCardRecord>) -> u64 {
        self.shell_cards.upsert_cards(cards)
    }

    /// Removes shell cards by `(machine_id, thread_id)`. Returns how many cards were removed.
    pub fn remove_shell_cards(&mut self, keys: &[ShellCardKey]) -> u64 {
        self.shell_cards.remove_cards(keys)
    }

    /// Removes every shell card from the secondary indexed view.
    pub fn clear_shell_cards(&mut self) {
        self.shell_cards.clear();
    }

    /// Cursor-paged indexed query over held shell cards, sorted deterministically by
    /// `updated_at_ms DESC, thread_id ASC, machine_id ASC`.
    pub fn query_cards(
        &self,
        filter: &CardQueryFilter,
        cursor: Option<&CardQueryCursor>,
        limit: u32,
    ) -> ShellCardsPage {
        self.shell_cards.query_cards(filter, cursor, limit)
    }

    /// Global, per-machine, per-launcher, and per-project shell card counts in
    /// O(machines + launchers + projects).
    pub fn shell_summary(&self) -> ShellSummary {
        self.shell_cards.shell_summary()
    }

    /// Batched primary-key lookup of held shell cards by `(machine_id, thread_id)` in O(K log N).
    pub fn get_shell_cards(&self, keys: &[ShellCardKey]) -> Vec<ShellCardRecord> {
        self.shell_cards.get_cards(keys)
    }

    /// Canonical `(node_id, raw_thread_id)` metadata lookup across direct and Hub-relayed cards.
    pub fn resolve_card_metadata(
        &self,
        node_id: Option<&str>,
        raw_thread_id: &str,
        transport_env_id: Option<&str>,
        machine_names: &BTreeMap<String, String>,
    ) -> Option<ResolvedCardMetadata> {
        self.shell_cards.lookup_card_metadata(
            node_id,
            raw_thread_id,
            transport_env_id,
            machine_names,
        )
    }

    /// The card `thread_id` on machine `node_id`.
    pub fn card(&self, thread_id: &str, node_id: Option<&str>) -> Option<HeldCard> {
        self.held(&CardKey::new(thread_id, node_id))
    }

    /// Every held card, in card-map order (arrival order; a replaced card keeps its place).
    pub fn held_cards(&self) -> Vec<HeldCard> {
        let mut held: Vec<&Held> = self.cards.values().collect();
        held.sort_by_key(|held| held.order);
        held.into_iter()
            .map(|held| HeldCard {
                rev: held.rev,
                card: held.card.clone(),
            })
            .collect()
    }

    /// How many cards are held.
    pub fn card_count(&self) -> u64 {
        self.cards.len() as u64
    }

    /// Sets the followed threads of `bot_id` to `rows`, a `channel.listFollowedThreads` answer kept whole and in order.
    /// An equal list tells nothing.
    pub fn replace_followed_threads(
        &mut self,
        bot_id: &str,
        rows: Vec<FollowedThread>,
    ) -> IndexNotifications {
        let mut told = FollowTold::default();
        self.follows.replace(bot_id, rows, &mut told);
        self.finish_follows(told)
    }

    /// `bot_id` follows the row's thread for the row's task (a held row of that thread and task is updated in place).
    pub fn follow_thread(&mut self, bot_id: &str, row: FollowedThread) -> IndexNotifications {
        let mut told = FollowTold::default();
        self.follows.follow(bot_id, row, &mut told);
        self.finish_follows(told)
    }

    /// `bot_id` stops following thread `thread_id` of environment `environment_id`, for every task.
    pub fn unfollow_thread(
        &mut self,
        bot_id: &str,
        environment_id: &str,
        thread_id: &str,
    ) -> IndexNotifications {
        let mut told = FollowTold::default();
        let thread = FollowedThreadKey {
            environment_id: environment_id.to_owned(),
            thread_id: thread_id.to_owned(),
        };
        self.follows.unfollow(bot_id, &thread, &mut told);
        self.finish_follows(told)
    }

    /// `bot_id` follows nothing any more (the bot was removed): the bot and every thread it followed are told.
    pub fn forget_bot(&mut self, bot_id: &str) -> IndexNotifications {
        self.replace_followed_threads(bot_id, Vec::new())
    }

    /// Forgets every follow (account switch): every bot and followed thread held is told.
    pub fn clear_follows(&mut self) -> IndexNotifications {
        let mut told = FollowTold::default();
        self.follows.clear(&mut told);
        self.finish_follows(told)
    }

    /// The threads `bot_id` follows, in the host's order (followedByBot).
    pub fn followed_threads(&self, bot_id: &str) -> Vec<FollowedThread> {
        self.follows.followed_by(bot_id)
    }

    /// The bots following thread `thread_id` of environment `environment_id`, sorted (followersByThread).
    pub fn thread_followers(&self, environment_id: &str, thread_id: &str) -> Vec<String> {
        self.follows.followers_of(&FollowedThreadKey {
            environment_id: environment_id.to_owned(),
            thread_id: thread_id.to_owned(),
        })
    }

    /// True when told keys wait for [CardIndexes::drain_notifications]; the drain may still return nothing when every
    /// waiting child list ended the frame as it started.
    pub fn has_pending_notifications(&self) -> bool {
        !(self.pending_child_lists.is_empty()
            && self.pending_bots.is_empty()
            && self.pending_threads.is_empty())
    }

    /// Every key told since the last drain, each once: one UI frame's worth of re-reads. A child list told during the
    /// frame that ends it holding the cards it started with (a card that joined in one call and left in the next) is
    /// left out, as one call leaves out such a list; bots and followed threads are reported as told. The shell drains
    /// once per frame: the frame state (each touched list's first members, the told keys) lives until the next drain.
    /// The keys each call returns are the same keys before the frame filter, for callers and tests that act at once.
    pub fn drain_notifications(&mut self) -> IndexNotifications {
        let frame_before = std::mem::take(&mut self.frame_before);
        let child_lists = std::mem::take(&mut self.pending_child_lists)
            .into_iter()
            .filter(|list| {
                let then = frame_before.get(list).and_then(Option::as_ref);
                !same_members(then, self.children_by_parent.get(list))
            })
            .collect();
        IndexNotifications {
            child_lists,
            bots: std::mem::take(&mut self.pending_bots).into_iter().collect(),
            followed_threads: std::mem::take(&mut self.pending_threads)
                .into_iter()
                .collect(),
        }
    }

    /// How many times a card was placed (looked at) since these indexes were made: a change costs the cards it touches.
    pub fn placements(&self) -> u64 {
        self.placements
    }

    /// The index sizes.
    pub fn inspect(&self) -> IndexSizes {
        let total = |index: &BTreeMap<String, BTreeSet<CardKey>>| {
            index.values().map(|keys| keys.len() as u64).sum()
        };
        let (following_bots, followed_rows, followed_threads, followers) = self.follows.sizes();
        IndexSizes {
            cards: self.cards.len() as u64,
            placed: self.parents_by_child.len() as u64,
            parents: self.children_by_parent.len() as u64,
            members: self
                .children_by_parent
                .values()
                .map(|m| m.len() as u64)
                .sum(),
            node_card_counts: self
                .node_card_counts
                .iter()
                .map(|(node_id, cards)| NodeCardCount {
                    node_id: node_id.clone(),
                    cards: *cards,
                })
                .collect(),
            delegated_by_launcher: total(&self.delegated_by_launcher),
            delegated_by_env: total(&self.delegated_by_env),
            following_bots,
            followed_rows,
            followed_threads,
            followers,
        }
    }

    fn held(&self, key: &CardKey) -> Option<HeldCard> {
        self.cards.get(key).map(|held| HeldCard {
            rev: held.rev,
            card: held.card.clone(),
        })
    }

    fn add_to(index: &mut BTreeMap<String, BTreeSet<CardKey>>, at: String, key: &CardKey) {
        index.entry(at).or_default().insert(key.clone());
    }

    fn remove_from(index: &mut BTreeMap<String, BTreeSet<CardKey>>, at: &str, key: &CardKey) {
        if let Some(keys) = index.get_mut(at) {
            keys.remove(key);
            if keys.is_empty() {
                index.remove(at);
            }
        }
    }

    fn unindex_dependency(&mut self, key: &CardKey, card: &ChildCard) {
        if let Some((launcher_id, env)) = launcher_dependency(card) {
            Self::remove_from(&mut self.delegated_by_launcher, launcher_id, key);
            Self::remove_from(&mut self.delegated_by_env, env, key);
        }
    }

    fn touch(&self, list: &str, changes: &mut ChildListChanges) {
        if !changes.before.contains_key(list) {
            changes
                .before
                .insert(list.to_owned(), self.children_by_parent.get(list).cloned());
        }
    }

    fn detach(&mut self, list: &str, key: &CardKey, changes: &mut ChildListChanges) {
        self.touch(list, changes);
        if let Some((_, order)) = self.parents_by_child.remove(key)
            && let Some(members) = self.children_by_parent.get_mut(list)
        {
            members.remove(&order);
            if members.is_empty() {
                self.children_by_parent.remove(list);
            }
        }
        changes.told.insert(list.to_owned());
    }

    fn attach(
        &mut self,
        list: String,
        key: &CardKey,
        order: u64,
        rev: u64,
        changes: &mut ChildListChanges,
    ) {
        self.touch(&list, changes);
        self.children_by_parent
            .entry(list.clone())
            .or_default()
            .insert(
                order,
                Member {
                    key: key.clone(),
                    rev,
                },
            );
        self.parents_by_child
            .insert(key.clone(), (list.clone(), order));
        changes.told.insert(list);
    }

    /// Lists the card under `key` where it belongs now (`placeCard`). A move changes two lists (both told); staying,
    /// the list holds the newest card and is told only when what its row shows changed.
    fn place(&mut self, key: &CardKey, previous: Previous<'_>, changes: &mut ChildListChanges) {
        self.placements += 1;
        let Some(held) = self.cards.get(key) else {
            return;
        };
        let (rev, order) = (held.rev, held.order);
        let to = child_list_of(&self.owners, &held.card);
        let from = self.parents_by_child.get(key).map(|(list, _)| list.clone());
        if from != to {
            if let Some(from) = from {
                self.detach(&from, key, changes);
            }
            if let Some(to) = to {
                self.attach(to, key, order, rev, changes);
            }
            return;
        }
        let Some(to) = to else {
            return;
        };
        let replaced = match previous {
            Previous::Unchanged => return,
            Previous::Card(card) => Some(card),
            Previous::Arrival => None,
        };
        self.touch(&to, changes);
        if let Some(member) = self
            .children_by_parent
            .get_mut(&to)
            .and_then(|m| m.get_mut(&order))
        {
            member.rev = rev;
        }
        let row_changed = match (replaced, self.cards.get(key)) {
            (Some(previous), Some(held)) => !view_equal(previous, &held.card),
            _ => true,
        };
        if row_changed {
            changes.told.insert(to);
        }
    }

    /// Lists a held card again after other cards changed who owns its launcher.
    fn place_again(&mut self, key: &CardKey, changes: &mut ChildListChanges) {
        if self.cards.contains_key(key) {
            self.place(key, Previous::Unchanged, changes);
        }
    }

    /// A card with id `thread_id` arrived or left, and when `flipped_node` is set it was that machine's first or last card:
    /// the only launches whose owner can change are those naming that launcher id or that machine.
    fn place_launches_again(
        &mut self,
        thread_id: &str,
        flipped_node: Option<&str>,
        changes: &mut ChildListChanges,
    ) {
        let mut keys = self
            .delegated_by_launcher
            .get(thread_id)
            .cloned()
            .unwrap_or_default();
        if let Some(by_env) = flipped_node.and_then(|node| self.delegated_by_env.get(node)) {
            keys.extend(by_env.iter().cloned());
        }
        for key in &keys {
            self.place_again(key, changes);
        }
    }

    /// The lists whose members differ from when the call first touched them (`tellChildListReaders`).
    fn finish(&mut self, changes: ChildListChanges) -> IndexNotifications {
        let ChildListChanges { told, before } = changes;
        let child_lists: Vec<String> = told
            .into_iter()
            .filter(|list| {
                let then = before.get(list).and_then(Option::as_ref);
                !same_members(then, self.children_by_parent.get(list))
            })
            .collect();
        // The frame keeps each list's members from its first touch, told or not.
        for (list, members) in before {
            self.frame_before.entry(list).or_insert(members);
        }
        self.pending_child_lists.extend(child_lists.iter().cloned());
        IndexNotifications {
            child_lists,
            ..IndexNotifications::default()
        }
    }

    fn finish_follows(&mut self, told: FollowTold) -> IndexNotifications {
        self.pending_bots.extend(told.bots.iter().cloned());
        self.pending_threads.extend(told.threads.iter().cloned());
        IndexNotifications {
            bots: told.bots.into_iter().collect(),
            followed_threads: told.threads.into_iter().collect(),
            ..IndexNotifications::default()
        }
    }
}
