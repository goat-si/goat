//! Write-side mutations (`apply_delta`, `replace_snapshot`, `apply_tombstones`, eviction/purge)
//! for [`RemoteCardCache`].

use std::collections::{BTreeMap, HashSet};

use rusqlite::{Connection, TransactionBehavior, params};

use super::sql::{
    bump_revision, cached_card, delete_card, ensure_snapshot_current, evict_cards, finish_peer,
    load_cursor, now_ms, prune_tombstones, remove_card, save_cursor, update_name, upsert_card,
    write_card,
};
use super::{CacheError, PeerDeltaBatchItem, RemoteCardCache, ReplaceDiff, Result};
use crate::contract::{ThreadCard, ThreadId};

impl RemoteCardCache {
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

    /// Applies a drained batch of peer deltas in a single SQLite write transaction, isolating
    /// each delta inside a `SAVEPOINT`. If a delta fails, its savepoint rolls back, that machine is
    /// purged inside the same transaction, all subsequent deltas for that machine in the batch are
    /// skipped, and `(node_id, error)` is returned so the mirror marks it untrusted. Other machines
    /// in the batch still commit cleanly.
    pub fn apply_peer_delta_batch(
        &mut self,
        items: &[PeerDeltaBatchItem<'_>],
    ) -> Result<Vec<(String, CacheError)>> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        self.maintain_periodically()?;
        let mut tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut failed_nodes = HashSet::new();
        let mut failures = Vec::new();
        for item in items {
            if failed_nodes.contains(item.node_id) {
                continue;
            }
            let step = {
                let sp = tx.savepoint()?;
                let res = load_cursor(&sp, item.node_id).and_then(|cursor| {
                    let generation = cursor
                        .and_then(|c| c.generation)
                        .filter(|g| !g.is_empty())
                        .ok_or(CacheError::SnapshotRequired)?;
                    apply_delta_in_tx(
                        &sp,
                        item.node_id,
                        &generation,
                        item.remote_epoch,
                        item.remote_seq,
                        item.cards,
                        item.removals,
                        Some((item.name, item.max_cards)),
                    )
                });
                match res {
                    Ok(()) => {
                        sp.commit()?;
                        Ok(())
                    }
                    Err(err) => Err(err),
                }
            };
            if let Err(err) = step {
                failed_nodes.insert(item.node_id.to_owned());
                tx.execute(
                    "DELETE FROM remote_machines WHERE node_id = ?1",
                    [item.node_id],
                )?;
                failures.push((item.node_id.to_owned(), err));
            }
        }
        tx.commit()?;
        Ok(failures)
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
        apply_delta_in_tx(
            &tx,
            node_id,
            generation,
            remote_epoch,
            remote_seq,
            cards,
            removals,
            peer,
        )?;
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
                    (row.get::<_, String>(1)?, super::sql::read_seq(row, 2)?),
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

#[allow(
    clippy::too_many_arguments,
    reason = "one peer change (node, generation, epoch, seq, cards, removals, name, eviction cap) commits as one unit"
)]
fn apply_delta_in_tx(
    tx: &Connection,
    node_id: &str,
    generation: &str,
    remote_epoch: &str,
    remote_seq: u64,
    cards: &[ThreadCard],
    removals: &[(ThreadId, u64)],
    peer: Option<(&str, usize)>,
) -> Result<()> {
    if let Some(saved) = load_cursor(tx, node_id)? {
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
        tx,
        node_id,
        Some(generation),
        remote_epoch,
        remote_seq,
        at_ms,
    )?;
    update_name(tx, node_id, cards)?;
    let mut changed = false;
    // Install removals first. This also handles a card followed by a removal in the same frame.
    for (id, seq) in removals {
        changed |= remove_card(tx, node_id, id, *seq, at_ms)?;
    }
    for card in cards {
        changed |= upsert_card(tx, node_id, card)?;
    }
    prune_tombstones(tx, node_id)?;
    bump_revision(tx, node_id, changed)?;
    if let Some((name, max_cards)) = peer {
        finish_peer(tx, node_id, name, max_cards)?;
    }
    Ok(())
}
