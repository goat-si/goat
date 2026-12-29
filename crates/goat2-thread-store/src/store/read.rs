//! Reads: cards, folds, subscriptions, pages and raw reads.

use std::collections::VecDeque;

use super::lifecycle::{LoadedSegment, load_segment_snapshot};
use super::*;

impl Store {
    /// The card of one thread (catching up its log tail on first touch).
    pub fn card(&self, id: &ThreadId) -> Result<Option<ThreadCard>> {
        let Some(slot) = self.slot(id) else {
            return Ok(None);
        };
        let mut slot = lock(&slot);
        if slot.is_deleted() {
            return Ok(None);
        }
        self.ensure_ready(&mut slot)?;
        Ok(Some(self.with_counts(slot.card.clone())))
    }

    /// Backfill `launched_by` onto a legacy top-level thread card whose `parent` and `launched_by`
    /// are both absent. Persists to `card.json` and the SQLite card index and emits
    /// `CardUpdate::Changed` without mutating the thread log (keeping log sequence numbers and
    /// fold replay deterministic). Returns `Ok(Some(card))` when updated, or `Ok(None)` when the
    /// thread is missing or already has `parent` or `launched_by`.
    pub fn backfill_launched_by(
        &self,
        id: &ThreadId,
        launched_by: LaunchLineage,
    ) -> Result<Option<ThreadCard>> {
        let Some(slot) = self.slot(id) else {
            return Ok(None);
        };
        let mut slot = lock(&slot);
        if slot.is_deleted() {
            return Ok(None);
        }
        self.ensure_ready(&mut slot)?;
        if slot.card.parent.is_some() || slot.card.launched_by.is_some() {
            return Ok(None);
        }
        // LH before the in-memory card changes: refused writes leave the card as it was.
        self.write_gate(&mut slot)?;
        self.sync_log(&mut slot)?;
        slot.card.launched_by = Some(launched_by);
        {
            let slot = &mut *slot;
            lock(&self.shared).put(&mut slot.card, &slot.fold, true);
        }
        if let Err(e) = self.write_cache(&mut slot) {
            slot.stale = true;
            slot.cache_error = Some(e.to_string());
            self.want_flush();
            return Err(e);
        }
        self.want_flush();
        Ok(Some(self.with_counts(slot.card.clone())))
    }

    /// Persist the owning host's confirmed repository identity (`repository_key`, `root_commit_sha`,
    /// `checkout`) onto the card cache (`card.json` + SQLite index) as one atomic generation without
    /// mutating `goat.jsonl`, `applied_seq`, or `updated_at`.
    ///
    /// Enforces the store's standard write invariants (`ensure_ready`, `write_gate`, `sync_log`)
    /// whenever an actual update is needed, while returning `Ok(false)` immediately without I/O
    /// when the stored card already matches or is deleted.
    pub fn update_repository_metadata(
        &self,
        id: &ThreadId,
        repository_key: Option<String>,
        root_commit_sha: Option<String>,
        checkout: Option<CardCheckout>,
    ) -> Result<bool> {
        let Some(slot) = self.slot(id) else {
            return Ok(false);
        };
        let mut slot = lock(&slot);
        if slot.is_deleted() {
            return Ok(false);
        }
        if slot.card.repository_key == repository_key
            && slot.card.root_commit_sha == root_commit_sha
            && slot.card.checkout == checkout
        {
            return Ok(false);
        }
        self.ensure_ready(&mut slot)?;
        if slot.card.repository_key == repository_key
            && slot.card.root_commit_sha == root_commit_sha
            && slot.card.checkout == checkout
        {
            return Ok(false);
        }
        // Standard store write gates before changing any in-memory or cached card state.
        self.write_gate(&mut slot)?;
        self.sync_log(&mut slot)?;
        let prev_key = slot.card.repository_key.clone();
        let prev_sha = slot.card.root_commit_sha.clone();
        let prev_checkout = slot.card.checkout.clone();
        slot.card.repository_key = repository_key;
        slot.card.root_commit_sha = root_commit_sha;
        slot.card.checkout = checkout;
        if let Err(e) = self.write_cache(&mut slot) {
            slot.card.repository_key = prev_key;
            slot.card.root_commit_sha = prev_sha;
            slot.card.checkout = prev_checkout;
            slot.stale = true;
            slot.cache_error = Some(e.to_string());
            self.want_flush();
            return Err(e);
        }
        {
            let slot = &mut *slot;
            lock(&self.shared).put(&mut slot.card, &slot.fold, false);
        }
        self.want_flush();
        Ok(true)
    }

