//! Inbound Slack messages into bot threads, transport events, and bot notifications back out.

use super::{SlackBridgeEvent as Sbe, agent as ag, *};
use crate::bot::untrusted::frame_channel_inbound;
use crate::channels::attachments::{HostAttachmentStageSink, staging_dir_for_host};
use crate::core::actor::InputAck;
use crate::core::commands::{AgentSendError as SendErr, ask_answered, send_with_agent_attachments};
use goat2_contracts::{AppEventProvider, ChatAttachment, limits::BLOB_THRESHOLD_BYTES as CAP};
use goat2_host_channels::app_event_sink::AppEventEnvelope;
use goat2_host_channels::slack::tools::SlackToolIo;
use goat2_host_channels::slack_agent::live::SlackMessage;
pub(crate) use goat2_host_channels::slack_bridge::conversation_of;
use goat2_host_channels::slack_bridge::inbound_event;
use goat2_host_channels::unified_runtime::AcceptedInbound;
use goat2_host_channels::{slack_attachments_extract as ext, slack_oauth as oauth};
use tokio::sync::broadcast::error::RecvError;
use tokio::task::spawn_blocking as bg;

type Rt = Arc<SlackRuntime>;
type Ev = SlackInboundEvent;
type Acc = AcceptedSlackInput;
type Rx = mpsc::UnboundedReceiver<Sbe>;
type Inb = ext::SlackInboundAttachments;
type Res<T = ()> = Result<T, String>;
type OptTid = Res<Option<(ThreadId, bool)>>;

fn red(rt: &Rt, cid: &str, e: impl ToString) -> String {
    rt.manager.redact_error(cid, &e.to_string())
}
async fn sb<T: Send + 'static, E: ToString + Send + 'static>(
    f: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Res<T> {
    let r = bg(f).await.map_err(|e| e.to_string())?;
    r.map_err(|e| e.to_string())
}

pub(super) async fn event_loop(host: Host, rt: Rt, mut rx: Rx) {
    while let Some(ev) = rx.recv().await {
        let (h, r) = (host.clone(), rt.clone());
        match ev {
            Sbe::Inbound {
                connection_id: c,
                handoff_id: id,
                envelope: e,
            } => {
                rt.spawn_owned(async move {
                    let ans = handle_inbound(&h, &r, &c, &e).await;
                    let b = json!({ "handoffId": id, "ok": ans.is_ok(), "reason": ans.err() });
                    let req = r.slot.request("slack/inbound_result", b, REQUEST_TIMEOUT);
                    let _ = req.await;
                });
            }
            Sbe::Sidecar {
                connection_id: c,
                event: e,
            } => {
                rt.manager.note_sidecar_status(&c, &e);
                rt.spawn_owned(async move { sidecar_event(&h, &r, &c, &e).await });
            }
            Sbe::Exited { reason } => helper_exited(&h, &r, &reason).await,
        }
    }
}

async fn helper_exited(host: &Host, rt: &Rt, reason: &str) {
    rt.slot.forget().await;
    let _ops = rt.bridge_ops.lock().await;
    for cid in rt.running() {
        let rem = rt
            .bridges
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&cid);
        rt.retire(rem.into_iter().flat_map(|b| b.tasks));
        let (m, id, w) = (rt.manager.clone(), cid.clone(), reason.to_owned());
        let f =
            blocking(move || m.record_error_status(&id, SlackConnectionStatus::Reconnecting, &w));
        let _ = f.await;
        super::schedule_restart(host, rt, &cid);
    }
}

async fn sidecar_event(h: &Host, rt: &Rt, cid: &str, ev: &Value) {
    use ext::SlackSidecarDirective as Dir;
    match ext::classify_sidecar_event(ev) {
        Dir::AgentSessionStopped => ag::agent_session_stopped(h, rt, cid, ev).await,
        Dir::SurfaceOpened => ag::surface_opened(rt, cid, ev).await,
        Dir::Interaction => ag::interaction(h, rt, cid, ev).await,
        Dir::LeaseLost(lost) => super::lease_lost(h, rt, cid, lost, "lease_conflict").await,
        Dir::FatalError(err) => {
            stop_bridge(rt, cid, &err).await;
            let (m, holder, id) = (rt.manager.clone(), rt.holder.clone(), cid.to_owned());
            let _ = blocking(move || {
                m.stop_connection(&id, &holder, now_ms())?;
                m.record_error_status(&id, SlackConnectionStatus::Error, &err)
            })
            .await;
        }
        Dir::Ignore => {}
    }
}

