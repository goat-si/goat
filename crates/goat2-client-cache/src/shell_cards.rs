//! Shell card projection cache, O(page) keyset cursor queries, counts & atomic sync (`M1-C`).
//!
//! Disjoint lane ownership: `M1-C` owns `crates/goat2-client-cache/src/shell_cards.rs` and `shell_cards/**`.

pub mod ops;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

pub use ops::{
    apply_delta, counts, delete_card, get_card, prune_environment_before, query_cards,
    query_page_keyset, sync_environment_atomic, upsert_cards,
};

/// Default page size for shell card queries.
pub const DEFAULT_SHELL_CARD_LIMIT: u32 = 50;
/// Hard cap on cards returned per page.
pub const MAX_SHELL_CARD_LIMIT: u32 = 500;
/// Hard cap on cards accepted in a single atomic batch/sync write.
pub const MAX_SHELL_CARD_BATCH_OPS: usize = 2_000;
/// Maximum UTF-8 byte size of a single card's `json_blob` (512 KiB).
pub const MAX_SHELL_CARD_JSON_BYTES: usize = 512 * 1024;

/// Persisted shell card row (`shell_cards`) backing cold-start Bots/Threads/Inbox rendering.
///
/// Field layout is frozen by `M1-0` (`sibling_store_seam.rs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardRecord {
    pub environment_id: String,
    pub thread_id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub sort_ts_ms: i64,
    pub json_blob: String,
}

/// Filter parameters for querying persisted `shell_cards`.
///
/// Field layout is frozen by `M1-0` (`sibling_store_seam.rs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardQuery {
    pub environment_id: Option<String>,
    pub kind: Option<String>,
    pub limit: Option<u32>,
}

/// Full shell card write/read payload including indexed filter columns (`project_id`, `status`, `owned`, `unread_count`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardUpsert {
    pub environment_id: String,
    pub thread_id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub project_id: String,
    pub status: String,
    pub owned: bool,
    pub unread_count: u32,
    pub sort_ts_ms: i64,
    pub json_blob: String,
}

impl From<ShellCardRecord> for ShellCardUpsert {
    fn from(record: ShellCardRecord) -> Self {
        Self {
            environment_id: record.environment_id,
            thread_id: record.thread_id,
            kind: record.kind,
            title: record.title,
            subtitle: record.subtitle,
            project_id: String::new(),
            status: "idle".to_owned(),
            owned: true,
            unread_count: 0,
            sort_ts_ms: record.sort_ts_ms,
            json_blob: record.json_blob,
        }
    }
}

impl ShellCardUpsert {
    pub fn to_record(&self) -> ShellCardRecord {
        ShellCardRecord {
            environment_id: self.environment_id.clone(),
            thread_id: self.thread_id.clone(),
            kind: self.kind.clone(),
            title: self.title.clone(),
            subtitle: self.subtitle.clone(),
            sort_ts_ms: self.sort_ts_ms,
            json_blob: self.json_blob.clone(),
        }
    }
}

/// Keyset cursor for O(page) pagination ordered by `(sort_ts_ms DESC, thread_id DESC, environment_id DESC)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardCursor {
    pub updated_at_ms: i64,
    pub thread_id: String,
    pub environment_id: Option<String>,
}

/// Rich keyset-paginated query over `shell_cards`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardPageQuery {
    pub environment_id: Option<String>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub owned_only: bool,
    pub cursor: Option<ShellCardCursor>,
    pub limit: Option<u32>,
}

/// One page returned by `query_page_keyset`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardPage {
    pub items: Vec<ShellCardUpsert>,
    pub next_cursor: Option<ShellCardCursor>,
    pub has_more: bool,
}

/// Filter for aggregate card counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardCountFilter {
    pub environment_id: Option<String>,
    pub kind: Option<String>,
    pub owned_only: bool,
}

/// One grouped count bucket (`environment_id`, `status`, or `kind`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardBucketCount {
    pub key: String,
    pub count: u64,
    pub unread_total: u64,
}

/// Aggregate counts across machines, statuses, kinds, and ownership.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardCounts {
    pub total: u64,
    pub owned_total: u64,
    pub unread_total: u64,
    pub by_environment: Vec<ShellCardBucketCount>,
    pub by_status: Vec<ShellCardBucketCount>,
    pub by_kind: Vec<ShellCardBucketCount>,
}

/// Composite primary identity of a shell card.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardKey {
    pub environment_id: String,
    pub thread_id: String,
}

/// Atomic delta mutation: upserts + explicit deletes + optional age prune for an environment.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardDelta {
    pub upserts: Vec<ShellCardUpsert>,
    pub deletes: Vec<ShellCardKey>,
    pub prune_environment_id: Option<String>,
    pub prune_before_ts_ms: Option<i64>,
}

/// Summary counts returned by delta apply or atomic environment sync.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCardSyncReport {
    pub upserted: u64,
    pub deleted: u64,
    pub pruned: u64,
}

/// DDL for `shell_cards` and its keyset + count indexes inside `shell-store.sqlite`.
pub fn shell_cards_schema_sql() -> &'static str {
    "CREATE TABLE IF NOT EXISTS shell_cards (
        rowid INTEGER PRIMARY KEY AUTOINCREMENT,
        environment_id TEXT NOT NULL,
        thread_id TEXT NOT NULL,
        kind TEXT NOT NULL,
        title TEXT NOT NULL,
        subtitle TEXT NOT NULL,
        project_id TEXT NOT NULL DEFAULT '',
        status TEXT NOT NULL DEFAULT 'idle',
        owned INTEGER NOT NULL DEFAULT 1 CHECK (owned IN (0, 1)),
        unread_count INTEGER NOT NULL DEFAULT 0 CHECK (unread_count >= 0),
        sort_ts_ms INTEGER NOT NULL,
        json_blob TEXT NOT NULL,
        UNIQUE (environment_id, thread_id)
    );
    CREATE INDEX IF NOT EXISTS shell_cards_keyset_all
        ON shell_cards (sort_ts_ms DESC, thread_id DESC, environment_id DESC);
    CREATE INDEX IF NOT EXISTS shell_cards_keyset_env
        ON shell_cards (environment_id, sort_ts_ms DESC, thread_id DESC);
    CREATE INDEX IF NOT EXISTS shell_cards_keyset_kind
        ON shell_cards (kind, sort_ts_ms DESC, thread_id DESC, environment_id DESC);
    CREATE INDEX IF NOT EXISTS shell_cards_keyset_env_kind
        ON shell_cards (environment_id, kind, sort_ts_ms DESC, thread_id DESC);
    CREATE INDEX IF NOT EXISTS shell_cards_counts
        ON shell_cards (environment_id, kind, status, owned);"
}
