//! Read marks and `ThreadCard.unread` (contracts step 2, owner decision): `mark_read` keeps
//! `lastReadSeq` per thread in `<dataDir>/ui-state.json` (UI state, never thread history), and
//! the host derives `unread` when it serves a card: the thread's newest line not from the person
//! (an agent item, a bot message, a request) is newer than the read mark.
//!
//! GOAT 2 design (v1 keeps `lastVisitedAt` per thread instead). Writes are batched: a mark sets a
//! dirty flag and a background task rewrites the file at most every 500 ms, keeping keys it does
//! not own (pin order, visits).

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use goat2_contracts::{LogEvent, LogLine, ThreadCard, ThreadId, TurnItemBody};
use serde_json::{Map, Value};

use crate::core::Host;

const FILE: &str = "ui-state.json";
const KEY: &str = "lastReadSeq";
const WAKE_KEY: &str = "snoozeWake";
const SCAN_PAGE: usize = 64;
const SCAN_PAGES: usize = 4;

/// A host snooze-timer wake persisted in `ui-state.json` until `lastReadSeq` passes `seq` or the
/// thread is replied to, snoozed, settled, archived, or pinned. Manual unsnooze never writes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TimerWake {
    pub(crate) seq: u64,
    pub(crate) at: String,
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
    /// [noted]).
    news: HashMap<ThreadId, u64>,
    /// Threads whose news seq is being scanned outside the lock (an append meanwhile records
    /// its seq in [Attention::news] directly).
    scanning: std::collections::HashSet<ThreadId>,
    generations: HashMap<ThreadId, u64>,
    pending: std::collections::HashSet<ThreadId>,
    pending_notify: std::sync::Arc<tokio::sync::Notify>,
    dirty: bool,
    /// Wakes the writer when [Attention::dirty] is set (P4-B: it sleeps otherwise).
    dirty_notify: std::sync::Arc<tokio::sync::Notify>,
}

impl Attention {
    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.dirty_notify.notify_one();
    }
}

fn path(host: &Host) -> PathBuf {
    host.options().data_dir.join(FILE)
}

/// A line the person did not write: what makes a thread unread.
pub fn is_news(line: &LogLine) -> bool {
    match &line.event {
        LogEvent::ItemCompleted(done) => {
            !matches!(done.item.body, TurnItemBody::UserMessage { .. })
        }
        LogEvent::UserNotified(_) | LogEvent::RequestOpened(_) => true,
        LogEvent::InputAccepted(i) => !i.from.is_human(),
        _ => false,
    }
}

