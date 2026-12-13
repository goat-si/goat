//! Host-bound bot attention events (pure log/queue/paging logic lives in `goat2_host_ports::bot::alerts`).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
use goat2_contracts::ChannelAttentionKind;
use goat2_contracts::{BotProfile, ChannelAttentionEvent, GoatBotAlerts, LogLine, ThreadId};

use crate::core::Host;

pub use goat2_host_ports::bot::alerts::*;

fn commit(
    host: &Host,
    a: std::sync::MutexGuard<'_, Alerts>,
    writer: Option<std::sync::mpsc::Sender<FileWrite>>,
    written: Vec<ChannelAttentionEvent>,
) {
    commit_with(&host.inner.bot.state().alerts_seq, a, writer, written);
}

pub fn flush(host: &Host) {
    let writer = host
        .inner
        .bot
        .state()
        .alerts
        .lock()
        .expect("alerts")
        .writer
        .clone();
    let Some(writer) = writer else { return };
    let (done, wait) = std::sync::mpsc::channel();
    if writer.send(FileWrite::Flush(done)).is_ok()
        && wait
            .recv_timeout(std::time::Duration::from_secs(2))
            .is_err()
    {
        tracing::warn!("attention events not all written before shutdown");
    }
}

/// Load the events once at host start (reads attention.jsonl), so the publish path never does,
/// and start the settle timer: while events wait for a sequence it retries every 2 s, so a
/// store that could not be read at start catches up without any client reading the feed. While
/// nothing waits it is parked with no timer (P4-B 0 Hz idle); [noted] wakes it.
pub fn preload(host: &Host) {
    if let Err(err) = ensure_loaded(host) {
        tracing::warn!(%err, "attention events not loaded; retried every 2 s while events wait");
    }
    let newest = host.inner.bot.state().alerts.lock().expect("alerts").newest;
    host.inner.bot.state().alerts_seq.send_replace(newest);
    let h = host.clone();
    let wake = host.inner.bot.state().alerts_wake.clone();
    let task = tokio::spawn(async move {
        let mut every =
            goat2_host_kit::util::GatedInterval::new(std::time::Duration::from_secs(2), wake);
        loop {
            every.tick(|| waiting(&h)).await;
            let s = h.clone();
            let _ = tokio::task::spawn_blocking(move || settle(&s)).await;
        }
    });
    host.track(&task);
}

/// Whether events wait for a sequence.
fn waiting(host: &Host) -> bool {
    let a = host.inner.bot.state().alerts.lock().expect("alerts");
    !a.queue.is_empty() || a.lost > 0
}

/// Number what waits (blocking: may load the store from disk first, outside the alerts lock).
pub fn settle(host: &Host) {
    if let Err(err) = ensure_loaded(host) {
        tracing::warn!(%err, "attention events still wait: the event store cannot be read");
        return;
    }
    let mut a = host.inner.bot.state().alerts.lock().expect("alerts");
    let writer = writer_of(host, &mut a);
    let written = drain(&mut a, writer.as_ref());
    commit(host, a, writer, written);
}

/// Host shutdown: number what waits once more; what still cannot be numbered is lost, and said
/// so with each event id (a restart would not know about it).
pub fn settle_for_shutdown(host: &Host) {
    settle(host);
    let a = host.inner.bot.state().alerts.lock().expect("alerts");
    if a.queue.is_empty() {
        return;
    }
    for e in &a.queue {
        tracing::warn!(event = %e.event_id, "attention event lost at shutdown: the store could not be read");
    }
    tracing::warn!(count = a.queue.len(), "attention events lost at shutdown");
}

fn file(host: &Host) -> PathBuf {
    host.options().data_dir.join(FILE)
}

fn seq_file(host: &Host) -> PathBuf {
    host.options().data_dir.join(SEQ_FILE)
}

