//! FTS5 full-text search index over `shell_cards` (`M1-C`).
//!
//! Disjoint lane ownership: `M1-C` owns `crates/goat2-client-cache/src/fts.rs` and `fts/**`.

pub mod escape;
pub mod ops;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

pub use escape::build_safe_fts_query;
pub use ops::{rebuild_fts_index, search_shell_cards, verify_fts_integrity};

/// Default top-K hit count for FTS5 local search.
pub const DEFAULT_FTS_LIMIT: u32 = 50;
/// Hard ceiling for FTS5 results per search call.
pub const MAX_FTS_LIMIT: u32 = 200;
/// Hard ceiling on raw user query UTF-8 bytes considered during tokenization.
pub const MAX_FTS_QUERY_BYTES: usize = 1_024;
/// Maximum number of search tokens included in one FTS5 `MATCH` expression.
pub const MAX_FTS_QUERY_TOKENS: usize = 16;

/// Ranked match returned by FTS5 search over `shell_cards_fts`.
///
/// Field layout is frozen by `M1-0` (`sibling_store_seam.rs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FtsHit {
    pub environment_id: String,
    pub thread_id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub sort_ts_ms: i64,
}

/// Filter and bound parameters for FTS5 local search over `shell_cards`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FtsSearchQuery {
    pub query: String,
    pub environment_id: Option<String>,
    pub kind: Option<String>,
    pub owned_only: bool,
    pub limit: Option<u32>,
}

/// DDL for the external-content `shell_cards_fts` virtual table and synchronization triggers.
pub fn fts_schema_sql() -> &'static str {
    "CREATE VIRTUAL TABLE IF NOT EXISTS shell_cards_fts USING fts5(
        title,
        subtitle,
        project_id,
        environment_id UNINDEXED,
        thread_id UNINDEXED,
        kind UNINDEXED,
        content='shell_cards',
        content_rowid='rowid',
        tokenize='unicode61 remove_diacritics 2'
    );
    CREATE TRIGGER IF NOT EXISTS shell_cards_ai AFTER INSERT ON shell_cards BEGIN
        INSERT INTO shell_cards_fts (rowid, title, subtitle, project_id, environment_id, thread_id, kind)
        VALUES (new.rowid, new.title, new.subtitle, new.project_id, new.environment_id, new.thread_id, new.kind);
    END;
    CREATE TRIGGER IF NOT EXISTS shell_cards_ad AFTER DELETE ON shell_cards BEGIN
        INSERT INTO shell_cards_fts (shell_cards_fts, rowid, title, subtitle, project_id, environment_id, thread_id, kind)
        VALUES ('delete', old.rowid, old.title, old.subtitle, old.project_id, old.environment_id, old.thread_id, old.kind);
    END;
    CREATE TRIGGER IF NOT EXISTS shell_cards_au
    AFTER UPDATE OF title, subtitle, project_id ON shell_cards
    WHEN (old.title IS NOT new.title OR old.subtitle IS NOT new.subtitle OR old.project_id IS NOT new.project_id)
    BEGIN
        INSERT INTO shell_cards_fts (shell_cards_fts, rowid, title, subtitle, project_id, environment_id, thread_id, kind)
        VALUES ('delete', old.rowid, old.title, old.subtitle, old.project_id, old.environment_id, old.thread_id, old.kind);
        INSERT INTO shell_cards_fts (rowid, title, subtitle, project_id, environment_id, thread_id, kind)
        VALUES (new.rowid, new.title, new.subtitle, new.project_id, new.environment_id, new.thread_id, new.kind);
    END;"
}

/// Migration DDL upgrading an existing v1 `shell-store.sqlite` database's broad
/// `AFTER UPDATE ON shell_cards` trigger to the v2 column-scoped + `WHEN`-guarded trigger
/// without touching persisted `shell_cards` rows or the `shell_cards_fts` index.
pub fn fts_migrate_v1_to_v2_sql() -> &'static str {
    "DROP TRIGGER IF EXISTS shell_cards_au;
    CREATE TRIGGER shell_cards_au
    AFTER UPDATE OF title, subtitle, project_id ON shell_cards
    WHEN (old.title IS NOT new.title OR old.subtitle IS NOT new.subtitle OR old.project_id IS NOT new.project_id)
    BEGIN
        INSERT INTO shell_cards_fts (shell_cards_fts, rowid, title, subtitle, project_id, environment_id, thread_id, kind)
        VALUES ('delete', old.rowid, old.title, old.subtitle, old.project_id, old.environment_id, old.thread_id, old.kind);
        INSERT INTO shell_cards_fts (rowid, title, subtitle, project_id, environment_id, thread_id, kind)
        VALUES (new.rowid, new.title, new.subtitle, new.project_id, new.environment_id, new.thread_id, new.kind);
    END;"
}