    /// The fold of one thread (queued / held inputs, active run, open requests), caught up like
    /// `card`.
    pub fn fold(&self, id: &ThreadId) -> Result<Option<Fold>> {
        self.with_fold(id, Fold::clone)
    }

    /// What `read` finds in the thread's fold, without copying the fold. `read` runs under the
    /// thread's slot lock: it must be short and must not call the store.
    pub fn with_fold<T>(&self, id: &ThreadId, read: impl FnOnce(&Fold) -> T) -> Result<Option<T>> {
        let Some(slot) = self.slot(id) else {
            return Ok(None);
        };
        let mut slot = lock(&slot);
        if slot.is_deleted() {
            return Ok(None);
        }
        self.ensure_ready(&mut slot)?;
        Ok(Some(read(&slot.fold)))
    }

    /// Both the card and fold of one thread read atomically under the same slot lock so
    /// `card.applied_seq` and `fold` always match the exact same log position.
    pub fn card_and_fold(&self, id: &ThreadId) -> Result<Option<(ThreadCard, Fold)>> {
        let Some(slot) = self.slot(id) else {
            return Ok(None);
        };
        let mut slot = lock(&slot);
        if slot.is_deleted() {
            return Ok(None);
        }
        self.ensure_ready(&mut slot)?;
        Ok(Some((
            self.with_counts(slot.card.clone()),
            slot.fold.clone(),
        )))
    }

    /// This thread's incarnation: a number no other slot of this process had, fixed when the
    /// thread is created, restored or loaded, so it changes whenever the thread is deleted and
    /// created or restored again under the same id (a restore keeps the log's epoch and seqs).
    /// Readers that keep what they read of a log (the host's approval gates) check it across
    /// their read. `None` for a missing or deleted thread.
    pub fn incarnation(&self, id: &ThreadId) -> Option<u64> {
        let slot = self.slot(id)?;
        let slot = lock(&slot);
        (!slot.is_deleted()).then_some(slot.log_key)
    }

    /// Cards matching the filter, from memory (the card index), newest update first.
    pub fn find(&self, filter: &CardFilter) -> Vec<ThreadCard> {
        let shared = lock(&self.shared);
        let mut cards: Vec<ThreadCard> = shared
            .cards
            .values()
            .filter(|c| filter.matches(c))
            .cloned()
            .collect();
        cards.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
        cards
    }

    pub(super) fn cards_after_locked(shared: &Shared, after: Option<&CardCursor>) -> CardsRead {
        let cursor = CardCursor {
            remotes: Vec::new(),
            epoch: shared.epoch.clone(),
            card_seq: shared.max_card_seq(),
        };
        let reset = match after {
            None => None,
            Some(c) if c.epoch != shared.epoch => Some(ResetReason::EpochChanged),
            Some(c) if c.card_seq > shared.max_card_seq() => Some(ResetReason::InvalidCursor),
            // docs/structure/30_wire.md: no tombstones in Part 1; a cursor from before a deletion resets.
            Some(c) if c.card_seq < shared.last_deletion_seq => Some(ResetReason::ThreadMissing),
            Some(c) => {
                let cards: Vec<ThreadCard> = shared.cards.after(c.card_seq).cloned().collect();
                return CardsRead {
                    reset: None,
                    cards,
                    cursor,
                };
            }
        };
        let mut cards: Vec<ThreadCard> = shared.cards.values().cloned().collect();
        cards.sort_by_key(|c| c.card_seq);
        CardsRead {
            reset,
            cards,
            cursor,
        }
    }

    /// Changed cards after the cursor, or every card with a reset reason.
    pub fn cards_after(&self, after: Option<&CardCursor>) -> CardsRead {
        Self::cards_after_locked(&lock(&self.shared), after)
    }

    /// Number of indexed cards, without copying the snapshot.
    pub fn card_count(&self) -> usize {
        lock(&self.shared).cards.len()
    }