fn ensure_loaded(host: &Host) -> Result<(), AlertsError> {
    if host.inner.bot.state().alerts.lock().expect("alerts").loaded {
        return Ok(());
    }
    let loaded = read_loaded(host)?;
    let mut a = host.inner.bot.state().alerts.lock().expect("alerts");
    if !a.loaded {
        a.ids = loaded.events.iter().map(|e| e.event_id.clone()).collect();
        a.events = loaded.events;
        a.next = loaded.next;
        a.newest = loaded.newest;
        a.reserved = Arc::new(AtomicU64::new(loaded.reserved));
        a.requested = loaded.reserved;
        a.lost_through = loaded.lost_through;
        a.lost_ranges = loaded.lost_ranges;
        a.loaded = true;
    }
    // A store loaded after a failed preload: the watch moves to its newest now, not at the next
    // event (a feed waiting for an all-aged-out gap reads it from here).
    let newest = a.newest;
    drop(a);
    host.inner.bot.state().alerts_seq.send_if_modified(|seq| {
        if newest > *seq {
            *seq = newest;
            true
        } else {
            false
        }
    });
    Ok(())
}

/// Read both files and reserve the first block before any sequence is handed out. Two reads at
/// once are safe: the one installed first wins and the other is discarded. If the discarded one
/// read after the winner's reservation it wrote a higher one, which the winner's writer may
/// later lower; nothing at or above the winner's confirmed reservation was handed out, so no
/// sequence can repeat. Temp file names are unique, so the writes never tear each other.
fn read_loaded(host: &Host) -> Result<Loaded, AlertsError> {
    let (mut events, seq, torn) = read_store(&file(host), &seq_file(host))?;
    let newest = events
        .iter()
        .map(|e| e.sequence)
        .max()
        .unwrap_or(0)
        .max(seq.newest);
    let next = (newest + 1).max(seq.reserved).max(1);
    let reserved = next + SEQ_BLOCK;
    // Retention at load counts as lost (a skipped reservation block does not).
    let pruned = prune_events(&mut events);
    let mut lost_ranges = seq.lost.clone();
    if lost_ranges.is_empty() && seq.lost_through > 0 {
        // Written by a build before lost ranges: its summary is the prefix.
        lost_ranges.push((1, seq.lost_through));
    }
    if let Some(removed) = pruned.filter(|r| *r > 0) {
        add_range(&mut lost_ranges, (1, removed));
    }
    // Events inside a lost range (retired by a fold before a restart, still in the file) are
    // not loaded, so every read agrees with page_after.
    let before = events.len();
    events.retain(|e| {
        !lost_ranges
            .iter()
            .any(|&(s, end)| e.sequence >= s && e.sequence <= end)
    });
    let retired = events.len() != before;
    let lost_through = lost_ranges.last().map_or(0, |r| r.1);
    let record = SeqFile {
        reserved,
        newest,
        lost_through,
        lost: lost_ranges.clone(),
    };
    write_seq(&seq_file(host), &record).map_err(|err| {
        tracing::warn!(%err, "attention.seq not written");
        AlertsError::Reserve
    })?;
    // A torn line or events past retention leave the file: append never lands after a torn line.
    if (pruned.is_some() || torn || retired)
        && let Err(err) = rewrite_events(&file(host), &events)
    {
        tracing::warn!(%err, "attention.jsonl not rewritten");
        return Err(AlertsError::Read);
    }
    Ok(Loaded {
        events,
        next,
        newest,
        reserved,
        lost_through,
        lost_ranges,
    })
}

/// Whether `a.next` is reserved on disk. Asks the writer for the next block halfway through
/// this one; never waits (it runs inside Host::publish): when the block already ran out (the
/// writer is behind, or attention.seq cannot be written) it asks again and the caller drops the
/// event rather than hand out a sequence that could repeat.

fn writer_of(host: &Host, a: &mut Alerts) -> Option<std::sync::mpsc::Sender<FileWrite>> {
    if !a.loaded {
        return None;
    }
    if a.writer.is_none() {
        let seq = SeqFile {
            reserved: a.reserved.load(Ordering::SeqCst),
            newest: a.newest,
            lost_through: a.lost_through,
            lost: a.lost_ranges.clone(),
        };
        a.writer = Some(start_writer(
            file(host),
            seq_file(host),
            a.reserved.clone(),
            seq,
        ));
    }
    a.writer.clone()
}

/// New events join the queue behind any already waiting (arrival order), past the cap the
/// oldest is dropped; then the queue is numbered as far as the store and the reservation allow.

fn bot_for(host: &Host, thread: &ThreadId) -> Option<BotProfile> {
    let bot = if let Some(bot) = super::registry::bot_of_thread(host, thread) {
        Some(bot)
    } else {
        let parent = host.store().card(thread)?.parent?.thread_id;
        super::registry::bot_of_thread(host, &parent)
    }?;
    bot.archived_at.is_none().then_some(bot)
}

