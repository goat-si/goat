//! Thread log replay, native-agent fold catch-up, and live thread subscription loop.

use std::{collections::HashSet, sync::Arc};

use crate::{
    api::{ThreadLive, WsHost},
    store::{StoreError, ThreadStore},
};
use goat2_contracts::{
    Epoch, HostFrame, ItemId, LogLine, ResetReason, ThreadCursor, ThreadId, TurnItem, limits,
};
use tokio::sync::{broadcast, mpsc};

use super::{
    framing::{Tx, error, send, send_whole_if_large},
    thread_stream::{Coalesce, Drawn, Streams, wire_kind},
};

pub(super) struct Replay {
    pub(super) epoch: Epoch,
    pub(super) lines: Vec<LogLine>,
    pub(super) last: u64,
    pub(super) reset: Option<ResetReason>,
    pub(super) native: NativeAgents,
}

/// A thread's native agent history (lane A's fold, lane C C5-8) as of a replay's last line:
/// what `thread_caught_up` carries.
#[derive(Default)]
pub(super) struct NativeAgents {
    pub(super) agents: Vec<goat2_contracts::NativeAgentSummary>,
    pub(super) truncated: u32,
    pub(super) from: Option<u64>,
}

/// The native agents of the fold the snapshot stands for: the fold of the thread's latest
/// checkpoint (or of its first line) with every later line up to `upto` applied, so the
/// history matches the replay's cursor, never a newer state. `from_checkpoint` starts at that
/// checkpoint line (or at seq 1). A tail that starts with neither gives no history (from is
/// absent: the UI reads it as partial); only a log cut outside the store can start that way.
fn native_agents_at(
    id: &ThreadId,
    epoch: &Epoch,
    from_checkpoint: &[LogLine],
    upto: u64,
) -> NativeAgents {
    let mut lines = from_checkpoint.iter().filter(|line| line.seq <= upto);
    let Some(first) = lines.next() else {
        return NativeAgents::default();
    };
    let (mut card, mut fold) = match &first.event {
        goat2_contracts::LogEvent::Checkpoint(checkpoint) => {
            (checkpoint.card.clone(), checkpoint.fold.clone())
        }
        goat2_contracts::LogEvent::ThreadCreated(created) => {
            goat2_thread_store::fold::initial(id, created, epoch, first.seq, &first.at)
        }
        _ => return NativeAgents::default(),
    };
    for line in lines {
        goat2_thread_store::fold::apply(&mut card, &mut fold, line);
    }
    NativeAgents {
        agents: fold.native_agents,
        truncated: fold.native_agents_truncated,
        from: fold.native_agents_from,
    }
}
/// The rule that picks a fresh replay's start, sent on every `thread_caught_up` so a client drops
/// lines it kept under another rule (owner 2026-12-01, G28: cached threads opened blank). Bump it
/// whenever the start rule changes. 1: the latest turns ([turn_checkpoint]).
pub(super) const REPLAY_RULE: u32 = 1;

/// How far back [turn_checkpoint] reads, in log seqs (unknown event types count too): a latest
/// turn longer than this (items, inputs and requests, not text deltas) opens at its run-end
/// checkpoint as before. Far above a cursor replay's bound ([limits::REPLAY_MAX_EVENTS]), since a
/// fresh replay already sends a running turn whole.
const TURN_SCAN_MAX_LINES: u64 = 8192;
/// Turns a fresh replay opens with, and the encoded size the turns before the latest may add
/// (v1 apps/server/src/orchestration-v2/threadHistoryPaging.ts:16-21 @ 916b5ccc1b2: 10 user turns,
/// 1 MiB; the latest turn is always whole, as a running one is).
const FRESH_TURNS: usize = 10;
const FRESH_MAX_BYTES: usize = limits::REPLAY_MAX_BYTES;

