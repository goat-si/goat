//! Authenticated WebSocket connection loop, client frame dispatch, and desktop relay attach.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{
    api::{WsHost, is_command},
    util,
};
use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, HostFrame, limits};
use serde_json::Value;
use tokio::{sync::mpsc, task::JoinHandle};

use super::{
    cards::cards,
    feeds::{
        InboxWires, ProvidersFlush, attention, flush_providers, inbox, providers, settings_feed,
        usage_feed,
    },
    feeds_extra::{fleet, fleet_summary, host_status, phones_feed, projects, storage_cleanup_feed},
    framing::{
        AFTER_CARDS_SENT, Body, NEXT_UI_CONN_ID, Outgoing, Sub, Tagged, Tx, UiConnGuard,
        VCS_READS_IN_FLIGHT, WriterPause, WsOptions, bad_frame_message, enqueue, error,
        overlong_worktree_path, retired, send, within_frame_cap,
    },
    phone,
    thread_replay::thread,
    thread_stream::Coalesce,
};

#[derive(Clone)]
pub(super) struct App {
    pub(super) host: Arc<dyn WsHost>,
    pub(super) options: WsOptions,
    /// Each inbox snapshot's wire form, shared by every connection's subscriptions.
    pub(super) inbox_wires: Arc<InboxWires>,
    /// Single-use short-TTL ticket store for browser WebSocket upgrades (`?ticket=`).
    pub(super) ws_tickets: Option<crate::auth::ws_ticket::WsTicketStore>,
    /// Tests only ([WriterPause]); None in a served router.
    pub(super) pause: Option<Arc<WriterPause>>,
}

