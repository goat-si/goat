//! The incremental child-card and follower indexes (`goat2_client_core::CardIndexes`, P12-7) for Swift and Kotlin, in
//! the same library as the engine. One object per host connection, safe to share across threads: every call runs
//! under one lock, and a panic inside a call leaves the indexes refused (`ClientCoreError::Poisoned`; build new ones and
//! record the cards again) instead of half-updated.
//!
//! The records are the core's own types re-declared for UniFFI (`#[uniffi::remote]`), as in `types.rs`: a field
//! change in the core fails this build.

use crate::error::ClientCoreError;
use crate::shell_store_ffi::{
    FfiCacheShellCardKey, FfiCardQueryCursor, FfiCardQueryFilter, FfiShellCardRecord,
    FfiShellCardsPage, FfiShellSummary,
};
use goat2_client_core::{
    CardIndexes as CoreCardIndexes, CardQueryCursor, CardQueryFilter, ChildCard, ChildCardsPage,
    ChildCardsSummary, FollowedThread, FollowedThreadKey, HeldCard, IndexNotifications, IndexSizes,
    LaunchedBy, NodeCardCount, ShellCardKey,
};
use std::sync::{Arc, Mutex};

#[uniffi::remote(Record)]
pub struct LaunchedBy {
    pub thread_id: String,
    pub environment_id: Option<String>,
    pub via: Option<String>,
    pub kind: Option<String>,
}

#[uniffi::remote(Record)]
pub struct ChildCard {
    pub id: String,
    pub node_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub launched_by: Option<LaunchedBy>,
    pub title: String,
    pub status: String,
    pub active_run_id: Option<String>,
    pub active_run_started_at: Option<String>,
    pub latest_run_completed_at: Option<String>,
    pub latest_run_outcome: Option<String>,
    pub latest_answer_excerpt: String,
    pub archived_at: Option<String>,
    pub fenced: bool,
    pub needs_you_kind: Option<String>,
    pub open_asks: u32,
    pub provider_instance_id: String,
    pub model: String,
}

#[uniffi::remote(Record)]
pub struct HeldCard {
    pub rev: u64,
    pub card: ChildCard,
}

#[uniffi::remote(Record)]
pub struct ChildCardsSummary {
    pub total: u64,
    pub running: u64,
    pub waiting: u64,
    pub failed: u64,
    pub done: u64,
    pub latest_activity_at: Option<String>,
}

#[uniffi::remote(Record)]
pub struct ChildCardsPage {
    pub cards: Vec<HeldCard>,
    pub next_cursor: Option<u64>,
    pub total: u64,
}

#[uniffi::remote(Record)]
pub struct FollowedThreadKey {
    pub environment_id: String,
    pub thread_id: String,
}

#[uniffi::remote(Record)]
pub struct FollowedThread {
    pub environment_id: String,
    pub thread_id: String,
    pub task_id: String,
    pub done_means: Option<String>,
    pub status: Option<String>,
    pub pull_request: Option<String>,
}

#[uniffi::remote(Record)]
pub struct IndexNotifications {
    pub child_lists: Vec<String>,
    pub bots: Vec<String>,
    pub followed_threads: Vec<FollowedThreadKey>,
}

#[uniffi::remote(Record)]
pub struct NodeCardCount {
    pub node_id: String,
    pub cards: u64,
}

#[uniffi::remote(Record)]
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

/// The child-card and follower indexes of one host connection (see the core's `CardIndexes` for what each call tells).
#[derive(uniffi::Object)]
pub struct CardIndexes {
    inner: Mutex<CoreCardIndexes>,
}

impl std::fmt::Debug for CardIndexes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CardIndexes").finish_non_exhaustive()
    }
}

impl CardIndexes {
    pub(crate) fn with<R>(
        &self,
        call: impl FnOnce(&mut CoreCardIndexes) -> R,
    ) -> Result<R, ClientCoreError> {
        let mut inner = self.inner.lock().map_err(|_| ClientCoreError::Poisoned)?;
        Ok(call(&mut inner))
    }

    pub(crate) fn with_core<R>(
        &self,
        call: impl FnOnce(&CoreCardIndexes) -> R,
    ) -> Result<R, ClientCoreError> {
        let inner = self.inner.lock().map_err(|_| ClientCoreError::Poisoned)?;
        Ok(call(&inner))
    }
}