    /// Whether `pred` holds for any indexed card. It runs under the card lock, stops at the first
    /// match and copies nothing, so it may look only at the card it is given: a call back into
    /// this store would deadlock.
    pub fn any_card(&self, pred: impl FnMut(&ThreadCard) -> bool) -> bool {
        lock(&self.shared).cards.values().any(pred)
    }

    /// The cards `pred` holds for, ordered by `cardSeq`. Only those are copied. The same rule as
    /// for [Self::any_card]: `pred` runs under the card lock.
    pub fn cards_where(&self, mut pred: impl FnMut(&ThreadCard) -> bool) -> Vec<ThreadCard> {
        let mut cards: Vec<ThreadCard> = lock(&self.shared)
            .cards
            .values()
            .filter(|card| pred(card))
            .cloned()
            .collect();
        cards.sort_by_key(|card| card.card_seq);
        cards
    }

    /// Memory-only O(K) lookup of specific indexed cards by ID, ordered by `cardSeq`.
    /// Reads only the in-memory card index without calling `ensure_ready` or touching disk.
    pub fn cards_by_ids(&self, ids: &[ThreadId]) -> Vec<ThreadCard> {
        if ids.is_empty() {
            return Vec::new();
        }
        let shared = lock(&self.shared);
        let mut cards: Vec<ThreadCard> = ids
            .iter()
            .filter_map(|id| shared.cards.get(id).cloned())
            .collect();
        cards.sort_by_key(|card| card.card_seq);
        cards
    }

    /// Total open asks and resends across local cards, summed in place without cloning cards.
    pub fn local_open_asks_count(&self) -> u32 {
        lock(&self.shared)
            .cards
            .values()
            .filter(|card| card.machine.is_none())
            .fold(0u32, |acc, card| {
                acc.saturating_add(card.open_asks)
                    .saturating_add(card.open_resends.unwrap_or(0))
            })
    }

    /// The newest `cardSeq` the store has numbered (the cursor `cards_after` would answer), read
    /// without copying the card set.
    pub fn card_head(&self) -> u64 {
        lock(&self.shared).max_card_seq()
    }

    /// `cards_after` plus a live channel registered under the same lock.
    pub fn subscribe_cards(&self, after: Option<&CardCursor>) -> (CardsRead, Receiver<CardUpdate>) {
        let mut shared = lock(&self.shared);
        let read = Self::cards_after_locked(&shared, after);
        let (tx, rx) = sync_channel(SUB_CAPACITY);
        shared.subs.push(tx);
        (read, rx)
    }

    /// Read a thread from a cursor. See the cursor contract in DESIGN.md.
    pub fn read(&self, id: &ThreadId, after: Option<&ThreadCursor>) -> Result<ThreadRead> {
        let Some(slot) = self.slot(id) else {
            return Ok(ThreadRead {
                reset: Some(ResetReason::ThreadMissing),
                snapshot: None,
                lines: Vec::new(),
                cursor: None,
            });
        };
        let mut slot = lock(&slot);
        if slot.is_deleted() {
            return Ok(ThreadRead {
                reset: Some(ResetReason::ThreadMissing),
                snapshot: None,
                lines: Vec::new(),
                cursor: None,
            });
        }
        self.ensure_ready(&mut slot)?;
        self.read_locked(&mut slot, after)
            .map_err(|e| quarantine(&mut slot, replaced_outside(id, e)))
    }

    /// `read` plus a live channel registered under the thread lock, so no line falls between the
    /// replay and the live updates. A full channel drops the subscriber; resubscribe with the last
    /// cursor.
    pub fn subscribe_thread(
        &self,
        id: &ThreadId,
        after: Option<&ThreadCursor>,
    ) -> Result<(ThreadRead, Receiver<ThreadUpdate>)> {
        let slot = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut slot = lock(&slot);
        self.ensure_ready(&mut slot)?;
        let read = self
            .read_locked(&mut slot, after)
            .map_err(|e| quarantine(&mut slot, replaced_outside(id, e)))?;
        let (tx, rx) = sync_channel(SUB_CAPACITY);
        slot.subs.push(tx);
        Ok((read, rx))
    }

    pub(super) fn current_snapshot(&self, slot: &Slot) -> Snapshot {
        Snapshot {
            seq: slot.card.applied_seq,
            card: self.with_counts(slot.card.clone()),
            fold: slot.fold.clone(),
            from_checkpoint: false,
        }
    }