pub(crate) async fn handle_inbound(h: &Host, rt: &Rt, cid: &str, env: &Value) -> Res {
    let ev = inbound_event(&rt.holder, cid, env)?;
    if let Some(kind) = env.get("appEventKind") {
        let kind = kind
            .as_str()
            .ok_or("the Slack envelope appEventKind is not a string")?;
        return handle_app_event(rt, cid, &ev, env, kind).await;
    }
    let key = format!("{}:{}:{}", ev.team_id, ev.channel_id, ev.message_ts);
    let (m, adm) = (rt.manager.clone(), ev.clone());
    let f = blocking(move || m.admit_event(adm, now_ms()));
    let out = f.await.map_err(|e| red(rt, cid, e))?;
    if let SlackIngestOutcome::Accepted(acc) = out {
        // Beside the message, which does not wait: a later one can show the names this learns.
        let (slot, lease_seq) = (rt.slot.clone(), ev.lease_seq);
        rt.spawn_owned(goat2_host_channels::slack::learn_names(
            rt.manager.clone(),
            ev.clone(),
            move || Some((slot as Arc<dyn SlackToolIo>, lease_seq)),
        ));
        // Auth-before-download: extract attachment metadata ONLY after sender admission passes.
        let a = ext::extract_slack_attachments(env);
        return deliver(h, rt, cid, (&ev, env), *acc, &key, a).await;
    }
    if matches!(out, SlackIngestOutcome::RejectedStaleLease { .. }) {
        return Err("stale Slack lease".into());
    }
    if let Some((addr, txt)) = oauth::inbound_auth_notice(&out, &ev, &rt.agent, cid) {
        let res = notice(rt, cid, ev.lease_seq, &key, addr, txt).await;
        if res.is_err() {
            oauth::clear_inbound_auth_notice_cooldown(&out, &ev, &rt.agent, cid);
        }
        return res;
    }
    Ok(())
}

async fn handle_app_event(rt: &Rt, cid: &str, ev: &Ev, env: &Value, kind: &str) -> Res {
    let (m, event) = (rt.manager.clone(), ev.clone());
    let allowed = blocking(move || m.authorize_app_event(&event, now_ms()))
        .await
        .map_err(|e| red(rt, cid, e))?;
    if !allowed {
        return Ok(());
    }
    let event = match kind {
        "message" => message_app_event(cid, ev, env)?,
        "reaction_added" => reaction_app_event(cid, ev, env)?,
        _ => return Err(format!("unknown Slack app event kind: {kind}")),
    };
    offer_app_event(rt, cid, event)
}

fn required_field<'a>(env: &'a Value, field: &str) -> Res<&'a str> {
    env.get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("the Slack app event has no {field}"))
}

