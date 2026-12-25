//! Terminal (one-shot) project/launch/lookup card reads.

use super::*;

pub(super) fn changed(change: &CardChange) -> Option<&ThreadCard> {
    match change {
        CardChange::Changed(card) => Some(card),
        CardChange::Removed { .. } => None,
    }
}

enum LaunchCursorKind {
    Single(Order, Option<Key>),
    Cross(Order, Option<CrossLaunchKey>),
}

/// One bounded read. No live receiver, bot replay, or advancement of CardsClient's cursor.
pub(in crate::ws) fn terminal(
    host: &dyn WsHost,
    tx: &Tx,
    sub_id: &str,
    request: ProjectCardRequest,
    include_remote: bool,
    subs: &HashMap<String, Sub>,
) -> Result<(), &'static str> {
    match request {
        ProjectCardRequest::Search {
            query,
            scopes,
            before,
        } => fleet_list::search(
            fleet_list::TerminalCtx {
                host,
                tx,
                sub_id,
                include_remote,
                subs,
            },
            query,
            scopes,
            before,
        ),
        ProjectCardRequest::List {
            node_id,
            local_only,
            status,
            query,
            sort,
            limit,
            before,
        } => fleet_list::list(
            fleet_list::TerminalCtx {
                host,
                tx,
                sub_id,
                include_remote,
                subs,
            },
            fleet_list::ListParams {
                node_id,
                local_only,
                status,
                query,
                sort,
                limit,
                before,
            },
        ),
        ProjectCardRequest::Children {
            parent_thread_id,
            node_id,
            before,
            subagents,
            unread_only,
        } => {
            if node_id.is_some() && !include_remote {
                return Err("remote project reads require includeRemote");
            }
            if let Some(live) = fold_feed::folded(subs) {
                let read = fold_feed::ChildrenRead {
                    owner: (node_id, parent_thread_id),
                    subagents,
                    unread_only,
                    before: before.as_deref(),
                };
                return fold_feed::children(host, tx, sub_id, live, read);
            }
            if subagents || unread_only {
                return Err("descendant pages need a foldDescendants subscription");
            }
            let invalid = "invalid launch cursor";
            let cursor_kind = if let Some(token) = before {
                let raw = URL_SAFE_NO_PAD.decode(token).map_err(|_| invalid)?;
                let arr: Vec<serde_json::Value> =
                    serde_json::from_slice(&raw).map_err(|_| invalid)?;
                match arr.first().and_then(serde_json::Value::as_str) {
                    Some("launch") => {
                        let (_, order, node, parent, key): (
                            String,
                            Order,
                            Option<String>,
                            String,
                            Key,
                        ) = serde_json::from_slice(&raw).map_err(|_| invalid)?;
                        if node != node_id || parent != parent_thread_id {
                            return Err(invalid);
                        }
                        LaunchCursorKind::Single(order, Some(key))
                    }
                    Some("launch_x") => {
                        let (_, order, node, parent, key): (
                            String,
                            Order,
                            Option<String>,
                            String,
                            CrossLaunchKey,
                        ) = serde_json::from_slice(&raw).map_err(|_| invalid)?;
                        if node != node_id || parent != parent_thread_id {
                            return Err(invalid);
                        }
                        LaunchCursorKind::Cross(order, Some(key))
                    }
                    _ => return Err(invalid),
                }
            } else if include_remote
                && subs
                    .values()
                    .filter_map(|s| s.hidden.as_ref())
                    .any(Hidden::cross_machine_launch)
            {
                LaunchCursorKind::Cross(Order::Updated, None)
            } else {
                LaunchCursorKind::Single(Order::Updated, None)
            };

            match cursor_kind {
                LaunchCursorKind::Single(order, key) => {
                    let mut deferred = Vec::new();
                    let local = if node_id.is_none() {
                        host.store()
                            .cards()
                            .into_iter()
                            .map(|card| {
                                let (card, unknown) = host.serve_snapshot_card(card);
                                if unknown {
                                    deferred.push(card.id.clone());
                                }
                                card
                            })
                            .collect::<Vec<_>>()
                    } else {
                        Vec::new()
                    };
                    let hub = include_remote.then(|| host.remote_cards()).flatten();
                    let machines = if let Some(node) = node_id.as_deref() {
                        vec![
                            hub.and_then(|h| h.answer_one(node))
                                .ok_or("unknown project machine")?,
                        ]
                    } else {
                        Vec::new()
                    };
                    let cards: Vec<_> = local
                        .iter()
                        .chain(
                            machines
                                .iter()
                                .flat_map(|m| m.changes.iter().filter_map(changed)),
                        )
                        .collect();
                    let family = family_ids(&cards);
                    let launchers = live_ids(&cards);
                    let keys = cards
                        .iter()
                        .filter(|c| {
                            folded_launcher(c, &launchers, &family)
                                == Some(parent_thread_id.as_str())
                        })
                        .map(|c| order.key(c))
                        .collect();
                    let (shown, page) = window(
                        keys,
                        order,
                        node_id,
                        None,
                        key.as_ref(),
                        LAUNCH_PAGE_STEP,
                        Some(parent_thread_id),
                    );
                    let by_id: HashMap<_, _> = cards.iter().map(|card| (&card.id, *card)).collect();
                    let result_cards = shown
                        .iter()
                        .take(LAUNCH_PAGE_STEP)
                        .map(|(_, _, id)| by_id[id].clone())
                        .collect::<Vec<_>>();
                    send_terminal_cards(host, tx, sub_id, subs, result_cards, vec![page], deferred);
                    Ok(())
                }
                LaunchCursorKind::Cross(order, key) => {
                    let mut deferred = Vec::new();
                    let local: Vec<ThreadCard> = host
                        .store()
                        .cards()
                        .into_iter()
                        .map(|card| {
                            let (card, unknown) = host.serve_snapshot_card(card);
                            if unknown {
                                deferred.push(card.id.clone());
                            }
                            card
                        })
                        .collect();
                    let hub = include_remote.then(|| host.remote_cards()).flatten();
                    let remote_machines = if let Some(hub) = hub {
                        let answer = hub.answer(None);
                        if let Some(req_node) = node_id.as_deref()
                            && !answer.machines.iter().any(|m| m.cursor.node_id == req_node)
                        {
                            return Err("unknown project machine");
                        }
                        answer.machines
                    } else {
                        if node_id.is_some() {
                            return Err("unknown project machine");
                        }
                        Vec::new()
                    };
                    let omitted_count = u32::try_from(
                        remote_machines
                            .iter()
                            .map(|m| m.omitted)
                            .fold(0u64, u64::saturating_add),
                    )
                    .unwrap_or(u32::MAX);
                    let mut all_cards: Vec<(Option<&str>, &ThreadCard)> =
                        local.iter().map(|c| (None, c)).collect();
                    for m in &remote_machines {
                        let node = m.cursor.node_id.as_str();
                        for card in m.changes.iter().filter_map(changed) {
                            all_cards.push((Some(node), card));
                        }
                    }
                    let local_node = host.this_machine().map(|m| m.node_id);
                    let family = fleet_family_ids(&all_cards, local_node.as_deref());
                    let launchers = fleet_live_launchers(&all_cards);
                    let target = (node_id.clone(), parent_thread_id.clone());
                    let keys: Vec<CrossLaunchKey> = all_cards
                        .iter()
                        .filter(|(child_node, card)| {
                            folded_launcher_cross_machine(
                                *child_node,
                                card,
                                &launchers,
                                &family,
                                local_node.as_deref(),
                            )
                            .as_ref()
                                == Some(&target)
                        })
                        .map(|(child_node, card)| cross_launch_key(order, *child_node, card))
                        .collect();
                    let (shown, page) = window_cross_launch(
                        keys,
                        order,
                        node_id,
                        parent_thread_id,
                        key.as_ref(),
                        LAUNCH_PAGE_STEP,
                        omitted_count,
                    );
                    let by_key: HashMap<(Option<&str>, &ThreadId), &ThreadCard> = all_cards
                        .iter()
                        .map(|(node, card)| ((*node, &card.id), *card))
                        .collect();
                    let result_cards: Vec<ThreadCard> = shown
                        .iter()
                        .take(LAUNCH_PAGE_STEP)
                        .filter_map(|(_, _, child_node, child_id)| {
                            by_key
                                .get(&(child_node.as_deref(), child_id))
                                .map(|card| (*card).clone())
                        })
                        .collect();
                    send_terminal_cards(host, tx, sub_id, subs, result_cards, vec![page], deferred);
                    Ok(())
                }
            }
        }
        ProjectCardRequest::Archived {
            query,
            sort,
            scopes,
            limit,
            before,
        } => archived::list(
            fleet_list::TerminalCtx {
                host,
                tx,
                sub_id,
                include_remote,
                subs,
            },
            archived::ArchivedParams {
                query,
                sort,
                scopes,
                limit,
                before,
            },
        ),
        ProjectCardRequest::Initial { .. } | ProjectCardRequest::Group { .. } => {
            Err("expected terminal project request")
        }
        request => {
            let node = match &request {
                ProjectCardRequest::Lookup { node_id, .. }
                | ProjectCardRequest::Next { node_id, .. } => node_id.as_deref(),
                ProjectCardRequest::Initial { .. }
                | ProjectCardRequest::Children { .. }
                | ProjectCardRequest::Search { .. }
                | ProjectCardRequest::Archived { .. }
                | ProjectCardRequest::Group { .. }
                | ProjectCardRequest::List { .. } => unreachable!(),
            };
            if node.is_some() && !include_remote {
                return Err("remote project reads require includeRemote");
            }
            let mut deferred = Vec::new();
            let local = if node.is_none() {
                // Even lookup uses the index. ThreadStore::card can verify a cold
                // thread by refolding its log, which does not belong on the feed.
                host.store()
                    .cards()
                    .into_iter()
                    .filter(|card| match &request {
                        ProjectCardRequest::Lookup { thread_ids, .. } => {
                            thread_ids.contains(&card.id.0)
                        }
                        _ => true,
                    })
                    .map(|card| {
                        let (card, unknown) = host.serve_snapshot_card(card);
                        if unknown {
                            deferred.push(card.id.clone());
                        }
                        card
                    })
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            let hub = include_remote.then(|| host.remote_cards()).flatten();
            let machines = if let Some(node) = node {
                vec![
                    hub.as_ref()
                        .and_then(|h| h.answer_one(node))
                        .ok_or("unknown project machine")?,
                ]
            } else {
                Vec::new()
            };
            let mut cards: Vec<_> = local
                .iter()
                .chain(
                    machines
                        .iter()
                        .flat_map(|m| m.changes.iter().filter_map(changed)),
                )
                .collect();
            let mut pages = Vec::new();
            match request {
                ProjectCardRequest::Next {
                    sort,
                    node_id,
                    project_id,
                    before,
                    fold_external_jobs,
                } => {
                    let counted = |c: &ThreadCard| !fold_external_jobs || !folded_job(c);
                    let order = Order::parse(sort.as_deref())?;
                    let key = before
                        .as_deref()
                        .map(|token| Anchor::decode(token, order, &node_id, &project_id))
                        .transpose()?;
                    let cross_machine = include_remote
                        && subs
                            .values()
                            .filter_map(|s| s.hidden.as_ref())
                            .any(Hidden::cross_machine_launch);
                    let keys = if cross_machine {
                        let extra_local: Vec<ThreadCard> = if node_id.is_some() {
                            host.store().cards()
                        } else {
                            Vec::new()
                        };
                        let all_remotes = hub
                            .as_ref()
                            .map(|h| h.answer(None).machines)
                            .unwrap_or_default();
                        let mut fleet_cards: Vec<(Option<&str>, &ThreadCard)> = if node_id.is_none()
                        {
                            local.iter().map(|c| (None, c)).collect()
                        } else {
                            extra_local.iter().map(|c| (None, c)).collect()
                        };
                        for m in &machines {
                            let m_node = m.cursor.node_id.as_str();
                            for c in m.changes.iter().filter_map(changed) {
                                fleet_cards.push((Some(m_node), c));
                            }
                        }
                        for m in &all_remotes {
                            if node_id.as_deref() == Some(m.cursor.node_id.as_str()) {
                                continue;
                            }
                            let m_node = m.cursor.node_id.as_str();
                            for c in m.changes.iter().filter_map(changed) {
                                fleet_cards.push((Some(m_node), c));
                            }
                        }
                        let local_node = host.this_machine().map(|m| m.node_id);
                        let family = fleet_family_ids(&fleet_cards, local_node.as_deref());
                        cards
                            .iter()
                            .copied()
                            .filter(|c| {
                                ordinary(c)
                                    && counted(c)
                                    && !family.contains(&(node_id.clone(), c.id.0.clone()))
                                    && c.project_id.as_ref().map(|id| id.as_str())
                                        == project_id.as_deref()
                            })
                            .map(|card| order.key(card))
                            .collect()
                    } else {
                        roots(&cards)
                            .filter(|c| {
                                counted(c)
                                    && c.project_id.as_ref().map(|id| id.as_str())
                                        == project_id.as_deref()
                            })
                            .map(|card| order.key(card))
                            .collect()
                    };
                    let (shown, page) =
                        window(keys, order, node_id, project_id, key.as_ref(), STEP, None);
                    pages.push(page);
                    let by_id: HashMap<_, _> = cards.iter().map(|card| (&card.id, *card)).collect();
                    cards = shown.iter().map(|(_, _, id)| by_id[id]).collect();
                }
                ProjectCardRequest::Lookup { thread_ids, .. } => {
                    cards.retain(|card| thread_ids.contains(&card.id.0));
                }
                ProjectCardRequest::Initial { .. }
                | ProjectCardRequest::Children { .. }
                | ProjectCardRequest::Search { .. }
                | ProjectCardRequest::Archived { .. }
                | ProjectCardRequest::Group { .. }
                | ProjectCardRequest::List { .. } => unreachable!(),
            }
            let cards = cards.into_iter().take(LAUNCH_PAGE_STEP).cloned();
            let cards = archived::with_owned(host, subs, cards, &mut deferred);
            send_terminal_cards(host, tx, sub_id, subs, cards, pages, deferred);
            Ok(())
        }
    }
}

pub(super) fn send_terminal_cards(
    host: &dyn WsHost,
    tx: &Tx,
    sub_id: &str,
    subs: &HashMap<String, Sub>,
    cards: impl IntoIterator<Item = ThreadCard>,
    pages: Vec<ProjectCardPage>,
    mut deferred: Vec<ThreadId>,
) {
    let cards: Vec<ThreadCard> = archived::deliver(host, subs, cards, &mut deferred);
    fold_feed::sent(host, tx, subs, &cards, || {
        for card in &cards {
            for hidden in subs.values().filter_map(|s| s.hidden.as_ref()) {
                if let Some(machine) = &card.machine {
                    hidden.remote_reveal(&machine.node_id, &card.id);
                } else {
                    hidden.reveal(&card.id);
                }
            }
            send(
                tx,
                HostFrame::CardChanged {
                    sub_id: sub_id.to_owned(),
                    card: Box::new(card.clone()),
                },
            );
        }
        ack(tx, sub_id, pages, None);
    });
    if !deferred.is_empty() {
        host.refresh_snapshot_cards(deferred);
    }
}
