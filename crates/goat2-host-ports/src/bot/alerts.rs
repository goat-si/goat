//! The attention-events error, moved from goat2-host `bot/alerts.rs` (PART_HOT Wave 2 W2-ports): `McpHost`
//! names it. The page size too (W2-ws): the WebSocket tests' fake host pages its events by it.

pub const PAGE_SIZE: usize = 50;

/// Why the attention events cannot be served. Fixed texts: never a path, a value or an OS message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AlertsError {
    #[error("the attention events could not be read")]
    Read,
    #[error("the attention events file is damaged")]
    Corrupt,
    #[error("the attention sequence could not be reserved")]
    Reserve,
}

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::{
    ChannelAttentionEvent, ChannelAttentionKind, ChannelAttentionRequest,
    ChannelAttentionRequestKind, ChildResultStatus, LogEvent, LogLine, RequestKind, ThreadId,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const FILE: &str = "attention.jsonl";
pub const SEQ_FILE: &str = "attention.seq";
pub const RETENTION_DAYS: i64 = 7;
pub const EVENT_LIMIT: usize = 500;
/// Sequences reserved on disk at a time.
pub const SEQ_BLOCK: u64 = 1000;
/// Events waiting for a sequence (store not loaded yet, or the reservation ran out). Past it
/// the oldest is dropped with a warning and its sequence number skipped, so a client sees a gap.
pub const QUEUE_LIMIT: usize = EVENT_LIMIT;

/// What the store holds: the oldest kept sequence (None when nothing is kept) and the newest
/// sequence ever handed out (0 when none), so a feed can tell "nothing new" from "pruned".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlertBounds {
    pub oldest_kept: Option<u64>,
    pub newest: u64,
    /// The highest sequence of any event this store will never deliver: removed by retention,
    /// or dropped from the queue at its cap. Numbers a reservation block skipped (after a
    /// restart) never raise it, so a feed reports a gap only when this is past its position.
    pub lost_through: u64,
}

/// One page for a feed ([page_after]): the gap right after the client's position (numbers it
/// will never get: events removed by retention or dropped at the queue cap; numbers that never
/// held an event may lie inside, C5-29), then the kept events after it, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttentionPage {
    pub gap: Option<(u64, u64)>,
    pub events: Vec<ChannelAttentionEvent>,
}

/// Lost ranges kept at most; past it the oldest folds into the retention prefix.
pub const LOST_RANGES_MAX: usize = 256;

/// `attention.seq`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeqFile {
    pub reserved: u64,
    pub newest: u64,
    /// [AlertBounds::lost_through], kept across restarts (absent in older files = 0).
    #[serde(default)]
    pub lost_through: u64,
    /// The lost ranges, sorted and merged (absent in older files: `lost_through` reads as the
    /// prefix 1..=lost_through).
    #[serde(default)]
    pub lost: Vec<(u64, u64)>,
}

/// Attention events in memory, mirrored to the file.
#[derive(Debug, Default)]
pub struct Alerts {
    pub loaded: bool,
    pub events: Vec<ChannelAttentionEvent>,
    pub ids: HashSet<String>,
    pub next: u64,
    /// The newest sequence handed out.
    pub newest: u64,
    /// Sequences below this are reserved on disk (raised by the writer once written).
    pub reserved: Arc<AtomicU64>,
    /// The highest reservation asked of the writer.
    pub requested: u64,
    /// Events not numbered yet, in arrival order ([settle] numbers them).
    pub queue: std::collections::VecDeque<ChannelAttentionEvent>,
    pub queued_ids: HashSet<String>,
    /// Queued events dropped at the cap: their sequence numbers are skipped, never handed out.
    pub lost: u64,
    /// [AlertBounds::lost_through].
    pub lost_through: u64,
    /// Sequences the store will never deliver, sorted and merged ([page_after]).
    pub lost_ranges: Vec<(u64, u64)>,
    /// The file writer (one thread, in order): the publish path never touches the disk.
    pub writer: Option<std::sync::mpsc::Sender<FileWrite>>,
}

/// A change to attention.jsonl, done by the writer thread.
#[derive(Debug)]
pub enum FileWrite {
    Append(Vec<ChannelAttentionEvent>),
    Rewrite(Vec<ChannelAttentionEvent>),
    /// Reserve sequences below this (nothing to write when already reserved).
    Reserve(u64),
    /// The lost ranges now (written when they differ from what is on disk).
    Lost(Vec<(u64, u64)>),
    /// Answered once every earlier write is done (host shutdown).
    Flush(std::sync::mpsc::Sender<()>),
}

