//! Read marks and `ThreadCard.unread` state machine (moved from `goat2-host-core::bot::attention`,
//! host free).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_contracts::{
    CommandError, LogEvent, LogLine, MarkReadManyResult, ReadMark, ReadMarkFailure, ThreadCard,
    ThreadId,
};
use serde_json::{Map, Value};

use crate::api::{Command, CommandValue, Reason, command_error};
use crate::push::dismiss::ThreadRead;
use crate::store::ThreadStore;
use crate::thread_rules as rules;

pub const FILE: &str = "ui-state.json";
const KEY: &str = "lastReadSeq";
const WAKE_KEY: &str = "snoozeWake";
const SCAN_PAGE: usize = 64;
const SCAN_PAGES: usize = 4;

/// A host snooze-timer wake persisted in `ui-state.json` until `lastReadSeq` passes `seq` or the
/// thread is replied to, snoozed, settled, archived, or pinned. Manual unsnooze never writes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimerWake {
    pub seq: u64,
    pub at: String,
}

/// Read marks and the newest-news cache.
#[derive(Debug, Default)]
pub struct Attention {
    loaded: bool,
    /// The whole file, so keys this module does not own survive a rewrite.
    doc: Map<String, Value>,
    read: HashMap<ThreadId, u64>,
    /// Active timer-driven snooze wakes keyed by thread id.
    wakes: HashMap<ThreadId, TimerWake>,
    /// Expired `snoozedUntil` timestamps already dismissed via `mark_read` before the host timer
    /// retired them (memory only: closes the millisecond race before `timers::wake` runs).
    acked_expired_snooze: HashMap<ThreadId, String>,
    /// Seq of the newest line not from the person, per thread (filled lazily, kept current by
    /// [noted_with]).
    news: HashMap<ThreadId, u64>,
    /// Threads whose news seq is being scanned outside the lock (an append meanwhile records
    /// its seq in [Attention::news] directly).
    scanning: HashSet<ThreadId>,
    generations: HashMap<ThreadId, u64>,
    pending: HashSet<ThreadId>,
    pending_notify: Arc<tokio::sync::Notify>,
    dirty: bool,
    /// Wakes the writer when [Attention::dirty] is set (P4-B: it sleeps otherwise).
    dirty_notify: Arc<tokio::sync::Notify>,
}

impl Attention {
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
        self.dirty_notify.notify_one();
    }

    pub fn pending_notify(&self) -> Arc<tokio::sync::Notify> {
        self.pending_notify.clone()
    }

    pub fn dirty_notify(&self) -> Arc<tokio::sync::Notify> {
        self.dirty_notify.clone()
    }

    pub fn pop_pending(&mut self) -> Option<ThreadId> {
        let id = self.pending.iter().next().cloned()?;
        self.pending.remove(&id);
        Some(id)
    }

    pub fn clear_news_cache(&mut self, thread: &ThreadId) {
        self.news.remove(thread);
    }
}

pub fn state_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// A line the person did not write: what makes a thread unread.
pub use goat2_host_store::is_news;
use goat2_host_store::is_news_for;

/// The store's persisted read mark and, when `thread_marks.through >= applied_seq`, its
/// authoritative newest news seq (avoiding a disk `scan_news` on cold threads).
fn stored_read_and_news(
    store: &dyn ThreadStore,
    thread: &ThreadId,
    applied_seq: u64,
) -> (u64, Option<u64>) {
    store
        .rollups()
        .and_then(|rollups| rollups.read_state(thread))
        .map_or((0, None), |state| {
            (
                state.read,
                (state.through >= applied_seq).then_some(state.news),
            )
        })
}

/// Read marks to make, and whether a person was there ([crate::push::dismiss::ThreadRead]).
#[derive(Debug, Clone)]
pub struct Reading {
    pub marks: Vec<ReadMark>,
    pub attended: bool,
}

/// What a mark_read or mark_read_many asks for, and the thread when it named just one. Any other command reads nothing.
pub fn reading(command: Command) -> (Reading, Option<ThreadId>) {
    let (marks, attended, one) = match command {
        Command::MarkRead {
            thread_id,
            seq,
            attended,
            ..
        } => {
            let one = Some(thread_id.clone());
            (vec![ReadMark { thread_id, seq }], attended, one)
        }
        Command::MarkReadMany {
            entries, attended, ..
        } => (entries, attended, None),
        _ => (Vec::new(), None, None),
    };
    let attended = attended.unwrap_or(true);
    (Reading { marks, attended }, one)
}

