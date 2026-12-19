//! Shared UniFFI records for the unified Rust shell store (`kv_entries` + indexed `shell_cards`,
//! `query_cards`, and `shell_summary`), bridged to both `goat2-client-cache` (SQLite WAL) and
//! `goat2-client-core` (`CardIndexes`).

use goat2_client_cache as cache;
use goat2_client_core as core;

/// One bounded KV metadata entry stored in `kv_entries`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCacheKvEntry {
    pub key: String,
    pub value: Vec<u8>,
    pub version: u64,
    pub updated_at_ms: i64,
    pub expires_at_ms: Option<i64>,
}

impl From<cache::KvEntry> for FfiCacheKvEntry {
    fn from(entry: cache::KvEntry) -> Self {
        Self {
            key: entry.key,
            value: entry.value,
            version: entry.version,
            updated_at_ms: entry.updated_at_ms,
            expires_at_ms: entry.expires_at_ms,
        }
    }
}

/// Primary key of one indexed mobile shell card.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCacheShellCardKey {
    pub machine_id: String,
    pub thread_id: String,
}

impl From<FfiCacheShellCardKey> for cache::ShellCardKey {
    fn from(key: FfiCacheShellCardKey) -> Self {
        Self {
            machine_id: key.machine_id,
            thread_id: key.thread_id,
        }
    }
}

impl From<FfiCacheShellCardKey> for core::ShellCardKey {
    fn from(key: FfiCacheShellCardKey) -> Self {
        Self {
            machine_id: key.machine_id,
            thread_id: key.thread_id,
        }
    }
}

/// One indexed mobile shell card record.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiShellCardRecord {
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

impl From<FfiShellCardRecord> for cache::ShellCardRecord {
    fn from(card: FfiShellCardRecord) -> Self {
        Self {
            machine_id: card.machine_id,
            thread_id: card.thread_id,
            project_id: card.project_id,
            parent_thread_id: card.parent_thread_id,
            title: card.title,
            status: card.status,
            running: card.running,
            needs_you: card.needs_you,
            archived: card.archived,
            updated_at_ms: card.updated_at_ms,
            card_seq: card.card_seq,
            payload: card.payload,
        }
    }
}

impl From<cache::ShellCardRecord> for FfiShellCardRecord {
    fn from(card: cache::ShellCardRecord) -> Self {
        Self {
            machine_id: card.machine_id,
            thread_id: card.thread_id,
            project_id: card.project_id,
            parent_thread_id: card.parent_thread_id,
            title: card.title,
            status: card.status,
            running: card.running,
            needs_you: card.needs_you,
            archived: card.archived,
            updated_at_ms: card.updated_at_ms,
            card_seq: card.card_seq,
            payload: card.payload,
        }
    }
}

impl From<FfiShellCardRecord> for core::ShellCardRecord {
    fn from(card: FfiShellCardRecord) -> Self {
        Self {
            machine_id: card.machine_id,
            thread_id: card.thread_id,
            project_id: card.project_id,
            parent_thread_id: card.parent_thread_id,
            title: card.title,
            status: card.status,
            running: card.running,
            needs_you: card.needs_you,
            archived: card.archived,
            updated_at_ms: card.updated_at_ms,
            card_seq: card.card_seq,
            payload: card.payload,
        }
    }
}

impl From<core::ShellCardRecord> for FfiShellCardRecord {
    fn from(card: core::ShellCardRecord) -> Self {
        Self {
            machine_id: card.machine_id,
            thread_id: card.thread_id,
            project_id: card.project_id,
            parent_thread_id: card.parent_thread_id,
            title: card.title,
            status: card.status,
            running: card.running,
            needs_you: card.needs_you,
            archived: card.archived,
            updated_at_ms: card.updated_at_ms,
            card_seq: card.card_seq,
            payload: card.payload,
        }
    }
}

/// Filter predicates for indexed `query_cards`.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiCardQueryFilter {
    pub machine_id: Option<String>,
    pub project_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub needs_you: Option<bool>,
    pub running: Option<bool>,
    pub search_query: Option<String>,
    pub archived: Option<bool>,
}

impl From<&FfiCardQueryFilter> for cache::CardQueryFilter {
    fn from(filter: &FfiCardQueryFilter) -> Self {
        Self {
            machine_id: filter.machine_id.clone(),
            project_id: filter.project_id.clone(),
            parent_thread_id: filter.parent_thread_id.clone(),
            needs_you: filter.needs_you,
            running: filter.running,
            search_query: filter.search_query.clone(),
            archived: filter.archived,
        }
    }
}

impl From<&FfiCardQueryFilter> for core::CardQueryFilter {
    fn from(filter: &FfiCardQueryFilter) -> Self {
        Self {
            machine_id: filter.machine_id.clone(),
            project_id: filter.project_id.clone(),
            parent_thread_id: filter.parent_thread_id.clone(),
            needs_you: filter.needs_you,
            running: filter.running,
            search_query: filter.search_query.clone(),
            archived: filter.archived,
        }
    }
}

