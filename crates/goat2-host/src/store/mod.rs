//! Thread store seam over `goat2-thread-store` (lane A).
//!
//! The host uses [ThreadStore]; [LaneAStore] implements it with lane A's `Store` (per-thread
//! folders, `cards.sqlite`, batched card writes, startup settlement, blobs). Lane A's API is
//! synchronous: body reads (`read_after`, `read_page`, `latest_checkpoint_seq`) may block and
//! are called from `spawn_blocking`; appends are short and called inline.
//!
//! The store writes `checkpoint` itself after every `run.finished` and settles runs left active
//! when it opens (`StartupReport.settled`); the host never writes either.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    BlobRef, CardCursor, Epoch, Fold, LogEvent, LogLine, ResetReason, ThreadCard, ThreadCreated,
    ThreadCursor, ThreadId,
};
use goat2_thread_store::{CardFilter, Store, StoreOptions};
pub use goat2_thread_store::{Result as StoreResult, StartupReport, StoreError};

/// Request id of the resend request for an unknown run (`resend:<runId>`).
pub use goat2_thread_store::fold::resend_request_id;

/// What an append produced.
#[derive(Debug, Clone)]
pub struct Appended {
    pub lines: Vec<LogLine>,
    pub card: ThreadCard,
    pub fold: Fold,
}

/// Cards changed after a cursor, or every card with a reset.
#[derive(Debug, Clone)]
pub struct CardsAfter {
    pub reset: Option<ResetReason>,
    pub cards: Vec<ThreadCard>,
    pub cursor: CardCursor,
}

/// The store operations the host uses.
pub trait ThreadStore: Send + Sync + 'static {
    /// Card index generation, new on every start.
    fn index_epoch(&self) -> Epoch;
    /// Create the folder and write the header plus `thread.created` (seq 1).
    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended>;
    /// Append events in order; the store assigns seq and `at`, validates and folds. Batches with
    /// `run.started` (the send boundary) are on disk when this returns.
    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended>;
    /// [ThreadStore::append] only if the thread is still at `expected` (its epoch and last seq);
    /// `Ok(None)` (nothing written) when another write came first or the thread is gone or was
    /// made again under the same id. Lets a decision made on a card commit only on that same
    /// card (thread actions, timers): pass [card_cursor] of the card decided on.
    fn append_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        // Not atomic: stores used in tests only. [LaneAStore] overrides it atomically.
        if self.card(id).map(|c| card_cursor(&c)).as_ref() != Some(expected) {
            return Ok(None);
        }
        self.append(id, events).map(Some)
    }
    /// Read the thread's card, build the events from it and append them as one step, so the
    /// events are decided on the card they commit on; `Ok(None)` when `build` returns nothing.
    /// [LaneAStore] holds its per-thread write lock across the read and the append.
    fn append_decided(
        &self,
        id: &ThreadId,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        // Not atomic: stores used in tests only. [LaneAStore] overrides it atomically.
        let card = self
            .card(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let events = build(&card);
        if events.is_empty() {
            return Ok(None);
        }
        self.append(id, events).map(Some)
    }
    fn card(&self, id: &ThreadId) -> Option<ThreadCard>;
    /// [ThreadStore::card] with a failed first-touch read returned as an error instead of
    /// `None`, for callers that must tell a deleted thread from an unreadable one (search).
    fn card_checked(&self, id: &ThreadId) -> StoreResult<Option<ThreadCard>> {
        Ok(self.card(id))
    }
    fn fold(&self, id: &ThreadId) -> Option<Fold>;
    /// Every card, ordered by `cardSeq`.
    fn cards(&self) -> Vec<ThreadCard>;
    /// Cards with `cardSeq` after the cursor; every card + a reset when the cursor is from
    /// another epoch, past the end or before a deletion.
    fn cards_after(&self, after: Option<&CardCursor>) -> CardsAfter;
    fn delete(&self, id: &ThreadId) -> StoreResult<()>;
    fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch>;
    /// Last written seq.
    fn last_seq(&self, id: &ThreadId) -> Option<u64>;
    /// Lines with `seq > after`, oldest first.
    fn read_after(&self, id: &ThreadId, after: u64) -> StoreResult<Vec<LogLine>>;
    /// Up to `limit` lines with `seq < before`, oldest first, and whether older lines exist.
    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)>;
    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>>;
    /// Seq of the latest `checkpoint` line.
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>>;
    /// Write batched in-run card updates (called on a timer).
    fn flush(&self) -> StoreResult<()>;
}