pub fn load_at(data_dir: &Path, a: &mut Attention) {
    if a.loaded {
        return;
    }
    a.loaded = true;
    let Ok(bytes) = std::fs::read(state_file_path(data_dir)) else {
        return;
    };
    let Ok(Value::Object(doc)) = serde_json::from_slice::<Value>(&bytes) else {
        tracing::warn!("ui-state.json is not a JSON object; read marks start empty");
        return;
    };
    if let Some(Value::Object(marks)) = doc.get(KEY) {
        for (id, seq) in marks {
            if let Some(seq) = seq.as_u64() {
                a.read.insert(ThreadId::new(id.clone()), seq);
            }
        }
    }
    if let Some(Value::Object(wakes)) = doc.get(WAKE_KEY) {
        for (id, entry) in wakes {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let Some(seq) = obj.get("seq").and_then(Value::as_u64) else {
                continue;
            };
            let Some(at) = obj.get("at").and_then(Value::as_str) else {
                continue;
            };
            if rules::parse_ms(at).is_some() {
                a.wakes.insert(
                    ThreadId::new(id.clone()),
                    TimerWake {
                        seq,
                        at: at.to_owned(),
                    },
                );
            }
        }
    }
    a.doc = doc;
}

fn active_woke_at(card: &ThreadCard, read: u64, wake: Option<&TimerWake>) -> Option<String> {
    let wake = wake?;
    if card.snoozed_until.is_some()
        || card.settled_at.is_some()
        || card.archived_at.is_some()
        || card.applied_seq < wake.seq
        || read >= wake.seq
        || card.last_snooze_wake_at.as_deref() != Some(wake.at.as_str())
    {
        return None;
    }
    if let (Some(pinned), Some(wake_ms)) = (
        card.pinned_at.as_deref().and_then(rules::parse_ms),
        rules::parse_ms(&wake.at),
    ) && pinned >= wake_ms
    {
        return None;
    }
    Some(wake.at.clone())
}

/// Tentatively registers a timer-driven wake right before `store.append_if` commits under the
/// thread's publish lock so the very first broadcast card already carries `woke_at`.
pub fn begin_timer_wake_with(
    data_dir: &Path,
    attention: &Mutex<Attention>,
    thread: &ThreadId,
    expected_seq: u64,
    at: &str,
) -> (bool, Option<TimerWake>) {
    let mut a = attention.lock().expect("attention");
    load_at(data_dir, &mut a);
    if a.acked_expired_snooze
        .get(thread)
        .is_some_and(|acked| acked == at)
    {
        return (false, None);
    }
    let prev = a.wakes.insert(
        thread.clone(),
        TimerWake {
            seq: expected_seq,
            at: at.to_owned(),
        },
    );
    (true, prev)
}

/// Finalizes a committed timer wake and marks `ui-state.json` dirty for persistence.
pub fn commit_timer_wake_with(
    data_dir: &Path,
    attention: &Mutex<Attention>,
    thread: &ThreadId,
    actual_seq: u64,
    at: &str,
) -> bool {
    let mut a = attention.lock().expect("attention");
    load_at(data_dir, &mut a);
    let read = a.read.get(thread).copied().unwrap_or(0);
    if a.acked_expired_snooze.remove(thread).as_deref() == Some(at) || read >= actual_seq {
        if a.wakes.remove(thread).is_some() {
            a.mark_dirty();
        }
        return false;
    }
    a.wakes.insert(
        thread.clone(),
        TimerWake {
            seq: actual_seq,
            at: at.to_owned(),
        },
    );
    a.mark_dirty();
    true
}

/// Clears any pending expired-snooze acknowledgement after a suppressed timer wake commits.
pub fn clear_acked_expired_snooze_with(attention: &Mutex<Attention>, thread: &ThreadId) {
    let mut a = attention.lock().expect("attention");
    a.acked_expired_snooze.remove(thread);
}

/// Restores prior wake state if the conditional timer-wake write raced or failed.
pub fn rollback_timer_wake_with(
    attention: &Mutex<Attention>,
    thread: &ThreadId,
    previous: Option<TimerWake>,
) {
    let mut a = attention.lock().expect("attention");
    match previous {
        Some(prev) => {
            a.wakes.insert(thread.clone(), prev);
        }
        None => {
            a.wakes.remove(thread);
        }
    }
}