pub fn start_writer(
    path: PathBuf,
    seq_path: PathBuf,
    confirmed: Arc<AtomicU64>,
    mut seq: SeqFile,
) -> std::sync::mpsc::Sender<FileWrite> {
    let (tx, rx) = std::sync::mpsc::channel::<FileWrite>();
    let spawned = std::thread::Builder::new()
        .name("goat2-attention-writer".into())
        .spawn(move || {
            for write in rx {
                let (result, written) = match write {
                    FileWrite::Append(events) => (append_events(&path, &events), events),
                    FileWrite::Rewrite(events) => (rewrite_events(&path, &events), events),
                    FileWrite::Reserve(upto) if upto <= seq.reserved => (Ok(()), Vec::new()),
                    FileWrite::Reserve(upto) => {
                        let before = seq.clone();
                        seq.reserved = seq.reserved.max(upto);
                        let result = write_seq(&seq_path, &seq);
                        match result {
                            Ok(()) => {
                                confirmed.fetch_max(seq.reserved, Ordering::SeqCst);
                            }
                            Err(_) => seq = before,
                        }
                        (result, Vec::new())
                    }
                    FileWrite::Lost(ranges) if ranges == seq.lost => (Ok(()), Vec::new()),
                    FileWrite::Lost(ranges) => {
                        let before = seq.clone();
                        seq.lost_through = ranges.last().map_or(0, |r| r.1);
                        seq.lost = ranges;
                        let result = write_seq(&seq_path, &seq);
                        if result.is_err() {
                            seq = before;
                        }
                        (result, Vec::new())
                    }
                    FileWrite::Flush(done) => {
                        let _ = done.send(());
                        (Ok(()), Vec::new())
                    }
                };
                if let Err(err) = result {
                    tracing::warn!(%err, "attention events not written");
                    continue;
                }
                // The newest sequence on disk, so it outlives a prune that empties the file.
                let newest = written.iter().map(|e| e.sequence).max().unwrap_or(0);
                if newest > seq.newest {
                    seq.newest = newest;
                    if let Err(err) = write_seq(&seq_path, &seq) {
                        tracing::warn!(%err, "attention.seq not written");
                    }
                }
            }
        });
    if let Err(err) = spawned {
        tracing::warn!(%err, "attention writer not started");
    }
    tx
}

pub fn append_events(path: &Path, events: &[ChannelAttentionEvent]) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    for e in events {
        writeln!(
            f,
            "{}",
            serde_json::to_string(e).map_err(std::io::Error::other)?
        )?;
    }
    Ok(())
}

pub fn rewrite_events(path: &Path, events: &[ChannelAttentionEvent]) -> std::io::Result<()> {
    let mut out = String::new();
    for e in events {
        out.push_str(&serde_json::to_string(e).map_err(std::io::Error::other)?);
        out.push('\n');
    }
    let tmp = path.with_extension(format!("{}.tmp", crate::util::new_id("w")));
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, path)
}

