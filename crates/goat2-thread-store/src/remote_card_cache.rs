//! Entry-host replica for remote thread cards, in a dedicated SQLite database.
//!
//! The caller owns transport ordering: only the current authenticated link may submit a
//! snapshot, a standalone removal, or a detach for its node. Deltas additionally check the
//! persisted generation and epoch. Use [RemoteCardCache::apply_delta] to commit mixed frames
//! and their resume cursor together. After eviction, a full snapshot can refill the cache.

mod page;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::contract::{ThreadCard, ThreadId};

pub use page::{KeysetCursor, RemoteCardFilter, RemoteCardPage, RemoteCardRow, RemoteCardStatus};

pub const MAX_TOMBSTONES_PER_MACHINE: i64 = 4096;
const SCHEMA_VERSION: i64 = 1;
/// How long a peer write waits for another connection's write lock.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error("remote card cache SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("remote card cache JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported remote card cache schema {0}")]
    SchemaVersion(i64),
    #[error("SQLite did not enable WAL mode")]
    WalUnavailable,
    #[error("remote card has an invalid updated_at timestamp")]
    InvalidTimestamp(#[from] time::error::Parse),
    #[error("remote card cache integer exceeds the SQLite range")]
    IntegerRange(#[from] std::num::TryFromIntError),
    #[error("remote card change is ahead of the supplied cursor")]
    ChangeAheadOfCursor,
    #[error("remote card frame is behind the saved cursor")]
    StaleFrame,
    #[error("remote card stream changed; an authoritative snapshot is required")]
    SnapshotRequired,
    #[error("remote card snapshot contains duplicate thread {0}")]
    DuplicateThread(ThreadId),
    #[error("remote card cache has no cursor for this machine")]
    UnknownMachine,
}

type Result<T> = std::result::Result<T, CacheError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRemoteCursor {
    /// Absent if the first snapshot was recorded before the transport announced a generation.
    pub generation: Option<String>,
    pub remote_epoch: String,
    pub remote_seq: u64,
    /// Per-machine revision of cached card and tombstone mutations.
    pub local_seq: u64,
    pub last_synced_at_ms: i64,
    pub detached: bool,
    pub detached_at_ms: Option<i64>,
    /// Cards evicted from SQLite by LRU/protected cap since the last full snapshot.
    pub omitted_count: u64,
}

/// A cached machine and the source cursor stored with its cards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedMachine {
    pub node_id: String,
    pub name: Option<String>,
    pub cursor: SavedRemoteCursor,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReplaceDiff {
    pub upserted: Vec<ThreadCard>,
    pub removed: Vec<ThreadId>,
}

pub struct RemoteCardCache {
    conn: Connection,
    writes: usize,
}

impl RemoteCardCache {
    /// Opens a dedicated cache file. A failed migration or unknown version leaves data intact.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        // Check the schema before changing persistent journal mode, then repeat under the write lock.
        schema_version(&conn)?;
        // Do not rewrite existing caches on startup: VACUUM can require unbounded time and disk.
        // Existing NONE databases keep that mode until rebuilt; new files get incremental vacuum.
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        conn.pragma_update(None, "journal_size_limit", 33_554_432_i64)?;
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(CacheError::WalUnavailable);
        }
        conn.pragma_update(None, "synchronous", "FULL")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if schema_version(&tx)? == 0 {
            tx.execute_batch(include_str!("remote_card_cache/schema.sql"))?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        tx.commit()?;
        Ok(Self { conn, writes: 0 })
    }

    // Run on the caller's writer thread before a write, so failures cannot follow a commit. Best effort: a busy or
    // failed pass never fails the peer change it runs before, it is retried on the next write.
    fn maintain_periodically(&mut self) -> Result<()> {
        self.writes += 1;
        let interval = if cfg!(test) { 1 } else { 64 };
        if self.writes >= interval {
            self.writes = 0;
            // incremental_vacuum frees one page per step: step it until it is done (at most 256 pages per pass).
            let vacuumed = (|| -> rusqlite::Result<()> {
                let mut stmt = self.conn.prepare("PRAGMA incremental_vacuum(256)")?;
                let mut rows = stmt.query([])?;
                while rows.next()?.is_some() {}
                Ok(())
            })();
            // TRUNCATE without a busy handler: a reader holding WAL frames makes it report busy at once instead of
            // stalling this peer write for the 5 s busy timeout.
            self.conn.busy_timeout(Duration::ZERO)?;
            let checkpoint = self
                .conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                    row.get::<_, i64>(0)
                });
            self.conn.busy_timeout(BUSY_TIMEOUT)?;
            // A busy, interrupted or failed pass runs again on the next write.
            if vacuumed.is_err() || !matches!(checkpoint, Ok(0)) {
                self.writes = interval - 1;
            }
        }
        Ok(())
    }

    pub fn load_machine_cursor(&self, node_id: &str) -> Result<Option<SavedRemoteCursor>> {
        load_cursor(&self.conn, node_id)
    }

    /// Record the authenticated machine name, including for an empty snapshot.
    pub fn set_machine_name(&mut self, node_id: &str, name: &str) -> Result<()> {
        if self.conn.execute(
            "UPDATE remote_machines SET name = ?2 WHERE node_id = ?1",
            params![node_id, name],
        )? == 0
        {
            return Err(CacheError::UnknownMachine);
        }
        Ok(())
    }

    /// Inventory includes machines with an empty snapshot, ordered by node ID.
    pub fn list_machines(&self) -> Result<Vec<CachedMachine>> {
        let mut stmt = self.conn.prepare(
            "SELECT node_id, name, generation, remote_epoch, remote_seq, local_seq, \
             last_synced_at_ms, detached, detached_at_ms, counts_json FROM remote_machines ORDER BY node_id",
        )?;
        let rows = stmt.query_map([], |row| {
            let counts_json: Option<String> = row.get(9)?;
            Ok(CachedMachine {
                node_id: row.get(0)?,
                name: row.get(1)?,
                cursor: SavedRemoteCursor {
                    generation: row.get(2)?,
                    remote_epoch: row.get(3)?,
                    remote_seq: read_seq(row, 4)?,
                    local_seq: read_seq(row, 5)?,
                    last_synced_at_ms: row.get(6)?,
                    detached: row.get(7)?,
                    detached_at_ms: row.get(8)?,
                    omitted_count: parse_omitted_count(counts_json.as_deref()),
                },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Return the original source-numbered cards in sequence order for hydration.
    pub fn load_machine_cards(&self, node_id: &str) -> Result<Vec<ThreadCard>> {
        let mut stmt = self.conn.prepare(
            "SELECT card_json FROM remote_cards WHERE node_id = ?1 ORDER BY card_seq, thread_id",
        )?;
        let rows = stmt.query_map([node_id], |row| row.get::<_, String>(0))?;
        let mut cards = Vec::new();
        for row in rows {
            cards.push(serde_json::from_str(&row?)?);
        }
        Ok(cards)
    }

    /// Applies incremental cards and saves the cursor. Equal card sequences can carry a refresh.
    pub fn upsert_cards(
        &mut self,
        node_id: &str,
        generation: &str,
        remote_epoch: &str,
        remote_seq: u64,
        cards: &[ThreadCard],
    ) -> Result<()> {
        self.apply_delta(node_id, generation, remote_epoch, remote_seq, cards, &[])
    }

    /// Commits upserts, removals and the resume cursor together. A removal wins a tie.
    pub fn apply_delta(
        &mut self,
        node_id: &str,
        generation: &str,
        remote_epoch: &str,
        remote_seq: u64,
        cards: &[ThreadCard],
        removals: &[(ThreadId, u64)],
    ) -> Result<()> {
        self.apply_delta_inner(
            node_id,
            generation,
            remote_epoch,
            remote_seq,
            cards,
            removals,
            None,
        )
    }

    /// Applies a peer delta, authenticated name and eviction atomically.
    #[allow(
        clippy::too_many_arguments,
        reason = "one peer change (node, generation, epoch, seq, cards, removals, name, eviction cap) commits as one unit"
    )]
    pub fn apply_peer_delta(
        &mut self,
        node_id: &str,
        generation: &str,
        remote_epoch: &str,
        remote_seq: u64,
        cards: &[ThreadCard],
        removals: &[(ThreadId, u64)],
        name: &str,
        max_cards: usize,
    ) -> Result<()> {
        self.apply_delta_inner(
            node_id,
            generation,
            remote_epoch,
            remote_seq,
            cards,
            removals,
            Some((name, max_cards)),
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "one peer change (node, generation, epoch, seq, cards, removals, name, eviction cap) commits as one unit"
    )]
    fn apply_delta_inner(
        &mut self,
        node_id: &str,
        generation: &str,
        remote_epoch: &str,
        remote_seq: u64,
        cards: &[ThreadCard],
        removals: &[(ThreadId, u64)],
        peer: Option<(&str, usize)>,
    ) -> Result<()> {
        self.maintain_periodically()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(saved) = load_cursor(&tx, node_id)? {
            if saved.remote_epoch != remote_epoch
                || saved
                    .generation
                    .as_deref()
                    .is_some_and(|old| old != generation)
            {
                return Err(CacheError::SnapshotRequired);
            }
            if remote_seq < saved.remote_seq {
                return Err(CacheError::StaleFrame);
            }
        }
        if cards.iter().any(|card| card.card_seq > remote_seq)
            || removals.iter().any(|(_, seq)| *seq > remote_seq)
        {
            return Err(CacheError::ChangeAheadOfCursor);
        }
        let at_ms = now_ms();
        save_cursor(
            &tx,
            node_id,
            Some(generation),
            remote_epoch,
            remote_seq,
            at_ms,
        )?;
        update_name(&tx, node_id, cards)?;
        let mut changed = false;
        // Install removals first. This also handles a card followed by a removal in the same frame.
        for (id, seq) in removals {
            changed |= remove_card(&tx, node_id, id, *seq, at_ms)?;
        }
        for card in cards {
            changed |= upsert_card(&tx, node_id, card)?;
        }
        prune_tombstones(&tx, node_id)?;
        bump_revision(&tx, node_id, changed)?;
        if let Some((name, max_cards)) = peer {
            finish_peer(&tx, node_id, name, max_cards)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Applies removals without advancing the resume cursor. A replay after a crash is harmless.
    pub fn apply_tombstones(&mut self, node_id: &str, removals: &[(ThreadId, u64)]) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if load_cursor(&tx, node_id)?.is_none() {
            return Err(CacheError::UnknownMachine);
        }
        let at_ms = now_ms();
        let mut changed = false;
        for (id, seq) in removals {
            changed |= remove_card(&tx, node_id, id, *seq, at_ms)?;
        }
        prune_tombstones(&tx, node_id)?;
        bump_revision(&tx, node_id, changed)?;
        tx.commit()?;
        Ok(())
    }

    /// Installs an authoritative snapshot and returns the exact cache diff, ordered by thread ID.
    /// Retains the current generation if one is known.
    pub fn atomic_replace_machine(
        &mut self,
        node_id: &str,
        new_epoch: &str,
        remote_seq: u64,
        snapshot: &[ThreadCard],
    ) -> Result<ReplaceDiff> {
        self.replace_snapshot(node_id, None, new_epoch, remote_seq, snapshot, None)
    }

    /// Installs a snapshot that also establishes the source generation.
    pub fn atomic_replace_machine_with_generation(
        &mut self,
        node_id: &str,
        generation: &str,
        new_epoch: &str,
        remote_seq: u64,
        snapshot: &[ThreadCard],
    ) -> Result<ReplaceDiff> {
        self.replace_snapshot(
            node_id,
            Some(generation),
            new_epoch,
            remote_seq,
            snapshot,
            None,
        )
    }

    /// Installs a peer snapshot, authenticated name and eviction atomically.
    #[allow(
        clippy::too_many_arguments,
        reason = "one peer change (node, generation, epoch, seq, cards, removals, name, eviction cap) commits as one unit"
    )]
    pub fn replace_peer_snapshot(
        &mut self,
        node_id: &str,
        generation: &str,
        epoch: &str,
        seq: u64,
        cards: &[ThreadCard],
        name: &str,
        max_cards: usize,
    ) -> Result<ReplaceDiff> {
        self.replace_snapshot(
            node_id,
            Some(generation),
            epoch,
            seq,
            cards,
            Some((name, max_cards)),
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "one peer change (node, generation, epoch, seq, cards, removals, name, eviction cap) commits as one unit"
    )]
    fn replace_snapshot(
        &mut self,
        node_id: &str,
        generation: Option<&str>,
        new_epoch: &str,
        remote_seq: u64,
        snapshot: &[ThreadCard],
        peer: Option<(&str, usize)>,
    ) -> Result<ReplaceDiff> {
        self.maintain_periodically()?;
        let mut incoming = BTreeMap::new();
        for card in snapshot {
            if card.card_seq > remote_seq {
                return Err(CacheError::ChangeAheadOfCursor);
            }
            if incoming.insert(&card.id, card).is_some() {
                return Err(CacheError::DuplicateThread(card.id.clone()));
            }
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous = load_cursor(&tx, node_id)?;
        let same_stream = previous.as_ref().is_some_and(|saved| {
            saved.remote_epoch == new_epoch
                && generation.is_none_or(|generation| {
                    saved
                        .generation
                        .as_deref()
                        .is_none_or(|old| old == generation)
                })
        });
        let mut old = {
            let mut stmt = tx.prepare(
                "SELECT thread_id, card_json, card_seq FROM remote_cards WHERE node_id = ?1",
            )?;
            stmt.query_map([node_id], |row| {
                Ok((
                    ThreadId(row.get(0)?),
                    (row.get::<_, String>(1)?, read_seq(row, 2)?),
                ))
            })?
            .collect::<rusqlite::Result<BTreeMap<_, _>>>()?
        };
        if same_stream {
            ensure_snapshot_current(&tx, node_id, remote_seq, &incoming, &old)?;
        }
        let at_ms = now_ms();
        save_cursor(&tx, node_id, generation, new_epoch, remote_seq, at_ms)?;
        tx.execute(
            "UPDATE remote_machines SET counts_json = NULL WHERE node_id = ?1",
            [node_id],
        )?;
        update_name(&tx, node_id, snapshot)?;
        if !same_stream {
            tx.execute(
                "DELETE FROM remote_tombstones WHERE node_id = ?1",
                [node_id],
            )?;
            tx.execute(
                "UPDATE remote_machines SET tombstone_floor = NULL WHERE node_id = ?1",
                [node_id],
            )?;
        }
        let mut diff = ReplaceDiff::default();
        for (id, card) in incoming {
            let cached = cached_card(card);
            let json = serde_json::to_string(&cached)?;
            let unchanged = old.remove(id).is_some_and(|(old_json, _)| old_json == json);
            if !unchanged {
                write_card(&tx, node_id, &cached, &json)?;
                diff.upserted.push(cached);
            }
        }
        for id in old.into_keys() {
            if same_stream {
                remove_card(&tx, node_id, &id, remote_seq, at_ms)?;
            } else {
                delete_card(&tx, node_id, &id)?;
            }
            diff.removed.push(id);
        }
        prune_tombstones(&tx, node_id)?;
        // A complete snapshot accounts for every ID at its cursor, including absent IDs
        // this cache has never seen. Late deltas cannot fill those holes with old cards.
        let covered_seq = i64::try_from(remote_seq)?;
        tx.execute(
            "UPDATE remote_machines SET tombstone_floor = max(coalesce(tombstone_floor, ?2), ?2)
             WHERE node_id = ?1",
            params![node_id, covered_seq],
        )?;
        bump_revision(
            &tx,
            node_id,
            !diff.upserted.is_empty() || !diff.removed.is_empty(),
        )?;
        if let Some((name, max_cards)) = peer {
            finish_peer(&tx, node_id, name, max_cards)?;
        }
        tx.commit()?;
        Ok(diff)
    }

    /// Records link loss without changing either sequence, the last sync time or any cards.
    pub fn mark_detached(&mut self, node_id: &str, at_ms: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE remote_machines SET detached = 1,
             detached_at_ms = max(coalesce(detached_at_ms, ?2), ?2) WHERE node_id = ?1",
            params![node_id, at_ms],
        )?;
        Ok(())
    }

    /// For explicit unpair or forget only. The foreign keys cascade in the same transaction.
    pub fn purge_machine(&mut self, node_id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM remote_machines WHERE node_id = ?1", [node_id])?;
        Ok(())
    }

    /// Maximum non-pinned protected cards retained above `max_cards` per machine before oldest
    /// protected entries (active first, then inbox) are evicted to bound worst-case disk/memory use.
    pub const MAX_PROTECTED_OVERFLOW: usize = 2_048;

    /// Trims oldest quiet idle/failed cards by updated time down to `max_cards`, preserving pinned,
    /// inbox (`needsYou`/`openAsks`/`openResends`), and active (`running`/`queued`/`activeRunId`)
    /// cards up to `max_cards + MAX_PROTECTED_OVERFLOW`.
    pub fn evict_lru_cards(&mut self, node_id: &str, max_cards: usize) -> Result<usize> {
        self.evict_lru_cards_with_protected_cap(
            node_id,
            max_cards,
            max_cards.saturating_add(Self::MAX_PROTECTED_OVERFLOW),
        )
    }

    /// Like [`Self::evict_lru_cards`], with an explicit upper ceiling `max_protected` for non-pinned
    /// protected cards (evicts quiet cards down to `max_cards`, then non-inbox active cards, then
    /// oldest inbox cards only if non-pinned rows still exceed `max_protected`).
    pub fn evict_lru_cards_with_protected_cap(
        &mut self,
        node_id: &str,
        max_cards: usize,
        max_protected: usize,
    ) -> Result<usize> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let evicted = evict_cards(&tx, node_id, max_cards, max_protected)?;
        tx.commit()?;
        Ok(evicted)
    }
}