    /// A card leaving the store carries its current child counts (derived in memory, never
    /// stored with the card) and the newest cardSeq it was published at.
    pub(super) fn with_counts(&self, mut card: ThreadCard) -> ThreadCard {
        let shared = lock(&self.shared);
        card.children = shared.counts_for(&card.id);
        if let Some(held) = shared.cards.get(&card.id) {
            card.card_seq = card.card_seq.max(held.card_seq);
        }
        card
    }

    /// Lines with seq > `after` while within the replay limits. `None` when over the limits.
    pub(super) fn lines_after(&self, slot: &mut Slot, after: u64) -> Result<Option<Vec<LogLine>>> {
        let file = self.open_log_read(&slot.log_path())?;
        let mut out: Vec<LogLine> = Vec::new();
        let mut count = 0usize;
        let mut bytes = 0usize;
        let mut over = false;
        let id = slot.id.to_string();
        let mut hints = Vec::new();
        let mut reached_cursor = false;
        let mut oldest = u64::MAX;
        log::scan_back(
            &file,
            slot.header_end,
            slot.len,
            |start, raw| -> Result<bool> {
                let parsed = line::decode(raw).map_err(|detail| StoreError::CorruptLog {
                    thread: id.clone(),
                    detail,
                })?;
                let seq = parsed.seq();
                if seq.is_multiple_of(HINT_EVERY) {
                    hints.push((seq, start));
                }
                if seq <= after {
                    reached_cursor = true;
                    return Ok(false);
                }
                oldest = seq;
                count += 1;
                bytes += raw.len() + 1;
                if count > REPLAY_MAX_EVENTS || bytes > REPLAY_MAX_BYTES {
                    over = true;
                    return Ok(false);
                }
                if let Parsed::Event(line) = parsed {
                    out.push(*line);
                }
                Ok(true)
            },
        )?;
        slot.hints.extend(hints);
        // A cursor older than a compacted log's first line: replay never reads sealed segments, so
        // the reader is too far behind and gets a snapshot.
        if over || (!reached_cursor && oldest > after + 1) {
            return Ok(None);
        }
        out.reverse();
        Ok(Some(out))
    }

    /// The view for a reader with no usable cursor.
    pub(super) fn initial_view(&self, slot: &mut Slot) -> Result<(Option<Snapshot>, Vec<LogLine>)> {
        let file = self.open_log_read(&slot.log_path())?;
        let mut collected: Vec<LogLine> = Vec::new();
        let mut count = 0usize;
        let mut bytes = 0usize;
        let mut checkpoint: Option<(u64, Checkpoint)> = None;
        let mut over = false;
        let id = slot.id.to_string();
        log::scan_back(&file, slot.header_end, slot.len, |_, raw| -> Result<bool> {
            let parsed = line::decode(raw).map_err(|detail| StoreError::CorruptLog {
                thread: id.clone(),
                detail,
            })?;
            if let Parsed::Event(line) = &parsed
                && let LogEvent::Checkpoint(cp) = &line.event
                && WRITE_CHECKPOINTS
                && line::checkpoint_is_complete(raw)
            {
                checkpoint = Some((line.seq, (**cp).clone()));
                return Ok(false);
            }
            count += 1;
            bytes += raw.len() + 1;
            if count > REPLAY_MAX_EVENTS || bytes > REPLAY_MAX_BYTES {
                over = true;
                return Ok(false);
            }
            if let Parsed::Event(line) = parsed {
                collected.push(*line);
            }
            Ok(true)
        })?;
        if over {
            return Ok((Some(self.current_snapshot(slot)), Vec::new()));
        }
        collected.reverse();
        let snapshot = checkpoint.map(|(seq, cp)| {
            // A checkpoint from an older build can lack a derived count (step 3h-2 openResends).
            let mut card = cp.card;
            strip_wire_only(&mut card);
            fold::refresh_counts(&mut card, &cp.fold);
            let card = self.with_counts(card);
            Snapshot {
                seq,
                card,
                fold: cp.fold,
                from_checkpoint: true,
            }
        });
        Ok((snapshot, collected))
    }