/// Where a fresh replay starts so it opens with the latest turns whole (G28): the newest
/// checkpoint older than the last [FRESH_TURNS] `run.started` lines and every `input.accepted`
/// those runs took, taking older turns only while the lines from there to the head stay within
/// [FRESH_MAX_BYTES]. `Some(Some(seq))` is that checkpoint, `Some(None)` the start of the log,
/// and `None` when even the latest turn's start lies more than [TURN_SCAN_MAX_LINES] seqs back
/// (the caller keeps the latest checkpoint). A thread that never ran starts at the log's start,
/// which holds its waiting inputs. Reads backwards a page at a time from the head.
fn turn_checkpoint(
    store: &dyn ThreadStore,
    id: &ThreadId,
) -> Result<Option<Option<u64>>, StoreError> {
    const TURN_PAGE: usize = 256;
    let Some(head) = store.last_seq(id) else {
        return Err(StoreError::ThreadMissing(id.to_string()));
    };
    let mut before = head.saturating_add(1);
    let mut bytes = 0usize;
    let mut runs = 0usize;
    // Inputs of the runs met so far whose input.accepted is not met yet.
    let mut waiting: HashSet<goat2_contracts::InputId> = HashSet::new();
    // The newest start found that holds every met run whole.
    let mut best: Option<u64> = None;
    loop {
        let (lines, more, first) = store.read_page_cursor(id, before, TURN_PAGE)?;
        for line in lines.iter().rev() {
            if best.is_some() {
                bytes += serde_json::to_vec(line).map_or(0, |v| v.len() + 1);
                if bytes > FRESH_MAX_BYTES {
                    return Ok(Some(best));
                }
            }
            match &line.event {
                goat2_contracts::LogEvent::RunStarted(started) => {
                    runs += 1;
                    waiting.extend(started.input_ids.iter().cloned());
                }
                goat2_contracts::LogEvent::InputAccepted(accepted) => {
                    waiting.remove(&accepted.input_id);
                }
                goat2_contracts::LogEvent::Checkpoint(_) if runs > 0 && waiting.is_empty() => {
                    if best.is_none() {
                        // The lines from here to the head count against the budget for the
                        // turns before (the latest turn itself is always sent whole).
                        bytes = 0;
                    }
                    best = Some(line.seq);
                    if runs >= FRESH_TURNS {
                        return Ok(Some(best));
                    }
                }
                _ => {}
            }
        }
        match first {
            Some(first) if more && first < before => {
                if best.is_none() && head.saturating_sub(first) > TURN_SCAN_MAX_LINES {
                    return Ok(None);
                }
                before = first;
            }
            // The start of the log; the whole log is within budget (or holds the latest turn).
            _ => return Ok(Some(None)),
        }
    }
}

pub(super) fn replay(
    store: &dyn ThreadStore,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    forced: Option<ResetReason>,
) -> Result<Replay, StoreError> {
    // A thread deleted and recreated under the same id between the reads below would mix the
    // old thread's checkpoint with the new one's lines: read again when the epoch moved (once;
    // a second move answers what the second read saw, and the next resume resets on the epoch).
    let first = replay_once(store, id, after.clone(), forced)?;
    if store.thread_epoch(id).as_ref() == Some(&first.epoch) {
        return Ok(first);
    }
    replay_once(store, id, after, forced)
}

