//! Bot attention events (OS notifications, PRD part2 index done criterion 5; structure/71_inbox.md
//! section 6) and the `goatBotAlerts` setting.
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2) `apps/server/src/channels/channelBotAttention.ts`:
//! events only for newly opened asks (question, approval, sign_in) and terminal results
//! (finished, failed) of a bot's work; no event for usage limits; dedupe by event id
//! (`thread + generation + kind:identity`, approval identity `[host, threadId, requestId]`); kept
//! 7 days and at most 500; pages of 50; the sequence never repeats. Setting
//! `goatBotAlerts` default `needs_you` (`goatBotSessionRouting.ts:8-10`, owner O-5).
//! Adapted: GOAT 2 has threads where v1 had channel tasks: a bot's work is its own thread and the
//! worker threads it started; a worker's report to the bot (`child.reported`) is the terminal
//! result. Stored in `<dataDir>/attention.jsonl` (v1 SQLite `channel_bot_attention`) and
//! `<dataDir>/settings.json`.
//!
//! Sequences: v1 took them from SQLite's autoincrement, which never hands one out twice. GOAT 2
//! keeps that promise with `<dataDir>/attention.seq` ({reserved, newest}): sequences below
//! `reserved` may have been handed out, so after a restart (or a failed append, or a prune that
//! emptied the file) the next one starts at `reserved` or later. The writer thread reserves the
//! next block ahead of use; an event waits for a reservation only when the block ran out first,
//! and is dropped (with a warning) rather than given a sequence that could repeat.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::{
    BotProfile, ChannelAttentionEvent, ChannelAttentionKind, ChannelAttentionRequest,
    ChannelAttentionRequestKind, ChildResultStatus, GoatBotAlerts, LogEvent, LogLine, RequestKind,
    ThreadId,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::Host;

const FILE: &str = "attention.jsonl";
const SEQ_FILE: &str = "attention.seq";
pub const RETENTION_DAYS: i64 = 7;
pub const EVENT_LIMIT: usize = 500;
pub const PAGE_SIZE: usize = 50;
/// Sequences reserved on disk at a time.
pub const SEQ_BLOCK: u64 = 1000;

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

/// What the store holds: the oldest kept sequence (None when nothing is kept) and the newest
/// sequence ever handed out (0 when none), so a feed can tell "nothing new" from "pruned".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlertBounds {
    pub oldest_kept: Option<u64>,
    pub newest: u64,
}

/// `attention.seq`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeqFile {
    pub reserved: u64,
    pub newest: u64,
}

/// Attention events in memory, mirrored to the file.
#[derive(Debug, Default)]
pub struct Alerts {
    loaded: bool,
    events: Vec<ChannelAttentionEvent>,
    ids: HashSet<String>,
    next: u64,
    /// The newest sequence handed out.
    newest: u64,
    /// Sequences below this are reserved on disk (raised by the writer once written).
    reserved: Arc<AtomicU64>,
    /// The highest reservation asked of the writer.
    requested: u64,
    /// The file writer (one thread, in order): the publish path never touches the disk.
    writer: Option<std::sync::mpsc::Sender<FileWrite>>,
}

/// A change to attention.jsonl, done by the writer thread.
#[derive(Debug)]
enum FileWrite {
    Append(Vec<ChannelAttentionEvent>),
    Rewrite(Vec<ChannelAttentionEvent>),
    /// Reserve sequences below this (nothing to write when already reserved).
    Reserve(u64),
    /// Answered once every earlier write is done (host shutdown).
    Flush(std::sync::mpsc::Sender<()>),
}