/// Written to a temp file, synced, then renamed: a crash leaves the old or the new record.
pub fn write_seq(path: &Path, seq: &SeqFile) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", crate::util::new_id("w")));
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(&serde_json::to_vec(seq).map_err(std::io::Error::other)?)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// What the two files hold: the events (a torn last line, from a crash mid-append, is left out
/// and reported), and the sequence record. A missing file is empty; any other read error, or a
/// damaged line before the last, is an error.
pub fn read_store(
    events_path: &Path,
    seq_path: &Path,
) -> Result<(Vec<ChannelAttentionEvent>, SeqFile, bool), AlertsError> {
    let mut events = Vec::new();
    let mut torn = false;
    match std::fs::read_to_string(events_path) {
        Ok(text) => {
            let complete = text.is_empty() || text.ends_with('\n');
            let parts: Vec<&str> = text.split('\n').collect();
            for (i, line) in parts.iter().enumerate() {
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<ChannelAttentionEvent>(line) {
                    Ok(e) => events.push(e),
                    Err(_) if !complete && i + 1 == parts.len() => torn = true,
                    Err(_) => return Err(AlertsError::Corrupt),
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            tracing::warn!(%err, "attention.jsonl not read");
            return Err(AlertsError::Read);
        }
    }
    let seq = match std::fs::read(seq_path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| AlertsError::Corrupt)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => SeqFile::default(),
        Err(err) => {
            tracing::warn!(%err, "attention.seq not read");
            return Err(AlertsError::Read);
        }
    };
    Ok((events, seq, torn))
}

pub fn cutoff() -> String {
    (chrono::Utc::now() - chrono::Duration::days(RETENTION_DAYS))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Read the store once. On an error nothing is marked loaded, so the next call tries again.
/// Reserves the first block of sequences on disk before any is handed out.
/// The store as read from disk, its first block of sequences reserved.
pub struct Loaded {
    pub events: Vec<ChannelAttentionEvent>,
    pub next: u64,
    pub newest: u64,
    pub reserved: u64,
    pub lost_through: u64,
    pub lost_ranges: Vec<(u64, u64)>,
}

/// Load a channel attention log outside the lock, then publish the winning reservation.
pub fn load_store(
    data_dir: &Path,
    alerts: &std::sync::Mutex<Alerts>,
    alerts_seq: &tokio::sync::watch::Sender<u64>,
) -> Result<(), AlertsError> {
    if alerts.lock().expect("alerts").loaded {
        return Ok(());
    }
    let loaded = read_loaded(data_dir)?;
    let mut a = alerts.lock().expect("alerts");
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
    alerts_seq.send_if_modified(|seq| {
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
fn read_loaded(data_dir: &Path) -> Result<Loaded, AlertsError> {
    let (mut events, seq, torn) = read_store(&data_dir.join(FILE), &data_dir.join(SEQ_FILE))?;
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
    write_seq(&data_dir.join(SEQ_FILE), &record).map_err(|err| {
        tracing::warn!(%err, "attention.seq not written");
        AlertsError::Reserve
    })?;
    // A torn line or events past retention leave the file: append never lands after a torn line.
    if (pruned.is_some() || torn || retired)
        && let Err(err) = rewrite_events(&data_dir.join(FILE), &events)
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

pub fn writer_of(data_dir: &Path, a: &mut Alerts) -> Option<std::sync::mpsc::Sender<FileWrite>> {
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
            data_dir.join(FILE),
            data_dir.join(SEQ_FILE),
            a.reserved.clone(),
            seq,
        ));
    }
    a.writer.clone()
}

pub fn ensure_reserved(a: &mut Alerts, writer: &std::sync::mpsc::Sender<FileWrite>) -> bool {
    if a.next + SEQ_BLOCK / 2 >= a.requested {
        a.requested = a.next + SEQ_BLOCK;
        let _ = writer.send(FileWrite::Reserve(a.requested));
    }
    if a.next < a.reserved.load(Ordering::SeqCst) {
        return true;
    }
    // A failed reservation leaves `next` where it is, so ask on every miss (the writer keeps
    // the largest).
    let _ = writer.send(FileWrite::Reserve(a.next + SEQ_BLOCK));
    false
}

pub fn admit(
    a: &mut Alerts,
    writer: Option<&std::sync::mpsc::Sender<FileWrite>>,
    incoming: Vec<ChannelAttentionEvent>,
) -> Vec<ChannelAttentionEvent> {
    for e in incoming {
        if !a.ids.contains(&e.event_id) && a.queued_ids.insert(e.event_id.clone()) {
            a.queue.push_back(e);
        }
    }
    while a.queue.len() > QUEUE_LIMIT {
        let Some(e) = a.queue.pop_front() else { break };
        a.queued_ids.remove(&e.event_id);
        a.lost += 1;
        // Each of the first ten, then every hundredth (a store that stays unreadable on a busy
        // host would otherwise log one line per event).
        if a.lost <= 10 || a.lost.is_multiple_of(100) {
            tracing::warn!(
                event = %e.event_id,
                lost = a.lost,
                "attention event lost: too many wait for a sequence"
            );
        }
    }
    drain(a, writer)
}

/// Number the queue in order: first skip the numbers of dropped events (so they are never
/// handed out and a client sees exactly that gap), then give each waiting event the next
/// reserved sequence. Stops at the first sequence not reserved yet.
pub fn drain(
    a: &mut Alerts,
    writer: Option<&std::sync::mpsc::Sender<FileWrite>>,
) -> Vec<ChannelAttentionEvent> {
    let mut out = Vec::new();
    let Some(writer) = writer.filter(|_| a.loaded) else {
        return out;
    };
    while a.lost > 0 {
        // The skipped number moves newest with nothing appended: a client sees the gap once a
        // later event lands; the reservation keeps the number from ever being handed out.
        if !ensure_reserved(a, writer) {
            return out;
        }
        a.newest = a.next;
        let n = a.next;
        record_lost(a, (n, n));
        a.next += 1;
        a.lost -= 1;
    }
    while let Some(front) = a.queue.front() {
        // Already in the store (written before a restart while it waited): never twice.
        if a.ids.contains(&front.event_id) {
            let e = a.queue.pop_front().expect("front");
            a.queued_ids.remove(&e.event_id);
            continue;
        }
        if !ensure_reserved(a, writer) {
            break;
        }
        let mut e = a.queue.pop_front().expect("front");
        a.queued_ids.remove(&e.event_id);
        e.sequence = a.next;
        a.next += 1;
        a.newest = e.sequence;
        a.ids.insert(e.event_id.clone());
        a.events.push(e.clone());
        out.push(e);
    }
    out
}

/// Write what was numbered (the writer thread) and wake the feed.
pub fn commit_with(
    alerts_seq: &tokio::sync::watch::Sender<u64>,
    mut a: std::sync::MutexGuard<'_, Alerts>,
    writer: Option<std::sync::mpsc::Sender<FileWrite>>,
    written: Vec<ChannelAttentionEvent>,
) {
    let newest = a.newest;
    if !written.is_empty()
        && let Some(writer) = writer
    {
        let write = if prune(&mut a) {
            FileWrite::Rewrite(a.events.clone())
        } else {
            FileWrite::Append(written)
        };
        if writer.send(write).is_err() {
            tracing::warn!("attention writer stopped: events kept in memory only");
        }
    }
    drop(a);
    // Only forward: two commits finish out of order after the lock (publish and the settle
    // timer), and the watch must never go back.
    alerts_seq.send_if_modified(|seq| {
        if newest > *seq {
            *seq = newest;
            true
        } else {
            false
        }
    });
}

/// v1 pruneOwner: older than 7 days, or beyond the newest 500. Returns whether anything left.
pub fn prune(a: &mut Alerts) -> bool {
    let Some(removed) = prune_events(&mut a.events) else {
        return false;
    };
    // Dedupe ids go with their events (the id set never outgrows what is kept).
    a.ids = a.events.iter().map(|e| e.event_id.clone()).collect();
    if removed > 0 {
        record_lost(a, (1, removed));
    }
    true
}

/// Add `r` to sorted, merged ranges (overlapping or touching ranges become one).
pub fn add_range(ranges: &mut Vec<(u64, u64)>, r: (u64, u64)) {
    ranges.push(r);
    ranges.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges.drain(..) {
        match merged.last_mut() {
            Some(last) if start <= last.1.saturating_add(1) => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    *ranges = merged;
}

/// Numbers the store will never deliver: kept as ranges (bounded: past [LOST_RANGES_MAX] the
/// two oldest fold into one prefix, and kept events under it go with it, so no kept event is
/// ever inside a lost range) and saved through the writer.
pub fn record_lost(a: &mut Alerts, r: (u64, u64)) {
    add_range(&mut a.lost_ranges, r);
    while a.lost_ranges.len() > LOST_RANGES_MAX {
        let end = a.lost_ranges[1].1;
        a.lost_ranges.drain(..2);
        a.lost_ranges.insert(0, (1, end));
        a.events.retain(|e| e.sequence > end);
        a.ids = a.events.iter().map(|e| e.event_id.clone()).collect();
    }
    a.lost_through = a.lost_ranges.last().map_or(0, |r| r.1);
    if let Some(writer) = &a.writer {
        let _ = writer.send(FileWrite::Lost(a.lost_ranges.clone()));
    }
}

/// v1 pruneOwner on a list; the highest sequence it removed, None when nothing went.
pub fn prune_events(events: &mut Vec<ChannelAttentionEvent>) -> Option<u64> {
    let cut = cutoff();
    let mut removed = None;
    events.retain(|e| {
        let keep = e.occurred_at > cut;
        if !keep {
            removed = removed.max(Some(e.sequence));
        }
        keep
    });
    if events.len() > EVENT_LIMIT {
        let drop = events.len() - EVENT_LIMIT;
        for e in events.drain(..drop) {
            removed = removed.max(Some(e.sequence));
        }
    }
    // Retention goes by occurred_at (wall clock), numbers by arrival: after a clock step back a
    // removed event can carry a higher number than one still kept. lost_through must never pass
    // a number the store still delivers, so it stops below the lowest kept one.
    match (removed, events.iter().map(|e| e.sequence).min()) {
        (Some(r), Some(low)) if r >= low => Some(low.saturating_sub(1)),
        (removed, _) => removed,
    }
}

pub struct New {
    pub kind: ChannelAttentionKind,
    pub thread: ThreadId,
    pub identity: String,
    pub request: Option<ChannelAttentionRequest>,
}

/// v1 asksFor + terminal results, from appended lines.
pub fn found(thread: &ThreadId, lines: &[LogLine]) -> Vec<New> {
    let mut out = Vec::new();
    for line in lines {
        match &line.event {
            LogEvent::RequestOpened(r) => {
                let kind = match r.kind {
                    RequestKind::Question | RequestKind::Decision => ChannelAttentionKind::Question,
                    RequestKind::Approval => ChannelAttentionKind::Approval,
                    // A secret or one-time code blocks the bot like a sign-in (owner O-3); a
                    // browser/desktop handoff is docked like a sign-in (P3-V, owner 2026-11-29).
                    RequestKind::Signin | RequestKind::Secret | RequestKind::Handoff => {
                        ChannelAttentionKind::SignIn
                    }
                    // A usage limit shows in the bot's strip only, no event (71 section 1).
                    RequestKind::UsageLimit => continue,
                    // A resend hold is the host's own (no v1 attention kind).
                    RequestKind::Resend => continue,
                    // A newer kind folds as a generic needs-you item (contracts no-downgrade rule).
                    RequestKind::Unknown(_) => ChannelAttentionKind::Question,
                };
                let identity = if kind == ChannelAttentionKind::SignIn {
                    line.at.clone()
                } else {
                    serde_json::json!([Value::Null, thread, r.request_id]).to_string()
                };
                out.push(New {
                    kind,
                    thread: thread.clone(),
                    identity,
                    request: Some(ChannelAttentionRequest {
                        request_id: r.request_id.clone(),
                        thread_id: thread.clone(),
                        kind: ChannelAttentionRequestKind::Runtime,
                    }),
                });
            }
            LogEvent::ChildReported(c) => {
                let kind = match c.status {
                    ChildResultStatus::Completed => ChannelAttentionKind::Finished,
                    ChildResultStatus::Failed => ChannelAttentionKind::Failed,
                    _ => continue,
                };
                let run = c
                    .child_run_id
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default();
                out.push(New {
                    kind,
                    thread: c.child_thread_id.clone(),
                    identity: run,
                    request: None,
                });
            }
            _ => {}
        }
    }
    out
}

pub fn kind_word(k: &ChannelAttentionKind) -> &'static str {
    match k {
        ChannelAttentionKind::Question => "question",
        ChannelAttentionKind::Approval => "approval",
        ChannelAttentionKind::SignIn => "sign_in",
        ChannelAttentionKind::Failed => "failed",
        ChannelAttentionKind::Finished => "finished",
        ChannelAttentionKind::Unknown(_) => "unknown",
    }
}

pub fn page_of(a: &Alerts, sequence: u64) -> AttentionPage {
    let ranges = &a.lost_ranges;
    let next = ranges.iter().find(|r| r.1 > sequence).copied();
    // The next lost range is this page's gap when nothing deliverable lies before it: it starts
    // right after the position, or only numbers that never held an event (a restart's skipped
    // block) lie between. Otherwise the page is the kept events up to it, and the gap comes next.
    let gap_next = next.filter(|&(start, _)| {
        start <= sequence + 1
            || !a
                .events
                .iter()
                .any(|e| e.sequence > sequence && e.sequence < start)
    });
    let (gap, from, until) = match (gap_next, next) {
        (Some((start, end)), _) => {
            let after = ranges.iter().find(|r| r.0 > end).map(|r| r.0);
            (Some((start.max(sequence + 1), end)), end, after)
        }
        (None, Some((start, _))) => (None, sequence, Some(start)),
        (None, None) => (None, sequence, None),
    };
    let events = a
        .events
        .iter()
        .filter(|e| e.sequence > from && until.is_none_or(|u| e.sequence < u))
        .take(PAGE_SIZE)
        .cloned()
        .collect();
    AttentionPage { gap, events }
}
