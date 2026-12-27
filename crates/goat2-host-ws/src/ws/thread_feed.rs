//! The thread feed, its started frames, tab owners and drawn agent cursors.

use super::*;

/// Why a thread subscription answers again.
pub(super) enum Again {
    /// The client keeps what it has: lines after the last one queued for it, then the streaming
    /// snapshot and the agent cursors. Overflow recovery (frames dropped over the cap, the live
    /// feed or owner broadcast lagged, a resync the queue had no room for) and a stream buffer
    /// that missed a delta: none changes the log, so none needs a thread_reset (PRD perf.md #14
    /// invariant 6).
    Resume,
    /// The live feed said the thread itself reset (its epoch changed): a replay with that reason.
    Reset(ResetReason),
}

// Same wire shape as HostFrame::ItemStarted, borrowed to avoid cloning an item's body per
// subscriber. Only the serialized frame is allocated by `send`.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ItemStartedFrame<'a> {
    #[serde(rename = "type")]
    pub(super) kind: &'static str,
    pub(super) sub_id: &'a str,
    pub(super) thread_id: &'a ThreadId,
    pub(super) item: &'a TurnItem,
}
pub(super) fn started_frame<'a>(
    sub: &'a str,
    id: &'a ThreadId,
    item: &'a TurnItem,
) -> ItemStartedFrame<'a> {
    ItemStartedFrame {
        kind: "item_started",
        sub_id: sub,
        thread_id: id,
        item,
    }
}
pub(super) fn send_started(tx: &Tx, sub: &str, id: &ThreadId, item: &TurnItem) {
    let mut item_owned = item.clone();
    goat2_host_kit::genui_sanitize::sanitize_turn_item(&mut item_owned);
    send(tx, started_frame(sub, id, &item_owned));
}
pub(super) fn send_running(tx: &Tx, sub: &str, id: &ThreadId, items: Vec<Arc<TurnItem>>) {
    for item in items {
        send_started(tx, sub, id, &item);
    }
}
// discipline-allow: suppression-reason moved unchanged from ws/mod.rs (PART_HOT W3 slice 4); the arguments are the feed inputs.
#[allow(clippy::too_many_arguments)]
pub(super) async fn thread(
    host: Arc<dyn WsHost>,
    tx: Tx,
    sub: String,
    id: ThreadId,
    after: Option<ThreadCursor>,
    budget: TailBudget,
    accept_batches: bool,
    include_inherited: bool,
    mut resync: mpsc::UnboundedReceiver<ItemId>,
    coalesce: Coalesce,
    local_ui: bool,
) {
    let full = tx.unbounded();
    // While this subscription lives the thread is open: its remote children's machines stay linked.
    let _view = host.open_thread_view(&id);
    let (mut rx, snapshot) = host.watch_thread(&id);
    let Some((mut sent, mut sparse_branch)) = do_replay(
        &host,
        &full,
        &sub,
        &id,
        after,
        None,
        budget,
        accept_batches,
        include_inherited,
    )
    .await
    else {
        return;
    };
    // `sent` is the client's position: the last line queued for it. `last` is the last line this
    // subscription has seen (sent or dropped), which skips live lines the replay already carried.
    let mut last = sent.seq;
    let hold_bot_no_reply = host
        .store()
        .card(&id)
        .is_some_and(|card| card.kind == goat2_contracts::ThreadKind::Bot);
    let mut streams = Streams::new(hold_bot_no_reply);
    streams.load(host.as_ref(), &full, &sub, &id, snapshot);
    send_running(&full, &sub, &id, host.running_items(&id));
    // The agent cursor (P3-K): after the snapshot and in the same burst, the latest snapshot of each
    // live target; then the host's coalesced snapshots. Ephemeral: never part of the replayed log.
    let (cursors, mut cursor_rx) = host.watch_cursor(&id);
    let mut drawn = Drawn::default();
    drawn.replay(&full, &sub, &id, cursors);
    // The thread's next-prompt suggestion, for the person's own UI only: a peer relaying this
    // thread would take an unknown frame for a lost one (remote_thread.rs).
    if local_ui && let Some(suggestion) = host.prompt_suggestion(&id) {
        send_suggestion(&full, &sub, &id, Some(suggestion));
    }
    // The revision this subscription showed last, once it showed any running work.
    let mut shown_work = None;
    if local_ui {
        replay_live_work(host.as_ref(), &full, &sub, &id, &mut shown_work);
    }
    let owner_relay = local_ui.then(|| host.screen_relay()).flatten();
    let owner_key = owner_relay
        .as_ref()
        .and_then(|relay| crate::screen::relay::TabPort::thread_key(relay.as_ref(), &id));
    let mut list_rx = owner_relay.as_ref().map(|relay| relay.list_changes());
    let mut owner_rx = if let (Some(relay), Some(_)) = (&owner_relay, &owner_key) {
        Some(send_tab_list(
            &full,
            &sub,
            &id,
            relay.watch_list(&id),
            relay,
        ))
    } else {
        None
    };
    let mut cursor_open = true;
    tx.burst_done();
    let mut tick = tokio::time::interval(coalesce.every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Start widget coalescing after one full window (not immediately at t=0) and re-arm on the
    // first delta of each fresh widget burst so idle gaps never cause a 0ms partial flush.
    let mut widget_tick = tokio::time::interval_at(
        tokio::time::Instant::now() + WIDGET_COALESCE_EVERY,
        WIDGET_COALESCE_EVERY,
    );
    widget_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        // Over the connection's queue cap a frame of this subscription was dropped: once the
        // client has read most of what is queued, resume from the last line it was sent.
        let mut again = None;
        if tx.behind() {
            streams.pending.clear();
            streams.pending_bytes = 0;
            streams.pending_widget_bytes = 0;
            again = Some(Again::Resume);
        }
        if again.is_none() {
            tokio::select! {
                owner = async { match owner_rx.as_mut() { Some(rx) => rx.recv().await, None => std::future::pending().await } }, if owner_rx.is_some() => match owner {
                    Ok(owner) if owner_key.as_ref().is_some_and(|key| owner.tab_ref.thread_id.as_str() == key.as_str()) => {
                        send_owner(&tx, &sub, &id, owner);
                        if tx.behind() {
                            again = Some(Again::Resume);
                        }
                    },
                    Ok(_) => {},
                    Err(broadcast::error::RecvError::Lagged(_)) => again = Some(Again::Resume),
                    Err(broadcast::error::RecvError::Closed) => {
                        error(&full, Some(sub.clone()), None, "owner_stream_lagged", "Browser ownership is unavailable.");
                        owner_rx = None;
                    },
                },
                // A desktop finished listing its tabs. Tabs that closed before this host knew them have no closed record,
                // so the client gets the whole list again.
                changed = async { match list_rx.as_mut() { Some(rx) => rx.changed().await, None => std::future::pending().await } }, if owner_rx.is_some() => {
                    if changed.is_err() {
                        list_rx = None;
                    } else if let (Some(relay), Some(old)) = (&owner_relay, owner_rx.as_mut()) {
                        // Read before the queue is emptied, so no close falls between the two. Of the queued records
                        // only the closed ones go first: the list leaves them out, and it has every other one, or
                        // the new receiver does.
                        let list = relay.watch_list(&id);
                        loop {
                            match old.try_recv() {
                                Ok(owner) => {
                                    if owner.closed && owner_key.as_ref().is_some_and(|key| owner.tab_ref.thread_id.as_str() == key.as_str()) {
                                        send_owner(&tx, &sub, &id, owner);
                                    }
                                },
                                Err(broadcast::error::TryRecvError::Lagged(_)) => {},
                                Err(_) => break,
                            }
                        }
                        owner_rx = Some(send_tab_list(&tx, &sub, &id, list, relay));
                        if tx.behind() {
                            again = Some(Again::Resume);
                        }
                    }
                },
                _ = tick.tick(), if streams.has_pending_non_widget() => streams.flush_non_widget(host.as_ref(), &tx, &full, &sub, &id),
                _ = widget_tick.tick(), if streams.has_pending_widget() => streams.flush_widget(host.as_ref(), &tx, &full, &sub, &id),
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
                        && !stream.is_holding()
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
                        if (sparse_branch || line.seq > 500)
                            && matches!(line.event, goat2_contracts::LogEvent::BranchSwitched(_))
                        {
                            again = Some(Again::Reset(ResetReason::TooFarBehind));
                        } else {
                            streams.past_replay = true;
                            last = line.seq;
                            // Serialized once for every subscription of this thread (Perf-R8).
                            send_line(&FANOUT, &tx, &full, &sub, &id, &line);
                            // Queued unless this subscription is dropping: the first drop makes every
                            // later frame drop too, so the client has every line up to this one.
                            if !tx.behind() {
                                sent.seq = line.seq;
                            }
                        }
                    }
                    Ok(ThreadLive::Text { item_id, stream, offset, stream_kind, text }) => {
                        let had_pending_widget = streams.has_pending_widget();
                        if !streams.append(item_id, stream, offset, stream_kind, text) {
                            // Refresh rather than retain an incomplete or divergent buffer: the
                            // resume's snapshot (offset 0) replaces the client's text of the item.
                            again = Some(Again::Resume);
                        } else if stream_kind == goat2_contracts::ContentStreamKind::WidgetHtml {
                            if streams.pending_widget_bytes >= WIDGET_COALESCE_BYTES {
                                streams.flush_widget(host.as_ref(), &tx, &full, &sub, &id);
                            } else if !had_pending_widget && streams.has_pending_widget() {
                                widget_tick.reset();
                            }
                        } else if streams.pending_bytes >= coalesce.bytes {
                            streams.flush_non_widget(host.as_ref(), &tx, &full, &sub, &id);
                        }
                    }
                    Ok(ThreadLive::ItemStarted(item)) => {
                        if host.item_is_running(&id, &item) {
                            streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                            // A large start (e.g. a Write carrying a whole file) goes whole, as log lines do.
                            send_item(&FANOUT, &tx, &full, &sub, &id, &item);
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
                    Ok(ThreadLive::PromptSuggestion(suggestion)) => {
                        if local_ui {
                            streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                            send_suggestion(&tx, &sub, &id, suggestion.map(|s| *s));
                        }
                    }
                    // A change the last snapshot already held is not sent again.
                    Ok(ThreadLive::LiveWork(work)) => {
                        if local_ui && shown_work.is_none_or(|shown| work.revision > shown) {
                            shown_work = Some(work.revision);
                            send_live_work(&tx, &sub, &id, &work);
                        }
                    }
                    Ok(ThreadLive::TextDone { item_id }) => {
                        streams.finish(host.as_ref(), &tx, &full, &sub, &id, &item_id);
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
            if owner_rx.is_some() {
                // This frame bypasses the capped queue: the client must hide owner-dependent
                // pictures before waiting for a fresh snapshot. The thread stream stays open.
                error(
                    &full,
                    Some(sub.clone()),
                    None,
                    "owner_stream_lagged",
                    "Browser ownership is being refreshed.",
                );
            }
            // Never start a burst on top of an unread one (a lag during a replay would otherwise
            // queue replay after replay): wait until the client has read the queue down first.
            tx.wait_drained().await;
            let (new_rx, items) = host.watch_thread(&id);
            rx = new_rx;
            let hold_bot_no_reply = host
                .store()
                .card(&id)
                .is_some_and(|card| card.kind == goat2_contracts::ThreadKind::Bot);
            streams = Streams::new(hold_bot_no_reply);
            let (after, forced) = match again {
                Again::Resume => (Some(sent.clone()), None),
                Again::Reset(reason) => (None, Some(reason)),
            };
            // The same answer a subscribe_thread with this cursor gets: the store may still answer
            // a reset for it (another epoch, or more than the replay bound behind).
            let Some((cursor, next_sparse)) = do_replay(
                &host,
                &full,
                &sub,
                &id,
                after,
                forced,
                budget,
                accept_batches,
                include_inherited,
            )
            .await
            else {
                return;
            };
            if matches!(again, Again::Reset(_)) || next_sparse {
                sparse_branch = next_sparse;
            }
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
            if local_ui && let Some(suggestion) = host.prompt_suggestion(&id) {
                send_suggestion(&full, &sub, &id, Some(suggestion));
            }
            if local_ui {
                replay_live_work(host.as_ref(), &full, &sub, &id, &mut shown_work);
            }
            if let (Some(relay), Some(_)) = (&owner_relay, &owner_key) {
                owner_rx = Some(send_tab_list(
                    &full,
                    &sub,
                    &id,
                    relay.watch_list(&id),
                    relay,
                ));
            }
            tx.burst_done();
        }
    }
}

/// The thread's next-prompt suggestion frame (None clears it).
pub(super) fn send_suggestion(
    tx: &Tx,
    sub: &str,
    thread: &ThreadId,
    suggestion: Option<goat2_contracts::PromptSuggestion>,
) {
    send(
        tx,
        HostFrame::PromptSuggestion {
            machine: None,
            sub_id: sub.to_owned(),
            thread_id: thread.clone(),
            suggestion,
        },
    );
}

/// The running native work of the thread as it is now, after a replay. Nothing is sent when none runs
/// and the client was not told of any.
fn replay_live_work(
    host: &dyn WsHost,
    tx: &Tx,
    sub: &str,
    thread: &ThreadId,
    shown: &mut Option<u64>,
) {
    match (host.live_work(thread), *shown) {
        (Some(work), _) => {
            *shown = Some(work.revision);
            send_live_work(tx, sub, thread, &work);
        }
        (None, Some(revision)) => {
            let none = goat2_contracts::ThreadLiveWork {
                revision,
                ..Default::default()
            };
            send_live_work(tx, sub, thread, &none);
        }
        (None, None) => {}
    }
}

fn send_live_work(tx: &Tx, sub: &str, thread: &ThreadId, work: &goat2_contracts::ThreadLiveWork) {
    send(
        tx,
        HostFrame::ThreadLiveWork {
            machine: None,
            sub_id: sub.to_owned(),
            thread_id: thread.clone(),
            work: work.clone(),
        },
    );
}

pub(super) fn send_owner(
    tx: &Tx,
    sub: &str,
    thread: &ThreadId,
    record: crate::screen::relay::TabOwner,
) {
    send(
        tx,
        HostFrame::BrowserTabOwner {
            machine: None,
            sub_id: sub.to_owned(),
            thread_id: thread.clone(),
            tab_id: record.tab_ref.tab_id.as_str().to_owned(),
            generation: record.tab_ref.generation,
            owner: record.owner,
            sequence: record.sequence,
            title: None,
            url: None,
            closed: record.closed,
        },
    );
}

/// Sends the thread's open browser tabs and the end marker, and returns the changes after them.
fn send_tab_list(
    tx: &Tx,
    sub: &str,
    thread: &ThreadId,
    list: crate::screen::relay::TabList,
    relay: &crate::screen::relay::TabRelay,
) -> broadcast::Receiver<crate::screen::relay::TabOwner> {
    for owner in list.owners {
        send_owner(tx, sub, thread, owner);
    }
    send(
        tx,
        HostFrame::BrowserTabOwnersCaughtUp {
            sub_id: sub.to_owned(),
            thread_id: thread.clone(),
            owner_epoch: Some(relay.owner_epoch().to_owned()),
            tabs_complete: list.complete,
        },
    );
    list.changes
}

/// Agent cursors a thread subscription may have drawn on its client: per target, the last
/// snapshot sent that did not hide it (hidden and yielded hide it, as in the cursor relay).
#[derive(Default)]
pub(super) struct Drawn(pub(super) HashMap<String, AgentCursorSnapshot>);

/// Hidden and yielded take a target's cursor off the client's screen.
pub(super) fn hides(snapshot: &AgentCursorSnapshot) -> bool {
    matches!(
        snapshot.phase,
        AgentCursorPhase::Hidden | AgentCursorPhase::Yielded
    )
}

impl Drawn {
    /// A replay burst's snapshot (never dropped): the target is drawn unless it hides.
    pub(super) fn note(&mut self, snapshot: &AgentCursorSnapshot) {
        let target = &snapshot.identity.target_id;
        if hides(snapshot) {
            self.0.remove(target);
        } else {
            self.0.insert(target.clone(), snapshot.clone());
        }
    }

    /// A live snapshot after its send, `behind` when the subscription is dropping (this frame
    /// may have been the one dropped). A drawing snapshot is kept either way (if it was dropped,
    /// the resume only sends a redundant hide). A hide forgets the target only if it was queued:
    /// a dropped hide keeps it, so the resume's replay hides it when it is no longer live (final
    /// review of 2930037 P2: forgetting it first left the client a stale cursor).
    pub(super) fn note_sent(&mut self, snapshot: &AgentCursorSnapshot, behind: bool) {
        if !(behind && hides(snapshot)) {
            self.note(snapshot);
        }
    }

    /// Part of a replay burst: a hiding snapshot for each target drawn but no longer live (its
    /// own hiding snapshot may have been dropped over the cap, and the relay forgets a target
    /// once it has hidden), then the latest snapshot of each live target. The hide repeats the
    /// last drawn snapshot one sequence later, hidden and without a point.
    pub(super) fn replay(
        &mut self,
        tx: &Tx,
        sub: &str,
        id: &ThreadId,
        live: Vec<AgentCursorSnapshot>,
    ) {
        let mut gone: Vec<AgentCursorSnapshot> = std::mem::take(&mut self.0)
            .into_values()
            .filter(|drawn| {
                !live
                    .iter()
                    .any(|s| s.identity.target_id == drawn.identity.target_id)
            })
            .collect();
        gone.sort_by(|a, b| a.identity.target_id.cmp(&b.identity.target_id));
        for mut snapshot in gone {
            snapshot.phase = AgentCursorPhase::Hidden;
            snapshot.point = None;
            snapshot.needs_you = None;
            snapshot.identity.sequence = snapshot.identity.sequence.saturating_add(1);
            send(
                tx,
                HostFrame::AgentCursor {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    snapshot,
                },
            );
        }
        for snapshot in live {
            self.note(&snapshot);
            send(
                tx,
                HostFrame::AgentCursor {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    snapshot,
                },
            );
        }
    }
}
