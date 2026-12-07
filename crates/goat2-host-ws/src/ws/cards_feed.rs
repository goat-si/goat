//! The cards feed.

use super::*;

pub(super) async fn cards(
    host: Arc<dyn WsHost>,
    tx: Tx,
    sub_id: String,
    after: Option<CardCursor>,
    // Some: the subscription asked for remote cards; the first caught_up's longest wait for them
    include_remote: Option<Duration>,
    // Some: this host serves push/1 (the connection's policy and the subscription's options)
    push: Option<CardsPush>,
) {
    let full = tx.unbounded();
    let mut rx = host.watch_cards();
    // Only a subscription that asked for remote cards gets them; any other takes exactly the local path
    // below, frame for frame (lane E condition 5).
    let mut remote = include_remote.and_then(|wait| {
        host.remote_cards()
            .map(|hub| RemoteSide::new(hub, after.is_some(), wait))
    });
    let (push, mut open_rx) = match push {
        Some(CardsPush {
            policy,
            options,
            open,
        }) => (Some((policy, options)), Some(open)),
        None => (None, None),
    };
    let fold = push
        .as_ref()
        .filter(|(_, o)| o.fold_launched == Some(true))
        .map(|(_, o)| push_fold::LaunchFolds::new(host.this_machine().map(|m| m.node_id), &o.open));
    let mut client = CardsClient {
        cursor: after,
        bots: HashSet::new(),
        policy: push.as_ref().map(|(p, _)| p.clone()),
        held: push::HeldCards::default(),
        local_sent: None,
        known: push.and_then(|(_, o)| o.known),
        fold,
        answer_sent: Vec::new(),
        whole_next: true,
    };
    let mut seen = cards_answer(&host, &full, &sub_id, &mut client, remote.as_mut()).await;
    client.refold(&host, remote.as_ref(), &tx, &sub_id);
    // The writer calls cards_caught_up once these frames are on the socket (P5-S backfill). A peer stream's writer
    // (ws/peer.rs) skips this marker: a peer's cards never start the UI backfill.
    let _ = full.inner.send(Outgoing {
        live: full.live.clone(),
        ..Outgoing::text(AFTER_CARDS_SENT.to_owned())
    });
    tx.burst_done();
    loop {
        // Dropped over the cap, or the card feed overflowed this receiver: once the client has
        // read the queue down, it gets the answer for its own cursor, as a new subscription with
        // that cursor would (PRD perf.md #14 invariant 6). cards_reset only when the store
        // answers one for that cursor, never because of the overflow itself.
        let mut lagged = tx.behind();
        let mut remote_lag = false;
        if !lagged {
            let next_timer = remote.as_ref().and_then(RemoteSide::next_timer);
            let held_until = client.held.deadline;
            let local = match remote.as_mut() {
                None => tokio::select! {
                    local = rx.recv() => Some(local),
                    () = sleep_or_never(held_until) => {
                        flush_push(&tx, &sub_id, &mut client, None);
                        None
                    }
                    Some(open) = recv_or_never(&mut open_rx) => {
                        client.set_open(&tx, &sub_id, &open);
                        None
                    }
                },
                // Unbiased: a steady local flood must not starve the remote receiver into its catch-up path
                // (lane E P3 on 24168a6ca0). Order between sources is free; each source keeps its own.
                Some(r) => tokio::select! {
                    local = rx.recv() => Some(local),
                    event = r.rx.recv() => {
                        remote_lag = match event {
                            Ok(event) => !r.on_event(event, &tx, &sub_id, &mut client),
                            Err(broadcast::error::RecvError::Lagged(_)) => true,
                            // the hub lives as long as this side holds it
                            Err(broadcast::error::RecvError::Closed) => false,
                        };
                        None
                    }
                    () = sleep_or_never(next_timer) => {
                        r.on_timer(&tx, &sub_id, &mut client);
                        None
                    }
                    () = sleep_or_never(held_until) => {
                        flush_push(&tx, &sub_id, &mut client, Some(r));
                        None
                    }
                    Some(open) = recv_or_never(&mut open_rx) => {
                        client.set_open(&tx, &sub_id, &open);
                        None
                    }
                },
            };
            match local {
                None => {}
                Some(Ok(CardUpdate::Changed(card))) if seen.fresh(&card.id, card.card_seq) => {
                    client.local_live(card.card_seq);
                    client.card_frame(&tx, &sub_id, host.serve_card((*card).clone()));
                }
                // The same card with host-derived state changed (unread after mark_read, fenced
                // after a failed log write): re-sent once the subscriber has this version, never
                // ahead of it.
                Some(Ok(CardUpdate::Refreshed(card))) if seen.has(&card.id, card.card_seq) => {
                    client.card_frame(&tx, &sub_id, host.serve_card((*card).clone()));
                }
                Some(Ok(CardUpdate::Removed {
                    thread_id,
                    card_seq,
                })) if seen.fresh(&thread_id, card_seq) => {
                    client.local_live(card_seq);
                    client.held.forget(&(None, thread_id.clone()));
                    client.flush_held(&tx, &sub_id);
                    if let Some(fold) = client.fold.as_mut() {
                        fold.on_removed(&(None, thread_id.clone()));
                    }
                    send(
                        &tx,
                        HostFrame::CardRemoved {
                            machine: None,
                            sub_id: sub_id.clone(),
                            thread_id,
                            card_seq,
                        },
                    );
                    client.release_unfolded(&tx, &sub_id);
                    client.send_folds(&tx, &sub_id);
                }
                Some(Ok(CardUpdate::BotChanged(bot))) => {
                    client.flush_held(&tx, &sub_id);
                    client.bots.insert(bot.bot_id.clone());
                    send(
                        &tx,
                        HostFrame::BotChanged {
                            sub_id: sub_id.clone(),
                            bot: Box::new((*bot).clone()),
                        },
                    );
                }
                Some(Ok(CardUpdate::BotProposalChanged(proposal))) => {
                    client.flush_held(&tx, &sub_id);
                    send(
                        &tx,
                        HostFrame::BotProposalChanged {
                            sub_id: sub_id.clone(),
                            proposal: Box::new((*proposal).clone()),
                        },
                    );
                }
                Some(Ok(CardUpdate::BotWorkChanged { bot_id, rows })) => {
                    client.flush_held(&tx, &sub_id);
                    send(
                        &tx,
                        HostFrame::BotWorkChanged {
                            sub_id: sub_id.clone(),
                            bot_id: bot_id.clone(),
                            rows: (*rows).clone(),
                        },
                    );
                }
                Some(Ok(CardUpdate::BotRemoved { bot_id })) => {
                    client.flush_held(&tx, &sub_id);
                    send(
                        &tx,
                        HostFrame::BotRemoved {
                            sub_id: sub_id.clone(),
                            bot_id: bot_id.clone(),
                        },
                    );
                    // Queued unless this subscription is dropping (the first drop makes every
                    // later frame drop too); a dropped removal is sent again by the answer.
                    if !tx.behind() {
                        client.bots.remove(&bot_id);
                    }
                }
                // The host's card relay fell behind the store across a deletion and missed cards:
                // answer the client's cursor again, as after an overflow (the store decides
                // whether that is a cards_reset).
                Some(Ok(CardUpdate::Reset(_))) => lagged = true,
                Some(Ok(_)) => {}
                Some(Err(broadcast::error::RecvError::Lagged(_))) => lagged = true,
                Some(Err(broadcast::error::RecvError::Closed)) => break,
            }
        }
        if lagged {
            // The answer for the client's cursor covers what is held (and what was sent since it).
            client.held.discard();
            client.local_sent = None;
            tx.wait_drained().await;
            // A fresh receiver: the old one may have overflowed again while the queue drained,
            // which would send a second answer right after this one.
            rx = host.watch_cards();
            if let Some(r) = remote.as_mut() {
                r.rx = r.hub.subscribe();
            }
            seen = cards_answer(&host, &full, &sub_id, &mut client, remote.as_mut()).await;
            client.refold(&host, remote.as_ref(), &tx, &sub_id);
            tx.burst_done();
        } else if remote_lag && let Some(r) = remote.as_mut() {
            // the remote answer starts from the delivered marks, which count what is held: send it first
            client.flush_held(&tx, &sub_id);
            client.whole_next = true;
            // Behind on the remote source only (its receiver lagged, or a generation this subscription was never
            // answered for): answer the remote side from what this subscription already sent of each machine (its
            // delivered marks: nothing was dropped on the socket, so nothing is sent twice and no machine's seq goes
            // back), then a caught_up with the same local cursor. The local side is not read again (lane E P2 on
            // 24168a6ca0; review of 25fac5f8ee1, P1).
            r.rx = r.hub.subscribe();
            // also before a cursorless subscription's first caught_up (review of e13fc1e2575, P2 2): the local part
            // is then the last answer's, which only the remote side reads here
            let after = client
                .cursor
                .clone()
                .or_else(|| r.local.clone())
                .map(|mut cursor| {
                    cursor.remotes = r.delivered();
                    cursor
                });
            let sent = client.fold.is_some().then_some(&mut client.answer_sent);
            r.answer(&full, &sub_id, after.as_ref(), None, sent);
            if r.waiting.as_ref().is_none_or(|w| w.is_empty()) {
                r.caught_up(&full, &sub_id, &mut client);
            }
            client.refold(&host, Some(&*r), &tx, &sub_id);
            tx.burst_done();
        }
    }
}

/// The first `cards_caught_up` of a cursorless `includeRemote` subscription waits at most this long from
/// subscribe for the reachable machines that have not synced yet; then they count as caught up with what the
/// host holds of them (lane E condition 2, lane C's CardsCaughtUp rule). Local cards never wait.
pub(super) const FIRST_REMOTE_CAUGHT_UP_WAIT: Duration = Duration::from_secs(2);

/// A later `cards_caught_up` (a machine synced after the first one went out) is sent at most this often.
pub(super) const LATER_CAUGHT_UP_EVERY: Duration = Duration::from_millis(50);