pub(super) async fn connection(
    socket: WebSocket,
    app: App,
    mut phone: Option<phone::PhoneSession>,
) {
    let conn_id = NEXT_UI_CONN_ID.fetch_add(1, Ordering::Relaxed);
    let conn_alive = Arc::new(AtomicBool::new(true));
    let _ui_conn_guard = UiConnGuard {
        host: app.host.clone(),
        conn_id,
        alive: conn_alive.clone(),
    };
    let (mut sink, mut stream) = socket.split();
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();
    let tx = Tx::new(raw_tx, app.options.queue_cap_bytes);
    // This connection's desktop tab relay attachment, once it attached with the relay credential.
    let mut relay_seq: Option<u64> = None;
    let mut subs: HashMap<String, Sub> = HashMap::new();
    if let Some(pause) = &app.pause {
        pause
            .queued
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(tx.enqueued.clone());
    }
    // This connection's providers subscription ids (see the refresh_providers answer below).
    let providers_subs: ProvidersFlush = Arc::default();
    let mut last_seen = Instant::now();
    // Terminal output has its own bounded queue: a slow client makes terminal streams wait and catch
    // up from their buffers, never grows this process (lane P3-T).
    let (terminal_tx, mut terminal_rx) =
        mpsc::channel::<Tagged>(crate::terminal::ws::TERMINAL_FRAMES);
    let mut terminal_conn = crate::terminal::ws::Conn::new(terminal_tx);
    // Changes tab reads in flight on this connection (lane P3-D): at most VCS_READS_IN_FLIGHT, and
    // each answer waits for the client to read the queue down before it is queued.
    let vcs_slots = Arc::new(tokio::sync::Semaphore::new(VCS_READS_IN_FLIGHT));
    // Thread searches on this connection: two running, eight waiting, then search_busy (P5-S).
    let search_gate = crate::search::ws::Gate::default();
    // Workspace listings and open-folder watches (lane P3-F); their frames share the control channel.
    let mut files_conn = crate::files::ws::Conn::default();
    // Terminal command results and errors: small control frames, never dropped.
    let (terminal_ctrl_tx, mut terminal_ctrl_rx) = mpsc::unbounded_channel::<Tagged>();
    // Push the live host-wide computer-use emergency stop state on local UI connect and on every
    // transition (dropped/aborted when this connection ends).
    let _cua_state_task = if phone.is_none() {
        app.host.watch_computer_use_state().map(|mut cua_rx| {
            let tx = tx.clone();
            let handle = tokio::spawn(async move {
                loop {
                    let state = cua_rx.borrow_and_update().clone();
                    send(&tx, HostFrame::computer_use_state(state));
                    if cua_rx.changed().await.is_err() {
                        break;
                    }
                }
            });
            struct AbortOnDrop(JoinHandle<()>);
            impl Drop for AbortOnDrop {
                fn drop(&mut self) {
                    self.0.abort();
                }
            }
            AbortOnDrop(handle)
        })
    } else {
        None
    };
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    loop {
        // Tests only ([WriterPause]): every writer arm holds its frames.
        let held = app.pause.as_ref().is_some_and(|p| p.held());
        tokio::select! {
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break }; last_seen = Instant::now();
                if phone.as_ref().is_some_and(|session| !session.is_still_active()) {
                    break;
                }
                match msg {
                    Message::Text(text) => {
                        let value: Value = match serde_json::from_str(&text) { Ok(v) => v, Err(e) => { error(&tx,None,None,"bad_frame",bad_frame_message(None,Some(&e))); continue; } };
                        // The relay attach carries a secret: answered here from the raw frame (credential
                        // first, then version), never through the command path or its cache.
                        if value.get("type").and_then(Value::as_str) == Some("desktop_screen_attach") {
                            if phone.is_some() {
                                phone::deny_raw_frame(&tx, &value);
                            } else {
                                relay_attach(&app, &tx, &value, &mut relay_seq);
                            }
                            continue;
                        }
                        let req_id = value.get("reqId").and_then(Value::as_str).map(str::to_owned);
                        let frame: ClientFrame = match serde_json::from_value(value.clone()) { Ok(f) => f, Err(_) => {
                            if let Some(req_id) = overlong_worktree_path(&value) {
                                send(&tx, HostFrame::command_err(req_id, crate::api::command_error(crate::api::Reason::InvalidRequest, "worktree path is too long")));
                            } else {
                                error(&tx,None,None,"bad_frame",bad_frame_message(Some(&value),None));
                            }
                            continue;
                        } };
                        if phone.is_some() && !phone::phone_frame_allowed(&frame) {
                            let sub_id = value.get("subId").and_then(Value::as_str).map(str::to_owned);
                            phone::deny_frame(&tx, &frame, req_id, sub_id);
                            continue;
                        }
                        // Terminal frames (lane P3-T) and workspace frames (lane P3-F) are served by their
                        // modules, outside the command lock.
                        let frame = { let mut spawn_sub = |sub_id: String, handle: JoinHandle<()>, live: Option<Arc<AtomicBool>>| { subs.insert(sub_id,Sub::new(handle,None,live)); };
                            let Some(frame) = crate::terminal::ws::handle(frame, &app.host, &terminal_ctrl_tx, &mut terminal_conn, &mut spawn_sub) else { continue };
                            match crate::files::ws::handle(frame, &app.host, &terminal_ctrl_tx, &mut files_conn, &mut spawn_sub) { Some(frame) => frame, None => continue } };
                        // list_refs (lane R-REF) is a git read: answered by the vcs_refs module, outside the command lock.
                        let frame = match crate::vcs_refs::take_frame(frame) {
                            Ok((req_id, request)) => { let tx=tx.clone(); tokio::spawn(async move { send(&tx, crate::vcs_refs::reply(req_id, request).await) }); continue; }
                            Err(frame) => frame,
                        };
                        // search_threads (P5-S) is an index read: answered by the search module, outside the command lock.
                        let frame = match crate::search::ws::take_frame(frame) {
                            Ok(taken) => {
                                let Some(admitted) = search_gate.admit() else { send(&tx, crate::search::ws::busy(taken.req_id)); continue; };
                                let (tx, host) = (tx.clone(), app.host.clone());
                                tokio::spawn(async move {
                                    if let Some(_slot) = admitted.slot().await { send(&tx, crate::search::ws::serve(&*host, taken).await) }
                                });
                                continue;
                            }
                            Err(frame) => frame,
                        };
                        // Forge & Git status reads (P3-G): answered outside the command lock.
                        let frame = match crate::forge::ws::take_read_frame(frame) {
                            Ok(taken) => { let (tx, host) = (tx.clone(), app.host.clone()); tokio::spawn(async move { send(&tx, crate::forge::ws::serve_read(&*host, taken).await) }); continue; }
                            Err(frame) => frame,
                        };
                        if is_command(&frame) {
                            let Some(req_id) = req_id else { error(&tx,None,None,"bad_frame","missing reqId"); continue; };
                            let host=app.host.clone(); let tx=tx.clone();
                            // refresh_providers: before the answer, every providers subscription
                            // this connection has at that moment sends the current list from its
                            // own task (the only sender of its frames, so a list never arrives
                            // after a newer one), so the client has it when the answer arrives.
                            let refresh = matches!(frame, ClientFrame::RefreshProviders { .. }).then(|| providers_subs.clone());
                            let conn_alive = conn_alive.clone();
                            tokio::spawn(async move { match host.command_from_connection(conn_id, conn_alive, frame).await {
                                Ok(value) => {
                                    if let Some(subs) = refresh { flush_providers(&subs).await; }
                                    send(&tx,HostFrame::command_ok(req_id,value))
                                }
                                Err(e) => send(&tx,HostFrame::command_err(req_id,e)) } });
                            continue;
                        }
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
                            ClientFrame::ScreenTabEvent { thread_key, tab_ref, kind, reset, .. } => {
                                match (app.host.screen_relay(), relay_seq) {
                                    (Some(relay), Some(seq)) => { relay.event(seq, &thread_key, &tab_ref, &kind, reset.as_ref()); }
                                    _ => error(&tx,None,None,"not_authorized","this connection is not the attached screen relay"),
                                }
                            }
                            ClientFrame::SubscribeCards { include_remote, sub_id, after } => {
                                subs.remove(&sub_id);
                                let host=app.host.clone(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let remote=(include_remote==Some(true)).then_some(app.options.first_remote_wait);
                                if let Some(trigger) = app.host.overflow_trigger() { trigger.register(&tx); }
                                let handle=tokio::spawn(async move { cards(host,tx,id,after,remote).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                            }
                            ClientFrame::SubscribeThread { sub_id, thread_id, after } => {
                                subs.remove(&sub_id);
                                let host=app.host.clone(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let (resync_tx,resync_rx)=mpsc::unbounded_channel(); let coalesce=Coalesce{every:app.options.coalesce,bytes:app.options.coalesce_bytes};
                                let handle=tokio::spawn(async move { thread(host,tx,id,thread_id,after,resync_rx,coalesce).await }); subs.insert(sub_id,Sub::new(handle,Some(resync_tx),live));
                            }
                            ClientFrame::Unsubscribe { sub_id } => { providers_subs.lock().expect("providers subs").remove(&sub_id); subs.remove(&sub_id); }
                            ClientFrame::ResyncItem { sub_id, item_id } => { if let Some(sender)=subs.get(&sub_id).and_then(|s| s.resync.as_ref()) { let _=sender.send(item_id); } }
                            ClientFrame::ReadPage { req_id, thread_id, before, limit } => {
                                if limit > 500 || limit == 0 { error(&tx,None,Some(req_id),"bad_frame","limit must be between 1 and 500"); continue; }
                                let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                                    let id=thread_id.clone(); let result=tokio::task::spawn_blocking(move || store.read_page(&id,before,limit as usize)).await;
                                    // A page the client asked for is a burst (its unread rest does not
                                    // count against the subscriptions' live frames) only when the queue
                                    // had room for one, as for the other bursts: burst_done moves the
                                    // watermark every subscription shares, so a client asking for pages
                                    // without reading would otherwise free a full cap each time.
                                    match result { Ok(Ok((lines,has_more))) => { let room=tx.has_burst_room(); send(&tx,HostFrame::Page { machine: None,req_id,thread_id,lines,has_more}); if room { tx.burst_done(); } } Ok(Err(e)) => error(&tx,None,Some(req_id),"store_error",e), Err(e) => error(&tx,None,Some(req_id),"store_error",e) }
                                });
                            }
                            ClientFrame::Pong { .. } => {}
                            // Changes tab lists and patches (lane P3-D): read-only, outside the command lock.
                            ClientFrame::VcsDiff { req_id, thread_id, scope, run_id, ignore_whitespace, base_ref } => {
                                let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no diffs"); continue; };
                                let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); continue; };
                                let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                                    let answer = crate::checkpoint::serve_diff(store.as_ref(),&svc,&thread_id,&scope,run_id.as_ref(),ignore_whitespace.unwrap_or(true),base_ref.as_ref().map(|b| b.as_str())).await;
                                    tx.wait_drained().await;
                                    match answer { Some(diff) => send(&tx,HostFrame::VcsDiff { machine: None,req_id,thread_id,diff}), None => error(&tx,None,Some(req_id),"thread_not_found","no such thread") }
                                    drop(slot);
                                });
                            }
                            ClientFrame::VcsPatch { req_id, thread_id, from, to, paths, ignore_whitespace } => {
                                let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no diffs"); continue; };
                                let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); continue; };
                                let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                                    let answer = crate::checkpoint::serve_patch(store.as_ref(),&svc,&thread_id,&from,&to,&paths,ignore_whitespace.unwrap_or(true)).await;
                                    tx.wait_drained().await;
                                    match answer { Ok(patch) => send(&tx,HostFrame::VcsPatch { machine: None,req_id,thread_id,patch}), Err((code,message)) => error(&tx,None,Some(req_id),code,message) }
                                    drop(slot);
                                });
                            }
                            ClientFrame::SubscribeProviders { sub_id } => {
                                subs.remove(&sub_id);
                                let (flush_tx, flush_rx) = mpsc::unbounded_channel();
                                providers_subs.lock().expect("providers subs").insert(sub_id.clone(), flush_tx);
                                let rx=app.host.watch_providers(); let handoff=app.host.provider_handoff(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone();
                                let handle=tokio::spawn(async move { providers(rx,tx,id,flush_rx,handoff).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                            }
                            ClientFrame::SubscribeInbox { sub_id, accept_parts } => {
                                subs.remove(&sub_id);
                                match app.host.watch_inbox() {
                                    Some(rx) => {
                                        let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let accept = accept_parts == Some(true); let wires=app.inbox_wires.clone();
                                        let handle=tokio::spawn(async move { inbox(rx,tx,id,accept,wires).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeAttention { sub_id, after_sequence } => {
                                subs.remove(&sub_id);
                                match app.host.watch_attention() {
                                    Some(rx) => { let host=app.host.clone(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let handle=tokio::spawn(async move { attention(host,rx,tx,id,after_sequence).await }); subs.insert(sub_id,Sub::new(handle,None,live)); }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeProjects { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_projects() {
                                    Ok(rx) => {
                                        let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { projects(rx,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    Err(reason) => error(&tx,Some(sub_id),None,"not_available",reason),
                                }
                            }
                            ClientFrame::SubscribeSettings { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_settings() {
                                    Some(rx) => { let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone(); let handle=tokio::spawn(async move { settings_feed(rx,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live)); }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeUsage { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_usage() {
                                    Some(rx) => {
                                        let tx = tx.tagged();
                                        let live = tx.live.clone();
                                        let id = sub_id.clone();
                                        let handle = tokio::spawn(async move { usage_feed(rx, tx, id).await });
                                        subs.insert(sub_id, Sub::new(handle, None, live));
                                    }
                                    None => error(&tx, Some(sub_id), None, "not_available", "usage ledger is not available on this host"),
                                }
                            }
                            ClientFrame::QueryUsage { req_id, refresh } => {
                                let host = app.host.clone();
                                let tx = tx.clone();
                                let refresh = refresh.unwrap_or(false);
                                tokio::spawn(async move {
                                    match host.query_usage(refresh).await {
                                        Some(snapshot) => {
                                            send(
                                                &tx,
                                                HostFrame::command_ok(
                                                    req_id,
                                                    goat2_contracts::CommandValue {
                                                        usage_ledger: Some(Box::new(snapshot)),
                                                        ..goat2_contracts::CommandValue::default()
                                                    },
                                                ),
                                            );
                                        }
                                        None => {
                                            send(
                                                &tx,
                                                HostFrame::command_err(
                                                    req_id,
                                                    crate::api::command_error(
                                                        crate::api::Reason::NotAvailable,
                                                        "usage ledger is not available on this host",
                                                    ),
                                                ),
                                            );
                                        }
                                    }
                                });
                            }
                            ClientFrame::SubscribeFleet { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_host_status() {
                                    Some(rx) => {
                                        let host=app.host.clone(); let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { fleet(host,rx,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeFleetSummary { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_host_status() {
                                    Some(rx) => {
                                        let host=app.host.clone(); let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { fleet_summary(host,rx,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeHostStatus { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_host_status() {
                                    Some(rx) => {
                                        let host=app.host.clone(); let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { host_status(host,rx,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeStorageCleanup { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_storage_cleanup() {
                                    Some(rx) => {
                                        let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { storage_cleanup_feed(rx,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","storage cleanup is not available on this host yet"),
                                }
                            }
                            ClientFrame::SubscribeMemory { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_memory_status() {
                                    Some(rx) => {
                                        let tx = tx.tagged();
                                        let live = tx.live.clone();
                                        let id = sub_id.clone();
                                        let handle = tokio::spawn(async move {
                                            crate::memory::commands::serve_memory_subscription(
                                                rx,
                                                id,
                                                move |frame| {
                                                    send(&tx, frame);
                                                    true
                                                },
                                            )
                                            .await
                                        });
                                        subs.insert(sub_id, Sub::new(handle, None, live));
                                    }
                                    None => error(&tx, Some(sub_id), None, "not_available", "memory is not available on this host"),
                                }
                            }
                            // R-D phones: the feed exists once this host serves phones (slices 3-4)
                            ClientFrame::SubscribePhones { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.phones() {
                                    Some(phones) => {
                                        let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { phones_feed(phones,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            // P3-G pull request surface lease + check/detail polling subscription.
                            ClientFrame::SubscribePullRequest {
                                sub_id,
                                cwd,
                                pull_request,
                                thread_id,
                            } => {
                                subs.remove(&sub_id);
                                match app.host.forge() {
                                    Some(forge) => {
                                        let host = app.host.clone();
                                        let tx = tx.tagged();
                                        let live = tx.live.clone();
                                        let id = sub_id.clone();
                                        let cwd_path = std::path::PathBuf::from(cwd.as_str());
                                        let handle = tokio::spawn(async move {
                                            crate::forge::ws::serve_pull_request_subscription(
                                                host,
                                                forge,
                                                id,
                                                cwd_path,
                                                pull_request,
                                                thread_id,
                                                move |frame| send(&tx, frame),
                                            )
                                            .await
                                        });
                                        subs.insert(sub_id, Sub::new(handle, None, live));
                                    }
                                    None => error(&tx, Some(sub_id), None, "not_available", "forge is not available on this host"),
                                }
                            }
                            _ => error(&tx,None,None,"bad_frame","unsupported frame"),
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            _ = async { if let Some(pause) = &app.pause { pause.resumed_or_tick().await } }, if held => {
                if let Some(pause) = &app.pause { pause.note_side(terminal_rx.len() + terminal_ctrl_rx.len()); }
            }
            out = rx.recv(), if !held => {
                let Some(out)=out else { break };
                // Not a frame (never counted in the queue): every frame before it is written.
                if out.is(AFTER_CARDS_SENT) { if !out.retired() { app.host.cards_caught_up(); } continue; }
                let len=out.len();
                // An ended subscription's frame is not written; the client never asked for it.
                if out.retired() { tx.queued.fetch_sub(len, Ordering::SeqCst); tx.sent.fetch_add(len as u64, Ordering::SeqCst); continue; } let text = match out.body {
                    // A relay request whose gate refuses is dropped unsent (its cell already ended it).
                    Body::Relay { mut frame, gate, .. } => {
                        let admitted = gate.admit(&mut frame).and_then(|deadline| serde_json::to_string(&frame).ok().map(|text| (text, deadline)));
                        match admitted { Some((text, deadline)) => (text, Some(deadline)), None => { tx.queued.fetch_sub(len, Ordering::SeqCst); tx.sent.fetch_add(len as u64, Ordering::SeqCst); continue; } }
                    }
                    body => (Outgoing { body, live: None }.into_text(), None),
                };
                let (text, relay_deadline) = text;
                // A relay request's write ends by its deadline: one still unwritten then drops the
                // connection rather than reach the desktop after the cell gave up.
                let sent = match relay_deadline {
                    // Expiry wins every poll (biased): a write that becomes ready after the
                    // deadline is abandoned with the connection, never completed late.
                    Some(deadline) => tokio::select! { biased;
                        _ = tokio::time::sleep_until(deadline) => Err(()),
                        sent = sink.send(Message::Text(text.into())) => sent.map_err(|_| ()),
                    },
                    None => sink.send(Message::Text(text.into())).await.map_err(|_| ()),
                };
                tx.queued.fetch_sub(len, Ordering::SeqCst); tx.sent.fetch_add(len as u64, Ordering::SeqCst); if sent.is_err() { break; }
            }
            // An ended subscription's terminal output or workspace frame is not written ([Sub]).
            Some((value, live)) = terminal_rx.recv(), if !held => { if !retired(&live) && sink.send(Message::Text(within_frame_cap(value.to_string()).into())).await.is_err() { break; } }
            Some((value, live)) = terminal_ctrl_rx.recv(), if !held => { if !retired(&live) && sink.send(Message::Text(within_frame_cap(value.to_string()).into())).await.is_err() { break; } }
            () = async {
                if let Some(p) = phone.as_mut() {
                    p.wait_closed().await;
                }
            }, if phone.is_some() => {
                break;
            }
            _ = timer.tick() => {
                let silence=last_seen.elapsed().saturating_sub(Duration::from_millis(app.host.stalled_ms_since(last_seen)));
                if silence >= app.options.ping_interval.saturating_mul(3) { break; }
                send(&tx,HostFrame::Ping {at:util::now_rfc3339()});
            }
        }
    }
    // Every subscription's task stops with the connection ([Sub]).
    drop(subs);
    if let (Some(seq), Some(relay)) = (relay_seq, app.host.screen_relay()) {
        relay.detach(seq);
    }
    if phone.is_some() {
        let _ = tokio::time::timeout(Duration::from_secs(1), sink.close()).await;
    }
}

/// desktop_screen_attach: credential, then version, then the whole frame; on success this
/// connection becomes the host's one desktop tab relay (replacing an older one). The answer is a
/// command_result for reqId; the frame itself is never echoed, logged or cached.
fn relay_attach(app: &App, tx: &Tx, value: &Value, relay_seq: &mut Option<u64>) {
    let Some(req_id) = value
        .get("reqId")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty() && r.encode_utf16().count() <= 256)
        .map(str::to_owned)
    else {
        error(
            tx,
            None,
            None,
            "bad_frame",
            "not a valid desktop_screen_attach frame",
        );
        return;
    };
    let refuse = |code, reason: &str, message: &str| {
        send(
            tx,
            HostFrame::command_err(
                req_id.clone(),
                goat2_contracts::CommandError {
                    code,
                    reason: reason.into(),
                    message: message.into(),
                    retryable: false,
                    details: None,
                },
            ),
        )
    };
    let Some(relay) = app.host.screen_relay() else {
        refuse(
            goat2_contracts::AgentSurfaceErrorCode::Unavailable,
            "not_available",
            "this host takes no desktop screen relay",
        );
        return;
    };
    if let Err(refusal) = relay.check_attach(value) {
        let (code, message) = match refusal {
            crate::screen::relay::AttachRefusal::Disabled => (
                goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                "the desktop screen relay is not switched on for this host",
            ),
            crate::screen::relay::AttachRefusal::NotAuthorized => (
                goat2_contracts::AgentSurfaceErrorCode::PermissionDenied,
                "the relay credential is missing or wrong",
            ),
            crate::screen::relay::AttachRefusal::VersionUnsupported => (
                goat2_contracts::AgentSurfaceErrorCode::FailedPrecondition,
                "this host speaks screen relay version 2 only",
            ),
        };
        refuse(code, refusal.reason(), message);
        return;
    }
    let Ok(ClientFrame::DesktopScreenAttach {
        epoch,
        capabilities,
        ..
    }) = serde_json::from_value::<ClientFrame>(value.clone())
    else {
        error(
            tx,
            None,
            Some(req_id),
            "bad_frame",
            "not a valid desktop_screen_attach frame",
        );
        return;
    };
    let sink_tx = tx.clone();
    let sink: crate::screen::relay::RelaySink = Arc::new(move |frame, gate| {
        if sink_tx.inner.is_closed() {
            return false;
        }
        let Ok(text) = serde_json::to_string(&frame) else {
            return false;
        };
        // Request frames are small (url <= 8192); one over the cap is not queued at all.
        if text.len() > limits::HOST_FRAME_MAX_BYTES {
            return false;
        }
        enqueue(
            &sink_tx,
            Outgoing {
                // budgetMs is stamped at write time (up to 10 digits).
                body: Body::Relay {
                    frame: Box::new(frame),
                    len: text.len() + 10,
                    gate,
                },
                live: None,
            },
        );
        !sink_tx.inner.is_closed()
    });
    if let Some(old) = relay_seq.take() {
        relay.detach(old);
    }
    // The answer is queued before the attachment is published, so the desktop always reads it
    // before any request (review r1 P2 on df50d014).
    send(tx, HostFrame::command_ok(req_id, Default::default()));
    // C5-44: a guide is only ever sent to an attachment that listed "permission_guide".
    let guide = capabilities.is_some_and(|c| {
        c.as_slice()
            .iter()
            .any(|cap| cap == crate::screen::relay::PERMISSION_GUIDE_CAPABILITY)
    });
    *relay_seq = Some(relay.attach_with(epoch, sink, guide));
}