/// Deterministic keyset cursor (`updated_at_ms DESC, thread_id ASC, machine_id ASC`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCardQueryCursor {
    pub updated_at_ms: i64,
    pub thread_id: String,
    pub machine_id: String,
}

impl From<&FfiCardQueryCursor> for cache::CardQueryCursor {
    fn from(cursor: &FfiCardQueryCursor) -> Self {
        Self {
            updated_at_ms: cursor.updated_at_ms,
            thread_id: cursor.thread_id.clone(),
            machine_id: cursor.machine_id.clone(),
        }
    }
}

impl From<cache::CardQueryCursor> for FfiCardQueryCursor {
    fn from(cursor: cache::CardQueryCursor) -> Self {
        Self {
            updated_at_ms: cursor.updated_at_ms,
            thread_id: cursor.thread_id,
            machine_id: cursor.machine_id,
        }
    }
}

impl From<&FfiCardQueryCursor> for core::CardQueryCursor {
    fn from(cursor: &FfiCardQueryCursor) -> Self {
        Self {
            updated_at_ms: cursor.updated_at_ms,
            thread_id: cursor.thread_id.clone(),
            machine_id: cursor.machine_id.clone(),
        }
    }
}

impl From<core::CardQueryCursor> for FfiCardQueryCursor {
    fn from(cursor: core::CardQueryCursor) -> Self {
        Self {
            updated_at_ms: cursor.updated_at_ms,
            thread_id: cursor.thread_id,
            machine_id: cursor.machine_id,
        }
    }
}

/// One cursor-paged slice of shell cards.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiShellCardsPage {
    pub cards: Vec<FfiShellCardRecord>,
    pub next_cursor: Option<FfiCardQueryCursor>,
    pub has_more: bool,
}

impl From<cache::ShellCardsPage> for FfiShellCardsPage {
    fn from(page: cache::ShellCardsPage) -> Self {
        Self {
            cards: page
                .cards
                .into_iter()
                .map(FfiShellCardRecord::from)
                .collect(),
            next_cursor: page.next_cursor.map(FfiCardQueryCursor::from),
            has_more: page.has_more,
        }
    }
}

impl From<core::ShellCardsPage> for FfiShellCardsPage {
    fn from(page: core::ShellCardsPage) -> Self {
        Self {
            cards: page
                .cards
                .into_iter()
                .map(FfiShellCardRecord::from)
                .collect(),
            next_cursor: page.next_cursor.map(FfiCardQueryCursor::from),
            has_more: page.has_more,
        }
    }
}

/// Per-machine shell card counts.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMachineCardSummary {
    pub machine_id: String,
    pub total_cards: u64,
    pub archived_cards: u64,
    pub running_cards: u64,
    pub needs_you_cards: u64,
    pub latest_updated_at_ms: i64,
}

impl From<cache::MachineCardSummary> for FfiMachineCardSummary {
    fn from(m: cache::MachineCardSummary) -> Self {
        Self {
            machine_id: m.machine_id,
            total_cards: m.total_cards,
            archived_cards: m.archived_cards,
            running_cards: m.running_cards,
            needs_you_cards: m.needs_you_cards,
            latest_updated_at_ms: m.latest_updated_at_ms,
        }
    }
}

impl From<core::MachineCardSummary> for FfiMachineCardSummary {
    fn from(m: core::MachineCardSummary) -> Self {
        Self {
            machine_id: m.machine_id,
            total_cards: m.total_cards,
            archived_cards: m.archived_cards,
            running_cards: m.running_cards,
            needs_you_cards: m.needs_you_cards,
            latest_updated_at_ms: m.latest_updated_at_ms,
        }
    }
}

/// Global and per-machine shell card counts (`shell_summary`).
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiShellSummary {
    pub total_cards: u64,
    pub archived_cards: u64,
    pub total_running: u64,
    pub total_needs_you: u64,
    pub machines: Vec<FfiMachineCardSummary>,
}

impl From<cache::ShellSummary> for FfiShellSummary {
    fn from(s: cache::ShellSummary) -> Self {
        Self {
            total_cards: s.total_cards,
            archived_cards: s.archived_cards,
            total_running: s.total_running,
            total_needs_you: s.total_needs_you,
            machines: s
                .machines
                .into_iter()
                .map(FfiMachineCardSummary::from)
                .collect(),
        }
    }
}

impl From<core::ShellSummary> for FfiShellSummary {
    fn from(s: core::ShellSummary) -> Self {
        Self {
            total_cards: s.total_cards,
            archived_cards: s.archived_cards,
            total_running: s.total_running,
            total_needs_you: s.total_needs_you,
            machines: s
                .machines
                .into_iter()
                .map(FfiMachineCardSummary::from)
                .collect(),
        }
    }
}