    pub(super) fn read_locked(
        &self,
        slot: &mut Slot,
        after: Option<&ThreadCursor>,
    ) -> Result<ThreadRead> {
        let head = slot.card.applied_seq;
        let cursor = Some(ThreadCursor {
            epoch: slot.card.epoch.clone(),
            seq: head,
        });
        let reset = match after {
            None => None,
            Some(c) if c.epoch != slot.card.epoch => Some(ResetReason::EpochChanged),
            Some(c) if c.seq > head => Some(ResetReason::InvalidCursor),
            Some(c) if c.seq == head => {
                return Ok(ThreadRead {
                    reset: None,
                    snapshot: None,
                    lines: Vec::new(),
                    cursor,
                });
            }
            Some(c) => match self.lines_after(slot, c.seq)? {
                Some(lines) => {
                    return Ok(ThreadRead {
                        reset: None,
                        snapshot: None,
                        lines,
                        cursor,
                    });
                }
                None => Some(ResetReason::TooFarBehind),
            },
        };
        let (snapshot, lines) = self.initial_view(slot)?;
        Ok(ThreadRead {
            reset,
            snapshot,
            lines,
            cursor,
        })
    }

    /// Up to `limit` lines with seq < `before`, oldest first.
    pub fn read_page(&self, id: &ThreadId, before: u64, limit: u32) -> Result<Page> {
        let page = self.read_page_sized(id, before, limit)?;
        Ok(Page {
            lines: page.lines,
            has_more: page.has_more,
            first_seq: page.first_seq,
        })
    }

    /// Up to `limit` lines with seq < `before`, oldest first, carrying each line's raw JSONL byte
    /// size (`raw.len() + 1`).
    pub fn read_page_sized(&self, id: &ThreadId, before: u64, limit: u32) -> Result<SizedPage> {
        if limit == 0 || limit > PAGE_MAX {
            return Err(StoreError::InvalidLimit(limit));
        }
        let slot = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        // Quarantine the slot this read used, never a thread recreated under the same id since.
        self.read_page_sized_inner(&slot, before, limit)
            .map_err(|e| quarantine(&mut lock(&slot), replaced_outside(id, e)))
    }

