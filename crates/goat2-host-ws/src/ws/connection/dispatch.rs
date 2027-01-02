//! Frames that reach the end of a connection's frame path: subscriptions, cards, pages and Version Control reads.

use super::*;
use goat2_contracts::{AgentSurfaceErrorCode, CommandError, CommandValue, ProjectCardRequest};
use goat2_host_kit::presence_registry::PresenceUpdate;

#[path = "dispatch_live.rs"]
mod live;
#[path = "dispatch_vcs.rs"]
mod vcs;

pub(super) fn replace_sub<Fut>(
    subs: &mut HashMap<String, Sub>,
    sub_id: String,
    sub_tx: Tx,
    spawn: impl FnOnce(Tx, String) -> Fut,
) -> &mut Sub
where
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    subs.remove(&sub_id);
    let live = sub_tx.live.as_ref().map(Arc::clone);
    let handle = tokio::spawn(spawn(sub_tx, sub_id.clone()));
    subs.entry(sub_id)
        .or_insert_with(|| Sub::new(handle, None, live))
}

pub(super) fn replace_sub_stream<Fut>(
    cx: &mut FrameCx<'_>,
    sub_id: String,
    spawn: impl FnOnce(Tx, String) -> Fut,
) where
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    replace_sub(cx.subs, sub_id, cx.tx.for_subscription(), spawn);
}

pub(super) fn replace_tagged<Fut>(
    cx: &mut FrameCx<'_>,
    sub_id: String,
    spawn: impl FnOnce(Tx, String) -> Fut,
) where
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    replace_sub(cx.subs, sub_id, cx.tx.tagged(), spawn);
}

pub(super) fn unavailable_sub(cx: &mut FrameCx<'_>, sub_id: String, message: &str) {
    cx.subs.remove(&sub_id);
    error(cx.tx, Some(sub_id), None, "not_available", message);
}

fn bad_sub(tx: &Tx, sub_id: String, reason: &str) {
    error(tx, Some(sub_id), None, "bad_frame", reason);
}

fn bad_req(tx: &Tx, req_id: String, reason: &str) {
    error(tx, None, Some(req_id), "bad_frame", reason);
}

pub(super) fn command_reply(
    req_id: String,
    result: Result<CommandValue, CommandError>,
) -> HostFrame {
    match result {
        Ok(value) => HostFrame::command_ok(req_id, value),
        Err(error) => HostFrame::command_err(req_id, error),
    }
}

pub(super) fn spawn_command<Fut>(tx: &Tx, req_id: String, work: Fut)
where
    Fut: std::future::Future<Output = Result<CommandValue, CommandError>> + Send + 'static,
{
    let tx = tx.clone();
    tokio::spawn(async move {
        send(&tx, command_reply(req_id, work.await));
    });
}

fn spawn_remote_forward(app: &App, tx: &Tx, machine: MachineRef, frame: ClientFrame) {
    let host = Arc::clone(&app.host);
    let tx = tx.clone();
    tokio::spawn(async move {
        remote_thread::forward(host, tx, machine, frame, None).await;
    });
}

fn send_burst(tx: &Tx, frame: HostFrame) {
    // A burst counts outside the subscriptions' live-frame cap only when the queue had room for
    // one: burst_done advances the shared watermark, so an unread client cannot keep freeing space.
    let room = tx.has_burst_room();
    send(tx, frame);
    if room {
        tx.burst_done();
    }
}

fn spawn_page_read(
    tx: &Tx,
    req_id: String,
    work: impl FnOnce() -> Result<HostFrame, String> + Send + 'static,
    err_code: fn(&str) -> &'static str,
) {
    let tx = tx.clone();
    tokio::spawn(async move {
        match tokio::task::spawn_blocking(work).await {
            Ok(Ok(mut frame)) => {
                match &mut frame {
                    HostFrame::Page { req_id: id, .. }
                    | HostFrame::HistoryBackfill { req_id: id, .. } => *id = req_id,
                    _ => {}
                }
                send_burst(&tx, frame);
            }
            Ok(Err(e)) => error(&tx, None, Some(req_id), err_code(&e), e),
            Err(e) => error(&tx, None, Some(req_id), "store_error", e),
        }
    });
}