fn load(host: &Host, a: &mut Attention) {
    if a.loaded {
        return;
    }
    a.loaded = true;
    let Ok(bytes) = std::fs::read(path(host)) else {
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
            if crate::thread_actions::rules::parse_ms(at).is_some() {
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
        card.pinned_at
            .as_deref()
            .and_then(crate::thread_actions::rules::parse_ms),
        crate::thread_actions::rules::parse_ms(&wake.at),
    ) && pinned >= wake_ms
    {
        return None;
    }
    Some(wake.at.clone())
}

/// Tentatively registers a timer-driven wake right before `store.append_if` commits under the
/// thread's publish lock so the very first broadcast card already carries `woke_at`. Returns
/// `(should_record, previous_wake)`; `should_record == false` when the user already dismissed this
/// exact expired `snoozedUntil` via `mark_read` before the timer fired.
pub(crate) fn begin_timer_wake(
    host: &Host,
    thread: &ThreadId,
    expected_seq: u64,
    at: &str,
) -> (bool, Option<TimerWake>) {
    let mut a = host.inner.bot.state().attention.lock().expect("attention");
    load(host, &mut a);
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
/// Returns `false` if `mark_read` acknowledged this exact expired snooze while the append was in
/// flight (clearing the tentative wake instead of committing it).
pub(crate) fn commit_timer_wake(host: &Host, thread: &ThreadId, actual_seq: u64, at: &str) -> bool {
    let mut a = host.inner.bot.state().attention.lock().expect("attention");
    load(host, &mut a);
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
pub(crate) fn clear_acked_expired_snooze(host: &Host, thread: &ThreadId) {
    let mut a = host.inner.bot.state().attention.lock().expect("attention");
    a.acked_expired_snooze.remove(thread);
}

/// Restores prior wake state if the conditional timer-wake write raced or failed.
pub(crate) fn rollback_timer_wake(host: &Host, thread: &ThreadId, previous: Option<TimerWake>) {
    let mut a = host.inner.bot.state().attention.lock().expect("attention");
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
pub(crate) fn forget(host: &Host, thread: &ThreadId) {
    let mut a = host.inner.bot.state().attention.lock().expect("attention");
    load(host, &mut a);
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

/// The newest news seq of a thread, from the end of its log.
fn scan_news(host: &Host, thread: &ThreadId) -> u64 {
    let store = host.store();
    let Some(mut before) = store.last_seq(thread).map(|s| s + 1) else {
        return 0;
    };
    for _ in 0..SCAN_PAGES {
        let Ok((lines, older)) = store.read_page(thread, before, SCAN_PAGE) else {
            return 0;
        };
        if let Some(line) = lines.iter().rev().find(|l| is_news(l)) {
            return line.seq;
        }
        match lines.first() {
            Some(first) if older => before = first.seq,
            _ => return 0,
        }
    }
    0
}

/// Hook (every appended batch): keep the news seq current and clear wakes superseded by human
/// replies, re-snoozes, settlements, or archiving.
pub(crate) fn noted(host: &Host, thread: &ThreadId, lines: &[LogLine]) {
    let news_seq = lines.iter().rev().find(|l| is_news(l)).map(|l| l.seq);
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
    let mut a = host.inner.bot.state().attention.lock().expect("attention");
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
        load(host, &mut a);
        if a.wakes.get(thread).is_some_and(|wake| seq >= wake.seq) {
            a.wakes.remove(thread);
            a.mark_dirty();
        }
    }
}

/// The card as the UI sees it: `unread` and `woke_at` derived from persisted UI state. Memory
/// only once the thread's newest-news seq is cached; the first serve of a thread may read up to
/// 256 log lines (never under the attention lock, which is dropped for the scan). Callers holding
/// another lock (Host::publish_refreshed under the publish-order lock) serve once before taking
/// it.
pub(crate) fn serve(host: &Host, mut card: ThreadCard) -> ThreadCard {
    let mut a = host.inner.bot.state().attention.lock().expect("attention");
    load(host, &mut a);
    let read = a.read.get(&card.id).copied().unwrap_or(0);
    card.woke_at = active_woke_at(&card, read, a.wakes.get(&card.id));
    if read >= card.applied_seq || card.applied_seq <= 1 {
        card.unread = false;
        return card;
    }
    let news = match a.news.get(&card.id) {
        Some(seq) => *seq,
        None => {
            // The log scan reads disk: never under the attention lock, which every append
            // (Host::publish -> noted) takes.
            a.scanning.insert(card.id.clone());
            let generation = a.generations.get(&card.id).copied().unwrap_or(0);
            drop(a);
            let scanned = scan_news(host, &card.id);
            let mut a = host.inner.bot.state().attention.lock().expect("attention");
            a.scanning.remove(&card.id);
            if a.generations.get(&card.id).copied().unwrap_or(0) != generation {
                card.unread = false;
                return card;
            }
            let entry = a.news.entry(card.id.clone()).or_insert(0);
            *entry = (*entry).max(scanned);
            *entry
        }
    };
    card.unread = news > read;
    card
}

/// Memory-only overlay for a snapshot; unknown history is resolved after the answer.
pub(crate) fn serve_snapshot(host: &Host, mut card: ThreadCard) -> (ThreadCard, bool) {
    let a = host.inner.bot.state().attention.lock().expect("attention");
    let read = a.read.get(&card.id).copied().unwrap_or(0);
    card.woke_at = active_woke_at(&card, read, a.wakes.get(&card.id));
    let known = read >= card.applied_seq || card.applied_seq <= 1;
    let news = a.news.get(&card.id).copied();
    card.unread = news.is_some_and(|seq| seq > read) && !known;
    (card, !known && news.is_none())
}

/// One host-wide worker coalesces subscriptions and performs at most one scan at a time.
pub(crate) fn refresh_snapshots(host: &Host, threads: Vec<ThreadId>) {
    let mut a = host.inner.bot.state().attention.lock().expect("attention");
    a.pending.extend(threads);
    a.pending_notify.notify_one();
}

fn start_snapshot_worker(host: &Host) {
    let h = host.clone();
    let task = tokio::spawn(async move {
        let notify = h
            .inner
            .bot
            .state()
            .attention
            .lock()
            .expect("attention")
            .pending_notify
            .clone();
        loop {
            let id = {
                let mut a = h.inner.bot.state().attention.lock().expect("attention");
                match a.pending.iter().next().cloned() {
                    Some(id) => {
                        a.pending.remove(&id);
                        Some(id)
                    }
                    None => None,
                }
            };
            let Some(id) = id else {
                notify.notified().await;
                continue;
            };
            let h2 = h.clone();
            if let Err(err) = tokio::task::spawn_blocking(move || {
                h2.note_read_refreshed(&id);
                h2.publish_refreshed(&id);
            })
            .await
            {
                tracing::warn!(%err, "snapshot unread refresh failed");
            }
        }
    });
    host.track(&task);
}

/// `mark_read {threadId, seq}`: the person read the thread up to `seq` (marks only move
/// forward). Returns the card to send again.
pub(crate) fn mark_read(host: &Host, thread: &ThreadId, seq: u64) -> Option<ThreadCard> {
    let card = host.store().card(thread)?;
    let last = host.store().last_seq(thread).unwrap_or(card.applied_seq);
    let advanced = {
        let mut a = host.inner.bot.state().attention.lock().expect("attention");
        load(host, &mut a);
        let mark = a.read.entry(thread.clone()).or_insert(0);
        let next = (*mark).max(seq.min(last));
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
            && crate::thread_actions::rules::parse_ms(until)
                .is_some_and(|until_ms| until_ms <= crate::thread_actions::rules::now_ms())
        {
            a.acked_expired_snooze
                .insert(thread.clone(), until.to_owned());
            if a.wakes.get(thread).is_some_and(|wake| wake.at == until) {
                a.wakes.remove(thread);
                a.mark_dirty();
            }
        }
        advanced
    };
    host.settle(thread, card.open_asks, |s| s.read(advanced));
    Some(serve(host, card))
}

/// Write the file if marks changed (atomic replace, serialized per host).
pub fn flush(host: &Host) -> std::io::Result<()> {
    let _flush_guard = host
        .inner
        .bot
        .state()
        .attention_flush
        .lock()
        .expect("attention flush");
    let bytes = {
        let mut a = host.inner.bot.state().attention.lock().expect("attention");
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
    let target = path(host);
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = target.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, target)
}

/// Start the batched writer.
pub fn start(host: &Host) {
    let wake = {
        let mut a = host.inner.bot.state().attention.lock().expect("attention");
        load(host, &mut a);
        a.dirty_notify.clone()
    };
    start_snapshot_worker(host);
    let h = host.clone();
    let task = tokio::spawn(async move {
        let mut backoff = goat2_host_kit::backoff::WriteRetryBackoff::default(); // #5619: no 500 ms spam on a full disk
        loop {
            wake.notified().await;
            tokio::time::sleep(backoff.delay()).await; // 500 ms batching, longer after failed writes
            let h2 = h.clone();
            let outcome = match tokio::task::spawn_blocking(move || flush(&h2)).await {
                Ok(result) => result.map_err(|err| err.to_string()),
                Err(err) => Err(format!("the flush task failed: {err}")),
            };
            // still unsaved: dirty again at once, so the next wake (or the shutdown flush) writes it
            if backoff.settle(FILE, outcome) {
                h.inner
                    .bot
                    .state()
                    .attention
                    .lock()
                    .expect("attention")
                    .mark_dirty();
            }
        }
    });
    host.track(&task);
}

/// For tests: the read marks as stored.
pub fn stored_marks(data_dir: &std::path::Path) -> HashMap<String, u64> {
    std::fs::read(data_dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get(KEY).cloned())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{CardUpdate, WsHost};
    use crate::core::HostOptions;
    use std::sync::Arc;

    #[tokio::test]
    async fn legacy_snapshot_is_refreshed_after_historical_scan() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let id = host.bots_snapshot()[0].session_thread_id.clone();
        host.store()
            .append(
                &id,
                vec![LogEvent::UserNotified(goat2_contracts::UserNotified {
                    stall: None,
                    run_id: None,
                    kind: goat2_contracts::NotifyKind::Result,
                    text: "ready".into(),
                    source: None,
                })],
            )
            .unwrap();
        host.inner
            .bot
            .state()
            .attention
            .lock()
            .unwrap()
            .news
            .remove(&id);
        let (initial, unknown) = host.serve_snapshot_card(host.store().card(&id).unwrap());
        assert!(unknown);
        assert!(!initial.unread);
        let mut rx = host.watch_cards();
        host.refresh_snapshot_cards(vec![id.clone()]);
        let refreshed = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(CardUpdate::Refreshed(card)) = rx.recv().await
                    && card.id == id
                {
                    break card;
                }
            }
        })
        .await
        .expect("historical card refresh");
        assert!(refreshed.unread);
        assert!(
            host.serve_snapshot_card(host.store().card(&id).unwrap())
                .0
                .unread
        );
    }
}