#[uniffi::export]
impl CardIndexes {
    /// Empty indexes for a connection to the host with node id `host_node_id` (when known).
    #[uniffi::constructor]
    pub fn new(host_node_id: Option<String>) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(CoreCardIndexes::new(host_node_id.as_deref())),
        })
    }

    /// The host's environment id (trimmed), as last set.
    pub fn environment_id(&self) -> Result<Option<String>, ClientCoreError> {
        self.with(|indexes| indexes.environment_id().map(str::to_owned))
    }

    /// Records the host's environment id from `phone_hello`.
    pub fn set_environment_id(
        &self,
        environment_id: Option<String>,
    ) -> Result<IndexNotifications, ClientCoreError> {
        self.with(|indexes| indexes.set_environment_id(environment_id.as_deref()))
    }

    /// Records cards in order: a held key is replaced, a new key goes to the end.
    pub fn record_cards(
        &self,
        cards: Vec<ChildCard>,
    ) -> Result<IndexNotifications, ClientCoreError> {
        self.with(|indexes| indexes.record_cards(cards))
    }

    /// Forgets the card `thread_id` on machine `node_id`.
    pub fn remove_card(
        &self,
        thread_id: String,
        node_id: Option<String>,
    ) -> Result<IndexNotifications, ClientCoreError> {
        self.with(|indexes| indexes.remove_card(&thread_id, node_id.as_deref()))
    }

    /// Forgets every card.
    pub fn clear_cards(&self) -> Result<IndexNotifications, ClientCoreError> {
        self.with(CoreCardIndexes::clear_cards)
    }

    /// Memory pressure: releases the indexes' spare capacity. Nothing held or pending changes.
    pub fn trim_memory(&self) -> Result<(), ClientCoreError> {
        self.with(CoreCardIndexes::shrink_to_fit)
    }

    /// Delta-upserts shell cards into the secondary indexed view; identical cards are skipped.
    /// Returns how many cards were inserted or modified.
    pub fn upsert_shell_cards(
        &self,
        cards: Vec<FfiShellCardRecord>,
    ) -> Result<u64, ClientCoreError> {
        let core_cards = cards.into_iter().map(Into::into).collect();
        self.with(|indexes| indexes.upsert_shell_cards(core_cards))
    }

    /// Cursor-paged indexed query over held shell cards, sorted deterministically by
    /// `updated_at_ms DESC, thread_id ASC, machine_id ASC`.
    pub fn query_cards(
        &self,
        filter: FfiCardQueryFilter,
        cursor: Option<FfiCardQueryCursor>,
        limit: u32,
    ) -> Result<FfiShellCardsPage, ClientCoreError> {
        let core_filter = CardQueryFilter::from(&filter);
        let core_cursor = cursor.as_ref().map(CardQueryCursor::from);
        self.with(|indexes| {
            FfiShellCardsPage::from(indexes.query_cards(&core_filter, core_cursor.as_ref(), limit))
        })
    }

    /// Global, per-machine, per-launcher, and per-project shell card counts in
    /// O(machines + launchers + projects).
    pub fn shell_summary(&self) -> Result<FfiShellSummary, ClientCoreError> {
        self.with(|indexes| FfiShellSummary::from(indexes.shell_summary()))
    }

    /// Batched primary-key lookup of held shell cards by `(machine_id, thread_id)` in O(K log N).
    pub fn get_shell_cards(
        &self,
        keys: Vec<FfiCacheShellCardKey>,
    ) -> Result<Vec<FfiShellCardRecord>, ClientCoreError> {
        let core_keys: Vec<ShellCardKey> = keys.into_iter().map(Into::into).collect();
        self.with(|indexes| {
            indexes
                .get_shell_cards(&core_keys)
                .into_iter()
                .map(FfiShellCardRecord::from)
                .collect()
        })
    }

    /// The card `thread_id` on machine `node_id`.
    pub fn card(
        &self,
        thread_id: String,
        node_id: Option<String>,
    ) -> Result<Option<HeldCard>, ClientCoreError> {
        self.with(|indexes| indexes.card(&thread_id, node_id.as_deref()))
    }

    /// How many cards are held.
    pub fn card_count(&self) -> Result<u64, ClientCoreError> {
        self.with(|indexes| indexes.card_count())
    }

    /// `bot_id` follows the row's thread for the row's task.
    pub fn follow_thread(
        &self,
        bot_id: String,
        row: FollowedThread,
    ) -> Result<IndexNotifications, ClientCoreError> {
        self.with(|indexes| indexes.follow_thread(&bot_id, row))
    }

    /// The threads `bot_id` follows, in the host's order.
    pub fn followed_threads(&self, bot_id: String) -> Result<Vec<FollowedThread>, ClientCoreError> {
        self.with(|indexes| indexes.followed_threads(&bot_id))
    }

    /// Every key told since the last drain, each once: one UI frame's worth of re-reads.
    pub fn drain_notifications(&self) -> Result<IndexNotifications, ClientCoreError> {
        self.with(CoreCardIndexes::drain_notifications)
    }

    /// How many times a card was placed since these indexes were made.
    pub fn placements(&self) -> Result<u64, ClientCoreError> {
        self.with(|indexes| indexes.placements())
    }

    /// The index sizes.
    pub fn inspect(&self) -> Result<IndexSizes, ClientCoreError> {
        self.with(|indexes| indexes.inspect())
    }
}