    pub(super) fn read_page_sized_inner(
        &self,
        slot: &Arc<Mutex<Slot>>,
        before: u64,
        limit: u32,
    ) -> Result<SizedPage> {
        let mut slot = lock(slot);
        self.ensure_ready(&mut slot)?;
        let head = slot.card.applied_seq;
        if before > head + 1 {
            return Err(StoreError::InvalidCursor(format!(
                "before {before} is past the head {head}"
            )));
        }
        // Start from the nearest known line start at or after `before`.
        let start_hint = slot
            .hints
            .range(before..)
            .next()
            .map(|(seq, offset)| (*seq, *offset));
        let end = start_hint.map(|(_, offset)| offset).unwrap_or(slot.len);
        let file = self.open_log_read(&slot.log_path())?;
        let mut out: Vec<LogLine> = Vec::new();
        let mut line_bytes: Vec<usize> = Vec::new();
        let mut first_seq = None;
        let mut page_bytes = 0usize;
        let mut taken = 0usize;
        let mut full = false;
        let mut hot_first = None;
        let id_text = slot.id.to_string();
        let mut hints = Vec::new();
        log::scan_back(&file, slot.header_end, end, |start, raw| -> Result<bool> {
            let parsed = line::decode(raw).map_err(|detail| StoreError::CorruptLog {
                thread: id_text.clone(),
                detail,
            })?;
            let seq = parsed.seq();
            hot_first = Some(seq);
            if seq.is_multiple_of(HINT_EVERY) {
                hints.push((seq, start));
            }
            if seq >= before {
                return Ok(true);
            }
            // v1 threadHistoryPaging.ts:16-21: every page also stops at 1 MiB of encoded lines.
            if taken > 0 && page_bytes + raw.len() + 1 > REPLAY_MAX_BYTES {
                full = true;
                return Ok(false);
            }
            page_bytes += raw.len() + 1;
            taken += 1;
            first_seq = Some(seq);
            if let Parsed::Event(line) = parsed {
                out.push(*line);
                line_bytes.push(raw.len() + 1);
            }
            full = taken >= limit as usize;
            Ok(!full)
        })?;
        drop(file);
        slot.hints.extend(hints);
        // Nothing scanned because the cached offset of `before` (or a later line) is the hot file's
        // start: that line is the hot file's first.
        if hot_first.is_none()
            && let Some((seq, offset)) = start_hint
            && offset == slot.header_end
        {
            hot_first = Some(seq);
        }
        // Older lines of a compacted log are in sealed segments: page on into them, newest first.
        // Segments never change once written, so they are read after the thread lock is released.
        let segments = match hot_first.filter(|f| !full && *f > 1 && before > 1) {
            Some(hot_first) => self.segments_for_read(&slot, hot_first)?,
            None => Vec::new(),
        };
        drop(slot);
        {
            for seg in segments.iter().rev() {
                if full || seg.first >= before {
                    continue;
                }
                let segment_error = |detail: String| StoreError::CorruptLog {
                    thread: id_text.clone(),
                    detail: format!("segment {}-{}: {detail}", seg.first, seg.last),
                };
                match load_segment_snapshot(&id_text, seg)? {
                    LoadedSegment::Snapshot(snapshot) => {
                        let last_seq = before.saturating_sub(1).min(seg.last);
                        let start_idx = (last_seq - seg.first) as usize;
                        for idx in (0..=start_idx).rev() {
                            let raw = snapshot.line(idx);
                            let raw_len = raw.len() + 1;
                            if taken > 0 && page_bytes + raw_len > REPLAY_MAX_BYTES {
                                full = true;
                                break;
                            }
                            let expected_seq = seg.first + idx as u64;
                            let parsed =
                                line::decode(raw).map_err(|detail| StoreError::CorruptLog {
                                    thread: id_text.clone(),
                                    detail,
                                })?;
                            if parsed.seq() != expected_seq {
                                return Err(segment_error(format!(
                                    "expected seq {expected_seq}, found {}",
                                    parsed.seq()
                                )));
                            }
                            page_bytes += raw_len;
                            taken += 1;
                            first_seq = Some(expected_seq);
                            if let Parsed::Event(line) = parsed {
                                out.push(*line);
                                line_bytes.push(raw_len);
                            }
                            if taken >= limit as usize {
                                full = true;
                                break;
                            }
                        }
                    }
                    LoadedSegment::TooLarge => {
                        let budget = REPLAY_MAX_BYTES.saturating_sub(page_bytes);
                        let room = limit as usize - taken;
                        let mut window: VecDeque<Vec<u8>> = Default::default();
                        let mut window_bytes = 0usize;
                        let mut trimmed = false;
                        let mut seq = seg.first;
                        let max_records = seg.last.saturating_sub(seg.first).saturating_add(1);
                        let seg_total_cap = segment_read_decompressed_cap(seg.first, seg.last);
                        let mut seen_lines = 0u64;
                        segment::for_each_line_bounded(
                            seg,
                            Some(MAX_RECOVERY_LINE_BYTES),
                            seg_total_cap,
                            segment_error,
                            |raw| -> Result<bool> {
                                seen_lines += 1;
                                if seen_lines > max_records {
                                    return Err(segment_error(
                                        "segment has more lines than declared range".into(),
                                    ));
                                }
                                if seq >= before {
                                    return Ok(false);
                                }
                                seq += 1;
                                window_bytes += raw.len() + 1;
                                window.push_back(raw.to_vec());
                                while (window.len() > room
                                    || (window_bytes > budget && (window.len() > 1 || taken > 0)))
                                    && let Some(dropped) = window.pop_front()
                                {
                                    window_bytes -= dropped.len() + 1;
                                    trimmed = true;
                                }
                                Ok(true)
                            },
                        )?;
                        if seq < before.min(seg.last + 1) {
                            return Err(segment_error(format!(
                                "ends at seq {} instead of {}",
                                seq - 1,
                                seg.last
                            )));
                        }
                        let newest = seq - 1;
                        for (i, raw) in window.iter().rev().enumerate() {
                            let parsed =
                                line::decode(raw).map_err(|detail| StoreError::CorruptLog {
                                    thread: id_text.clone(),
                                    detail,
                                })?;
                            if parsed.seq() != newest - i as u64 {
                                return Err(segment_error(format!(
                                    "expected seq {}, found {}",
                                    newest - i as u64,
                                    parsed.seq()
                                )));
                            }
                            first_seq = Some(parsed.seq());
                            if let Parsed::Event(line) = parsed {
                                out.push(*line);
                                line_bytes.push(raw.len() + 1);
                            }
                        }
                        taken += window.len();
                        page_bytes += window_bytes;
                        full = trimmed || taken >= limit as usize;
                    }
                }
            }
        }
        out.reverse();
        line_bytes.reverse();
        Ok(SizedPage {
            has_more: first_seq.is_some_and(|s| s > 1),
            lines: out,
            line_bytes,
            first_seq,
        })
    }