pub(crate) fn noted(host: &Host, thread: &ThreadId, lines: &[LogLine]) {
    let new = found(thread, lines);
    if new.is_empty() {
        return;
    }
    let Some(bot) = bot_for(host, thread) else {
        return;
    };
    let incoming: Vec<ChannelAttentionEvent> = new
        .into_iter()
        .map(|n| ChannelAttentionEvent {
            bot_id: bot.bot_id.clone(),
            request_id: n.request.as_ref().map(|r| r.request_id.clone()),
            request: n.request,
            // v1 attentionEventIdFor(task, generation, kind:identity); GOAT 2 threads have one
            // generation.
            event_id: format!("{}:1:{}:{}", n.thread, kind_word(&n.kind), n.identity),
            thread_id: n.thread,
            // Numbered by [drain], in arrival order.
            sequence: 0,
            kind: n.kind,
            generation: 1,
            occurred_at: crate::util::now_rfc3339(),
            bot_name: bot.name.clone(),
        })
        .collect();
    // Memory only: events that cannot be numbered yet (store not loaded, reservation used up)
    // wait in the queue for [settle]; nothing here reads the disk or waits.
    let mut a = host.inner.bot.state().alerts.lock().expect("alerts");
    let writer = writer_of(host, &mut a);
    let written = admit(&mut a, writer.as_ref(), incoming);
    commit(host, a, writer, written);
    if waiting(host) {
        host.inner.bot.state().alerts_wake.notify_one();
    }
}

/// Events after `sequence`, oldest first, at most [PAGE_SIZE] (v1 attention feed page).
/// Reads <dataDir>/attention.jsonl from disk on its first call after host start (blocking: call
/// that one from spawn_blocking, or once when the feed starts); memory only after that. While
/// the store cannot be read (preload failed) every call tries again and returns the error.
pub fn events_after(host: &Host, sequence: u64) -> Result<Vec<ChannelAttentionEvent>, AlertsError> {
    ensure_loaded(host)?;
    settle(host);
    let mut a = host.inner.bot.state().alerts.lock().expect("alerts");
    prune(&mut a);
    Ok(a.events
        .iter()
        .filter(|e| e.sequence > sequence)
        .take(PAGE_SIZE)
        .cloned()
        .collect())
}

/// One feed page after `sequence`, gap and events decided together under the alerts lock
/// (lane E, C5-22/C5-29). When a lost range begins at or right after `sequence + 1`, the page
/// opens with it as the gap, then the kept events after it; otherwise there is no gap. Either
/// way the events stop before the next lost range, so a page carries at most one gap and it
/// comes first, and at most [PAGE_SIZE] events. Numbers a restart's reservation skipped are
/// never a gap. Same disk rule as [events_after].
pub fn page_after(host: &Host, sequence: u64) -> Result<AttentionPage, AlertsError> {
    ensure_loaded(host)?;
    settle(host);
    let mut a = host.inner.bot.state().alerts.lock().expect("alerts");
    prune(&mut a);
    Ok(page_of(&a, sequence))
}

pub fn bounds(host: &Host) -> Result<AlertBounds, AlertsError> {
    ensure_loaded(host)?;
    settle(host);
    let mut a = host.inner.bot.state().alerts.lock().expect("alerts");
    prune(&mut a);
    Ok(AlertBounds {
        oldest_kept: a.events.first().map(|e| e.sequence),
        newest: a.newest,
        lost_through: a.lost_through,
    })
}

/// The newest handed-out sequence: set from the store at host start (0 only when the store has
/// none or could not be read), then on every new event (lane E's feed watches it).
pub fn watch(host: &Host) -> tokio::sync::watch::Receiver<u64> {
    host.inner.bot.state().alerts_seq.subscribe()
}

/// `goatBotAlerts` (default needs_you, owner O-5), from the host settings store
/// (`<dataDir>/settings.json`, lane E's [crate::settings]).
pub fn alerts_mode(host: &Host) -> GoatBotAlerts {
    host.inner.settings.get().goat_bot_alerts
}