pub(super) async fn dispatch(frame: ClientFrame, mut cx: FrameCx<'_>) {
    let Some(frame) = live::try_dispatch(frame, &mut cx).await else {
        return;
    };
    let Some(frame) = vcs::try_dispatch(frame, &cx) else {
        return;
    };
    match frame {
        ClientFrame::SubscribeCards {
            include_remote,
            sub_id,
            after,
            options,
            project_page,
            event_log_id,
        } => {
            if project_page.is_some()
                && (after.is_some() || options.as_ref().is_some_and(|o| o.known.is_some()))
            {
                bad_sub(
                    cx.tx,
                    sub_id,
                    "projectPage cannot be combined with after or known",
                );
                return;
            }
            // A host without push/1 ignores options, as an older host does.
            let options = options.filter(|_| cx.app.options.push);
            if let Some(Err(reason)) = options.as_ref().map(|o| o.check(after.is_some())) {
                bad_sub(cx.tx, sub_id, reason);
                return;
            }
            let mut zero = None;
            let pages = match project_page {
                None => None,
                Some(ProjectCardRequest::Initial {
                    sort,
                    launch_children,
                    cross_machine_launch_children,
                    zero_idle_children: true,
                    initial_budget,
                    fold_descendants,
                    archived_pages,
                    fold_external_jobs,
                }) => {
                    let other_answer = launch_children
                        || cross_machine_launch_children
                        || fold_descendants
                        || archived_pages
                        || fold_external_jobs;
                    match project_pages_rollups::ZeroIdle::new(
                        cx.app.host.as_ref(),
                        sort.as_deref(),
                        other_answer,
                        initial_budget,
                    ) {
                        Ok(asked) => {
                            zero = Some(asked);
                            None
                        }
                        Err(reason) => {
                            bad_sub(cx.tx, sub_id, reason);
                            return;
                        }
                    }
                }
                Some(ProjectCardRequest::Initial {
                    initial_budget: Some(_),
                    ..
                }) => {
                    bad_sub(cx.tx, sub_id, "initialBudget needs zeroIdleChildren");
                    return;
                }
                Some(ProjectCardRequest::Initial {
                    sort,
                    launch_children,
                    cross_machine_launch_children,
                    fold_descendants,
                    archived_pages,
                    fold_external_jobs,
                    ..
                }) => match project_pages::ProjectFeed::new(
                    sort.as_deref(),
                    launch_children,
                    cross_machine_launch_children,
                    fold_descendants,
                    fold_external_jobs,
                    cx.app.host.this_machine().map(|m| m.node_id),
                ) {
                    Ok(pages) => Some(pages.with_archived_pages(archived_pages)),
                    Err(reason) => {
                        bad_sub(cx.tx, sub_id, reason);
                        return;
                    }
                },
                Some(request) => {
                    if cx.subs.contains_key(&sub_id) {
                        bad_sub(cx.tx, sub_id, "project read requires a fresh subId");
                    } else if matches!(request, ProjectCardRequest::Group { .. }) {
                        let feeds = cx.subs.values().filter_map(|s| s.hidden.clone()).collect();
                        if let Err(reason) = project_pages_rollups::group_page(
                            &cx.app.host,
                            cx.tx,
                            sub_id.clone(),
                            request,
                            include_remote == Some(true),
                            feeds,
                        ) {
                            bad_sub(cx.tx, sub_id, reason);
                        }
                    } else if let Err(reason) = project_pages::terminal(
                        cx.app.host.as_ref(),
                        cx.tx,
                        &sub_id,
                        request,
                        include_remote == Some(true),
                        cx.subs,
                    ) {
                        bad_sub(cx.tx, sub_id, reason);
                    }
                    return;
                }
            };
            let sub_tx = cx.tx.for_subscription();
            if let Some(trigger) = cx.app.host.overflow_trigger() {
                trigger.register(&sub_tx.dropped);
            }
            let hidden = zero
                .as_ref()
                .map(|z| z.shown.clone())
                .or_else(|| pages.as_ref().map(|f| f.hidden.clone()));
            let host = Arc::clone(&cx.app.host);
            let remote = (include_remote == Some(true)).then_some(cx.app.options.first_remote_wait);
            let feed = FeedOptions {
                local_management: cx.phone.is_none(),
                pages,
                policy: cx.app.options.push.then(|| Arc::clone(cx.push_policy)),
                options: options.unwrap_or_default(),
                cold_unread_warmed: Some(Arc::clone(&cx.app.cold_unread_warmed)),
            };
            let sub = replace_sub(cx.subs, sub_id, sub_tx, |tx, id| async move {
                match zero {
                    Some(zero) => {
                        project_pages_rollups::feed(host, tx, id, remote.is_some(), feed, zero)
                            .await
                    }
                    None => cards(host, tx, id, after, event_log_id, remote, Some(feed)).await,
                }
            });
            sub.hidden = hidden;
        }
        ClientFrame::SetPush { coalesce_ms } => {
            let tx = cx.tx;
            if !cx.app.options.push {
                error(
                    tx,
                    None,
                    None,
                    "not_available",
                    "this host does not serve push/1",
                );
            } else if !goat2_contracts::valid_coalesce_ms(coalesce_ms) {
                error(
                    tx,
                    None,
                    None,
                    "bad_frame",
                    "coalesceMs must be 0 or 100..=2000",
                );
            } else {
                cx.push_policy.set(coalesce_ms);
            }
        }
        ClientFrame::SetClientPresence {
            seq,
            device_kind,
            focused,
            visible,
            mode,
            active_thread_ids,
            selected_inbox_request_id,
            voice_active,
            banners_deliverable,
        } => {
            if cx.dismiss_forwarder.is_none() {
                let dismissals = cx.app.host.notification_dismissals();
                // Paired phones read the phone alert feed; each alert checks the live grant.
                let alerts = match (cx.phone.as_ref(), cx.app.options.phone_alerts.as_ref()) {
                    (Some(session), Some(hub)) => Some((hub.subscribe(), session.alert_reader())),
                    _ => None,
                };
                if dismissals.is_some() || alerts.is_some() {
                    let sub_tx = cx.tx.for_subscription();
                    let live = sub_tx.live.as_ref().map(Arc::clone);
                    *cx.dismiss_forwarder = Some(Sub::new(
                        tokio::spawn(notification_dismiss::forward_all(
                            dismissals, alerts, sub_tx,
                        )),
                        None,
                        live,
                    ));
                }
            }
            cx.app.host.update_presence(
                cx.conn_id,
                cx.phone.is_some(),
                PresenceUpdate {
                    seq,
                    device_kind,
                    focused,
                    visible,
                    mode,
                    active_thread_ids,
                    selected_inbox_request_id,
                    voice_active,
                    banners_deliverable,
                },
            );
        }
        ClientFrame::PushSealKey {
            req_id,
            account_id,
            device_id,
            known_kid,
            disable,
        } => {
            let store = cx
                .app
                .options
                .phone_alerts
                .as_ref()
                .and_then(|hub| hub.seal_store());
            push_seal::answer(
                cx.tx,
                store,
                cx.phone.as_ref(),
                push_seal::Ask {
                    req_id,
                    account_id,
                    device_id,
                    known_kid,
                    disable,
                },
            )
            .await;
        }
        ClientFrame::SubscribeThread {
            sub_id,
            thread_id,
            machine,
            after,
            compact_window,
            max_turns,
            max_bytes,
            accept_batches,
            include_inherited,
            fold_settled_turns,
            allow_replay_gap,
            event_log_id,
        } => {
            cx.subs.remove(&sub_id);
            let host = Arc::clone(&cx.app.host);
            let sub_tx = cx.thread_tx.for_subscription();
            let live = sub_tx.live.as_ref().map(Arc::clone);
            let (resync_tx, resync_rx) = mpsc::unbounded_channel();
            let coalesce = Coalesce {
                every: cx.app.options.coalesce,
                bytes: cx.app.options.coalesce_bytes,
            };
            let budget = TailBudget::from_subscribe(compact_window, max_turns, max_bytes)
                .with_replay_flags(fold_settled_turns, allow_replay_gap);
            let accept_batches = accept_batches == Some(true);
            let remote = remote_thread::remote_machine(cx.app.host.as_ref(), machine);
            // The open thread is the connection's focus: its card is never held (push/1).
            let focus = cx.push_policy.focus((
                remote.as_ref().map(|m| m.node_id.clone()),
                thread_id.clone(),
            ));
            let id = sub_id.clone();
            let handle = tokio::spawn(async move {
                if let Some(machine) = remote {
                    let frame = ClientFrame::SubscribeThread {
                        sub_id: id,
                        thread_id,
                        machine: None,
                        after,
                        compact_window,
                        max_turns,
                        max_bytes,
                        accept_batches: Some(accept_batches),
                        include_inherited,
                        fold_settled_turns,
                        allow_replay_gap,
                        event_log_id,
                    };
                    remote_thread::forward(host, sub_tx, machine, frame, Some(resync_rx)).await;
                } else {
                    thread(
                        host,
                        sub_tx,
                        id,
                        thread_id,
                        after,
                        event_log_id,
                        budget,
                        accept_batches,
                        include_inherited == Some(true),
                        resync_rx,
                        coalesce,
                        prompt_suggestion::Reader::Client,
                    )
                    .await;
                }
            });
            cx.subs.insert(
                sub_id,
                Sub::new(handle, Some(resync_tx), live).with_focus(focus),
            );
        }
        ClientFrame::Unsubscribe { sub_id } => {
            cx.providers_subs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&sub_id);
            cx.subs.remove(&sub_id);
        }
        ClientFrame::ResyncItem { sub_id, item_id } => {
            if let Some(sender) = cx.subs.get(&sub_id).and_then(|s| s.resync.as_ref()) {
                let _ = sender.send(item_id);
            }
        }
        ClientFrame::ReadPage {
            req_id,
            thread_id,
            machine,
            before,
            limit,
            include_inherited,
            inherited_cursor,
            max_bytes,
        } => {
            let tx = cx.thread_tx;
            if limit > 500 || limit == 0 {
                bad_req(tx, req_id, "limit must be between 1 and 500");
                return;
            }
            if inherited_cursor.is_some() && include_inherited != Some(true) {
                bad_req(tx, req_id, "inherited cursor requires opt-in");
                return;
            }
            if let Some(machine) = remote_thread::remote_machine(cx.app.host.as_ref(), machine) {
                spawn_remote_forward(
                    cx.app,
                    tx,
                    machine,
                    ClientFrame::ReadPage {
                        req_id,
                        thread_id,
                        machine: None,
                        before,
                        limit,
                        include_inherited,
                        inherited_cursor,
                        max_bytes,
                    },
                );
                return;
            }
            let store = cx.app.host.store();
            let ask = page_budget::PageRequest {
                before,
                limit,
                max_bytes,
                include_inherited,
                inherited_cursor,
            };
            spawn_page_read(
                tx,
                req_id,
                move || page_budget::page_answer(store.as_ref(), String::new(), thread_id, &ask),
                |e| {
                    if e == "inherited history line exceeds frame limit" {
                        "payload_too_large"
                    } else {
                        "store_error"
                    }
                },
            );
        }
        ClientFrame::HistoryBackfill {
            req_id,
            thread_id,
            machine,
            from_seq,
            before_seq,
            limit,
            max_bytes,
        } => {
            let tx = cx.thread_tx;
            if limit == 0 || limit > replay_gap::BACKFILL_MAX_LIMIT {
                bad_req(tx, req_id, "limit must be between 1 and 500");
                return;
            }
            if from_seq < 1 || before_seq <= from_seq {
                bad_req(tx, req_id, "fromSeq must be >= 1 and < beforeSeq");
                return;
            }
            if let Some(machine) = remote_thread::remote_machine(cx.app.host.as_ref(), machine) {
                spawn_remote_forward(
                    cx.app,
                    tx,
                    machine,
                    ClientFrame::HistoryBackfill {
                        req_id,
                        thread_id,
                        machine: None,
                        from_seq,
                        before_seq,
                        limit,
                        max_bytes,
                    },
                );
                return;
            }
            let store = cx.app.host.store();
            spawn_page_read(
                tx,
                req_id,
                move || {
                    page_budget::backfill_answer(
                        store.as_ref(),
                        String::new(),
                        thread_id,
                        from_seq..before_seq,
                        limit,
                        max_bytes,
                    )
                },
                |_| "store_error",
            );
        }
        ClientFrame::FindInThread {
            req_id,
            thread_id,
            machine,
            query,
            include_inherited,
        } => {
            let trimmed_chars = query.trim().chars().count();
            if trimmed_chars == 0
                || query.chars().count() > goat2_contracts::THREAD_FIND_QUERY_MAX_CHARS
            {
                bad_req(cx.tx, req_id, "query must be 1..=200 non-blank characters");
                return;
            }
            if let Some(machine) = remote_thread::remote_machine(cx.app.host.as_ref(), machine) {
                spawn_remote_forward(
                    cx.app,
                    cx.tx,
                    machine,
                    ClientFrame::FindInThread {
                        req_id,
                        thread_id,
                        machine: None,
                        query,
                        include_inherited,
                    },
                );
                return;
            }
            let Ok(slot) = Arc::clone(cx.find_slots).try_acquire_owned() else {
                error(
                    cx.tx,
                    None,
                    Some(req_id),
                    "busy",
                    "too many thread find reads in flight on this connection",
                );
                return;
            };
            let cancel = Arc::new(AtomicBool::new(false));
            if let Some(prev) = cx.find_cancels.get_mut(&thread_id) {
                std::mem::replace(prev, Arc::clone(&cancel)).store(true, Ordering::Relaxed);
            } else {
                cx.find_cancels
                    .insert(thread_id.clone(), Arc::clone(&cancel));
            }
            let store = cx.app.host.store();
            let tx = cx.tx.clone();
            tokio::spawn(async move {
                let cancel_scan = Arc::clone(&cancel);
                let result = tokio::task::spawn_blocking(move || {
                    let found = local_find_in_thread(
                        store.as_ref(),
                        &thread_id,
                        &query,
                        include_inherited,
                        &cancel_scan,
                    );
                    (thread_id, found)
                })
                .await;
                drop(slot);
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match result {
                    Ok((thread_id, Ok(found))) => send_burst(
                        &tx,
                        HostFrame::ThreadFindMatches {
                            machine: None,
                            req_id,
                            thread_id,
                            matches: found.matches,
                            total: found.total,
                            truncated: found.truncated,
                            incomplete: found.incomplete,
                            scanned_through_seq: found.scanned_through_seq,
                        },
                    ),
                    Ok((_, Err(e))) => error(&tx, None, Some(req_id), "store_error", e),
                    Err(e) => error(&tx, None, Some(req_id), "store_error", e),
                }
            });
        }
        ClientFrame::Pong { .. } | ClientFrame::ClientPing { .. } => {}
        ClientFrame::SubscribeProviders { sub_id, .. } => {
            let (flush_tx, flush_rx) = mpsc::unbounded_channel();
            cx.providers_subs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(sub_id.clone(), flush_tx);
            let rx = cx.app.host.watch_providers();
            let handoff = cx.app.host.provider_handoff();
            replace_sub_stream(&mut cx, sub_id, |tx, id| async move {
                providers(rx, tx, id, flush_rx, handoff).await
            });
        }
        ClientFrame::SubscribeInbox {
            sub_id,
            accept_parts,
        } => {
            // The host starts its inbox feed during restart recovery, after the listener answers.
            let host = Arc::clone(&cx.app.host);
            let accept = accept_parts == Some(true);
            let wires = Arc::clone(&cx.app.inbox_wires);
            replace_sub_stream(&mut cx, sub_id, |tx, id| async move {
                let feed = match host.watch_inbox() {
                    Some(rx) => Ok(rx),
                    None => {
                        let recovered = host.wait_operational().await;
                        host.watch_inbox().ok_or_else(|| {
                            recovered
                                .err()
                                .unwrap_or_else(|| "this host has no inbox feed".to_owned())
                        })
                    }
                };
                match feed {
                    Ok(rx) => {
                        inbox_with_remote(rx, host.remote_cards(), tx, id, accept, wires).await
                    }
                    Err(why) => error(&tx.unbounded(), Some(id), None, "not_available", why),
                }
            });
        }
        ClientFrame::SubscribeAttention {
            sub_id,
            after_sequence,
        } => {
            let rx = cx.app.host.watch_attention();
            let host = Arc::clone(&cx.app.host);
            replace_sub_stream(&mut cx, sub_id, |tx, id| async move {
                attention(host, rx, tx, id, after_sequence).await
            });
        }
        ClientFrame::SubscribeProjectClones { sub_id } => {
            let mut rx = cx.app.host.watch_project_clones();
            replace_sub_stream(&mut cx, sub_id, |tx, id| async move {
                loop {
                    let clones = rx.borrow_and_update().clone();
                    send(
                        &tx.unbounded(),
                        HostFrame::ProjectClones {
                            sub_id: id.clone(),
                            clones,
                        },
                    );
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
            });
        }
        ClientFrame::CloneProject {
            req_id,
            client_request_id,
            remote_url,
            destination_path,
            title,
            protocol,
        } => {
            let host = Arc::clone(&cx.app.host);
            spawn_command(cx.tx, req_id, async move {
                let req = crate::projects::StartProjectCloneRequest {
                    client_request_id,
                    remote_url,
                    destination_path,
                    title,
                    protocol,
                };
                host.start_project_clone(req)
                    .map(|started| CommandValue {
                        project_clone_started: Some(Box::new(started)),
                        ..Default::default()
                    })
                    .map_err(|e| *e)
            });
        }
        ClientFrame::CancelProjectClone {
            req_id,
            client_request_id: _,
            clone_id,
        } => {
            let host = Arc::clone(&cx.app.host);
            spawn_command(cx.tx, req_id, async move {
                host.cancel_project_clone(&clone_id)
                    .await
                    .map(|action| CommandValue {
                        project_clone_action: Some(action),
                        ..Default::default()
                    })
                    .ok_or_else(|| CommandError {
                        code: AgentSurfaceErrorCode::Unavailable,
                        reason: "not_available".into(),
                        message: "Project cloning is unavailable.".into(),
                        retryable: false,
                        details: None,
                    })
            });
        }
        ClientFrame::SubscribeProjects { sub_id, .. } => match cx.app.host.watch_projects() {
            Ok(rx) => replace_sub_stream(&mut cx, sub_id, |tx, id| projects(rx, tx, id)),
            Err(reason) => unavailable_sub(&mut cx, sub_id, &reason),
        },
        ClientFrame::SubscribeThreadGroups { sub_id } => {
            match super::thread_groups::store(cx.app.options.orchestration.as_deref()) {
                Ok(store) => {
                    replace_sub_stream(&mut cx, sub_id, |tx, id| {
                        super::thread_groups::feed(store, tx, id)
                    });
                }
                Err(reason) => unavailable_sub(&mut cx, sub_id, &reason),
            }
        }
        ClientFrame::SubscribeExternalJobs { sub_id } => {
            match super::external_jobs::store(cx.app.options.orchestration.as_deref()) {
                Ok(store) => {
                    let host = Arc::clone(&cx.app.host);
                    replace_sub_stream(&mut cx, sub_id, |tx, id| {
                        super::external_jobs::feed(host, store, tx, id)
                    });
                }
                Err(refused) => {
                    cx.subs.remove(&sub_id);
                    error(cx.tx, Some(sub_id), None, refused.reason, &refused.message);
                }
            }
        }
        ClientFrame::SubscribeSettings { sub_id, .. } => {
            let rx = cx.app.host.watch_settings();
            let issue = cx.app.host.settings_read_issue();
            replace_tagged(&mut cx, sub_id, |tx, id| settings_feed(rx, tx, id, issue));
        }
        ClientFrame::SubscribeUsage { sub_id } => match cx.app.host.watch_usage() {
            Some(rx) => {
                let policy = Arc::clone(cx.push_policy);
                replace_tagged(&mut cx, sub_id, |tx, id| usage_feed(rx, tx, id, policy));
            }
            None => unavailable_sub(
                &mut cx,
                sub_id,
                "usage ledger is not available on this host",
            ),
        },
        frame => super::dispatch_rest::dispatch_rest(frame, cx).await,
    }
}