    /// Raw JSON lines with seq > `after`, up to `limit`, oldest first. Works for threads this build
    /// cannot fold.
    pub fn read_raw(&self, id: &ThreadId, after: u64, limit: u32) -> Result<Vec<String>> {
        if limit == 0 || limit > PAGE_MAX {
            return Err(StoreError::InvalidLimit(limit));
        }
        let slot = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        self.read_raw_inner(id, &slot, after, limit)
            .map_err(|e| quarantine(&mut lock(&slot), replaced_outside(id, e)))
    }

    pub(super) fn read_raw_inner(
        &self,
        id: &ThreadId,
        slot: &Arc<Mutex<Slot>>,
        after: u64,
        limit: u32,
    ) -> Result<Vec<String>> {
        let slot = lock(slot);
        if slot.is_deleted() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        // Raw access works on threads with unsupported events, but not past a failed sync: those
        // bytes may not survive a power loss.
        if let Health::Poisoned(detail) = &slot.health {
            return Err(StoreError::Poisoned {
                thread: slot.id.to_string(),
                detail: detail.clone(),
            });
        }
        let file = self.open_log_read(&slot.log_path())?;
        let len = file.metadata()?.len();
        // A verified thread knows how much it wrote; a shorter file was replaced or truncated
        // outside the store, and reading it would quietly drop lines.
        let replaced =
            matches!(&slot.health, Health::Corrupt(detail) if detail.as_str() == REPLACED_OUTSIDE);
        if replaced
            || (matches!(slot.health, Health::Ready | Health::Unsupported { .. }) && len < slot.len)
        {
            return Err(StoreError::Io(std::io::ErrorKind::UnexpectedEof.into()));
        }
        let (_, header_end) = log::read_header(&file, len).map_err(|e| StoreError::CorruptLog {
            thread: slot.id.to_string(),
            detail: tail_problem(e).unwrap_or_else(|e| e.to_string()),
        })?;
        let mut out = Vec::new();
        let mut index = 0u64;
        // A compacted log's older lines come first, from its sealed segments.
        let (hot_first, _, _) = self.hot_lines(&slot.dir, &slot.id, None)?;
        if hot_first > 1 {
            let id_text = slot.id.to_string();
            for seg in self.segments_for_read(&slot, hot_first)? {
                let max_records = seg.last.saturating_sub(seg.first).saturating_add(1);
                if index.saturating_add(max_records) <= after {
                    index = index.saturating_add(max_records);
                    continue;
                }
                match load_segment_snapshot(&id_text, &seg)? {
                    LoadedSegment::Snapshot(snapshot) => {
                        let skip = after.saturating_sub(index) as usize;
                        for idx in skip..snapshot.len() {
                            out.push(String::from_utf8_lossy(snapshot.line(idx)).into_owned());
                            if out.len() >= limit as usize {
                                return Ok(out);
                            }
                        }
                        index += snapshot.len() as u64;
                    }
                    LoadedSegment::TooLarge => {
                        let seg_total_cap = segment_read_decompressed_cap(seg.first, seg.last);
                        let corrupt = |detail: String| StoreError::CorruptLog {
                            thread: id_text.clone(),
                            detail: format!("segment {}-{}: {detail}", seg.first, seg.last),
                        };
                        let mut seen_lines = 0u64;
                        segment::for_each_line_bounded(
                            &seg,
                            Some(MAX_RECOVERY_LINE_BYTES),
                            seg_total_cap,
                            corrupt,
                            |raw| -> Result<bool> {
                                seen_lines += 1;
                                if seen_lines > max_records {
                                    return Err(corrupt(
                                        "segment has more lines than declared range".into(),
                                    ));
                                }
                                index += 1;
                                if index > after {
                                    out.push(String::from_utf8_lossy(raw).into_owned());
                                }
                                Ok(out.len() < limit as usize)
                            },
                        )?;
                        if out.len() >= limit as usize {
                            return Ok(out);
                        }
                        if seen_lines != max_records {
                            return Err(corrupt(format!(
                                "{seen_lines} lines instead of {max_records}"
                            )));
                        }
                    }
                }
            }
        }
        log::scan_forward(&file, header_end, len, |_, raw| -> Result<bool> {
            index += 1;
            if index > after {
                out.push(String::from_utf8_lossy(raw).into_owned());
            }
            Ok(out.len() < limit as usize)
        })?;
        Ok(out)
    }