/// [ThreadStore] over lane A's `goat2_thread_store::Store`.
pub struct LaneAStore {
    store: Store,
    /// One write lock per thread, held across every append so [ThreadStore::append_if] checks
    /// the card and appends as one step, and by delete. Entries are never removed, so every
    /// writer of an id always meets the same lock (one small entry per thread ever seen in this
    /// process). The fold comes from lane A's `Store::fold` and
    /// `Appended.fold` (kept in its card.json and slot), so no write re-reads a thread's log;
    /// the host's own fold cache, which replayed the log on a cold thread, is gone (P5-T).
    writes: Mutex<HashMap<ThreadId, Arc<Mutex<()>>>>,
}

const PAGE: u32 = 512;

impl LaneAStore {
    /// Lines with `seq > after`, oldest first, read forward by raw seq: lines of event types this
    /// build does not know are skipped (the log format's forward rule); a known type that does not
    /// parse is a corrupt log.
    fn read_after_forward(&self, id: &ThreadId, after: u64) -> StoreResult<Vec<LogLine>> {
        let mut out = Vec::new();
        let mut next = after;
        loop {
            let raw = self.store.read_raw(id, next, PAGE)?;
            if raw.is_empty() {
                return Ok(out);
            }
            next += raw.len() as u64;
            for text in raw {
                match serde_json::from_str::<LogLine>(&text) {
                    Ok(line) => out.push(line),
                    Err(e) => {
                        let value: serde_json::Value =
                            serde_json::from_str(&text).unwrap_or_default();
                        let known = value
                            .get("type")
                            .and_then(serde_json::Value::as_str)
                            .is_none_or(|t| LogEvent::TYPE_TAGS.contains(&t));
                        if known {
                            return Err(StoreError::CorruptLog {
                                thread: id.to_string(),
                                detail: format!("a line after seq {after} does not parse: {e}"),
                            });
                        }
                    }
                }
            }
        }
    }

    /// Open `<data_dir>`: lane A settles runs left active and reports them.
    pub fn open(data_dir: &Path) -> StoreResult<(Self, StartupReport)> {
        let (store, report) = Store::open(data_dir, StoreOptions::default())?;
        Ok((
            Self {
                store,
                writes: Mutex::new(HashMap::new()),
            },
            report,
        ))
    }

    fn write_lock(&self, id: &ThreadId) -> Arc<Mutex<()>> {
        self.writes
            .lock()
            .expect("writes")
            .entry(id.clone())
            .or_default()
            .clone()
    }

    fn append_locked(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        let appended = self.store.append(id, events)?;
        Ok(Appended {
            lines: appended.lines,
            card: appended.card,
            fold: appended.fold,
        })
    }
}

impl ThreadStore for LaneAStore {
    fn index_epoch(&self) -> Epoch {
        self.store.index_epoch()
    }

    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
        let lock = self.write_lock(id);
        let _write = lock.lock().expect("write");
        let card = self.store.create_thread(Some(id.clone()), created)?;
        let lines = self.store.read(id, None)?.lines;
        let fold = self.store.fold(id)?.unwrap_or_default();
        Ok(Appended { lines, card, fold })
    }

    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        let lock = self.write_lock(id);
        let _write = lock.lock().expect("write");
        self.append_locked(id, events)
    }

    fn append_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        let lock = self.write_lock(id);
        let _write = lock.lock().expect("write");
        // A store error (a failed first-touch read) is returned, not taken for a change.
        if self.store.card(id)?.map(|c| card_cursor(&c)).as_ref() != Some(expected) {
            return Ok(None);
        }
        self.append_locked(id, events).map(Some)
    }

    fn append_decided(
        &self,
        id: &ThreadId,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        let lock = self.write_lock(id);
        let _write = lock.lock().expect("write");
        let card = self
            .store
            .card(id)?
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let events = build(&card);
        if events.is_empty() {
            return Ok(None);
        }
        self.append_locked(id, events).map(Some)
    }

    fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
        self.store.card(id).ok().flatten()
    }

    fn card_checked(&self, id: &ThreadId) -> StoreResult<Option<ThreadCard>> {
        self.store.card(id)
    }

    fn fold(&self, id: &ThreadId) -> Option<Fold> {
        self.store.fold(id).ok().flatten()
    }

    fn cards(&self) -> Vec<ThreadCard> {
        let mut cards = self.store.find(&CardFilter::default());
        cards.sort_by_key(|c| c.card_seq);
        cards
    }

    fn cards_after(&self, after: Option<&CardCursor>) -> CardsAfter {
        let read = self.store.cards_after(after);
        CardsAfter {
            reset: read.reset,
            cards: read.cards,
            cursor: read.cursor,
        }
    }

    fn delete(&self, id: &ThreadId) -> StoreResult<()> {
        let lock = self.write_lock(id);
        let _write = lock.lock().expect("write");
        self.store.delete_thread(id)
    }

    fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
        self.card(id).map(|c| c.epoch)
    }

    fn last_seq(&self, id: &ThreadId) -> Option<u64> {
        self.card(id).map(|c| c.applied_seq)
    }

    fn read_after(&self, id: &ThreadId, after: u64) -> StoreResult<Vec<LogLine>> {
        let Some(head) = self.last_seq(id) else {
            return Err(StoreError::ThreadMissing(id.to_string()));
        };
        let mut out: Vec<LogLine> = Vec::new();
        let mut before = head + 1;
        while before > after + 1 {
            let page = self.store.read_page(id, before, PAGE)?;
            let Some(first) = page.lines.first().map(|l| l.seq) else {
                // A whole page of event types this build does not know (forward-compatible lines
                // readers skip): the page says nothing about where it started, so read the rest
                // forward by raw seq instead of stopping short (P5-S review).
                if page.has_more {
                    return self.read_after_forward(id, after);
                }
                break;
            };
            let mut lines: Vec<LogLine> =
                page.lines.into_iter().filter(|l| l.seq > after).collect();
            lines.append(&mut out);
            out = lines;
            if !page.has_more || first <= after + 1 {
                break;
            }
            before = first;
        }
        Ok(out)
    }

    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)> {
        let head = self.last_seq(id).unwrap_or(0);
        let before = before.min(head + 1);
        let page = self
            .store
            .read_page(id, before, limit.clamp(1, PAGE as usize) as u32)?;
        Ok((page.lines, page.has_more))
    }

    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
        self.store.read_blob(id, blob)
    }

    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
        let Some(head) = self.last_seq(id) else {
            return Ok(None);
        };
        let mut before = head + 1;
        loop {
            let page = self.store.read_page(id, before, PAGE)?;
            if let Some(line) = page
                .lines
                .iter()
                .rev()
                .find(|l| matches!(l.event, LogEvent::Checkpoint(_)))
            {
                return Ok(Some(line.seq));
            }
            match page.lines.first() {
                Some(first) if page.has_more => before = first.seq,
                _ => return Ok(None),
            }
        }
    }

    fn flush(&self) -> StoreResult<()> {
        self.store.flush()
    }
}

