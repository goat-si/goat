//! The cards feed.

use super::*;

pub(super) async fn cards(
    host: Arc<dyn WsHost>,
    tx: Tx,
    sub_id: String,
    after: Option<CardCursor>,
    // Some: the subscription asked for remote cards; the first caught_up's longest wait for them
    include_remote: Option<Duration>,
    options: Option<FeedOptions>,
) {
    let full = tx.unbounded();
    project_pages_rollups::sync_reads(&host);
    let mut rx = host.watch_cards();
    // Only a subscription that asked for remote cards gets them; any other takes exactly the local path
    // below, frame for frame (lane E condition 5).
    let mut remote = include_remote.and_then(|wait| {
        host.remote_cards()
            .map(|hub| RemoteSide::new(host.clone(), hub, after.is_some(), wait))
    });
    let FeedOptions {
        local_management,
        pages,
        policy,
        options,
        cold_unread_warmed,
    } = options.unwrap_or_default();
    let mut client = CardsClient {
        local_management,
        cursor: after,
        bots: HashSet::new(),
        policy,
        pages,
        held: push::HeldCards::default(),
        local_sent: None,
        known: options.known,
        whole_next: true,
        pages_due: None,
    };
    let mut seen = cards_answer(
        &host,
        &full,
        &sub_id,
        &mut client,
        remote.as_mut(),
        cold_unread_warmed.as_deref(),
    )
    .await;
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
            let held_until = client.next_flush();
            let local = match remote.as_mut() {
                None => tokio::select! {
                    local = rx.recv() => Some(local),
                    () = sleep_or_never(held_until) => {
                        flush_push(&tx, &sub_id, &mut client, None);
                        client.flush_pages(&tx, &sub_id);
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
                        client.flush_pages(&tx, &sub_id);
                        None
                    }
                },
            };
            match local {
                None => {}
                Some(Ok(CardUpdate::Changed(card))) if seen.fresh(&card.id, card.card_seq) => {
                    let served = host.serve_card((*card).clone());
                    let named = client.local_changed(&served);
                    client.local_live(card.card_seq);
                    if let Some(named) = named {
                        cards_remote::send_child_keys(
                            &host,
                            None,
                            &tx,
                            &sub_id,
                            &mut client,
                            named,
                        );
                        client.card_frame(&tx, &sub_id, served, &card);
                    }
                    if project_pages::unfolds_launched(&card) {
                        release_launched(&host, &tx, &sub_id, &mut client, card.id.as_str());
                    }
                    release_archived(&host, &tx, &sub_id, &mut client, &card);
                }
                // The same card with host-derived state changed (unread after mark_read, fenced
                // after a failed log write): re-sent once the subscriber has this version, never
                // ahead of it.
                Some(Ok(update @ (CardUpdate::Refreshed(_) | CardUpdate::RefreshedMany(_)))) => {
                    for card in update.cards() {
                        if !seen.has(&card.id, card.card_seq) {
                            continue;
                        }
                        let served = host.serve_card((**card).clone());
                        if let Some(named) = client.local_refreshed(&served) {
                            cards_remote::send_child_keys(
                                &host,
                                None,
                                &tx,
                                &sub_id,
                                &mut client,
                                named,
                            );
                            client.card_frame(&tx, &sub_id, served, card);
                            release_archived(&host, &tx, &sub_id, &mut client, card);
                        }
                    }
                }
                Some(Ok(CardUpdate::Removed {
                    thread_id,
                    card_seq,
                })) if seen.fresh(&thread_id, card_seq) => {
                    if let Some(pages) = &client.pages {
                        let released = pages.hidden.removed(None, &thread_id);
                        cards_remote::send_child_keys(
                            &host,
                            None,
                            &tx,
                            &sub_id,
                            &mut client,
                            released,
                        );
                    }
                    release_launched(&host, &tx, &sub_id, &mut client, thread_id.as_str());
                    client.local_live(card_seq);
                    client.held.forget(&(None, thread_id.clone()));
                    client.flush_held(&tx, &sub_id);
                    let released = (client.pages.as_ref())
                        .map(|pages| pages.hidden.archived.release_removed(None, &thread_id));
                    send(
                        &tx,
                        HostFrame::CardRemoved {
                            machine: None,
                            sub_id: sub_id.clone(),
                            thread_id,
                            card_seq,
                        },
                    );
                    cards_remote::send_child_keys(
                        &host,
                        None,
                        &tx,
                        &sub_id,
                        &mut client,
                        released.unwrap_or_default(),
                    );
                }
                Some(Ok(
                    update @ (CardUpdate::BotChanged(_)
                    | CardUpdate::BotWorkChanged { .. }
                    | CardUpdate::ProactiveChanged { .. }
                    | CardUpdate::BotRemoved { .. }),
                )) => bot_update(&host, &tx, &sub_id, &mut client, update),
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
            seen = cards_answer(
                &host,
                &full,
                &sub_id,
                &mut client,
                remote.as_mut(),
                cold_unread_warmed.as_deref(),
            )
            .await;
            if let Some(pages) = &client.pages {
                cards_remote::send_child_keys_raw(&host, None, &full, &sub_id, pages.resend());
                pages.hidden.send_page_updates(&full, &sub_id);
            }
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
            r.answer(&full, &sub_id, after.as_ref(), None, client.pages.as_mut());
            if r.waiting.as_ref().is_none_or(|w| w.is_empty()) {
                r.caught_up(&full, &sub_id, &mut client);
            }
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

/// Sends the archived cards that were left out and go with a card the feed just sent.
fn release_archived(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub_id: &str,
    client: &mut CardsClient,
    card: &goat2_contracts::ThreadCard,
) {
    let Some(pages) = &client.pages else { return };
    let released = pages.hidden.archived.release(None, card);
    cards_remote::send_child_keys(host, None, tx, sub_id, client, released);
}

/// Sends the hidden launched threads of a launcher that was archived, settled or removed: clients may no longer fold
/// them under its row, so a launch page could not reach them (project_pages::unfolds_launched). Rare, so the index
/// scan is fine.
fn release_launched(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub_id: &str,
    client: &mut CardsClient,
    launcher: &str,
) {
    let Some(pages) = &client.pages else {
        return;
    };
    let released = pages.hidden.release_for_launcher(None, launcher);
    if released.is_empty() {
        return;
    }
    cards_remote::send_child_keys(host, None, tx, sub_id, client, released);
}

/// A bot's change on a live cards feed. Other updates are the caller's.
pub(super) fn bot_update(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub_id: &str,
    client: &mut CardsClient,
    update: CardUpdate,
) {
    match update {
        CardUpdate::BotChanged(bot) if host.bot_event_visible(&bot.bot_id) => {
            client.flush_held(tx, sub_id);
            client.bots.insert(bot.bot_id.clone());
            send(
                tx,
                HostFrame::BotChanged {
                    sub_id: sub_id.to_owned(),
                    bot: Box::new((*bot).clone()),
                },
            );
        }
        CardUpdate::BotWorkChanged { bot_id, rows } if host.bot_event_visible(&bot_id) => {
            client.flush_held(tx, sub_id);
            send(
                tx,
                HostFrame::BotWorkChanged {
                    sub_id: sub_id.to_owned(),
                    bot_id: bot_id.clone(),
                    rows: (*rows).clone(),
                },
            );
        }
        CardUpdate::ProactiveChanged { status } => {
            client.flush_held(tx, sub_id);
            send(
                tx,
                HostFrame::ProactiveChanged {
                    sub_id: sub_id.to_owned(),
                    status: Box::new((*status).clone()),
                },
            );
        }
        CardUpdate::BotRemoved { bot_id } if client.bots.contains(&bot_id) => {
            client.flush_held(tx, sub_id);
            // On the owner's desktop an archived profile remains in
            // Settings. Re-read it after the tombstone has committed.
            if client.local_management
                && let Some(bot) = host
                    .bots()
                    .into_iter()
                    .find(|b| b.bot_id == bot_id && b.archived_at.is_some())
            {
                send(
                    tx,
                    HostFrame::BotChanged {
                        sub_id: sub_id.to_owned(),
                        bot: Box::new(bot),
                    },
                );
                return;
            }
            send(
                tx,
                HostFrame::BotRemoved {
                    sub_id: sub_id.to_owned(),
                    bot_id: bot_id.clone(),
                },
            );
            // Queued unless this subscription is dropping (the first drop makes every
            // later frame drop too); a dropped removal is sent again by the answer.
            if !tx.behind() {
                client.bots.remove(&bot_id);
            }
        }
        _ => {}
    }
}