fn replay_once(
    store: &dyn ThreadStore,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    forced: Option<ResetReason>,
) -> Result<Replay, StoreError> {
    // Read first: every seq read after it (last, the replayed lines) is at or past this
    // checkpoint, so the native history below always folds from a checkpoint inside the replay's
    // range (a run finishing between two later reads would otherwise put the latest checkpoint
    // past the replay's end; review P2).
    let checkpoint = store.latest_checkpoint_seq(id)?;
    let epoch = store
        .thread_epoch(id)
        .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
    let last = store
        .last_seq(id)
        .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
    let mut reset = forced;
    let mut start = match after {
        Some(cursor) if reset.is_none() && cursor.epoch != epoch => {
            reset = Some(ResetReason::EpochChanged);
            None
        }
        Some(cursor) if reset.is_none() && cursor.seq > last => {
            reset = Some(ResetReason::InvalidCursor);
            None
        }
        Some(cursor) if reset.is_none() => Some(cursor.seq),
        _ => None,
    };
    if let Some(seq) = start {
        let lines = store.read_after(id, seq)?;
        let bytes: usize = lines
            .iter()
            .map(|line| {
                serde_json::to_vec(line)
                    .map(|v| v.len() + 1)
                    .map_err(|e| StoreError::Io(std::io::Error::other(e)))
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .sum();
        // The store's cursor contract (subscribe.rs ResetReason::TooFarBehind): more than the replay
        // bound behind answers the latest checkpoint and a reset instead. That holds for a client
        // the queue cap cut off too: one away longer than the bound resumes from the checkpoint,
        // since a longer replay would cost the client more than the checkpoint does.
        if lines.len() > limits::REPLAY_MAX_EVENTS || bytes > limits::REPLAY_MAX_BYTES {
            reset = Some(ResetReason::TooFarBehind);
            start = None;
        } else {
            // The client keeps its own copy of everything up to its cursor; the history is
            // folded from the latest checkpoint to the replay's end.
            let upto = lines.last().map_or(last, |line| line.seq.max(last));
            let from = checkpoint.unwrap_or(1).saturating_sub(1);
            let native = native_agents_at(id, &epoch, &store.read_after(id, from)?, upto);
            return Ok(Replay {
                epoch,
                lines,
                last,
                reset,
                native,
            });
        }
    }
    let from = match start {
        Some(v) => v,
        // A fresh replay starts at the checkpoint before the latest turn, so a reopened thread
        // shows that turn (its input.accepted, run and late items) with older turns behind
        // read_page (G28; v1 apps/web/src/components/chat/TimelineHistoryControl.tsx:4-20
        // @ 916b5ccc1b2 opens with the latest turns visible). The latest checkpoint alone sits at
        // the run's end, which left a finished thread showing almost nothing. When the turn's
        // start is further back than the scan bound, the latest checkpoint stays the start.
        None => {
            let turn = turn_checkpoint(store, id)?;
            let base = match (turn, checkpoint) {
                // The earlier of the two: a run started after the checkpoint read above has its
                // own turn checkpoint at or past it.
                (Some(turn), Some(latest)) => turn.map_or(0, |c| c.min(latest)),
                (Some(turn), None) => turn.unwrap_or(0),
                (None, latest) => latest.unwrap_or(0),
            };
            base.saturating_sub(1)
        }
    };
    let lines = store.read_after(id, from)?;
    let upto = lines.last().map_or(last, |line| line.seq.max(last));
    let native = native_agents_at(id, &epoch, &lines, upto);
    Ok(Replay {
        epoch,
        lines,
        last,
        reset,
        native,
    })
}
async fn do_replay(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub: &str,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    forced: Option<ResetReason>,
) -> Option<ThreadCursor> {
    let store = host.store();
    let read_id = id.clone();
    let result =
        tokio::task::spawn_blocking(move || replay(store.as_ref(), &read_id, after, forced)).await;
    let replay = match result {
        Ok(Ok(r)) => r,
        Ok(Err(StoreError::ThreadMissing(_))) => {
            send(
                tx,
                HostFrame::ThreadReset {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    reason: ResetReason::ThreadMissing,
                    epoch: Epoch::new(""),
                },
            );
            return None;
        }
        Ok(Err(e)) => {
            error(tx, Some(sub.into()), None, "store_error", e);
            return None;
        }
        Err(e) => {
            error(tx, Some(sub.into()), None, "store_error", e);
            return None;
        }
    };
    if let Some(reason) = replay.reset {
        send(
            tx,
            HostFrame::ThreadReset {
                machine: None,
                sub_id: sub.into(),
                thread_id: id.clone(),
                reason,
                epoch: replay.epoch.clone(),
            },
        );
    }
    let mut last = replay.last;
    for line in replay.lines {
        last = last.max(line.seq);
        send(
            tx,
            HostFrame::ThreadEvent {
                machine: None,
                sub_id: sub.into(),
                thread_id: id.clone(),
                line: Box::new(line),
            },
        );
    }
    let cursor = ThreadCursor {
        epoch: replay.epoch,
        seq: last,
    };
    send(
        tx,
        HostFrame::ThreadCaughtUp {
            machine: None,
            sub_id: sub.into(),
            thread_id: id.clone(),
            cursor: cursor.clone(),
            native_agents: replay.native.agents,
            native_agents_truncated: replay.native.truncated,
            native_agents_from: replay.native.from,
            replay_rule: REPLAY_RULE,
        },
    );
    Some(cursor)
}

/// Why a thread subscription answers again.
enum Again {
    /// The client keeps what it has: lines after the last one queued for it, then the streaming
    /// snapshot and the agent cursors. Overflow recovery (frames dropped over the cap, the live
    /// feed lagged, a resync the queue had no room for) and a stream buffer that missed a delta:
    /// none of them changes the log, so none needs a thread_reset (PRD perf.md #14 invariant 6).
    Resume,
    /// The live feed said the thread itself reset (its epoch changed): a replay with that reason.
    Reset(ResetReason),
}

// Same wire shape as HostFrame::ItemStarted, borrowed to avoid cloning an item's body per
// subscriber. Only the serialized frame is allocated by `send`.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ItemStartedFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    sub_id: &'a str,
    thread_id: &'a ThreadId,
    item: &'a TurnItem,
}
fn started_frame<'a>(sub: &'a str, id: &'a ThreadId, item: &'a TurnItem) -> ItemStartedFrame<'a> {
    ItemStartedFrame {
        kind: "item_started",
        sub_id: sub,
        thread_id: id,
        item,
    }
}
fn send_started(tx: &Tx, sub: &str, id: &ThreadId, item: &TurnItem) {
    send(tx, started_frame(sub, id, item));
}
fn send_running(tx: &Tx, sub: &str, id: &ThreadId, items: Vec<Arc<TurnItem>>) {
    for item in items {
        send_started(tx, sub, id, &item);
    }
}
pub(super) async fn thread(
    host: Arc<dyn WsHost>,
    tx: Tx,
    sub: String,
    id: ThreadId,
    after: Option<ThreadCursor>,
    mut resync: mpsc::UnboundedReceiver<ItemId>,
    coalesce: Coalesce,
) {
    let full = tx.unbounded();
    let (mut rx, snapshot) = host.watch_thread(&id);
    let Some(mut sent) = do_replay(&host, &full, &sub, &id, after, None).await else {
        return;
    };
    // `sent` is the client's position: the last line queued for it. `last` is the last line this
    // subscription has seen (sent or dropped), which skips live lines the replay already carried.
    let mut last = sent.seq;
    let mut streams = Streams::default();
    streams.load(host.as_ref(), &full, &sub, &id, snapshot);
    send_running(&full, &sub, &id, host.running_items(&id));
    // The agent cursor (P3-K): after the snapshot and in the same burst, the latest snapshot of each
    // live target; then the host's coalesced snapshots. Ephemeral: never part of the replayed log.
    let (cursors, mut cursor_rx) = host.watch_cursor(&id);
    let mut drawn = Drawn::default();
    drawn.replay(&full, &sub, &id, cursors);
    let mut cursor_open = true;
    tx.burst_done();
    let mut tick = tokio::time::interval(coalesce.every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        // Over the connection's queue cap a frame of this subscription was dropped: once the
        // client has read most of what is queued, resume from the last line it was sent.
        let mut again = None;
        if tx.behind() {
            streams.pending.clear();
            again = Some(Again::Resume);
        }
        if again.is_none() {
            tokio::select! {
                _ = tick.tick(), if !streams.pending.is_empty() => streams.flush(host.as_ref(), &tx, &full, &sub, &id),
                cursor = cursor_rx.recv(), if cursor_open => match cursor {
                    Some(snapshot) => {
                        streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                        let noted = snapshot.clone();
                        send(&tx, HostFrame::AgentCursor { machine: None,
                            sub_id: sub.clone(),
                            thread_id: id.clone(),
                            snapshot,
                        });
                        drawn.note_sent(&noted, tx.behind());
                    }
                    None => cursor_open = false,
                },
                requested = resync.recv() => {
                    streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                    // Only a stream still live now: an ended one's text is never sent again (its
                    // ending line reached or reaches the client after what was sent).
                    if let Some(item_id) = requested
                        && let Some(stream) = streams.live(host.as_ref(), &id, &item_id)
                    {
                        // The whole item, asked for by the client: a burst like a snapshot while
                        // the queue has room; otherwise the subscription resumes once the client
                        // has read the queue down, and that answer carries the item's snapshot (a
                        // client that repeats resync_item without reading cannot grow the queue).
                        if tx.has_burst_room() && !tx.behind() {
                            let (base, text) = stream.sendable();
                            send(&full, HostFrame::TextAppend { machine: None,
                                sub_id: sub.clone(),
                                thread_id: id.clone(),
                                item_id,
                                offset: base,
                                stream_kind: wire_kind(stream.kind),
                                text: text.to_owned(),
                                replace: true,
                            });
                            tx.burst_done();
                        } else {
                            tx.mark_behind();
                        }
                    }
                }
                update = rx.recv() => match update {
                    Ok(ThreadLive::Line(line)) if line.seq > last => {
                        streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                        streams.past_replay = true;
                        last = line.seq;
                        send_whole_if_large(&tx, &full, HostFrame::ThreadEvent { machine: None,
                            sub_id: sub.clone(),
                            thread_id: id.clone(),
                            line: Box::new((*line).clone()),
                        });
                        // Queued unless this subscription is dropping: the first drop makes every
                        // later frame drop too, so the client has every line up to this one.
                        if !tx.behind() {
                            sent.seq = line.seq;
                        }
                    }
                    Ok(ThreadLive::Text { item_id, stream, offset, stream_kind, text }) => {
                        if !streams.append(item_id, stream, offset, stream_kind, text) {
                            // Refresh rather than retain an incomplete or divergent buffer: the
                            // resume's snapshot (offset 0) replaces the client's text of the item.
                            again = Some(Again::Resume);
                        } else if streams.pending_bytes >= coalesce.bytes {
                            streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                        }
                    }
                    Ok(ThreadLive::ItemStarted(item)) => {
                        if host.item_is_running(&id, &item) {
                            streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                            // A large start (e.g. a Write carrying a whole file) goes whole, as log lines do.
                            send_whole_if_large(&tx, &full, started_frame(&sub, &id, &item));
                        }
                    }
                    Ok(ThreadLive::Usage { usage, updated_at }) => {
                        streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                        send(&tx, HostFrame::ThreadUsage { machine: None,
                            sub_id: sub.clone(),
                            thread_id: id.clone(),
                            usage: *usage,
                            updated_at,
                        });
                    }
                    Ok(ThreadLive::TextDone { item_id }) => {
                        streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                        streams.texts.remove(&item_id);
                    }
                    Ok(ThreadLive::Reset { reason, .. }) => again = Some(Again::Reset(reason)),
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        again = Some(Again::Resume);
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                },
            }
        }
        if let Some(again) = again {
            // Never start a burst on top of an unread one (a lag during a replay would otherwise
            // queue replay after replay): wait until the client has read the queue down first.
            tx.wait_drained().await;
            let (new_rx, items) = host.watch_thread(&id);
            rx = new_rx;
            streams = Streams::default();
            let (after, forced) = match again {
                Again::Resume => (Some(sent.clone()), None),
                Again::Reset(reason) => (None, Some(reason)),
            };
            // The same answer a subscribe_thread with this cursor gets: the store may still answer
            // a reset for it (another epoch, or more than the replay bound behind).
            let Some(cursor) = do_replay(&host, &full, &sub, &id, after, forced).await else {
                return;
            };
            last = cursor.seq;
            sent = cursor;
            streams.load(host.as_ref(), &full, &sub, &id, items);
            // The items still running, checked now: an item that completed while the client was
            // away is not started again (P3-R running tool rows, after a resume or a reset).
            send_running(&full, &sub, &id, host.running_items(&id));
            // The live cursors in the burst: the client drops what it showed on thread_reset, and
            // after a resume a hiding snapshot may have been dropped with the overflow.
            let (cursors, new_cursor_rx) = host.watch_cursor(&id);
            cursor_rx = new_cursor_rx;
            cursor_open = true;
            drawn.replay(&full, &sub, &id, cursors);
            tx.burst_done();
        }
    }
}