/// Current cursor of a thread.
pub fn thread_cursor(store: &dyn ThreadStore, id: &ThreadId) -> Option<ThreadCursor> {
    Some(ThreadCursor {
        epoch: store.thread_epoch(id)?,
        seq: store.last_seq(id)?,
    })
}

/// The thread position a card was folded at (its epoch and `appliedSeq`), for
/// [ThreadStore::append_if].
pub fn card_cursor(card: &ThreadCard) -> ThreadCursor {
    ThreadCursor {
        epoch: card.epoch.clone(),
        seq: card.applied_seq,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{
        EngineConfig, FollowUpMode, InputAccepted, InputMode, InputSource, ModelSelection,
        RuntimeMode, ThreadKind,
    };

    #[test]
    fn concurrent_appends_keep_the_cached_fold_in_seq_order() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        let id = ThreadId::new("t");
        store
            .create(
                &id,
                ThreadCreated {
                    kind: ThreadKind::User,
                    title: "t".into(),
                    project_id: None,
                    bot_id: None,
                    side_chat_of: None,
                    parent: None,
                    engine: EngineConfig {
                        provider_instance_id: "codex".into(),
                        model_selection: ModelSelection {
                            instance_id: "codex".into(),
                            model: "m".into(),
                            options: None,
                        },
                        runtime_mode: RuntimeMode::FullAccess,
                        cwd: "/tmp".into(),
                    },
                    follow_up_mode: FollowUpMode::Steer,
                },
            )
            .unwrap();
        let workers: Vec<_> = (0..8)
            .map(|w| {
                let (store, id) = (store.clone(), id.clone());
                std::thread::spawn(move || {
                    for i in 0..25 {
                        store
                            .append(
                                &id,
                                vec![LogEvent::InputAccepted(InputAccepted {
                                    input_id: format!("in_{w}_{i}").into(),
                                    from: InputSource::User,
                                    mode: InputMode::Followup,
                                    text: "x".into(),
                                    attachments: vec![],
                                    client_request_id: format!("k_{w}_{i}"),
                                })],
                            )
                            .unwrap();
                    }
                })
            })
            .collect();
        for w in workers {
            w.join().unwrap();
        }
        let in_log: Vec<String> = store
            .read_after(&id, 0)
            .unwrap()
            .into_iter()
            .filter_map(|l| match l.event {
                LogEvent::InputAccepted(i) => Some(i.input_id.to_string()),
                _ => None,
            })
            .collect();
        let cached: Vec<String> = store
            .fold(&id)
            .unwrap()
            .queued_inputs
            .into_iter()
            .map(|q| q.input_id.to_string())
            .collect();
        assert_eq!(in_log.len(), 200);
        assert_eq!(cached, in_log, "the cache follows the log order");
    }
}
