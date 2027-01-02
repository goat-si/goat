//! The answer to a cards subscription.

use super::*;

/// The answer for the client's cursor: what a new subscription gets, and what a subscription gets
/// once its client has read the queue down after an overflow (PRD perf.md #14 invariant 6). One
/// function, so a reconnect and an overflow recovery always answer the same cursor the same way.
///
/// The store's cursor contract decides: the cards changed after the cursor, or (another epoch, a
/// cursor past the end, or one from before a deletion: no tombstones in Part 1) every card plus
/// `cards_reset`. Then `bot_removed` for bots the client may still show that are gone (bots have no
/// cursor), every bot, and `cards_caught_up` with the store's cursor, which becomes the client's.
/// `tx` is the whole-burst sender: like the first snapshot, the answer may exceed the cap once.
pub(super) async fn cards_answer(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub_id: &str,
    client: &mut CardsClient,
    mut remote: Option<&mut RemoteSide>,
    cold_unread_warmed: Option<&AtomicBool>,
) -> CardsSeen {
    let resuming = client.cursor.is_some();
    let mut read = host
        .store()
        .cards_after_with_event_log(client.cursor.as_ref(), client.event_log_id.as_deref());
    let active_event_log_id = host.store().event_log_id();
    client.whole_next = true;
    let mut seen = CardsSeen::from_cursor(match (&read.reset, &client.cursor) {
        (None, Some(cursor)) => cursor.card_seq,
        _ => 0,
    });
    if let (Some(reason), Some(_)) = (read.reset, &client.cursor) {
        let reset = HostFrame::CardsReset {
            machine: None,
            sub_id: sub_id.to_owned(),
            reason,
            epoch: read.cursor.epoch.clone(),
        };
        match &client.pages {
            Some(pages) => pages.hidden.reset(None, || send(tx, reset)),
            None => send(tx, reset),
        }
    }
    // push/1 known cards: a client without a cursor names what it holds; same epoch and cardSeq is
    // not sent again, and a listed card the store no longer has is removed.
    let known = client
        .cursor
        .is_none()
        .then(|| client.known.clone())
        .flatten();
    let known_local: HashMap<ThreadId, u64> = known
        .as_ref()
        .filter(|k| k.epoch == read.cursor.epoch)
        .map(|k| {
            k.cards
                .iter()
                .filter(|c| c.node_id.is_none())
                .map(|c| (c.thread_id.clone(), c.card_seq))
                .collect()
        })
        .unwrap_or_default();
    // Known cards carry only cardSeq. A same-sequence unread or runtime refresh
    // may have completed after the client disconnected.
    let refreshed: HashSet<_> = if known_local.is_empty() {
        HashSet::new()
    } else {
        host.read_refreshed_since(0)
            .into_iter()
            .chain(host.overlaid_threads())
            .collect()
    };
    let mut present: HashSet<ThreadId> = HashSet::new();
    // A combined remote answer takes its remote snapshot in this same burst. Keep it
    // synchronous so a remote catch-up cannot overtake a local overflow recovery.
    let stream_local = remote.is_none() && read.cards.len() >= 32;
    let mut sent = 0usize;
    let mut deferred = Vec::new();
    // Unread, wake and fence overlays can promote an otherwise ordinary root.
    // Resolve unknown histories on the normal background scanner, hidden cards included.
    let bootstrap = client.pages.is_some() && (!resuming || read.reset.is_some());
    let mut bootstrap_remote = None;
    if bootstrap && let Some(pages) = &mut client.pages {
        read.cards = read
            .cards
            .into_iter()
            .map(|card| {
                let (card, unknown) = host.serve_snapshot_card(card);
                if unknown {
                    deferred.push(card.id.clone());
                }
                card
            })
            .collect();
        if let Some(r) = remote.as_deref() {
            pages.hidden.archived.learn_bots(&r.hub);
        }
        if pages.cross_machine() {
            if let Some(r) = remote.as_deref_mut() {
                let mut prepared = r.prepare_bootstrap();
                pages.bootstrap_fleet(&mut read.cards, &mut prepared.ready);
                pages.hold_back_archived(&mut read.cards, &mut prepared.ready);
                bootstrap_remote = Some(prepared);
            } else {
                pages.bootstrap_fleet(&mut read.cards, &mut []);
                pages.hold_back_archived(&mut read.cards, &mut []);
            }
        } else {
            pages.local(&mut read.cards);
            pages.hold_back_archived(&mut read.cards, &mut []);
        }
    }
    let archived = (client.pages.as_ref()).map(|pages| pages.hidden.archived.clone());
    // Archived cards that a change after the cursor brings along, below the cursor's cardSeq.
    let along = match &archived {
        Some(archived) if !bootstrap => {
            archived.recover(None, &mut read.cards, |c| Ok(c), || host.store().cards())
        }
        _ => Vec::new(),
    };
    for card in read.cards {
        if !known_local.is_empty() {
            present.insert(card.id.clone());
        }
        if seen.fresh(&card.id, card.card_seq) {
            let card = if bootstrap {
                card
            } else {
                let (card, unknown) = host.serve_snapshot_card(card);
                if unknown {
                    deferred.push(card.id.clone());
                }
                let Some(named) = client.local_changed(&card) else {
                    continue;
                };
                cards_remote::send_child_keys_raw(host, None, tx, sub_id, named);
                card
            };
            if known_local.get(&card.id) == Some(&card.card_seq) && !refreshed.contains(&card.id) {
                continue;
            }
            send(
                tx,
                HostFrame::CardChanged {
                    sub_id: sub_id.to_owned(),
                    card: Box::new(card),
                },
            );
            // Let the socket writer deliver the first usable card while we encode the rest.
            if stream_local && sent.is_multiple_of(32) {
                tokio::task::yield_now().await;
            }
            sent += 1;
        }
    }
    send_along(host, tx, sub_id, along);
    let mut gone_known: Vec<&ThreadId> = known_local
        .keys()
        .filter(|id| !present.contains(*id))
        .collect();
    gone_known.sort();
    for thread_id in gone_known {
        send(
            tx,
            HostFrame::CardRemoved {
                machine: None,
                sub_id: sub_id.to_owned(),
                thread_id: thread_id.clone(),
                card_seq: read.cursor.card_seq,
            },
        );
    }
    // The store answers only cards changed after the cursor. A fenced thread's card at or below
    // it is in the client's cache without its fence (a fence moves no cardSeq): send it now, same
    // cardSeq, the client replaces it. Also after an overflow, where a Refreshed may have dropped.
    let store = host.store();
    let mut overlaid = host.overlaid_threads();
    // mark_read serves `unread` again at the same cardSeq; a subscriber that was away then resumes
    // at or past it, so the cards whose read state changed since its cursor go out again too.
    if let (None, Some(cursor)) = (&read.reset, &client.cursor) {
        overlaid.extend(host.read_refreshed_since(cursor.card_seq));
    }
    overlaid.sort();
    overlaid.dedup();
    // Paged snapshots already applied every overlay. For a delta use the same
    // memory-only index as the reader, avoiding verification of cold thread logs.
    if bootstrap {
        overlaid.clear();
    }
    let mut indexed = (client.pages.is_some() && !overlaid.is_empty()).then(|| {
        store
            .cards_by_ids(&overlaid)
            .into_iter()
            .map(|card| (card.id.clone(), card))
            .collect::<HashMap<_, _>>()
    });
    for id in overlaid {
        if !seen.by_thread.contains_key(&id)
            && let Some(card) = match &mut indexed {
                Some(cards) => cards.remove(&id),
                None => store.card(&id),
            }
            && seen.has(&card.id, card.card_seq)
        {
            let (card, unknown) = host.serve_snapshot_card(card);
            if unknown {
                deferred.push(card.id.clone());
            }
            if let Some(named) = client.local_refreshed(&card) {
                cards_remote::send_child_keys_raw(host, None, tx, sub_id, named);
                send(
                    tx,
                    HostFrame::CardChanged {
                        sub_id: sub_id.to_owned(),
                        card: Box::new(card),
                    },
                );
            }
        }
    }
    if let Some(r) = remote.as_deref_mut() {
        if let Some(prepared) = bootstrap_remote {
            r.finish_bootstrap(tx, sub_id, prepared, known.as_ref());
        } else {
            // A full reset also evicts remote cards on the client.
            let after = if bootstrap {
                None
            } else {
                client.cursor.as_ref()
            };
            r.answer(tx, sub_id, after, known.as_ref(), client.pages.as_mut());
        }
    }
    // P4-B: the cards above go out at once; the bots are loaded by restart recovery, so they (and
    // the caught-up marker after this answer) wait for it.
    let _ = host.wait_operational().await;
    // Recovery during wait_operational() can create or update local cards (such as the default
    // main GOAT bot thread on a fresh host). Emit any non-reset additions/updates and advance
    // the answer cursor before bots and CardsCaughtUp so every bot's session thread arrives
    // before caught-up and the live feed skips those already-sent versions via `seen`.
    let mut cursor = read.cursor;
    let mut after_operational = host.store().cards_after(Some(&cursor));
    if after_operational.reset.is_none() {
        let along = archived.as_ref().map(|archived| {
            let cards = &mut after_operational.cards;
            archived.recover(None, cards, |c| Ok(c), || host.store().cards())
        });
        for card in after_operational.cards {
            if seen.fresh(&card.id, card.card_seq) {
                let (card, unknown) = host.serve_snapshot_card(card);
                if unknown {
                    deferred.push(card.id.clone());
                }
                let Some(named) = client.local_changed(&card) else {
                    continue;
                };
                cards_remote::send_child_keys_raw(host, None, tx, sub_id, named);
                if known_local.get(&card.id) == Some(&card.card_seq)
                    && !refreshed.contains(&card.id)
                {
                    continue;
                }
                send(
                    tx,
                    HostFrame::CardChanged {
                        sub_id: sub_id.to_owned(),
                        card: Box::new(card),
                    },
                );
            }
        }
        send_along(host, tx, sub_id, along.unwrap_or_default());
        cursor = after_operational.cursor;
    }
    send_bots(host, tx, sub_id, client);
    // The store's cursor, read under its lock: the answer covers every change up to it, a
    // deletion included. The newest card's seq would sit below a later deletion, and every
    // answer for that cursor would be a reset.
    // Local cards at or below the store's cursor are covered by this answer (CardsSeen::floor);
    // prune redundant per-thread entries covered by the raised floor so bootstrap does not retain
    // thousands of `ThreadId` allocations per subscription.
    seen.advance_floor(cursor.card_seq);
    client.event_log_id = active_event_log_id.clone();
    match remote {
        None => {
            if let Some(pages) = &mut client.pages {
                pages.flush(tx, sub_id);
            }
            send(
                tx,
                HostFrame::CardsCaughtUp {
                    remotes_truncated: Vec::new(),
                    sub_id: sub_id.to_owned(),
                    cursor: cursor.clone(),
                    delta: false,
                    event_log_id: active_event_log_id,
                },
            );
            client.cursor = Some(cursor);
        }
        Some(r) => {
            r.local = Some(cursor);
            if r.waiting.as_ref().is_none_or(|w| w.is_empty()) {
                r.caught_up(tx, sub_id, client);
            }
        }
    }
    // A resumed client can already hold cards that are absent from this delta. After a host
    // restart their historical unread cache is cold too, so arrange a refresh for those cards
    // once per router/host lifetime; subsequent resumed reconnects skip the O(N) full-store scan.
    let already_warmed = cold_unread_warmed.is_some_and(|flag| flag.load(Ordering::Acquire));
    let full_initial_scan = !resuming || read.reset.is_some();
    let mut ran_cold_scan = false;
    if resuming && !bootstrap && !already_warmed {
        ran_cold_scan = true;
        for card in host.store().cards_after(None).cards {
            let (card, unknown) = host.serve_snapshot_card(card);
            if unknown {
                deferred.push(card.id);
            }
        }
    }
    host.refresh_snapshot_cards(deferred);
    if let Some(flag) = cold_unread_warmed
        && after_operational.reset.is_none()
        && (full_initial_scan || ran_cold_scan)
    {
        flag.store(true, Ordering::Release);
    }
    seen
}