    /// Stream-scan a thread's persisted segments and hot log for `find_in_thread` (`Cmd+F`),
    /// optionally stopping at `upto_seq` (for inherited fork history) and respecting `cancelled`.
    pub fn find_in_thread(
        &self,
        id: &ThreadId,
        query: &str,
        upto_seq: Option<u64>,
        source_thread_id: Option<&ThreadId>,
        max_bytes: usize,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<crate::find::ThreadFindScan> {
        let trimmed = query.trim();
        let slot_arc = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        #[cfg(windows)]
        let (snapshots, snapshot);
        let (file, header_end, len, segments) = {
            let mut slot = lock(&slot_arc);
            self.ensure_ready(&mut slot)?;
            if trimmed.is_empty() {
                return Ok(crate::find::ThreadFindScan {
                    matches: Vec::new(),
                    total: 0,
                    truncated: false,
                    scanned_through_seq: slot.card.applied_seq,
                });
            }
            #[cfg(windows)]
            {
                snapshots = slot.log_snapshots.clone();
                snapshot = snapshots.read().unwrap_or_else(|p| p.into_inner());
            }
            let file = self.open_log_read(&slot.log_path())?;
            let (hot_first, _, _) = self.hot_lines_in(&file, &slot.id, None)?;
            let segments = if hot_first > 1 {
                self.segments_for_read(&slot, hot_first)?
            } else {
                Vec::new()
            };
            (file, slot.header_end, slot.len, segments)
        };
        let folded_query = crate::find::fold_find_case(query);
        let mut acc = crate::find::ThreadFindAccumulator::new();
        let mut stop = false;

        for seg in segments {
            if stop || cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            if let Some(limit) = upto_seq
                && seg.first > limit
            {
                break;
            }
            let seg_total_cap = segment_read_decompressed_cap(seg.first, seg.last);
            let corrupt = |detail: String| StoreError::CorruptLog {
                thread: id.to_string(),
                detail: format!("segment {}-{}: {detail}", seg.first, seg.last),
            };
            segment::for_each_line_bounded(
                &seg,
                Some(MAX_RECOVERY_LINE_BYTES),
                seg_total_cap,
                corrupt,
                |raw| -> Result<bool> {
                    if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                        stop = true;
                        return Ok(false);
                    }
                    if let Ok(line) = serde_json::from_slice::<LogLine>(raw) {
                        if let Some(limit) = upto_seq
                            && line.seq > limit
                        {
                            stop = true;
                            return Ok(false);
                        }
                        acc.observe(&line);
                    }
                    Ok(true)
                },
            )?;
        }

        if !stop && !cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            log::scan_forward(&file, header_end, len, |_, raw| -> Result<bool> {
                if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                    return Ok(false);
                }
                if let Ok(line) = serde_json::from_slice::<LogLine>(raw) {
                    if let Some(limit) = upto_seq
                        && line.seq > limit
                    {
                        return Ok(false);
                    }
                    acc.observe(&line);
                }
                Ok(true)
            })?;
        }

        drop(file);
        #[cfg(windows)]
        drop(snapshot);
        let scanned_through_seq = acc.scanned_through_seq;
        let mut sink = crate::find::FindCollectSink::new();
        acc.collect_matches(
            &folded_query,
            source_thread_id,
            max_bytes,
            cancelled,
            &mut sink,
        );
        Ok(crate::find::ThreadFindScan {
            matches: sink.matches,
            total: sink.total,
            truncated: sink.truncated,
            scanned_through_seq,
        })
    }
}