fn message_app_event(cid: &str, ev: &Ev, env: &Value) -> Res<AppEventEnvelope> {
    let conversation_key = env
        .get("dedup")
        .and_then(|dedup| dedup.get("conversationKey"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| conversation_of(ev).0);
    let event_type = if env.get("surface").and_then(Value::as_str) == Some("mention") {
        "app_mention"
    } else if ev.is_direct_message {
        "message.direct"
    } else {
        "message"
    };
    Ok(AppEventEnvelope {
        provider: AppEventProvider::Slack,
        connection_id: cid.to_owned(),
        account_id: None,
        event_type: event_type.into(),
        channel_id: Some(ev.channel_id.clone()),
        conversation_key: Some(conversation_key),
        sender_id: Some(ev.user_id.clone()),
        dedup_key: format!("slack:{}:{}:{}", ev.team_id, ev.channel_id, ev.message_ts),
        text: ev.text.clone(),
        payload: json!({
            "teamId": ev.team_id,
            "channelId": ev.channel_id,
            "ts": ev.message_ts,
            "threadTs": ev.thread_ts,
            "senderId": ev.user_id,
            "text": ev.text,
            "isDirect": ev.is_direct_message,
        }),
        ingress_signature_verified: true,
        received_at_ms: i64::try_from(now_ms()).unwrap_or(i64::MAX),
    })
}

fn reaction_app_event(cid: &str, ev: &Ev, env: &Value) -> Res<AppEventEnvelope> {
    let reaction = required_field(env, "reaction")?;
    let item_channel = required_field(env, "itemChannel")?;
    let item_ts = required_field(env, "itemTs")?;
    if item_channel != ev.channel_id || item_ts != ev.message_ts {
        return Err("the Slack reaction item does not match its dedup metadata".into());
    }
    Ok(AppEventEnvelope {
        provider: AppEventProvider::Slack,
        connection_id: cid.to_owned(),
        account_id: None,
        event_type: "reaction_added".into(),
        channel_id: Some(item_channel.to_owned()),
        conversation_key: Some(format!("{}:{}:{}", ev.team_id, item_channel, item_ts)),
        sender_id: Some(ev.user_id.clone()),
        dedup_key: format!(
            "slack:{}:reaction:{}:{}:{}:{}",
            ev.team_id, item_channel, item_ts, ev.user_id, reaction
        ),
        text: format!(":{reaction}:"),
        payload: json!({
            "reaction": reaction,
            "itemChannel": item_channel,
            "itemTs": item_ts,
            "user": ev.user_id,
        }),
        ingress_signature_verified: true,
        received_at_ms: i64::try_from(now_ms()).unwrap_or(i64::MAX),
    })
}

fn offer_app_event(rt: &Rt, cid: &str, event: AppEventEnvelope) -> Res {
    rt.manager
        .app_event_sink_slot()
        .offer(event)
        .map(|_| ())
        .map_err(|e| red(rt, cid, e))
}

async fn notice(rt: &Rt, cid: &str, seq: u64, k: &str, a: ReplyAddress, t: &str) -> Res {
    let (m, h, id) = (rt.manager.clone(), rt.holder.clone(), cid.to_owned());
    let (nk, tx) = (format!("notice:{k}"), t.to_owned());
    let f = blocking(move || m.enqueue_reply(&id, &h, seq, nk, a, tx, now_ms()));
    f.await.map_err(|e| red(rt, cid, e))?;
    rt.flush.notify_one();
    Ok(())
}

type Meta<'a> = (&'a str, &'a str, bool);
type Ba = (String, Vec<ChatAttachment>);

/// Sends one admitted message. `Ok(true)`: the input was accepted; `Ok(false)`: refused by the
/// conversation's runtime ceiling (the sender was told), so no app event follows.
async fn go(h: &Host, rt: &Rt, tid: &ThreadId, m: Meta<'_>, ea: (&Ev, &Acc), ba: Ba) -> Res<bool> {
    const DENY: &str = "This conversation runs with more access than your Slack account allows, so I did not pass your message on.";
    let ((cid, mk, created), (ev, acc), (text, atts)) = (m, ea, ba);
    let addr = conversation_of(ev).1;
    let target = oauth::slack_agent_target(cid, ev, &addr);
    rt.agent.note_inbound(tid.as_str(), target.clone());
    let since_ms = now_ms();
    let key = format!("slack:{cid}:{mk}");
    let ceil = acc.effective_runtime_mode.clone();
    let mk_in = |text, attachments| NewInput {
        caller_run: None,
        from: acc.input_source.clone(),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text,
        attachments,
        context_records: Vec::new(),
        mode: None,
        client_request_id: key.clone(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    // Before the Hub receipt, which on a bot's thread waits for the whole turn.
    let answered = |ack: &InputAck| {
        let accepted = AcceptedInbound {
            thread: tid,
            repeated: ack.repeated,
            running: h.runtime_of(tid).is_some_and(|r| r.busy),
        };
        let message = SlackMessage {
            thread: tid,
            target: target.clone(),
            text: &ev.text,
            linked: acc.linked,
            since_ms,
            created,
        };
        super::live(h, rt).follow_accepted(accepted, message);
    };
    let send = |inp: NewInput| {
        let make = |tx| Msg::InputWithCeiling(inp, ceil.clone(), tx);
        ask_answered(h, tid, make, answered)
    };
    let res = if atts.is_empty() {
        let f = send(mk_in(text, Vec::new()));
        f.await.map_err(SendErr::Refused)
    } else {
        let f = send_with_agent_attachments(h, tid, atts, &key, |x| send(mk_in(text.clone(), x)));
        let mut r = f.await;
        if let Err(SendErr::Resolve(err)) = r {
            let body = ext::staged_failure_notice(text, &err.message, CAP);
            let f2 = send(mk_in(body, Vec::new()));
            r = f2.await.map_err(SendErr::Refused);
        }
        r
    };
    match res {
        Ok(_) => Ok(true),
        Err(SendErr::Refused(r)) if r.code == Reason::NotAllowed => {
            notice(rt, cid, ev.lease_seq, mk, addr, DENY)
                .await
                .map(|()| false)
        }
        Err(SendErr::Refused(r)) => Err(r.message),
        Err(SendErr::Resolve(e)) => Err(e.message),
    }
}

async fn deliver(
    h: &Host,
    rt: &Rt,
    cid: &str,
    incoming: (&Ev, &Value),
    acc: Acc,
    key: &str,
    inb: Inb,
) -> Res {
    let (ev, env) = incoming;
    const UNAVAIL: &str = "The GOAT bot for this channel is not available.";
    let addr = conversation_of(ev).1;
    // The connector retains credentials and deduplication keys. A transferred
    // conversation is routed before rejecting its archived local profile.
    if h.control_plane().is_auto() {
        let (conversation_key, _) = oauth::slack_conversation_key_and_address(ev, acc.linked);
        let (st, c, k) = (
            rt.conversations.clone(),
            cid.to_owned(),
            conversation_key.clone(),
        );
        if let Some(conv) = sb(move || st.by_key(&c, &k)).await? {
            let message = goat2_host_channels::unified_runtime::UnifiedInboundMessage {
                platform: goat2_contracts::ChannelPlatform::Slack,
                connection_id: cid.to_owned(),
                conversation_key,
                existing_thread_id: Some(conv.thread_id.clone()),
                suggested_thread_id: conv.thread_id,
                input_source: acc.input_source.clone(),
                sender_id: ev.user_id.clone(),
                linked: acc.linked,
                text: ext::append_failure_notices(acc.text.clone(), &inb.pre_rejected, CAP),
                effective_runtime_mode: acc.effective_runtime_mode.clone(),
                target_bot_id: acc.bound_bot_id.clone(),
                client_request_id: format!("slack:{cid}:{key}"),
                attachments: inb.refs.clone(),
                auth_header_value: None,
            };
            if h.bot_channels()
                .ok_or("connector unavailable")?
                .supervisor()
                .route_inbound(&message)
                .await?
                .is_some()
            {
                return commit(rt, cid, Some((ev, env)), &acc).await;
            }
        }
    }
    let Some((tid, created)) = conv_tid(h, rt, cid, ev, &acc).await? else {
        notice(rt, cid, ev.lease_seq, key, addr, UNAVAIL).await?;
        return commit(rt, cid, Some((ev, env)), &acc).await;
    };
    let framed = frame_channel_inbound("slack", &ev.user_id, acc.linked, &acc.text);
    if inb.refs.is_empty() {
        let txt = ext::append_failure_notices(framed, &inb.pre_rejected, CAP);
        let delivered = go(h, rt, &tid, (cid, key, created), (ev, &acc), (txt, vec![])).await?;
        return commit(rt, cid, delivered.then_some((ev, env)), &acc).await;
    }
    let (m, id) = (rt.manager.clone(), cid.to_owned());
    let cred = blocking(move || Ok::<_, SlackManagerError>(m.socket_credentials(&id).ok()));
    let tok = cred.await.ok().flatten().map(|c| c.bot_token);
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let (h2, r2, ev2, acc2) = (h.clone(), rt.clone(), ev.clone(), acc.clone());
    let (cid2, mk) = (cid.to_owned(), key.to_owned());
    if !rt.spawn_owned(async move {
        if rx.await.is_err() { return; }
        let (dir, scope) = (staging_dir_for_host(&h2), format!("slack:{cid2}:{mk}"));
        let sink = HostAttachmentStageSink::new(h2.clone(), tid.clone(), scope);
        let ba = ext::download_slack_attachments_with_text(inb, tok.as_deref(), &dir, &sink, framed, CAP).await;
        // The app event was stored before the ACK; only the chat delivery happens here.
        if let Err(e) = go(&h2, &r2, &tid, (&cid2, &mk, created), (&ev2, &acc2), ba).await {
            tracing::warn!(connection_id = %cid2, thread_id = %tid, error = %red(&r2, &cid2, e), "Slack inbound with attachments failed after ACK");
        }
    }) { return Err("Slack runtime is closing".into()); }
    // The app event does not depend on the attachments: it is stored before the ACK, so a
    // retryable failure is redelivered by Slack (Fleet Hub decision 2a).
    commit(rt, cid, Some((ev, env)), &acc).await?;
    let _ = tx.send(());
    Ok(())
}

/// Offers the app event (when given) and then records the chat deduplication keys. A retryable
/// app event failure returns before the keys are recorded, so Slack redelivers the message.
async fn commit(rt: &Rt, cid: &str, app_event: Option<(&Ev, &Value)>, acc: &Acc) -> Res {
    if let Some((ev, env)) = app_event {
        offer_app_event(rt, cid, message_app_event(cid, ev, env)?)?;
    }
    let (m, keys) = (rt.manager.clone(), acc.dedup_keys.clone());
    blocking(move || m.commit_admitted(&keys, now_ms()))
        .await
        .map_err(|e| red(rt, cid, e))
}

async fn conv_tid(h: &Host, rt: &Rt, cid: &str, ev: &Ev, acc: &Acc) -> OptTid {
    let (key, addr) = oauth::slack_conversation_key_and_address(ev, acc.linked);
    let (st, c, k) = (rt.conversations.clone(), cid.to_owned(), key.clone());
    let existing = sb(move || st.by_key(&c, &k)).await?;
    let target = match acc.bound_bot_id.as_ref() {
        Some(id) => h.roster_bot(id),
        None => h.roster_main(),
    };
    let Some(bot) = target.filter(|b| b.archived_at.is_none()) else {
        return Ok(None);
    };
    if let Some(conv) = existing {
        let tid = ThreadId::new(conv.thread_id);
        let (rd, chk) = (rt.reading_store(h.store().clone()), tid.clone());
        let f = bg(move || rd.store().card(&chk));
        let card = f.await.map_err(|e| e.to_string())?;
        let gone = |id| h.bot(&id).is_none_or(|b| b.archived_at.is_some());
        return Ok((!card.and_then(|c| c.bot_id).is_some_and(gone)).then_some((tid, false)));
    }
    let (tid, item_id, title) = oauth::build_slack_thread_spec(cid, &key, acc.linked, &ev.text);
    let (kind, bot_id) = (ThreadKind::Bot, Some(bot.bot_id.clone()));
    let parent = Some(ParentRef::escalation_only(
        bot.session_thread_id.clone(),
        item_id,
    ));
    let engine = engine_config(
        &bot.default_model_selection,
        acc.effective_runtime_mode.clone(),
        h.options().default_cwd.clone(),
    );
    let fence = h.secrets_state().memory().send_fence_read().await;
    let nt = NewThread {
        kind,
        bot_work_kind: None,
        title,
        bot_id,
        parent,
        launched_by: None,
        side_chat_of: None,
        project_id: None,
        engine,
    };
    let created = create_thread(h, Some(tid.clone()), nt);
    drop(fence);
    match created {
        Ok(_) | Err(StoreError::ThreadExists(_)) => {}
        Err(e) => return Err(e.to_string()),
    }
    let st = rt.conversations.clone();
    let rec = oauth::new_slack_conv(cid, &key, &tid, addr, now_ms());
    let stored = sb(move || st.insert_or_get(&rec)).await?;
    let b = json!({ "connectionId": cid, "conversationKeys": [key] });
    let _ = rt.slot.request("slack/track", b, REQUEST_TIMEOUT).await;
    let exact = stored.thread_id == tid.as_str();
    Ok(Some((ThreadId::new(stored.thread_id), exact)))
}

pub(super) async fn outbound_loop(h: Host, r: Rt) {
    let mut cards = h.cards_tx().subscribe();
    loop {
        match cards.recv().await {
            Ok(CardUpdate::Changed(c)) if c.kind == ThreadKind::Bot => {
                scan_thread(&h, &r, c.id.as_str()).await
            }
            Ok(_) => {}
            Err(RecvError::Lagged(_)) => scan_all(&h, &r).await,
            Err(RecvError::Closed) => return,
        }
    }
}

pub(super) async fn scan_all(host: &Host, rt: &Rt) {
    for cid in rt.running() {
        let st = rt.conversations.clone();
        let list = bg(move || st.list(&cid)).await.ok().and_then(Result::ok);
        for c in list.unwrap_or_default() {
            scan_thread(host, rt, &c.thread_id).await;
        }
    }
}

pub(crate) async fn scan_thread(h: &Host, rt: &Rt, thread_id: &str) {
    let _one = rt.outbound.lock().await;
    let (st, id) = (rt.conversations.clone(), thread_id.to_owned());
    let Ok(Ok(Some(conv))) = bg(move || st.by_thread(&id)).await else {
        return;
    };
    let Some(seq) = rt.running_lease(&conv.connection_id) else {
        return;
    };
    let tid = ThreadId::new(conv.thread_id.clone());
    if h.control_plane().is_auto() && crate::bot::output_allowed(h, &tid).await.is_err() {
        return;
    }
    let rd = rt.reading_store(h.store().clone());
    let (after, rtid) = (conv.notified_seq, tid.clone());
    let fut = bg(move || (rd.store().read_after(&rtid, after), rd.store().fold(&rtid)));
    let Ok((Ok(lines), fold)) = fut.await else {
        return;
    };
    let open = fold.map(|f| f.open_requests).unwrap_or_default();
    let card = h.store().card(&tid);
    let scan = ext::collect_slack_scan_items(&lines);
    let bid = card.as_ref().and_then(|c| c.bot_id.clone());
    let bid = bid.filter(|id| id.as_str() != MAIN_BOT);
    let bname = bid.and_then(|id| h.bot(&id)).map(|b| b.name);
    rt.agent.set_bot_name(&conv.thread_id, bname);
    if let Some(last) = lines.last().map(|l| l.seq) {
        if !scan.replies.is_empty() && rt.agent.stream_open(&conv.thread_id) {
            ag::reconcile_cards(h, rt, &conv, seq, &open, &scan.filed);
            return;
        }
        let (m, hd) = (rt.manager.clone(), rt.holder.clone());
        let (cs, sc, rep) = (rt.conversations.clone(), conv.clone(), scan.replies);
        if h.control_plane().is_auto() && crate::bot::output_still_valid(h, &tid).is_err() {
            return;
        }
        let f = blocking(move || oauth::enqueue(&m, &cs, &hd, &sc, seq, &rep, last, now_ms()));
        if let Err(err) = f.await {
            tracing::debug!(thread = %thread_id, %err, "Slack replies not queued yet");
            rt.flush.notify_one();
            return;
        }
        rt.live.outbox_read(&tid, last);
        for req_id in &scan.resolved {
            ag::request_resolved(rt, &conv.connection_id, seq, req_id.as_str());
        }
    }
    ag::reconcile_cards(h, rt, &conv, seq, &open, &scan.filed);
    rt.flush.notify_one();
}

#[cfg(test)]
mod attachment_extract_tests {
    use super::*;

    #[test]
    fn extracts_routed_attachments_raw_files_and_rejected_notices() {
        let routed = json!({
            "attachments": [{
                "id": "F1", "filename": "shot.png", "mimeType": "image/png",
                "sizeBytes": 42, "downloadUrl": "https://files.slack.com/files-pri/T1-F1/shot.png"
            }],
            "rejectedAttachments": [{
                "id": "F2", "filename": "bad.exe", "reason": "blocked_type", "detail": "Blocked attachment type"
            }]
        });
        let extracted = ext::extract_slack_attachments(&routed);
        assert_eq!(extracted.refs.len(), 1);
        assert_eq!(extracted.refs[0].channel_kind, "slack");
        assert_eq!(extracted.refs[0].external_id, "F1");
        assert_eq!(extracted.refs[0].declared_size_bytes, Some(42));
        assert_eq!(extracted.pre_rejected.len(), 1);
        assert_eq!(extracted.pre_rejected[0].filename, "bad.exe");

        let raw_files = json!({
            "files": [{
                "id": "F9", "name": "doc.pdf", "mimetype": "application/pdf", "size": 100,
                "url_private_download": "https://files.slack.com/files-pri/T1-F9/download/doc.pdf"
            }]
        });
        let from_raw = ext::extract_slack_attachments(&raw_files);
        assert_eq!(from_raw.refs.len(), 1);
        assert_eq!(from_raw.refs[0].external_id, "F9");
        assert_eq!(from_raw.refs[0].filename.as_deref(), Some("doc.pdf"));
    }
}