/// The bots a client gets with an answer, their work rows, and what the main bot has waiting. Bots the client may
/// still show that are gone are removed first.
pub(super) fn send_bots(host: &Arc<dyn WsHost>, tx: &Tx, sub_id: &str, client: &mut CardsClient) {
    let mut bots = host.bots();
    if !client.local_management {
        bots.retain(|b| b.archived_at.is_none() || host.bot_event_visible(&b.bot_id));
    }
    let current: HashSet<BotId> = bots.iter().map(|bot| bot.bot_id.clone()).collect();
    let serves_work = host.serves_bot_work_ledger();
    let mut gone: Vec<BotId> = client.bots.difference(&current).cloned().collect();
    gone.sort();
    for bot_id in gone {
        send(
            tx,
            HostFrame::BotRemoved {
                sub_id: sub_id.to_owned(),
                bot_id,
            },
        );
    }
    for bot in bots {
        // S5 review R1 P1: rows a lagged or reset subscription missed come back with the answer
        // (live changes are sent once, only when a bot's rows change). An empty list is sent too,
        // so rows that left the ledger during the lag are cleared.
        let rows = (serves_work && host.bot_event_visible(&bot.bot_id))
            .then(|| host.bot_work_rows(&bot.bot_id));
        let bot_id = bot.bot_id.clone();
        send(
            tx,
            HostFrame::BotChanged {
                sub_id: sub_id.to_owned(),
                bot: Box::new(bot),
            },
        );
        if let Some(rows) = rows {
            send(
                tx,
                HostFrame::BotWorkChanged {
                    sub_id: sub_id.to_owned(),
                    bot_id,
                    rows,
                },
            );
        }
    }
    // An unread briefing or a waiting draft: a client that connects shows it at once. With neither
    // nothing is sent, so an empty start costs no byte.
    if let Some(status) = host
        .proactive_status()
        .filter(|s| s.unread_briefings > 0 || s.pending_drafts > 0)
    {
        send(
            tx,
            HostFrame::ProactiveChanged {
                sub_id: sub_id.to_owned(),
                status: Box::new((*status).clone()),
            },
        );
    }
    client.bots = current;
}

fn send_along(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub_id: &str,
    cards: Vec<goat2_contracts::ThreadCard>,
) {
    for card in cards {
        send(
            tx,
            HostFrame::CardChanged {
                sub_id: sub_id.to_owned(),
                card: Box::new(host.serve_card(card)),
            },
        );
    }
}