/// Not called by an app today, so not exported.
impl CardIndexes {
    /// The children listed under `parent_thread_id` (any encoding of a remote id), in card-map order.
    pub fn child_cards(&self, parent_thread_id: String) -> Result<Vec<HeldCard>, ClientCoreError> {
        self.with(|indexes| indexes.child_cards(&parent_thread_id))
    }

    /// How many children `parent_thread_id` lists, by work status, and their newest activity. Copies no card: use it
    /// for a collapsed group header instead of `child_cards`.
    pub fn child_cards_summary(
        &self,
        parent_thread_id: String,
    ) -> Result<ChildCardsSummary, ClientCoreError> {
        self.with(|indexes| indexes.child_cards_summary(&parent_thread_id))
    }

    /// Up to `limit` (1..=256) children of `parent_thread_id` after `after` (`None`: from the start), in `child_cards`
    /// order. Pass the page's `next_cursor` back as `after` until it is `None`. Only the page crosses the FFI.
    pub fn child_cards_page(
        &self,
        parent_thread_id: String,
        after: Option<u64>,
        limit: u32,
    ) -> Result<ChildCardsPage, ClientCoreError> {
        self.with(|indexes| indexes.child_cards_page(&parent_thread_id, after, limit))
    }

    /// Removes shell cards by `(machine_id, thread_id)`. Returns how many cards were removed.
    pub fn remove_shell_cards(
        &self,
        keys: Vec<FfiCacheShellCardKey>,
    ) -> Result<u64, ClientCoreError> {
        let core_keys: Vec<ShellCardKey> = keys.into_iter().map(Into::into).collect();
        self.with(|indexes| indexes.remove_shell_cards(&core_keys))
    }

    /// Removes every shell card from the secondary indexed view.
    pub fn clear_shell_cards(&self) -> Result<(), ClientCoreError> {
        self.with(CoreCardIndexes::clear_shell_cards)
    }

    /// Every held card, in card-map order.
    pub fn held_cards(&self) -> Result<Vec<HeldCard>, ClientCoreError> {
        self.with(|indexes| indexes.held_cards())
    }

    /// Sets the followed threads of `bot_id` to `rows` (kept whole and in order).
    pub fn replace_followed_threads(
        &self,
        bot_id: String,
        rows: Vec<FollowedThread>,
    ) -> Result<IndexNotifications, ClientCoreError> {
        self.with(|indexes| indexes.replace_followed_threads(&bot_id, rows))
    }

    /// `bot_id` stops following thread `thread_id` of environment `environment_id`, for every task.
    pub fn unfollow_thread(
        &self,
        bot_id: String,
        environment_id: String,
        thread_id: String,
    ) -> Result<IndexNotifications, ClientCoreError> {
        self.with(|indexes| indexes.unfollow_thread(&bot_id, &environment_id, &thread_id))
    }

    /// `bot_id` follows nothing any more.
    pub fn forget_bot(&self, bot_id: String) -> Result<IndexNotifications, ClientCoreError> {
        self.with(|indexes| indexes.forget_bot(&bot_id))
    }

    /// Forgets every follow (account switch).
    pub fn clear_follows(&self) -> Result<IndexNotifications, ClientCoreError> {
        self.with(CoreCardIndexes::clear_follows)
    }

    /// The bots following thread `thread_id` of environment `environment_id`, sorted.
    pub fn thread_followers(
        &self,
        environment_id: String,
        thread_id: String,
    ) -> Result<Vec<String>, ClientCoreError> {
        self.with(|indexes| indexes.thread_followers(&environment_id, &thread_id))
    }

    /// True when told keys wait for `drain_notifications`.
    pub fn has_pending_notifications(&self) -> Result<bool, ClientCoreError> {
        self.with(|indexes| indexes.has_pending_notifications())
    }
}

/// The child-list key a reader's parent thread id names (its one canonical encoding), as `IndexNotifications`
/// reports lists.
#[uniffi::export]
pub fn child_list_key(parent_thread_id: String) -> String {
    goat2_client_core::indexes::child_list_key(&parent_thread_id)
}