fn finish_peer(conn: &Connection, node_id: &str, name: &str, max_cards: usize) -> Result<()> {
    if conn.execute(
        "UPDATE remote_machines SET name = ?2 WHERE node_id = ?1",
        params![node_id, name],
    )? == 0
    {
        return Err(CacheError::UnknownMachine);
    }
    evict_cards(
        conn,
        node_id,
        max_cards,
        max_cards.saturating_add(RemoteCardCache::MAX_PROTECTED_OVERFLOW),
    )?;
    Ok(())
}

fn evict_cards(
    conn: &Connection,
    node_id: &str,
    max_cards: usize,
    max_protected: usize,
) -> Result<usize> {
    let max_cards_i64 = i64::try_from(max_cards)?;
    let max_protected_i64 = i64::try_from(max_protected.max(max_cards))?;
    let mut evicted = conn.execute(
        "DELETE FROM remote_cards WHERE node_id = ?1 AND thread_id IN (
            SELECT thread_id FROM remote_cards
            WHERE node_id = ?1 AND pinned = 0 AND status IN ('idle', 'failed')
              AND json_extract(card_json, '$.needsYou') IS NULL
              AND coalesce(json_extract(card_json, '$.openAsks'), 0) = 0
              AND coalesce(json_extract(card_json, '$.openResends'), 0) = 0
              AND json_extract(card_json, '$.activeRunId') IS NULL
            ORDER BY updated_at_ms ASC, thread_id DESC
            LIMIT (SELECT max(0, count(*) - ?2) FROM remote_cards WHERE node_id = ?1)
         )",
        params![node_id, max_cards_i64],
    )?;
    // Hard ceiling on non-pinned protected rows: evict non-inbox active cards first, then
    // oldest inbox cards only if still above `max_protected`.
    evicted += conn.execute(
        "DELETE FROM remote_cards WHERE node_id = ?1 AND thread_id IN (
            SELECT thread_id FROM remote_cards
            WHERE node_id = ?1 AND pinned = 0
            ORDER BY
              CASE
                WHEN status = 'needs_you'
                  OR json_extract(card_json, '$.needsYou') IS NOT NULL
                  OR coalesce(json_extract(card_json, '$.openAsks'), 0) > 0
                  OR coalesce(json_extract(card_json, '$.openResends'), 0) > 0
                THEN 2
                WHEN status IN ('running', 'queued')
                  OR json_extract(card_json, '$.activeRunId') IS NOT NULL
                THEN 1
                ELSE 0
              END ASC,
              updated_at_ms ASC,
              thread_id DESC
            LIMIT (SELECT max(0, count(*) - ?2) FROM remote_cards WHERE node_id = ?1 AND pinned = 0)
         )",
        params![node_id, max_protected_i64],
    )?;
    if evicted > 0 {
        let prev: Option<String> = conn
            .query_row(
                "SELECT counts_json FROM remote_machines WHERE node_id = ?1",
                [node_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let next_omitted = parse_omitted_count(prev.as_deref()).saturating_add(evicted as u64);
        let encoded = format!("{{\"omitted\":{next_omitted}}}");
        conn.execute(
            "UPDATE remote_machines SET counts_json = ?2 WHERE node_id = ?1",
            params![node_id, encoded],
        )?;
    }
    bump_revision(conn, node_id, evicted != 0)?;
    Ok(evicted)
}

fn schema_version(conn: &Connection) -> Result<i64> {
    let version = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    match version {
        0 | SCHEMA_VERSION => Ok(version),
        other => Err(CacheError::SchemaVersion(other)),
    }
}

fn now_ms() -> i64 {
    // A real clock timestamp in milliseconds fits within SQLite's signed INTEGER range.
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

fn read_seq(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<u64> {
    let seq = row.get::<_, i64>(column)?;
    u64::try_from(seq).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(column, seq))
}

fn parse_omitted_count(counts_json: Option<&str>) -> u64 {
    let Some(raw) = counts_json else {
        return 0;
    };
    serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .and_then(|v| v.get("omitted").and_then(|n| n.as_u64()))
        .unwrap_or(0)
}

fn load_cursor(conn: &Connection, node_id: &str) -> Result<Option<SavedRemoteCursor>> {
    Ok(conn
        .query_row(
            "SELECT generation, remote_epoch, remote_seq, local_seq, last_synced_at_ms,
                detached, detached_at_ms, counts_json FROM remote_machines WHERE node_id = ?1",
            [node_id],
            |row| {
                let counts_json: Option<String> = row.get(7)?;
                Ok(SavedRemoteCursor {
                    generation: row.get(0)?,
                    remote_epoch: row.get(1)?,
                    remote_seq: read_seq(row, 2)?,
                    local_seq: read_seq(row, 3)?,
                    last_synced_at_ms: row.get(4)?,
                    detached: row.get(5)?,
                    detached_at_ms: row.get(6)?,
                    omitted_count: parse_omitted_count(counts_json.as_deref()),
                })
            },
        )
        .optional()?)
}

fn save_cursor(
    conn: &Connection,
    node_id: &str,
    generation: Option<&str>,
    epoch: &str,
    seq: u64,
    at_ms: i64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO remote_machines(node_id, generation, remote_epoch, remote_seq, last_synced_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(node_id) DO UPDATE SET
             generation = coalesce(excluded.generation, remote_machines.generation),
             remote_epoch = excluded.remote_epoch, remote_seq = excluded.remote_seq,
             last_synced_at_ms = excluded.last_synced_at_ms, detached = 0, detached_at_ms = NULL",
        params![node_id, generation, epoch, i64::try_from(seq)?, at_ms],
    )?;
    Ok(())
}

fn update_name(conn: &Connection, node_id: &str, cards: &[ThreadCard]) -> Result<()> {
    if let Some(machine) = cards
        .iter()
        .filter_map(|card| card.machine.as_ref())
        .find(|machine| machine.node_id == node_id)
    {
        conn.execute(
            "UPDATE remote_machines SET name = ?2 WHERE node_id = ?1",
            params![node_id, machine.name],
        )?;
    }
    Ok(())
}

fn bump_revision(conn: &Connection, node_id: &str, changed: bool) -> Result<()> {
    if changed {
        conn.execute(
            "UPDATE remote_machines SET local_seq = local_seq + 1 WHERE node_id = ?1",
            [node_id],
        )?;
    }
    Ok(())
}

fn cached_card(card: &ThreadCard) -> ThreadCard {
    let mut card = card.clone();
    // Origin is keyed by the authenticated node, outside the serialized card.
    card.machine = None;
    card
}

fn write_card(conn: &Connection, node: &str, card: &ThreadCard, json: &str) -> Result<()> {
    let timestamp = OffsetDateTime::parse(&card.updated_at, &Rfc3339)?;
    let updated_at_ms = i64::try_from(timestamp.unix_timestamp_nanos().div_euclid(1_000_000))?;
    conn.execute(
        "INSERT INTO remote_cards(node_id, thread_id, status, updated_at_ms, card_seq, pinned, card_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(node_id, thread_id) DO UPDATE SET status = excluded.status,
           updated_at_ms = excluded.updated_at_ms, card_seq = excluded.card_seq,
           pinned = excluded.pinned, card_json = excluded.card_json",
        params![node, card.id.as_str(), card.status.as_str(), updated_at_ms,
            i64::try_from(card.card_seq)?, card.pinned_at.is_some(), json],
    )?;
    Ok(())
}

fn upsert_card(conn: &Connection, node: &str, card: &ThreadCard) -> Result<bool> {
    let id = card.id.as_str();
    let existing: Option<(u64, String)> = conn
        .query_row(
            "SELECT card_seq, card_json FROM remote_cards WHERE node_id = ?1 AND thread_id = ?2",
            params![node, id],
            |row| Ok((read_seq(row, 0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((seq, _)) = existing.as_ref() {
        if *seq > card.card_seq {
            return Ok(false);
        }
    } else {
        let (behind_floor, deleted): (bool, bool) = conn.query_row(
            "SELECT coalesce(tombstone_floor >= ?3, 0), EXISTS (
                SELECT 1 FROM remote_tombstones
                WHERE node_id = ?1 AND thread_id = ?2 AND deleted_at_seq >= ?3
             ) FROM remote_machines WHERE node_id = ?1",
            params![node, id, i64::try_from(card.card_seq)?],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if deleted {
            return Ok(false);
        }
        if behind_floor {
            // Once a tombstone has been pruned, only a snapshot can distinguish a replay
            // from a still-live card first seen below the floor.
            return Err(CacheError::SnapshotRequired);
        }
    }
    let card = cached_card(card);
    let json = serde_json::to_string(&card)?;
    if existing.is_some_and(|(_, old)| old == json) {
        return Ok(false);
    }
    write_card(conn, node, &card, &json)?;
    Ok(true)
}

fn remove_card(conn: &Connection, node: &str, id: &ThreadId, seq: u64, at_ms: i64) -> Result<bool> {
    let seq = i64::try_from(seq)?;
    let deleted = conn.execute(
        "DELETE FROM remote_cards WHERE node_id = ?1 AND thread_id = ?2 AND card_seq <= ?3",
        params![node, id.as_str(), seq],
    )?;
    let recorded = conn.execute(
        "INSERT INTO remote_tombstones(node_id, thread_id, deleted_at_seq, deleted_at_ms)
         SELECT ?1, ?2, ?3, ?4 FROM remote_machines WHERE node_id = ?1
           AND (tombstone_floor IS NULL OR tombstone_floor < ?3)
           AND NOT EXISTS (SELECT 1 FROM remote_cards WHERE node_id = ?1 AND thread_id = ?2)
         ON CONFLICT(node_id, thread_id) DO UPDATE SET
           deleted_at_seq = excluded.deleted_at_seq, deleted_at_ms = excluded.deleted_at_ms
         WHERE excluded.deleted_at_seq > remote_tombstones.deleted_at_seq",
        params![node, id.as_str(), seq, at_ms],
    )?;
    Ok(deleted != 0 || recorded != 0)
}

fn delete_card(conn: &Connection, node: &str, id: &ThreadId) -> Result<()> {
    conn.execute(
        "DELETE FROM remote_cards WHERE node_id = ?1 AND thread_id = ?2",
        params![node, id.as_str()],
    )?;
    Ok(())
}

fn prune_tombstones(conn: &Connection, node: &str) -> Result<()> {
    // Keep a fence at the highest pruned sequence so replay cannot resurrect a deleted card.
    let cutoff: Option<(i64, String)> = conn
        .query_row(
            "SELECT deleted_at_seq, thread_id FROM remote_tombstones WHERE node_id = ?1
         ORDER BY deleted_at_seq DESC, thread_id DESC LIMIT 1 OFFSET ?2",
            params![node, MAX_TOMBSTONES_PER_MACHINE],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((seq, id)) = cutoff {
        conn.execute(
            "UPDATE remote_machines SET tombstone_floor = max(coalesce(tombstone_floor, ?2), ?2)
             WHERE node_id = ?1",
            params![node, seq],
        )?;
        conn.execute(
            "DELETE FROM remote_tombstones WHERE node_id = ?1 AND (deleted_at_seq, thread_id) <= (?2, ?3)",
            params![node, seq, id],
        )?;
    }
    Ok(())
}

fn ensure_snapshot_current(
    conn: &Connection,
    node: &str,
    seq: u64,
    incoming: &BTreeMap<&ThreadId, &ThreadCard>,
    old: &BTreeMap<ThreadId, (String, u64)>,
) -> Result<()> {
    let stale: bool = conn.query_row(
        "SELECT remote_seq > ?2 OR coalesce(tombstone_floor > ?2, 0) OR EXISTS (
            SELECT 1 FROM remote_tombstones WHERE node_id = ?1 AND deleted_at_seq > ?2
         ) FROM remote_machines WHERE node_id = ?1",
        params![node, i64::try_from(seq)?],
        |row| row.get(0),
    )?;
    if stale {
        return Err(CacheError::StaleFrame);
    }
    let mut deleted = conn.prepare(
        "SELECT 1 FROM remote_tombstones WHERE node_id = ?1 AND thread_id = ?2 AND deleted_at_seq >= ?3",
    )?;
    for (id, card) in incoming {
        if old.get(id).is_some_and(|(_, seq)| *seq > card.card_seq)
            || deleted.exists(params![node, id.as_str(), i64::try_from(card.card_seq)?])?
        {
            return Err(CacheError::StaleFrame);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "remote_card_cache/tests.rs"]
mod tests;

#[cfg(test)]
mod hygiene_tests {
    use super::*;

    #[test]
    fn new_cache_enables_incremental_vacuum_and_limits_journal() {
        let dir = tempfile::tempdir().unwrap();
        let cache = RemoteCardCache::open(dir.path().join("cache.sqlite")).unwrap();
        let vacuum: i64 = cache
            .conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        let limit: i64 = cache
            .conn
            .pragma_query_value(None, "journal_size_limit", |r| r.get(0))
            .unwrap();
        assert_eq!(vacuum, 2);
        assert_eq!(limit, 33_554_432);
    }

    #[test]
    fn maintenance_reclaims_pages_and_truncates_wal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.sqlite");
        let mut cache = RemoteCardCache::open(&path).unwrap();
        cache.conn.execute_batch("CREATE TABLE waste(data BLOB); INSERT INTO waste SELECT zeroblob(1000000); DELETE FROM waste;").unwrap();
        let before: i64 = cache
            .conn
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap();
        assert!(before > 0);
        assert!(
            std::fs::metadata(path.with_extension("sqlite-wal"))
                .unwrap()
                .len()
                > 32768
        );
        assert!(
            before <= 256,
            "one maintenance pass frees up to 256 pages: {before}"
        );
        // One write runs one maintenance pass (every write in tests): it frees every free page, not one per pass.
        cache
            .apply_delta("node", "gen", "epoch", 0, &[], &[])
            .unwrap();
        let after: i64 = cache
            .conn
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap();
        assert_eq!(after, 0, "freelist {before} -> {after}");
        assert!(
            std::fs::metadata(path.with_extension("sqlite-wal"))
                .unwrap()
                .len()
                <= 32768
        );
    }

    #[test]
    fn a_pinned_reader_never_stalls_peer_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.sqlite");
        let mut cache = RemoteCardCache::open(&path).unwrap();
        cache
            .apply_delta("node", "gen", "epoch", 0, &[], &[])
            .unwrap();
        // Another connection (a reader in this process or another) holds a read transaction open.
        let pin = Connection::open(&path).unwrap();
        pin.execute_batch("BEGIN").unwrap();
        let _: i64 = pin
            .query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| row.get(0))
            .unwrap();
        for seq in 1..4 {
            let started = std::time::Instant::now();
            cache
                .apply_delta("node", "gen", "epoch", seq, &[], &[])
                .unwrap();
            assert!(
                started.elapsed() < Duration::from_secs(1),
                "delta {seq} waited {:?} for the pinned reader",
                started.elapsed()
            );
        }
        pin.execute_batch("COMMIT").unwrap();
    }

    #[test]
    fn peer_change_rolls_back_when_eviction_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut cache = RemoteCardCache::open(dir.path().join("cache.sqlite")).unwrap();
        cache
            .apply_delta("node", "gen", "epoch", 1, &[], &[])
            .unwrap();
        cache.conn.execute_batch("CREATE TRIGGER reject_eviction BEFORE DELETE ON remote_cards BEGIN SELECT RAISE(ABORT, 'eviction failed'); END; INSERT INTO remote_cards(node_id, thread_id, status, updated_at_ms, card_seq, pinned, card_json) VALUES ('node', 'card', 'idle', 0, 1, 0, '{}');").unwrap();
        let result = cache.apply_peer_delta("node", "gen", "epoch", 2, &[], &[], "new", 0);
        assert!(result.is_err());
        assert_eq!(
            cache
                .load_machine_cursor("node")
                .unwrap()
                .unwrap()
                .remote_seq,
            1
        );
    }
}