/// Change `goatBotAlerts` through the host settings store (saved, then published to
/// `subscribe_settings`).
pub fn set_alerts_mode(host: &Host, mode: GoatBotAlerts) -> Result<(), String> {
    host.inner
        .settings
        .update(|s| s.goat_bot_alerts = mode)
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(id: &str) -> ChannelAttentionEvent {
        let mut e: ChannelAttentionEvent = serde_json::from_str(&line(0)).unwrap();
        e.event_id = id.to_owned();
        e
    }

    fn loaded_from(a: &mut Alerts, next: u64) {
        a.loaded = true;
        a.next = next;
        a.reserved = Arc::new(AtomicU64::new(next + SEQ_BLOCK));
        a.requested = next + SEQ_BLOCK;
    }

    /// Lane E 1: once events wait, a new one goes behind them, so sequences follow arrival.
    fn with(seqs: &[u64]) -> Alerts {
        let mut a = Alerts::default();
        loaded_from(&mut a, 1000);
        a.events = seqs
            .iter()
            .map(|s| {
                let mut e = ev(&format!("e{s}"));
                e.sequence = *s;
                e
            })
            .collect();
        a
    }

    fn seqs(p: &AttentionPage) -> Vec<u64> {
        p.events.iter().map(|e| e.sequence).collect()
    }

    /// Lane E case 1: a loss inside what would be one page is its own gap, in order.
    #[test]
    fn a_dropped_event_between_two_kept_ones_is_a_gap_of_its_own() {
        let mut a = with(&[1, 3]);
        record_lost(&mut a, (2, 2));
        let p = page_of(&a, 0);
        assert_eq!((p.gap, seqs(&p)), (None, vec![1]), "stops before the gap");
        let p = page_of(&a, 1);
        assert_eq!((p.gap, seqs(&p)), (Some((2, 2)), vec![3]));
        let p = page_of(&a, 3);
        assert_eq!((p.gap, seqs(&p)), (None, vec![]));
    }

    /// Lane E case 2: numbers a restart skipped are never a gap; a later drop is, and only for
    /// a client past what is still delivered.
    #[test]
    fn skipped_numbers_are_no_gap_and_a_later_drop_is_its_own() {
        let mut a = with(&[1, 129, 131]);
        record_lost(&mut a, (130, 130));
        let p = page_of(&a, 1);
        assert_eq!((p.gap, seqs(&p)), (None, vec![129]));
        let p = page_of(&a, 129);
        assert_eq!((p.gap, seqs(&p)), (Some((130, 130)), vec![131]));
        assert_eq!(a.lost_through, 130);
    }

    /// cc-02 P1: a lost range behind numbers that never held an event (a restart's skipped
    /// block) is the next gap; a client never stalls in front of it.
    #[test]
    fn a_lost_range_behind_skipped_numbers_is_the_next_gap() {
        let mut a = with(&[5, 1003]);
        record_lost(&mut a, (1001, 1002));
        let p = page_of(&a, 5);
        // The gap is the lost range itself; 6..1000 never held an event.
        assert_eq!((p.gap, seqs(&p)), (Some((1001, 1002)), vec![1003]));
        // Several skipped blocks and ranges in a row.
        let mut a = with(&[5, 3001]);
        record_lost(&mut a, (1001, 1002));
        record_lost(&mut a, (2001, 2001));
        let p = page_of(&a, 5);
        assert_eq!((p.gap, seqs(&p)), (Some((1001, 1002)), vec![]));
        let p = page_of(&a, 1002);
        assert_eq!((p.gap, seqs(&p)), (Some((2001, 2001)), vec![3001]));
        // A kept event before the range still comes first, without a gap.
        let mut a = with(&[5, 900, 1003]);
        record_lost(&mut a, (1001, 1002));
        let p = page_of(&a, 5);
        assert_eq!((p.gap, seqs(&p)), (None, vec![900]));
    }

    /// Retention is one prefix range; a client inside a range gets the rest of it.
    #[test]
    fn retention_is_a_prefix_gap_and_ranges_merge() {
        let mut a = with(&[5, 6]);
        record_lost(&mut a, (1, 4));
        let p = page_of(&a, 0);
        assert_eq!((p.gap, seqs(&p)), (Some((1, 4)), vec![5, 6]));
        let p = page_of(&a, 2);
        assert_eq!(p.gap, Some((3, 4)), "only what the client has not passed");
        let mut r = vec![(1, 3), (5, 6)];
        add_range(&mut r, (4, 4));
        assert_eq!(r, [(1, 6)]);
        add_range(&mut r, (9, 9));
        add_range(&mut r, (8, 8));
        assert_eq!(r, [(1, 6), (8, 9)]);
    }

    /// The range list is bounded: the two oldest fold into one prefix, and kept events under it
    /// go with it (nothing kept is ever inside a lost range).
    #[test]
    fn lost_ranges_are_bounded_by_folding_the_oldest_into_the_prefix() {
        let kept: Vec<u64> = (0..=LOST_RANGES_MAX as u64).map(|i| 3 * i + 2).collect();
        let mut a = with(&kept);
        for i in 0..=LOST_RANGES_MAX as u64 {
            record_lost(&mut a, (3 * i + 1, 3 * i + 1));
        }
        assert_eq!(a.lost_ranges.len(), LOST_RANGES_MAX);
        assert_eq!(a.lost_ranges[0], (1, 4));
        assert!(a.events.iter().all(|e| e.sequence > 4));
        let p = page_of(&a, 0);
        assert_eq!((p.gap, seqs(&p)), (Some((1, 4)), vec![5]));
        // A client inside the folded area (it had the retired event 2): the rest of the prefix
        // is its gap, and the retired events are never served.
        let p = page_of(&a, 2);
        assert_eq!((p.gap, seqs(&p)), (Some((3, 4)), vec![5]));
        let p = page_of(&a, 3);
        assert_eq!((p.gap, seqs(&p)), (Some((4, 4)), vec![5]));
    }

    #[test]
    fn lost_through_never_passes_a_kept_event_after_a_clock_step_back() {
        // cc-02 P3: sequence 4 is stamped older than sequence 3 (the clock stepped back).
        let mut a = Alerts::default();
        loaded_from(&mut a, 10);
        let mut kept = ev("kept");
        kept.sequence = 3;
        let mut old = ev("old");
        old.sequence = 4;
        old.occurred_at = "2000-01-01T00:00:00.000Z".into();
        a.events = vec![kept, old];
        assert!(prune(&mut a));
        assert_eq!(a.events.len(), 1);
        assert_eq!(a.lost_through, 2, "3 is still delivered");
    }

    /// Lane E 1: once events wait, a new one goes behind them, so sequences follow arrival.
    #[test]
    fn retention_raises_lost_through() {
        // Lane E (C5-22): retention raises lost_through to the highest sequence it removed and
        // tells the writer to keep it.
        let (tx, rx) = std::sync::mpsc::channel::<FileWrite>();
        let mut a = Alerts::default();
        loaded_from(&mut a, 10);
        a.writer = Some(tx);
        for (i, at) in [
            (3, "2000-01-01T00:00:00.000Z"),
            (4, "2000-01-02T00:00:00.000Z"),
        ] {
            let mut e = ev(&format!("old{i}"));
            e.sequence = i;
            e.occurred_at = at.into();
            a.events.push(e);
        }
        let mut fresh = ev("new");
        fresh.sequence = 5;
        a.events.push(fresh);
        assert!(prune(&mut a));
        assert_eq!(a.lost_through, 4);
        assert_eq!(a.events.len(), 1);
        assert!(
            rx.try_iter()
                .any(|w| matches!(w, FileWrite::Lost(ref v) if v == &[(1, 4)]))
        );
        assert!(!prune(&mut a), "nothing more to remove");
    }

    /// Lane E 1: once events wait, a new one goes behind them, so sequences follow arrival.
    #[test]
    fn waiting_events_are_numbered_in_arrival_order() {
        let (tx, _rx) = std::sync::mpsc::channel::<FileWrite>();
        let mut a = Alerts::default();
        assert!(
            admit(&mut a, None, vec![ev("e1"), ev("e2")]).is_empty(),
            "not loaded"
        );
        assert_eq!(a.queue.len(), 2);
        loaded_from(&mut a, 1);
        let out = admit(&mut a, Some(&tx), vec![ev("e3"), ev("e1")]);
        let got: Vec<_> = out
            .iter()
            .map(|e| (e.event_id.as_str(), e.sequence))
            .collect();
        assert_eq!(
            got,
            [("e1", 1), ("e2", 2), ("e3", 3)],
            "a repeat of e1 is not queued twice"
        );
        assert!(a.queue.is_empty() && a.queued_ids.is_empty());
    }

    /// Lane E 2: events dropped at the queue cap leave exactly their numbers unused.
    #[test]
    fn a_full_queue_drops_the_oldest_and_skips_their_numbers() {
        let (tx, _rx) = std::sync::mpsc::channel::<FileWrite>();
        let mut a = Alerts::default();
        let many: Vec<_> = (0..QUEUE_LIMIT + 2).map(|i| ev(&format!("e{i}"))).collect();
        assert!(admit(&mut a, None, many).is_empty());
        assert_eq!((a.queue.len(), a.lost), (QUEUE_LIMIT, 2));
        assert_eq!(a.queue.front().unwrap().event_id, "e2", "the oldest went");
        loaded_from(&mut a, 10);
        let out = drain(&mut a, Some(&tx));
        assert_eq!(out.len(), QUEUE_LIMIT);
        assert_eq!(
            out[0].sequence, 12,
            "10 and 11 belong to the two lost events"
        );
        assert_eq!(a.lost_through, 11, "the dropped events' numbers are lost");
        assert_eq!(out.last().unwrap().sequence, 11 + QUEUE_LIMIT as u64);
        assert_eq!(a.lost, 0);
        assert_eq!(a.next, 12 + QUEUE_LIMIT as u64);
    }

    /// cc-02 P2: a used-up reservation never waits inside publish; it asks the writer again on
    /// every miss and the event is dropped.
    #[test]
    fn a_used_up_reservation_never_waits_and_asks_again() {
        let (tx, rx) = std::sync::mpsc::channel::<FileWrite>();
        let mut a = Alerts {
            loaded: true,
            next: 10,
            reserved: Arc::new(AtomicU64::new(10)),
            requested: 1010,
            ..Alerts::default()
        };
        let start = std::time::Instant::now();
        assert!(!ensure_reserved(&mut a, &tx), "nothing reserved at 10");
        assert!(!ensure_reserved(&mut a, &tx));
        assert!(start.elapsed() < std::time::Duration::from_millis(100));
        let asked: Vec<u64> = rx
            .try_iter()
            .filter_map(|w| match w {
                FileWrite::Reserve(upto) => Some(upto),
                _ => None,
            })
            .collect();
        assert_eq!(
            asked,
            [10 + SEQ_BLOCK, 10 + SEQ_BLOCK],
            "asked on every miss"
        );
        a.reserved.store(1010, Ordering::SeqCst);
        assert!(ensure_reserved(&mut a, &tx));
    }

    fn line(sequence: u64) -> String {
        let e = ChannelAttentionEvent {
            bot_id: goat2_contracts::BotId::new("b"),
            thread_id: ThreadId::new("t"),
            request_id: None,
            request: None,
            event_id: format!("t:1:finished:{sequence}"),
            sequence,
            kind: ChannelAttentionKind::Finished,
            generation: 1,
            occurred_at: crate::util::now_rfc3339(),
            bot_name: "GOAT".into(),
        };
        serde_json::to_string(&e).unwrap()
    }

    #[test]
    fn missing_files_are_an_empty_store() {
        let dir = tempfile::tempdir().unwrap();
        let (events, seq, torn) =
            read_store(&dir.path().join(FILE), &dir.path().join(SEQ_FILE)).unwrap();
        assert!(events.is_empty() && !torn);
        assert_eq!(seq, SeqFile::default());
    }

    #[test]
    fn a_read_failure_or_a_damaged_line_is_an_error_and_a_torn_last_line_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let events = dir.path().join(FILE);
        let seq = dir.path().join(SEQ_FILE);
        std::fs::create_dir(&events).unwrap();
        assert_eq!(read_store(&events, &seq).unwrap_err(), AlertsError::Read);
        std::fs::remove_dir(&events).unwrap();
        std::fs::write(&events, format!("{}\nnot json\n{}\n", line(1), line(2))).unwrap();
        assert_eq!(read_store(&events, &seq).unwrap_err(), AlertsError::Corrupt);
        std::fs::write(&events, format!("{}\n{}\n{{\"bot", line(1), line(2))).unwrap();
        let (kept, _, torn) = read_store(&events, &seq).unwrap();
        assert_eq!(kept.iter().map(|e| e.sequence).collect::<Vec<_>>(), [1, 2]);
        assert!(torn);
        std::fs::write(&seq, "{").unwrap();
        assert_eq!(read_store(&events, &seq).unwrap_err(), AlertsError::Corrupt);
        assert_eq!(
            AlertsError::Read.to_string(),
            "the attention events could not be read"
        );
    }
}