fn start_writer(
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
                        let before = seq;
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

fn append_events(path: &Path, events: &[ChannelAttentionEvent]) -> std::io::Result<()> {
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

fn rewrite_events(path: &Path, events: &[ChannelAttentionEvent]) -> std::io::Result<()> {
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
fn write_seq(path: &Path, seq: &SeqFile) -> std::io::Result<()> {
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

/// Wait (at most 2 s) until every queued event is on disk (host shutdown).
pub fn flush(host: &Host) {
    let writer = host.inner.bot.alerts.lock().expect("alerts").writer.clone();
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

/// Load the events once at host start (reads attention.jsonl), so the publish path never does.
pub(crate) fn preload(host: &Host) {
    let mut a = host.inner.bot.alerts.lock().expect("alerts");
    match load(host, &mut a) {
        Ok(()) => {
            let newest = a.newest;
            drop(a);
            host.inner.bot.alerts_seq.send_replace(newest);
        }
        Err(err) => tracing::warn!(%err, "attention events not loaded; retried on the next read"),
    }
}

fn file(host: &Host) -> PathBuf {
    host.options().data_dir.join(FILE)
}

fn seq_file(host: &Host) -> PathBuf {
    host.options().data_dir.join(SEQ_FILE)
}

fn cutoff() -> String {
    (chrono::Utc::now() - chrono::Duration::days(RETENTION_DAYS))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Read the store once. On an error nothing is marked loaded, so the next call tries again.
/// Reserves the first block of sequences on disk before any is handed out.
fn load(host: &Host, a: &mut Alerts) -> Result<(), AlertsError> {
    if a.loaded {
        return Ok(());
    }
    let (events, seq, torn) = read_store(&file(host), &seq_file(host))?;
    let newest = events
        .iter()
        .map(|e| e.sequence)
        .max()
        .unwrap_or(0)
        .max(seq.newest);
    let next = (newest + 1).max(seq.reserved).max(1);
    let reserved = next + SEQ_BLOCK;
    write_seq(&seq_file(host), &SeqFile { reserved, newest }).map_err(|err| {
        tracing::warn!(%err, "attention.seq not written");
        AlertsError::Reserve
    })?;
    a.ids = events.iter().map(|e| e.event_id.clone()).collect();
    a.events = events;
    a.next = next;
    a.newest = newest;
    a.reserved = Arc::new(AtomicU64::new(reserved));
    a.requested = reserved;
    // A torn line or events past retention leave the file: append never lands after a torn line.
    if (prune(a) || torn)
        && let Err(err) = rewrite_events(&file(host), &a.events)
    {
        tracing::warn!(%err, "attention.jsonl not rewritten");
        a.events.clear();
        a.ids.clear();
        return Err(AlertsError::Read);
    }
    a.loaded = true;
    Ok(())
}

/// Whether `a.next` is reserved on disk. Asks the writer for the next block halfway through
/// this one; never waits (it runs inside Host::publish): when the block already ran out (the
/// writer is behind, or attention.seq cannot be written) it asks again and the caller drops the
/// event rather than hand out a sequence that could repeat.
fn ensure_reserved(a: &mut Alerts, writer: &std::sync::mpsc::Sender<FileWrite>) -> bool {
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

/// v1 pruneOwner: older than 7 days, or beyond the newest 500. Returns whether anything left.
fn prune(a: &mut Alerts) -> bool {
    let before = a.events.len();
    let cut = cutoff();
    a.events.retain(|e| e.occurred_at > cut);
    if a.events.len() > EVENT_LIMIT {
        let drop = a.events.len() - EVENT_LIMIT;
        a.events.drain(..drop);
    }
    let changed = a.events.len() != before;
    if changed {
        // Dedupe ids go with their events (the id set never outgrows what is kept).
        a.ids = a.events.iter().map(|e| e.event_id.clone()).collect();
    }
    changed
}

/// The bot a thread works for: its own bot thread, or the bot thread that started this worker.
fn bot_for(host: &Host, thread: &ThreadId) -> Option<BotProfile> {
    if let Some(bot) = super::registry::bot_of_thread(host, thread) {
        return Some(bot);
    }
    let parent = host.store().card(thread)?.parent?.thread_id;
    super::registry::bot_of_thread(host, &parent)
}

struct New {
    kind: ChannelAttentionKind,
    thread: ThreadId,
    identity: String,
    request: Option<ChannelAttentionRequest>,
}

/// v1 asksFor + terminal results, from appended lines.
fn found(thread: &ThreadId, lines: &[LogLine]) -> Vec<New> {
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

fn kind_word(k: &ChannelAttentionKind) -> &'static str {
    match k {
        ChannelAttentionKind::Question => "question",
        ChannelAttentionKind::Approval => "approval",
        ChannelAttentionKind::SignIn => "sign_in",
        ChannelAttentionKind::Failed => "failed",
        ChannelAttentionKind::Finished => "finished",
        ChannelAttentionKind::Unknown(_) => "unknown",
    }
}

/// Hook (every appended batch): write the attention events it makes.
pub(crate) fn noted(host: &Host, thread: &ThreadId, lines: &[LogLine]) {
    let new = found(thread, lines);
    if new.is_empty() {
        return;
    }
    let Some(bot) = bot_for(host, thread) else {
        return;
    };
    let mut a = host.inner.bot.alerts.lock().expect("alerts");
    // The store is loaded at host start (preload) or by a feed read (events_after, bounds, off
    // the async workers); the publish path never reads the disk, so until then events are
    // dropped.
    if !a.loaded {
        tracing::warn!("attention events not recorded: the event store is not loaded");
        return;
    }
    let writer = match &a.writer {
        Some(w) => w.clone(),
        None => {
            let seq = SeqFile {
                reserved: a.reserved.load(Ordering::SeqCst),
                newest: a.newest,
            };
            let w = start_writer(file(host), seq_file(host), a.reserved.clone(), seq);
            a.writer = Some(w.clone());
            w
        }
    };
    let mut written = Vec::new();
    for n in new {
        // v1 attentionEventIdFor(task, generation, kind:identity); GOAT 2 threads have one generation.
        let event_id = format!("{}:1:{}:{}", n.thread, kind_word(&n.kind), n.identity);
        if a.ids.contains(&event_id) {
            continue;
        }
        if !ensure_reserved(&mut a, &writer) {
            tracing::warn!("attention event dropped: no sequence could be reserved");
            continue;
        }
        a.ids.insert(event_id.clone());
        let event = ChannelAttentionEvent {
            bot_id: bot.bot_id.clone(),
            thread_id: n.thread,
            request_id: n.request.as_ref().map(|r| r.request_id.clone()),
            request: n.request,
            event_id,
            sequence: a.next,
            kind: n.kind,
            generation: 1,
            occurred_at: crate::util::now_rfc3339(),
            bot_name: bot.name.clone(),
        };
        a.next += 1;
        a.newest = event.sequence;
        a.events.push(event.clone());
        written.push(event);
    }
    if written.is_empty() {
        return;
    }
    let pruned = prune(&mut a);
    let write = if pruned {
        FileWrite::Rewrite(a.events.clone())
    } else {
        FileWrite::Append(written)
    };
    if writer.send(write).is_err() {
        tracing::warn!("attention writer stopped: events kept in memory only");
    }
    let last = a.newest;
    drop(a);
    host.inner.bot.alerts_seq.send_replace(last);
}

/// Events after `sequence`, oldest first, at most [PAGE_SIZE] (v1 attention feed page).
/// Reads <dataDir>/attention.jsonl from disk on its first call after host start (blocking: call
/// that one from spawn_blocking, or once when the feed starts); memory only after that. While
/// the store cannot be read (preload failed) every call tries again and returns the error.
pub fn events_after(host: &Host, sequence: u64) -> Result<Vec<ChannelAttentionEvent>, AlertsError> {
    let mut a = host.inner.bot.alerts.lock().expect("alerts");
    load(host, &mut a)?;
    prune(&mut a);
    Ok(a.events
        .iter()
        .filter(|e| e.sequence > sequence)
        .take(PAGE_SIZE)
        .cloned()
        .collect())
}

/// The oldest kept and the newest handed-out sequence. Same disk rule as [events_after].
pub fn bounds(host: &Host) -> Result<AlertBounds, AlertsError> {
    let mut a = host.inner.bot.alerts.lock().expect("alerts");
    load(host, &mut a)?;
    prune(&mut a);
    Ok(AlertBounds {
        oldest_kept: a.events.first().map(|e| e.sequence),
        newest: a.newest,
    })
}

/// The newest handed-out sequence: set from the store at host start (0 only when the store has
/// none or could not be read), then on every new event (lane E's feed watches it).
pub fn watch(host: &Host) -> tokio::sync::watch::Receiver<u64> {
    host.inner.bot.alerts_seq.subscribe()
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
