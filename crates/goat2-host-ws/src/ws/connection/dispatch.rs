//! Frames that reach the end of a connection's frame path: subscriptions, cards, pages and Version Control reads.

use super::*;

// The arms keep the text they had inside the connection's select! loop, where rustfmt does not reach.
#[rustfmt::skip]
#[expect(
    clippy::needless_borrow,
    reason = "the arms keep the text they had in the connection loop, where tx and the other locals were owned"
)]
pub(super) async fn dispatch(frame: ClientFrame, cx: FrameCx<'_>) {
    let FrameCx { app, tx, thread_tx, subs, push_policy, preview_sub_counts, live_view_queue, vcs_slots, find_slots, find_cancels, relay_seq, providers_subs, dismiss_forwarder, conn_alive, conn_id, phone, local_window } = cx;
    match frame {
        ClientFrame::ScreenTabReply { id, outcome } => {
            match (app.host.screen_relay(), relay_seq) {
                (Some(relay), Some(seq)) => { relay.reply(seq, &id, outcome); }
                _ => error(&tx,None,None,"not_authorized","this connection is not the attached screen relay"),
            }
        }
        ClientFrame::PermissionGuideReply { id, outcome } => {
            match (app.host.screen_relay(), relay_seq) {
                (Some(relay), Some(seq)) => { relay.guide_reply(seq, &id, outcome); }
                _ => error(&tx,None,None,"not_authorized","this connection is not the attached screen relay"),
            }
        }
        ClientFrame::ScreenTabEvent { thread_key, tab_ref, kind, reset, controller, title, url, .. } => {
            match (app.host.screen_relay(), relay_seq) {
                (Some(relay), Some(seq)) => { relay.event_with_metadata(seq, &thread_key, &tab_ref, &kind, reset.as_ref(), controller.as_ref(), title.as_deref().zip(url.as_deref())); }
                _ => error(&tx,None,None,"not_authorized","this connection is not the attached screen relay"),
            }
        }
        ClientFrame::ScreenTabFavicon { thread_key, tab_id, origin, data_url } => {
            match (app.host.screen_relay(), relay_seq) {
                (Some(relay), Some(_seq)) => { relay.record_tab_favicon(thread_key.as_str(), &tab_id, &origin, data_url.as_str()); }
                _ => error(&tx,None,None,"not_authorized","this connection is not the attached screen relay"),
            }
        }
        ClientFrame::SubscribeCards { include_remote, sub_id, after, options, project_page, event_log_id } => {
            if project_page.is_some() && (after.is_some() || options.as_ref().is_some_and(|o| o.known.is_some())) {
                error(tx,Some(sub_id),None,"bad_frame","projectPage cannot be combined with after or known");
                return;
            }
            // A host without push/1 ignores options, as an older host does.
            let options = options.filter(|_| app.options.push);
            if let Some(Err(reason)) = options.as_ref().map(|o| o.check(after.is_some())) { error(&tx,Some(sub_id),None,"bad_frame",reason); return; }
            let mut zero = None;
            let pages = match project_page {
                None => None,
                Some(goat2_contracts::ProjectCardRequest::Initial { sort, launch_children, cross_machine_launch_children, zero_idle_children: true, initial_budget, fold_descendants, archived_pages, fold_external_jobs }) => {
                    match project_pages_rollups::ZeroIdle::new(&*app.host, sort.as_deref(), launch_children || cross_machine_launch_children || fold_descendants || archived_pages || fold_external_jobs, initial_budget) {
                        Ok(asked) => { zero = Some(asked); None }
                        Err(reason) => { error(tx,Some(sub_id),None,"bad_frame",reason); return; }
                    }
                }
                Some(goat2_contracts::ProjectCardRequest::Initial { initial_budget: Some(_), .. }) => {
                    error(tx,Some(sub_id),None,"bad_frame","initialBudget needs zeroIdleChildren");
                    return;
                }
                Some(goat2_contracts::ProjectCardRequest::Initial { sort, launch_children, cross_machine_launch_children, fold_descendants, archived_pages, fold_external_jobs, .. }) => {
                    match project_pages::ProjectFeed::new(sort.as_deref(), launch_children, cross_machine_launch_children, fold_descendants, fold_external_jobs, app.host.this_machine().map(|m| m.node_id)) {
                        Ok(pages) => Some(pages.with_archived_pages(archived_pages)),
                        Err(reason) => { error(tx,Some(sub_id),None,"bad_frame",reason); return; }
                    }
                }
                Some(request) => {
                    if subs.contains_key(&sub_id) {
                        error(tx,Some(sub_id),None,"bad_frame","project read requires a fresh subId");
                    } else if matches!(request, goat2_contracts::ProjectCardRequest::Group { .. }) {
                        let feeds = subs.values().filter_map(|s| s.hidden.clone()).collect();
                        if let Err(reason) = project_pages_rollups::group_page(&app.host, tx, sub_id.clone(), request, include_remote == Some(true), feeds) {
                            error(tx,Some(sub_id),None,"bad_frame",reason);
                        }
                    } else if let Err(reason) = project_pages::terminal(&*app.host, tx, &sub_id, request, include_remote == Some(true), subs) {
                        error(tx,Some(sub_id),None,"bad_frame",reason);
                    }
                    return;
                }
            };
            subs.remove(&sub_id);
            let host=app.host.clone(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let remote=(include_remote==Some(true)).then_some(app.options.first_remote_wait);
            if let Some(trigger) = app.host.overflow_trigger() { trigger.register(&tx.dropped); }
            let hidden = zero.as_ref().map(|zero| zero.shown.clone()).or_else(|| pages.as_ref().map(|feed| feed.hidden.clone()));
            let feed = FeedOptions {
                local_management: phone.is_none(),
                pages,
                policy: app.options.push.then(|| push_policy.clone()),
                options: options.unwrap_or_default(),
                cold_unread_warmed: Some(app.cold_unread_warmed.clone()),
            };
            let handle=tokio::spawn(async move {
                match zero {
                    Some(zero) => project_pages_rollups::feed(host,tx,id,remote.is_some(),feed,zero).await,
                    None => cards(host,tx,id,after,event_log_id,remote,Some(feed)).await,
                }
            });
            let mut sub = Sub::new(handle,None,live);
            sub.hidden = hidden;
            subs.insert(sub_id,sub);
        }
        ClientFrame::SetPush { coalesce_ms } => {
            if !app.options.push { error(&tx,None,None,"not_available","this host does not serve push/1"); }
            else if !goat2_contracts::valid_coalesce_ms(coalesce_ms) { error(&tx,None,None,"bad_frame","coalesceMs must be 0 or 100..=2000"); }
            else { push_policy.set(coalesce_ms); }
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
            if dismiss_forwarder.is_none() {
                let dismissals = app.host.notification_dismissals();
                // A paired phone's connection reads the phone alert feed (phone_alerts/1); each alert goes out only while
                // its pairing's live grant may read orchestration, so a grant changed later applies at once.
                let alerts = match (phone.as_ref(), app.options.phone_alerts.as_ref()) {
                    (Some(session), Some(hub)) => Some((hub.subscribe(), session.alert_reader())),
                    _ => None,
                };
                if dismissals.is_some() || alerts.is_some() {
                    let tx = tx.for_subscription(); let live = tx.live.clone();
                    *dismiss_forwarder = Some(Sub::new(tokio::spawn(notification_dismiss::forward_all(dismissals, alerts, tx)), None, live));
                }
            }
            app.host.update_presence(
                conn_id,
                phone.is_some(),
                goat2_host_kit::presence_registry::PresenceUpdate {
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
        ClientFrame::PushSealKey { req_id, account_id, device_id, known_kid, disable } => {
            let store = app.options.phone_alerts.as_ref().and_then(|hub| hub.seal_store());
            push_seal::answer(tx, store, phone.as_ref(), push_seal::Ask { req_id, account_id, device_id, known_kid, disable }).await;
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
            subs.remove(&sub_id);
            let host=app.host.clone(); let tx=thread_tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let (resync_tx,resync_rx)=mpsc::unbounded_channel(); let coalesce=Coalesce{every:app.options.coalesce,bytes:app.options.coalesce_bytes};
            let budget = TailBudget::from_subscribe(compact_window, max_turns, max_bytes).with_replay_flags(fold_settled_turns, allow_replay_gap);
            let accept_batches = accept_batches == Some(true);
            // The open thread is the connection's focus: its card is never held (push/1).
            let focus = push_policy.focus((remote_thread::is_remote(&*app.host, machine.as_ref()).then(|| machine.as_ref().map(|m| m.node_id.clone())).flatten(), thread_id.clone()));
            let handle=tokio::spawn(async move {
                if let Some(machine) = remote_thread::remote_machine(&*host, machine) {
                    let frame=ClientFrame::SubscribeThread { sub_id:id.clone(), thread_id, machine:None, after, compact_window, max_turns, max_bytes, accept_batches:Some(accept_batches), include_inherited, fold_settled_turns, allow_replay_gap, event_log_id };
                    remote_thread::forward(host,tx,machine,frame,Some(resync_rx)).await;
                } else { thread(host,tx,id,thread_id,after,event_log_id,budget,accept_batches,include_inherited == Some(true),resync_rx,coalesce,prompt_suggestion::Reader::Client).await }
            }); subs.insert(sub_id,Sub::new(handle,Some(resync_tx),live).with_focus(focus));
        }
        ClientFrame::Unsubscribe { sub_id } => { providers_subs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&sub_id); subs.remove(&sub_id); }
        ClientFrame::ResyncItem { sub_id, item_id } => { if let Some(sender)=subs.get(&sub_id).and_then(|s| s.resync.as_ref()) { let _=sender.send(item_id); } }
        ClientFrame::ReadPage { req_id, thread_id, machine, before, limit, include_inherited, inherited_cursor, max_bytes } => {
            let tx = thread_tx;
            if limit > 500 || limit == 0 { error(&tx,None,Some(req_id),"bad_frame","limit must be between 1 and 500"); return; }
            if inherited_cursor.is_some() && include_inherited != Some(true) { error(&tx,None,Some(req_id),"bad_frame","inherited cursor requires opt-in"); return; }
            if let Some(machine) = remote_thread::remote_machine(&*app.host, machine) {
                let (host, tx) = (app.host.clone(), tx.clone());
                tokio::spawn(async move { remote_thread::forward(host, tx, machine, ClientFrame::ReadPage { req_id, thread_id, machine:None, before, limit, include_inherited, inherited_cursor, max_bytes }, None).await });
                return;
            }
            let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                let ask = page_budget::PageRequest { before, limit, max_bytes, include_inherited, inherited_cursor };
                let answer_id = req_id.clone();
                let result=tokio::task::spawn_blocking(move || page_budget::page_answer(store.as_ref(), answer_id, thread_id, &ask)).await;
                // A page the client asked for is a burst (its unread rest does not
                // count against the subscriptions' live frames) only when the queue
                // had room for one, as for the other bursts: burst_done moves the
                // watermark every subscription shares, so a client asking for pages
                // without reading would otherwise free a full cap each time.
                match result { Ok(Ok(page)) => { let room=tx.has_burst_room(); send(&tx,page); if room { tx.burst_done(); } } Ok(Err(e)) => { let code = if e == "inherited history line exceeds frame limit" { "payload_too_large" } else { "store_error" }; error(&tx,None,Some(req_id),code,e) }, Err(e) => error(&tx,None,Some(req_id),"store_error",e) }
            });
        }
        ClientFrame::HistoryBackfill { req_id, thread_id, machine, from_seq, before_seq, limit, max_bytes } => {
            let tx = thread_tx;
            if limit == 0 || limit > replay_gap::BACKFILL_MAX_LIMIT { error(&tx,None,Some(req_id),"bad_frame","limit must be between 1 and 500"); return; }
            if from_seq < 1 || before_seq <= from_seq { error(&tx,None,Some(req_id),"bad_frame","fromSeq must be >= 1 and < beforeSeq"); return; }
            if let Some(machine) = remote_thread::remote_machine(&*app.host, machine) {
                let (host, tx) = (app.host.clone(), tx.clone());
                tokio::spawn(async move { remote_thread::forward(host, tx, machine, ClientFrame::HistoryBackfill { req_id, thread_id, machine: None, from_seq, before_seq, limit, max_bytes }, None).await });
                return;
            }
            let store = app.host.store(); let tx = tx.clone(); tokio::spawn(async move {
                let answer_id = req_id.clone();
                let result = tokio::task::spawn_blocking(move || page_budget::backfill_answer(store.as_ref(), answer_id, thread_id, from_seq..before_seq, limit, max_bytes)).await;
                match result { Ok(Ok(slice)) => { let room = tx.has_burst_room(); send(&tx, slice); if room { tx.burst_done(); } } Ok(Err(e)) => error(&tx, None, Some(req_id), "store_error", e), Err(e) => error(&tx, None, Some(req_id), "store_error", e) }
            });
        }
        ClientFrame::FindInThread { req_id, thread_id, machine, query, include_inherited } => {
            let trimmed_chars = query.trim().chars().count();
            if trimmed_chars == 0 || query.chars().count() > goat2_contracts::THREAD_FIND_QUERY_MAX_CHARS {
                error(&tx, None, Some(req_id), "bad_frame", "query must be 1..=200 non-blank characters");
                return;
            }
            if let Some(machine) = remote_thread::remote_machine(&*app.host, machine) {
                let (host, tx) = (app.host.clone(), tx.clone());
                tokio::spawn(async move {
                    remote_thread::forward(
                        host,
                        tx,
                        machine,
                        ClientFrame::FindInThread { req_id, thread_id, machine: None, query, include_inherited },
                        None,
                    ).await;
                });
                return;
            }
            let Ok(slot) = find_slots.clone().try_acquire_owned() else {
                error(&tx, None, Some(req_id), "busy", "too many thread find reads in flight on this connection");
                return;
            };
            let cancel = Arc::new(AtomicBool::new(false));
            if let Some(prev) = find_cancels.insert(thread_id.clone(), cancel.clone()) {
                prev.store(true, Ordering::Relaxed);
            }
            let store = app.host.store();
            let tx = tx.clone();
            tokio::spawn(async move {
                let id = thread_id.clone();
                let cancel_scan = cancel.clone();
                let result = tokio::task::spawn_blocking(move || {
                    local_find_in_thread(store.as_ref(), &id, &query, include_inherited, &cancel_scan)
                }).await;
                drop(slot);
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match result {
                    Ok(Ok(found)) => {
                        let room = tx.has_burst_room();
                        send(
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
                        );
                        if room { tx.burst_done(); }
                    }
                    Ok(Err(e)) => error(&tx, None, Some(req_id), "store_error", e),
                    Err(e) => error(&tx, None, Some(req_id), "store_error", e),
                }
            });
        }
        ClientFrame::Pong { .. } | ClientFrame::ClientPing { .. } => {}
        // Changes tab lists and patches (lane P3-D): read-only, outside the command lock.
        ClientFrame::VcsCommits { req_id, thread_id, run_id, .. } => {
            let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no diffs"); return; };
            let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); return; };
            let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                let answer=crate::checkpoint::serve_commits(store.as_ref(),&svc,&thread_id,run_id.as_ref()).await;
                tx.wait_drained().await;
                match answer { Ok(list) => send(&tx,HostFrame::VcsCommits { machine: None,req_id,thread_id,list }), Err((code,message)) => error(&tx,None,Some(req_id),code,message) }
                drop(slot);
            });
        }
        ClientFrame::VcsDiff { req_id, thread_id, scope, run_id, ignore_whitespace, base_ref, commit_sha, .. } => {
            if let Err((code,message)) = crate::checkpoint::validate_commit_selector(&scope, commit_sha.as_deref()) { error(&tx,None,Some(req_id),code,message); return; }
            let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no diffs"); return; };
            let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); return; };
            let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                let answer = if let Some(sha) = commit_sha.as_deref() {
                    crate::checkpoint::serve_commit_diff(store.as_ref(),&svc,&thread_id,run_id.as_ref(),sha,ignore_whitespace.unwrap_or(true)).await
                } else {
                    crate::checkpoint::serve_diff(store.as_ref(),&svc,&thread_id,&scope,run_id.as_ref(),ignore_whitespace.unwrap_or(true),base_ref.as_ref().map(|b| b.as_str())).await.ok_or(("thread_not_found", "no such thread".to_owned()))
                };
                tx.wait_drained().await;
                match answer { Ok(diff) => send(&tx,HostFrame::VcsDiff { machine: None,req_id,thread_id,diff}), Err((code,message)) => error(&tx,None,Some(req_id),code,message) }
                drop(slot);
            });
        }
        ClientFrame::VcsPatch { req_id, thread_id, from, to, paths, ignore_whitespace, .. } => {
            let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no diffs"); return; };
            let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); return; };
            let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                let answer = crate::checkpoint::serve_patch(store.as_ref(),&svc,&thread_id,&from,&to,&paths,ignore_whitespace.unwrap_or(true)).await;
                tx.wait_drained().await;
                match answer { Ok(patch) => send(&tx,HostFrame::VcsPatch { machine: None,req_id,thread_id,patch}), Err((code,message)) => error(&tx,None,Some(req_id),code,message) }
                drop(slot);
            });
        }
        ClientFrame::VcsDiffFileContents { req_id, thread_id, from, to, old_path, new_path, change_type, .. } => {
            let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no diffs"); return; };
            let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); return; };
            let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                let answer = crate::checkpoint::serve_diff_file_contents(store.as_ref(),&svc,&thread_id,&from,&to,&old_path,&new_path,change_type).await;
                tx.wait_drained().await;
                match answer { Ok(contents) => send(&tx,HostFrame::VcsDiffFileContents { machine: None,req_id,thread_id,contents}), Err((code,message)) => error(&tx,None,Some(req_id),code,message) }
                drop(slot);
            });
        }
        // Part 2-02 §3.1-3.2: checkpoint restore (dry-run plan or apply) and redo, this host's threads.
        ClientFrame::CheckpointRestore { req_id, thread_id, checkpoint_id, dry_run, expected_plan_hash, .. } => {
            let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no checkpoints"); return; };
            let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); return; };
            let host=app.host.clone(); let tx=tx.clone(); tokio::spawn(async move {
                let answer = goat2_host_ports::checkpoint_restore::serve_checkpoint_restore(host,&svc,&thread_id,&checkpoint_id,dry_run,expected_plan_hash.as_deref()).await;
                tx.wait_drained().await;
                match answer { Ok(answer) => send(&tx,HostFrame::CheckpointRestore { req_id,thread_id,answer }), Err((code,message)) => error(&tx,None,Some(req_id),code,message) }
                drop(slot);
            });
        }
        ClientFrame::CheckpointRedo { req_id, thread_id, redo_id, .. } => {
            let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no checkpoints"); return; };
            let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); return; };
            let host=app.host.clone(); let tx=tx.clone(); tokio::spawn(async move {
                let answer = goat2_host_ports::checkpoint_restore::serve_checkpoint_redo(host,&svc,&thread_id,&redo_id).await;
                tx.wait_drained().await;
                match answer { Ok(answer) => send(&tx,HostFrame::CheckpointRedo { req_id,thread_id,answer }), Err((code,message)) => error(&tx,None,Some(req_id),code,message) }
                drop(slot);
            });
        }
        ClientFrame::SubscribeProviders { sub_id, .. } => {
            subs.remove(&sub_id);
            let (flush_tx, flush_rx) = mpsc::unbounded_channel();
            providers_subs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(sub_id.clone(), flush_tx);
            let rx=app.host.watch_providers(); let handoff=app.host.provider_handoff(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone();
            let handle=tokio::spawn(async move { providers(rx,tx,id,flush_rx,handoff).await }); subs.insert(sub_id,Sub::new(handle,None,live));
        }
        ClientFrame::SubscribeInbox { sub_id, accept_parts } => {
            subs.remove(&sub_id);
            // The host starts its inbox feed in restart recovery (P4-B), after the listener
            // answers: a subscription made while recovery runs waits for the feed, and one made
            // after a failed recovery is told why there is none.
            let host=app.host.clone(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let accept = accept_parts == Some(true); let wires=app.inbox_wires.clone();
            let handle=tokio::spawn(async move {
                let feed = match host.watch_inbox() {
                    Some(rx) => Ok(rx),
                    None => {
                        let recovered = host.wait_operational().await;
                        host.watch_inbox().ok_or_else(|| recovered.err().unwrap_or_else(|| "this host has no inbox feed".to_owned()))
                    }
                };
                match feed {
                    Ok(rx) => inbox_with_remote(rx,host.remote_cards(),tx,id,accept,wires).await,
                    Err(why) => error(&tx.unbounded(),Some(id),None,"not_available",why),
                }
            });
            subs.insert(sub_id,Sub::new(handle,None,live));
        }
        ClientFrame::SubscribeAttention { sub_id, after_sequence } => {
            subs.remove(&sub_id);
            let rx = app.host.watch_attention(); let host=app.host.clone(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let handle=tokio::spawn(async move { attention(host,rx,tx,id,after_sequence).await }); subs.insert(sub_id,Sub::new(handle,None,live));
        }
        ClientFrame::SubscribeProjectClones { sub_id } => {
            subs.remove(&sub_id);
            let mut rx=app.host.watch_project_clones(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone();
            let handle=tokio::spawn(async move { loop { let clones=rx.borrow_and_update().clone(); send(&tx.unbounded(), HostFrame::ProjectClones { sub_id:id.clone(), clones }); if rx.changed().await.is_err() { break; } } });
            subs.insert(sub_id, Sub::new(handle,None,live));
        }
        ClientFrame::CloneProject { req_id, client_request_id, remote_url, destination_path, title, protocol } => {
            let host=app.host.clone(); let tx=tx.clone();
            tokio::spawn(async move { let req=crate::projects::StartProjectCloneRequest { client_request_id, remote_url, destination_path, title, protocol }; let frame=match host.start_project_clone(req) { Ok(started) => HostFrame::command_ok(req_id, goat2_contracts::CommandValue { project_clone_started:Some(Box::new(started)), ..Default::default() }), Err(e) => HostFrame::command_err(req_id, *e) }; send(&tx,frame); });
        }
        ClientFrame::CancelProjectClone { req_id, client_request_id: _, clone_id } => {
            let host=app.host.clone(); let tx=tx.clone();
            tokio::spawn(async move { let action=host.cancel_project_clone(&clone_id).await; let frame=if let Some(action)=action { HostFrame::command_ok(req_id, goat2_contracts::CommandValue { project_clone_action:Some(action), ..Default::default() }) } else { HostFrame::command_err(req_id, goat2_contracts::CommandError { code:goat2_contracts::AgentSurfaceErrorCode::Unavailable, reason:"not_available".into(), message:"Project cloning is unavailable.".into(), retryable:false, details:None }) }; send(&tx,frame); });
        }
        ClientFrame::SubscribeProjects { sub_id, .. } => {
            subs.remove(&sub_id);
            match app.host.watch_projects() {
                Ok(rx) => {
                    let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone();
                    let handle=tokio::spawn(async move { projects(rx,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                }
                Err(reason) => error(&tx,Some(sub_id),None,"not_available",reason),
            }
        }
        ClientFrame::SubscribeThreadGroups { sub_id } => {
            subs.remove(&sub_id);
            match super::thread_groups::store(app.options.orchestration.as_deref()) {
                Ok(store) => { let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let handle=tokio::spawn(async move { super::thread_groups::feed(store,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live)); }
                Err(reason) => error(&tx,Some(sub_id),None,"not_available",&reason),
            }
        }
        ClientFrame::SubscribeExternalJobs { sub_id } => {
            subs.remove(&sub_id);
            match super::external_jobs::store(app.options.orchestration.as_deref()) {
                Ok(store) => {
                    let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let host=app.host.clone();
                    let handle=tokio::spawn(async move { super::external_jobs::feed(host,store,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                }
                Err(refused) => error(&tx,Some(sub_id),None,&refused.reason,&refused.message),
            }
        }
        ClientFrame::SubscribeSettings { sub_id, .. } => {
            subs.remove(&sub_id);
            let rx = app.host.watch_settings(); let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone(); let issue=app.host.settings_read_issue(); let handle=tokio::spawn(async move { settings_feed(rx,tx,id,issue).await }); subs.insert(sub_id,Sub::new(handle,None,live));
        }
        ClientFrame::SubscribeUsage { sub_id } => {
            subs.remove(&sub_id);
            match app.host.watch_usage() {
                Some(rx) => {
                    let tx = tx.tagged();
                    let live = tx.live.clone();
                    let id = sub_id.clone();
                    let policy = push_policy.clone();
                    let handle = tokio::spawn(async move { usage_feed(rx, tx, id, policy).await });
                    subs.insert(sub_id, Sub::new(handle, None, live));
                }
                None => error(&tx, Some(sub_id), None, "not_available", "usage ledger is not available on this host"),
            }
        }
        ClientFrame::SubscribePreviewFrames {
            sub_id,
            thread_id,
            machine: _,
            surface,
            tab_id,
            bundle_id,
            target,
            max_width,
            frame_interval_ms,
            frame_cap,
        } => {
            subs.remove(&sub_id);
            let effective_surface =
                surface.unwrap_or(goat2_contracts::PreviewFrameSurface::Desktop);
            if phone.is_some()
                && let Err(denied) = live_access::admit(&*app.host, effective_surface, goat2_contracts::LiveAccessMode::View)
            {
                error(&tx, Some(sub_id), None, denied.reason(), denied.message());
                return;
            }
            let guard_tid = thread_id.clone();
            if !preview_connection_has_room(&preview_sub_counts) {
                error(&tx, Some(sub_id), None, PREVIEW_VIEWER_LIMIT, PREVIEW_CONNECTION_LIMIT_MESSAGE);
                return;
            }
            let Some(host_slot) = PreviewHostSlot::acquire() else {
                error(&tx, Some(sub_id), None, PREVIEW_VIEWER_LIMIT, PREVIEW_HOST_LIMIT_MESSAGE);
                return;
            };
            if let Some(sub) = subscribe_preview_frames(
                &app.host,
                &tx,
                sub_id.clone(),
                thread_id,
                surface,
                tab_id,
                bundle_id,
                target,
                max_width,
                frame_interval_ms,
                frame_cap,
            ) {
                *preview_sub_counts
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .entry((guard_tid.clone(), effective_surface))
                    .or_insert(0) += 1;
                let sub = sub.with_preview_guard(PreviewSubGuard {
                    counts: preview_sub_counts.clone(),
                    queue: live_view_queue.clone(),
                    thread_id: guard_tid,
                    surface: effective_surface,
                    _host_slot: host_slot,
                });
                subs.insert(sub_id, sub);
            }
        }
        ClientFrame::LiveViewTakeControl {
            req_id,
            client_request_id: _,
            thread_id,
            machine: _,
            surface,
            tab_id,
        } => {
            if surface == goat2_contracts::PreviewFrameSurface::Desktop
                && preview_sub_counts
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&(thread_id.clone(), surface))
                    .copied()
                    .unwrap_or(0)
                    == 0
            {
                send(
                    &tx,
                    HostFrame::command_err(
                        req_id,
                        live_view_control_err(
                            "not_available",
                            "Open desktop live view before taking control.",
                        ),
                    ),
                );
                return;
            }
            let ticket = if phone.is_some() {
                match live_access::admit(&*app.host, surface, goat2_contracts::LiveAccessMode::Control) {
                    Ok(ticket) => ticket,
                    Err(denied) => {
                        send(&tx, HostFrame::command_err(req_id, live_access::denied_error(denied)));
                        return;
                    }
                }
            } else {
                None
            };
            live_view_queue.enqueue_take(
                req_id,
                ticket,
                conn_alive.clone(),
                thread_id,
                surface,
                tab_id,
            );
        }
        ClientFrame::LiveViewReleaseControl {
            req_id,
            client_request_id: _,
            thread_id,
            machine: _,
            surface,
            tab_id,
        } => {
            live_view_queue.enqueue_release(
                req_id,
                thread_id,
                surface,
                tab_id,
            );
        }
        ClientFrame::LiveViewInput {
            req_id,
            thread_id,
            machine: _,
            surface,
            tab_id,
            event,
        } => {
            if surface == goat2_contracts::PreviewFrameSurface::Desktop
                && preview_sub_counts
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&(thread_id.clone(), surface))
                    .copied()
                    .unwrap_or(0)
                    == 0
            {
                send(
                    &tx,
                    HostFrame::command_err(
                        req_id,
                        live_view_control_err(
                            "not_available",
                            "Open desktop live view before sending input.",
                        ),
                    ),
                );
                return;
            }
            let ticket = if phone.is_some() {
                match live_access::admit(&*app.host, surface, goat2_contracts::LiveAccessMode::Control) {
                    Ok(ticket) => ticket,
                    Err(denied) => {
                        send(&tx, HostFrame::command_err(req_id, live_access::denied_error(denied)));
                        return;
                    }
                }
            } else {
                None
            };
            live_view_queue.enqueue_input(
                req_id,
                ticket,
                thread_id,
                surface,
                tab_id,
                event,
            );
        }
        ClientFrame::LiveViewNavigate {
            req_id,
            client_request_id: _,
            thread_id,
            machine: _,
            tab_id,
            url,
            open_new_tab,
        } => {
            let ticket = if phone.is_some() {
                match live_access::admit(
                    &*app.host,
                    goat2_contracts::PreviewFrameSurface::Browser,
                    goat2_contracts::LiveAccessMode::Control,
                ) {
                    Ok(ticket) => ticket,
                    Err(denied) => {
                        send(
                            &tx,
                            HostFrame::command_err(
                                req_id,
                                live_access::denied_error(denied),
                            ),
                        );
                        return;
                    }
                }
            } else {
                None
            };
            live_view_queue.spawn_navigate(
                live_view_control::SpawnNavigateRequest {
                    req_id,
                    ticket,
                    conn_alive: conn_alive.clone(),
                    thread_id,
                    tab_id,
                    url,
                    open_new_tab: open_new_tab.unwrap_or(false),
                },
            );
        }
        ClientFrame::LiveViewCloseTab {
            req_id,
            client_request_id: _,
            thread_id,
            machine: _,
            tab_id,
        } => {
            // A phone closes a browser tab only with live control access, as it navigates one.
            let ticket = if phone.is_some() {
                match live_access::admit(
                    &*app.host,
                    goat2_contracts::PreviewFrameSurface::Browser,
                    goat2_contracts::LiveAccessMode::Control,
                ) {
                    Ok(ticket) => ticket,
                    Err(denied) => {
                        send(
                            &tx,
                            HostFrame::command_err(req_id, live_access::denied_error(denied)),
                        );
                        return;
                    }
                }
            } else {
                None
            };
            // A phone's own grant (paired, admitted, orchestration:operate) is read again while the close runs.
            let grant = phone.as_ref().map(|session| {
                Arc::new(session.scope_check("orchestration:operate"))
                    as Arc<dyn Fn() -> bool + Send + Sync>
            });
            live_view_queue.spawn_close_tab(live_view_control::SpawnCloseTabRequest {
                req_id,
                ticket,
                grant,
                thread_id,
                tab_id,
            });
        }
        ClientFrame::LiveViewRemoteGuard {
            req_id,
            client_request_id: _,
            action,
        } => {
            // Only the person at this machine guards it; a phone is one of the remote viewers.
            if phone.is_some() {
                send(
                    &tx,
                    HostFrame::command_err(
                        req_id,
                        live_view_control_err(
                            "not_allowed",
                            "Only the person at this machine can pause or cut remote viewers.",
                        ),
                    ),
                );
                return;
            }
            // No browser live view here means no remote browser control to show or end.
            let state = match app.host.browser_preview_frames() {
                None => goat2_contracts::LiveViewRemoteState::default(),
                Some(hub) => match action {
                    goat2_contracts::LiveViewRemoteGuardAction::Status => hub.remote_state(),
                    goat2_contracts::LiveViewRemoteGuardAction::Pause => {
                        hub.set_remote_paused(true).await
                    }
                    goat2_contracts::LiveViewRemoteGuardAction::Resume => {
                        hub.set_remote_paused(false).await
                    }
                    goat2_contracts::LiveViewRemoteGuardAction::Cut => hub.cut_remote(),
                },
            };
            send(
                &tx,
                HostFrame::command_ok(
                    req_id,
                    goat2_contracts::CommandValue {
                        live_view_remote: Some(Box::new(state)),
                        ..goat2_contracts::CommandValue::default()
                    },
                ),
            );
        }
        frame => super::dispatch_rest::dispatch_rest(frame, FrameCx { app, tx, thread_tx, subs, push_policy, preview_sub_counts, live_view_queue, vcs_slots, find_slots, find_cancels, relay_seq, providers_subs, dismiss_forwarder, conn_alive, conn_id, phone, local_window }).await,
    }
}
