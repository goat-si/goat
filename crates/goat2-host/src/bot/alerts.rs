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

use std::collections::HashSet;
use std::io::Write;
use std::path::PathBuf;

use goat2_contracts::{
    BotProfile, ChannelAttentionEvent, ChannelAttentionKind, ChannelAttentionRequest,
    ChannelAttentionRequestKind, ChildResultStatus, GoatBotAlerts, LogEvent, LogLine, RequestKind,
    ThreadId,
};
use serde_json::Value;

use crate::core::Host;

const FILE: &str = "attention.jsonl";
pub const RETENTION_DAYS: i64 = 7;
pub const EVENT_LIMIT: usize = 500;
pub const PAGE_SIZE: usize = 50;

/// Attention events in memory, mirrored to the file.
#[derive(Debug, Default)]
pub struct Alerts {
    loaded: bool,
    events: Vec<ChannelAttentionEvent>,
    ids: HashSet<String>,
    next: u64,
    /// The file writer (one thread, in order): the publish path never touches the disk.
    writer: Option<std::sync::mpsc::Sender<FileWrite>>,
}

/// A change to attention.jsonl, done by the writer thread.
#[derive(Debug)]
enum FileWrite {
    Append(Vec<ChannelAttentionEvent>),
    Rewrite(Vec<ChannelAttentionEvent>),
    /// Answered once every earlier write is done (host shutdown).
    Flush(std::sync::mpsc::Sender<()>),
}

fn start_writer(path: PathBuf) -> std::sync::mpsc::Sender<FileWrite> {
    let (tx, rx) = std::sync::mpsc::channel::<FileWrite>();
    let spawned = std::thread::Builder::new()
        .name("goat2-attention-writer".into())
        .spawn(move || {
            for write in rx {
                let result = match write {
                    FileWrite::Append(events) => append_events(&path, &events),
                    FileWrite::Rewrite(events) => rewrite_events(&path, &events),
                    FileWrite::Flush(done) => {
                        let _ = done.send(());
                        Ok(())
                    }
                };
                if let Err(err) = result {
                    tracing::warn!(%err, "attention events not written");
                }
            }
        });
    if let Err(err) = spawned {
        tracing::warn!(%err, "attention writer not started");
    }
    tx
}

fn append_events(path: &std::path::Path, events: &[ChannelAttentionEvent]) -> std::io::Result<()> {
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

fn rewrite_events(path: &std::path::Path, events: &[ChannelAttentionEvent]) -> std::io::Result<()> {
    let mut out = String::new();
    for e in events {
        out.push_str(&serde_json::to_string(e).map_err(std::io::Error::other)?);
        out.push('\n');
    }
    let tmp = path.with_extension(format!("{}.tmp", crate::util::new_id("w")));
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, path)
}

/// Wait (at most 2 s) until every queued event is on disk (host shutdown).
pub(crate) fn flush(host: &Host) {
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
    load(host, &mut a);
}

fn file(host: &Host) -> PathBuf {
    host.options().data_dir.join(FILE)
}

fn cutoff() -> String {
    (chrono::Utc::now() - chrono::Duration::days(RETENTION_DAYS))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn load(host: &Host, a: &mut Alerts) {
    if a.loaded {
        return;
    }
    a.loaded = true;
    let Ok(text) = std::fs::read_to_string(file(host)) else {
        a.next = 1;
        return;
    };
    for line in text.lines() {
        if let Ok(e) = serde_json::from_str::<ChannelAttentionEvent>(line) {
            a.next = a.next.max(e.sequence + 1);
            a.ids.insert(e.event_id.clone());
            a.events.push(e);
        }
    }
    a.next = a.next.max(1);
    prune(a);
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
    load(host, &mut a);
    let mut written = Vec::new();
    for n in new {
        // v1 attentionEventIdFor(task, generation, kind:identity); GOAT 2 threads have one generation.
        let event_id = format!("{}:1:{}:{}", n.thread, kind_word(&n.kind), n.identity);
        if !a.ids.insert(event_id.clone()) {
            continue;
        }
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
    let writer = a
        .writer
        .get_or_insert_with(|| start_writer(file(host)))
        .clone();
    if writer.send(write).is_err() {
        tracing::warn!("attention writer stopped: events kept in memory only");
    }
    let last = a.next - 1;
    drop(a);
    host.inner.bot.alerts_seq.send_replace(last);
}

/// Events after `sequence`, oldest first, at most [PAGE_SIZE] (v1 attention feed page).
/// Reads <dataDir>/attention.jsonl from disk on its first call after host start (blocking: call
/// that one from spawn_blocking, or once when the feed starts); memory only after that.
pub fn events_after(host: &Host, sequence: u64) -> Vec<ChannelAttentionEvent> {
    let mut a = host.inner.bot.alerts.lock().expect("alerts");
    load(host, &mut a);
    prune(&mut a);
    a.events
        .iter()
        .filter(|e| e.sequence > sequence)
        .take(PAGE_SIZE)
        .cloned()
        .collect()
}

/// The newest written sequence; changes whenever events are appended (lane E's feed watches it).
pub fn watch(host: &Host) -> tokio::sync::watch::Receiver<u64> {
    host.inner.bot.alerts_seq.subscribe()
}

/// \`goatBotAlerts\` (default needs_you, owner O-5), from the host settings store
/// (\`<dataDir>/settings.json\`, lane E's [crate::settings]).
pub fn alerts_mode(host: &Host) -> GoatBotAlerts {
    host.inner.settings.get().goat_bot_alerts
}

/// Change \`goatBotAlerts\` through the host settings store (saved, then published to
/// \`subscribe_settings\`).
pub fn set_alerts_mode(host: &Host, mode: GoatBotAlerts) -> Result<(), String> {
    host.inner
        .settings
        .update(|s| s.goat_bot_alerts = mode)
        .map(|_| ())
}