/// Drops read and wake UI state when a thread is deleted.
pub fn forget_with(data_dir: &Path, attention: &Mutex<Attention>, thread: &ThreadId) {
    let mut a = attention.lock().expect("attention");
    load_at(data_dir, &mut a);
    let removed_read = a.read.remove(thread).is_some();
    let removed_wake = a.wakes.remove(thread).is_some();
    a.acked_expired_snooze.remove(thread);
    a.news.remove(thread);
    a.pending.remove(thread);
    *a.generations.entry(thread.clone()).or_default() += 1;
    if removed_read || removed_wake {
        a.mark_dirty();
    }
}

/// The newest news seq of a thread, from the end of its log. None: a bot's quiet runs fill every page looked at here,
/// and only the store's own scan ([goat2_host_store::Rollups::resolve_thread]) goes further.
fn scan_news(store: &dyn ThreadStore, card: &ThreadCard) -> Option<u64> {
    let thread = &card.id;
    let bot = card.kind == goat2_contracts::ThreadKind::Bot;
    let Some(mut before) = store.last_seq(thread).map(|s| s + 1) else {
        return Some(0);
    };
    for _ in 0..SCAN_PAGES {
        let Ok((lines, older)) = store.read_page(thread, before, SCAN_PAGE) else {
            return Some(0);
        };
        if let Some(line) = lines.iter().rev().find(|l| is_news_for(l, bot)) {
            return Some(line.seq);
        }
        match lines.first() {
            Some(first) if older => before = first.seq,
            _ => return Some(0),
        }
    }
    (!bot || store.rollups().is_none()).then_some(0)
}

/// Hook (every appended batch): keep the news seq current and clear wakes superseded by human
/// replies, re-snoozes, settlements, or archiving.
pub fn noted_with(
    data_dir: &Path,
    attention: &Mutex<Attention>,
    card: &ThreadCard,
    lines: &[LogLine],
) {
    let thread = &card.id;
    let bot = card.kind == goat2_contracts::ThreadKind::Bot;
    let news_seq = lines
        .iter()
        .rev()
        .find(|l| is_news_for(l, bot))
        .map(|l| l.seq);
    let clear_wake_seq = lines
        .iter()
        .rev()
        .find(|line| match &line.event {
            LogEvent::InputAccepted(i) => i.from.is_human(),
            LogEvent::ThreadChanged(c) => {
                matches!(c.snoozed_until, Some(Some(_)))
                    || matches!(c.settled_at, Some(Some(_)))
                    || matches!(c.archived_at, Some(Some(_)))
                    || matches!(c.pinned_at, Some(Some(_)))
            }
            _ => false,
        })
        .map(|l| l.seq);
    let clears_acked_snooze = lines.iter().any(|line| {
        matches!(
            &line.event,
            LogEvent::ThreadChanged(c) if matches!(c.snoozed_until, Some(Some(_)))
        )
    });
    if news_seq.is_none() && clear_wake_seq.is_none() && !clears_acked_snooze {
        return;
    }
    let mut a = attention.lock().expect("attention");
    if let Some(seq) = news_seq {
        if let Some(known) = a.news.get_mut(thread) {
            *known = (*known).max(seq);
        } else if a.scanning.contains(thread) {
            // A scan is running without the lock: this newer line wins over what it finds.
            a.news.insert(thread.clone(), seq);
        }
    }
    if clears_acked_snooze {
        a.acked_expired_snooze.remove(thread);
    }
    if let Some(seq) = clear_wake_seq {
        load_at(data_dir, &mut a);
        if a.wakes.get(thread).is_some_and(|wake| seq >= wake.seq) {
            a.wakes.remove(thread);
            a.mark_dirty();
        }
    }
}

fn held(attention: &Mutex<Attention>) -> MutexGuard<'_, Attention> {
    attention.lock().expect("attention")
}

/// The card as the UI sees it: `unread` and `woke_at` derived from persisted UI state.
pub fn serve_with(
    data_dir: &Path,
    attention: &Mutex<Attention>,
    store: &dyn ThreadStore,
    mut card: ThreadCard,
) -> ThreadCard {
    // Before the attention lock, which every append takes: the store's lock is held through its writes.
    let (stored, stored_news) = stored_read_and_news(store, &card.id, card.applied_seq);
    let mut a = held(attention);
    load_at(data_dir, &mut a);
    let own = a.read.get(&card.id).copied().unwrap_or(0);
    let read = own.max(stored);
    if own > stored
        && let Some(rollups) = store.rollups()
    {
        drop(a);
        rollups.note_read(&card.id, own);
        a = held(attention);
    }
    card.woke_at = active_woke_at(&card, read, a.wakes.get(&card.id));
    if read >= card.applied_seq || card.applied_seq <= 1 {
        card.unread = false;
        return card;
    }
    let news = match (a.news.get(&card.id).copied(), stored_news) {
        (Some(seq), Some(mark)) => seq.max(mark),
        (Some(seq), None) => seq,
        // Use `thread_marks.news` directly without inserting into `a.news`, so an in-place epoch
        // rewrite (which resets `RollupIndex.through = 0`) is never shadowed by stale `a.news`.
        (None, Some(mark)) => mark,
        (None, None) => {
            // The log scan reads disk: never under the attention lock, which every append
            // (Host::publish -> noted) takes.
            a.scanning.insert(card.id.clone());
            let generation = a.generations.get(&card.id).copied().unwrap_or(0);
            drop(a);
            let scanned = scan_news(store, &card);
            let mut a = held(attention);
            a.scanning.remove(&card.id);
            if a.generations.get(&card.id).copied().unwrap_or(0) != generation {
                card.unread = false;
                return card;
            }
            let Some(scanned) = scanned else {
                // Not cached: the snapshot worker has the store look further, then serves the card again.
                a.pending.insert(card.id.clone());
                a.pending_notify.notify_one();
                card.unread = false;
                return card;
            };
            let entry = a.news.entry(card.id.clone()).or_insert(0);
            *entry = (*entry).max(scanned);
            *entry
        }
    };
    card.unread = news > read;
    card
}

/// Memory-only overlay for a snapshot; unknown history is resolved after the answer.
pub fn serve_snapshot_with(
    attention: &Mutex<Attention>,
    store: &dyn ThreadStore,
    mut card: ThreadCard,
) -> (ThreadCard, bool) {
    let (stored, stored_news) = stored_read_and_news(store, &card.id, card.applied_seq);
    let a = attention.lock().expect("attention");
    let read = a.read.get(&card.id).copied().unwrap_or(0).max(stored);
    card.woke_at = active_woke_at(&card, read, a.wakes.get(&card.id));
    let known = read >= card.applied_seq || card.applied_seq <= 1;
    let news = match (a.news.get(&card.id).copied(), stored_news) {
        (Some(cached), Some(mark)) => Some(cached.max(mark)),
        (Some(cached), None) => Some(cached),
        (None, Some(mark)) => Some(mark),
        (None, None) => None,
    };
    card.unread = news.is_some_and(|seq| seq > read) && !known;
    (card, !known && news.is_none())
}

/// Queue threads for the background historical snapshot scanner.
pub fn refresh_snapshots_with(attention: &Mutex<Attention>, threads: Vec<ThreadId>) {
    let mut a = attention.lock().expect("attention");
    a.pending.extend(threads);
    a.pending_notify.notify_one();
}

/// One mark per thread, in the order first named, each with the highest seq asked for.
pub fn merge_read_marks(marks: Vec<ReadMark>) -> Vec<ReadMark> {
    let mut at: HashMap<ThreadId, usize> = HashMap::with_capacity(marks.len());
    let mut merged: Vec<ReadMark> = Vec::with_capacity(marks.len());
    for mark in marks {
        if let Some(&i) = at.get(&mark.thread_id) {
            merged[i].seq = merged[i].seq.max(mark.seq);
        } else {
            at.insert(mark.thread_id.clone(), merged.len());
            merged.push(mark);
        }
    }
    merged
}

/// The answer to a [reading]: one gone thread refuses mark_read; mark_read_many names each with that refusal.
#[allow(clippy::result_large_err)] // -- the error type every command answers with
pub fn marked_value(
    one: Option<ThreadId>,
    missing: Vec<ThreadId>,
) -> Result<CommandValue, CommandError> {
    let refusal = command_error(Reason::ThreadNotFound, "thread not found");
    if one.is_some() {
        return if missing.is_empty() {
            Ok(CommandValue {
                thread_id: one,
                ..Default::default()
            })
        } else {
            Err(refusal)
        };
    }
    let failed = missing
        .into_iter()
        .map(|thread_id| ReadMarkFailure {
            thread_id,
            code: refusal.code,
            reason: refusal.reason.clone(),
        })
        .collect();
    Ok(CommandValue {
        mark_read_many: Some(Box::new(MarkReadManyResult { failed })),
        ..Default::default()
    })
}

/// Advances the marks of the threads this host has under one attention lock, so the writer wakes
/// once for all of them. Returns each card with whether its stored mark advanced, and the threads
/// that are gone.
pub fn mark_found(
    data_dir: &Path,
    attention: &Mutex<Attention>,
    store: &dyn ThreadStore,
    reading: Reading,
) -> (Vec<(ThreadCard, ThreadRead)>, Vec<ThreadId>) {
    let last = |card: &ThreadCard| store.last_seq(&card.id).unwrap_or(card.applied_seq);
    mark_found_by(data_dir, attention, &|id| store.card(id), &last, reading)
}

/// [mark_found] with its two reads of the store passed in.
fn mark_found_by(
    data_dir: &Path,
    attention: &Mutex<Attention>,
    card_of: &dyn Fn(&ThreadId) -> Option<ThreadCard>,
    last_seq: &dyn Fn(&ThreadCard) -> u64,
    reading: Reading,
) -> (Vec<(ThreadCard, ThreadRead)>, Vec<ThreadId>) {
    let (mut found, mut missing) = (Vec::with_capacity(reading.marks.len()), Vec::new());
    for mark in merge_read_marks(reading.marks) {
        match card_of(&mark.thread_id) {
            Some(card) => {
                let last = last_seq(&card);
                found.push((card, mark.seq.min(last)));
            }
            None => missing.push(mark.thread_id),
        }
    }
    let marked: Vec<_> = {
        let mut a = attention.lock().expect("attention");
        load_at(data_dir, &mut a);
        let advance = |(card, seq): (ThreadCard, u64)| {
            let read = ThreadRead {
                seq,
                attended: reading.attended,
                advanced: advance_read_mark(&mut a, &card, seq),
            };
            (card, read)
        };
        found.into_iter().map(advance).collect()
    };
    // A thread deleted since it was read has already been forgotten: drop the mark made after that.
    let (kept, gone): (Vec<_>, Vec<_>) = marked
        .into_iter()
        .partition(|(card, _)| card_of(&card.id).is_some());
    for (card, _) in gone {
        forget_with(data_dir, attention, &card.id);
        missing.push(card.id);
    }
    (kept, missing)
}

/// Advance the read mark and clear wakes / expired snooze state for `mark_read`. Returns whether
/// the stored read mark advanced.
fn advance_read_mark(a: &mut Attention, card: &ThreadCard, seq: u64) -> bool {
    let thread = &card.id;
    let mark = a.read.entry(thread.clone()).or_insert(0);
    let next = (*mark).max(seq);
    let advanced = next != *mark;
    if advanced {
        *mark = next;
        a.mark_dirty();
    }
    if a.wakes.get(thread).is_some_and(|wake| next >= wake.seq) {
        a.wakes.remove(thread);
        a.mark_dirty();
    }
    if let Some(until) = card.snoozed_until.as_deref()
        && rules::parse_ms(until).is_some_and(|until_ms| until_ms <= rules::now_ms())
    {
        a.acked_expired_snooze
            .insert(thread.clone(), until.to_owned());
        if a.wakes.get(thread).is_some_and(|wake| wake.at == until) {
            a.wakes.remove(thread);
            a.mark_dirty();
        }
    }
    advanced
}

/// Write the file if marks changed (atomic replace, serialized per host).
pub fn flush_with(
    data_dir: &Path,
    attention: &Mutex<Attention>,
    flush_lock: &Mutex<()>,
) -> std::io::Result<()> {
    let _flush_guard = flush_lock.lock().expect("attention flush");
    let bytes = {
        let mut a = attention.lock().expect("attention");
        if !a.dirty {
            return Ok(());
        }
        a.dirty = false;
        let marks: Map<String, Value> = a
            .read
            .iter()
            .map(|(id, seq)| (id.to_string(), Value::from(*seq)))
            .collect();
        let wakes: Map<String, Value> = a
            .wakes
            .iter()
            .map(|(id, wake)| {
                let mut entry = Map::new();
                entry.insert("seq".to_owned(), Value::from(wake.seq));
                entry.insert("at".to_owned(), Value::from(wake.at.clone()));
                (id.to_string(), Value::Object(entry))
            })
            .collect();
        let mut doc = a.doc.clone();
        doc.insert(KEY.to_owned(), Value::Object(marks));
        doc.insert(WAKE_KEY.to_owned(), Value::Object(wakes));
        a.doc = doc.clone();
        serde_json::to_vec_pretty(&Value::Object(doc)).map_err(std::io::Error::other)?
    };
    let target = state_file_path(data_dir);
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = target.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, target)
}

/// For tests: the read marks as stored.
pub fn stored_marks(data_dir: &Path) -> HashMap<String, u64> {
    std::fs::read(state_file_path(data_dir))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get(KEY).cloned())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "attention_tests.rs"]
mod tests;
