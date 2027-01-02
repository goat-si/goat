//! Inbound Slack messages into bot threads, transport events, and bot notifications back out.

use super::{SlackBridgeEvent as Sbe, agent as ag, *};
use crate::bot::untrusted::frame_channel_inbound;
use crate::channels::attachments::{HostAttachmentStageSink, staging_dir_for_host};
use crate::core::actor::InputAck;
use crate::core::commands::{AgentSendError as SendErr, ask_answered, send_with_agent_attachments};
use goat2_contracts::{AppEventProvider, ChatAttachment, limits::BLOB_THRESHOLD_BYTES as CAP};
use goat2_host_channels::app_event_sink::AppEventEnvelope;
use goat2_host_channels::slack::SlackDedupKeys;
use goat2_host_channels::slack::conversations::SlackConversationError;
use goat2_host_channels::slack::tools::SlackToolIo;
use goat2_host_channels::slack_agent::Target;
use goat2_host_channels::slack_agent::live::SlackMessage;
pub(crate) use goat2_host_channels::slack_bridge::conversation_of;
use goat2_host_channels::slack_bridge::inbound_event;
use goat2_host_channels::unified_runtime::AcceptedInbound;
use goat2_host_channels::{slack_attachments_extract as ext, slack_oauth as oauth};
use std::fmt::Display;
use tokio::sync::broadcast::error::RecvError;
use tokio::task::spawn_blocking as bg;

type Rt = Arc<SlackRuntime>;
type Ev = SlackInboundEvent;
type Acc = AcceptedSlackInput;
type Rx = mpsc::UnboundedReceiver<Sbe>;
type Inb = ext::SlackInboundAttachments;
type Res<T = ()> = Result<T, String>;
type OptTid = Res<Option<(ThreadId, bool)>>;

fn red(rt: &Rt, cid: &str, e: impl Display) -> String {
    rt.manager.redact_error(cid, &e.to_string())
}
async fn sb<T: Send + 'static, E: Display + Send + 'static>(
    f: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Res<T> {
    let r = bg(f).await.map_err(|e| e.to_string())?;
    r.map_err(|e| e.to_string())
}

pub(super) async fn event_loop(host: Host, rt: Rt, mut rx: Rx) {
    while let Some(ev) = rx.recv().await {
        match ev {
            Sbe::Inbound {
                connection_id: c,
                handoff_id: id,
                envelope: e,
            } => {
                let (h, r) = (host.clone(), rt.clone());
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
                let (h, r) = (host.clone(), rt.clone());
                rt.spawn_owned(async move { sidecar_event(&h, &r, c, &e).await });
            }
            Sbe::Exited { reason } => helper_exited(&host, &rt, reason).await,
        }
    }
}

async fn helper_exited(host: &Host, rt: &Rt, reason: String) {
    rt.slot.forget().await;
    let _ops = rt.bridge_ops.lock().await;
    let running = rt.running();
    if running.is_empty() {
        return;
    }
    let reason = Arc::new(reason);
    for cid in running {
        let rem = rt
            .bridges
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&cid);
        rt.retire(rem.into_iter().flat_map(|b| b.tasks));
        let (m, w) = (rt.manager.clone(), reason.clone());
        if let Ok(cid) = bg(move || {
            let _ = m.record_error_status(&cid, SlackConnectionStatus::Reconnecting, &w);
            cid
        })
        .await
        {
            super::schedule_restart(host, rt, &cid);
        }
    }
}

async fn sidecar_event(h: &Host, rt: &Rt, cid: String, ev: &Value) {
    use ext::SlackSidecarDirective as Dir;
    match ext::classify_sidecar_event(ev) {
        Dir::AgentSessionStopped => ag::agent_session_stopped(h, rt, &cid, ev).await,
        Dir::SurfaceOpened => ag::surface_opened(rt, &cid, ev).await,
        Dir::Interaction => ag::interaction(h, rt, &cid, ev).await,
        Dir::LeaseLost(lost) => super::lease_lost(h, rt, &cid, lost, "lease_conflict").await,
        Dir::FatalError(err) => {
            stop_bridge(rt, &cid, &err).await;
            let r = rt.clone();
            let _ = blocking(move || {
                r.manager.stop_connection(&cid, &r.holder, now_ms())?;
                r.manager
                    .record_error_status(&cid, SlackConnectionStatus::Error, &err)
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
        return handle_app_event(rt, cid, ev, env, kind).await;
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
        return deliver(h, rt, cid, (ev, env), *acc, key, a).await;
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

async fn handle_app_event(rt: &Rt, cid: &str, ev: Ev, env: &Value, kind: &str) -> Res {
    let m = rt.manager.clone();
    let (ev, auth) = bg(move || {
        let res = m.authorize_app_event(&ev, now_ms());
        (ev, res)
    })
    .await
    .map_err(|_| red(rt, cid, SlackManagerError::SecretStore("slack task failed")))?;
    let allowed = auth.map_err(|e| red(rt, cid, e))?;
    if !allowed {
        return Ok(());
    }
    let event = match kind {
        "message" => message_app_event(ev, env),
        "reaction_added" => reaction_app_event(ev, env)?,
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

fn message_app_event(ev: Ev, env: &Value) -> AppEventEnvelope {
    let conversation_key = env
        .get("dedup")
        .and_then(|dedup| dedup.get("conversationKey"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| conversation_of(&ev).0);
    let event_type = if env.get("surface").and_then(Value::as_str) == Some("mention") {
        "app_mention"
    } else if ev.is_direct_message {
        "message.direct"
    } else {
        "message"
    };
    let dedup_key = format!("slack:{}:{}:{}", ev.team_id, ev.channel_id, ev.message_ts);
    let payload = json!({
        "teamId": ev.team_id,
        "channelId": ev.channel_id,
        "ts": ev.message_ts,
        "threadTs": ev.thread_ts,
        "senderId": ev.user_id,
        "text": ev.text,
        "isDirect": ev.is_direct_message,
    });
    AppEventEnvelope {
        provider: AppEventProvider::Slack,
        connection_id: ev.connection_id,
        account_id: None,
        event_type: event_type.into(),
        channel_id: Some(ev.channel_id),
        conversation_key: Some(conversation_key),
        sender_id: Some(ev.user_id),
        dedup_key,
        text: ev.text,
        payload,
        ingress_signature_verified: true,
        received_at_ms: i64::try_from(now_ms()).unwrap_or(i64::MAX),
    }
}

fn reaction_app_event(ev: Ev, env: &Value) -> Res<AppEventEnvelope> {
    let reaction = required_field(env, "reaction")?;
    let item_channel = required_field(env, "itemChannel")?;
    let item_ts = required_field(env, "itemTs")?;
    if item_channel != ev.channel_id || item_ts != ev.message_ts {
        return Err("the Slack reaction item does not match its dedup metadata".into());
    }
    let conversation_key = format!("{}:{}:{}", ev.team_id, item_channel, item_ts);
    let dedup_key = format!(
        "slack:{}:reaction:{}:{}:{}:{}",
        ev.team_id, item_channel, item_ts, ev.user_id, reaction
    );
    let payload = json!({
        "reaction": reaction,
        "itemChannel": item_channel,
        "itemTs": item_ts,
        "user": ev.user_id,
    });
    Ok(AppEventEnvelope {
        provider: AppEventProvider::Slack,
        connection_id: ev.connection_id,
        account_id: None,
        event_type: "reaction_added".into(),
        channel_id: Some(ev.channel_id),
        conversation_key: Some(conversation_key),
        sender_id: Some(ev.user_id),
        dedup_key,
        text: format!(":{reaction}:"),
        payload,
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
    let (r, id) = (rt.clone(), cid.to_owned());
    let (nk, tx) = (format!("notice:{k}"), t.to_owned());
    let f = blocking(move || {
        r.manager
            .enqueue_reply(&id, &r.holder, seq, nk, a, tx, now_ms())
    });
    f.await.map_err(|e| red(rt, cid, e))?;
    rt.flush.notify_one();
    Ok(())
}

struct GoContext {
    addr: ReplyAddress,
    target: Target,
    lease_seq: u64,
    input_source: goat2_contracts::InputSource,
    effective_runtime_mode: goat2_contracts::RuntimeMode,
    linked: bool,
}

type Meta<'a> = (&'a str, &'a str, bool);
type Ba = (String, Vec<ChatAttachment>);

/// Sends one admitted message. `Ok(true)`: the input was accepted; `Ok(false)`: refused by the
/// conversation's runtime ceiling (the sender was told), so no app event follows.
async fn go(
    h: &Host,
    rt: &Rt,
    tid: &ThreadId,
    m: Meta<'_>,
    ctx: GoContext,
    raw_text: &str,
    ba: Ba,
) -> Res<bool> {
    const DENY: &str = "This conversation runs with more access than your Slack account allows, so I did not pass your message on.";
    let ((cid, mk, created), (text, atts)) = (m, ba);
    let GoContext {
        addr,
        target,
        lease_seq,
        input_source,
        effective_runtime_mode,
        linked,
    } = ctx;
    rt.agent.note_inbound(tid.as_str(), target.clone());
    let since_ms = now_ms();
    let key = format!("slack:{cid}:{mk}");
    let send_once = |text, attachments, from, ceil, target, client_request_id| {
        let inp = NewInput {
            caller_run: None,
            from,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            text,
            attachments,
            context_records: Vec::new(),
            mode: None,
            client_request_id,
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
            quoted_message: None,
            trigger: None,
        };
        // Before the Hub receipt, which on a bot's thread waits for the whole turn.
        let answered = move |ack: &InputAck| {
            let accepted = AcceptedInbound {
                thread: tid,
                repeated: ack.repeated,
                running: h.runtime_of(tid).is_some_and(|r| r.busy),
            };
            let message = SlackMessage {
                thread: tid,
                target,
                text: raw_text,
                linked,
                since_ms,
                created,
            };
            super::live(h, rt).follow_accepted(accepted, message);
        };
        ask_answered(
            h,
            tid,
            move |tx| Msg::InputWithCeiling(inp, ceil, tx),
            answered,
        )
    };
    let res = if atts.is_empty() {
        send_once(
            text,
            Vec::new(),
            input_source,
            effective_runtime_mode,
            target,
            key,
        )
        .await
        .map_err(SendErr::Refused)
    } else {
        let mut pending = Some((text, input_source, effective_runtime_mode, target));
        let mut r = send_with_agent_attachments(h, tid, atts, &key, |resolved| {
            let (text, from, ceil, target) =
                pending.take().expect("send closure runs at most once");
            send_once(text, resolved, from, ceil, target, key.clone())
        })
        .await;
        if let Err(SendErr::Resolve(ref err)) = r
            && let Some((text, from, ceil, target)) = pending.take()
        {
            let body = ext::staged_failure_notice(text, &err.message, CAP);
            r = send_once(body, Vec::new(), from, ceil, target, key)
                .await
                .map_err(SendErr::Refused);
        }
        r
    };
    match res {
        Ok(_) => Ok(true),
        Err(SendErr::Refused(r)) if r.code == Reason::NotAllowed => {
            notice(rt, cid, lease_seq, mk, addr, DENY)
                .await
                .map(|()| false)
        }
        Err(SendErr::Refused(r)) => Err(r.message),
        Err(SendErr::Resolve(e)) => Err(e.message),
    }
}

async fn lookup_existing_thread(
    rt: &Rt,
    cid: String,
    conversation_key: String,
) -> Res<(String, String, Option<String>)> {
    let st = rt.conversations.clone();
    sb(move || {
        let existing = st.by_key(&cid, &conversation_key)?;
        Ok::<_, SlackConversationError>((cid, conversation_key, existing.map(|c| c.thread_id)))
    })
    .await
}

async fn deliver(
    h: &Host,
    rt: &Rt,
    cid: &str,
    incoming: (Ev, &Value),
    mut acc: Acc,
    key: String,
    mut inb: Inb,
) -> Res {
    let (mut ev, env) = incoming;
    const UNAVAIL: &str = "The GOAT bot for this channel is not available.";
    let (conversation_key, addr) = oauth::slack_conversation_key_and_address(&ev, acc.linked);
    let cid_owned = std::mem::take(&mut ev.connection_id);
    let (cid_owned, mut conversation_key, mut existing_tid) =
        lookup_existing_thread(rt, cid_owned, conversation_key).await?;
    ev.connection_id = cid_owned;
    // The connector retains credentials and deduplication keys. A transferred
    // conversation is routed before rejecting its archived local profile.
    if h.control_plane().is_auto()
        && let Some(thread_id) = existing_tid.take()
    {
        let text_for_route = if inb.pre_rejected.is_empty() {
            std::mem::take(&mut acc.text)
        } else {
            ext::append_failure_notices(acc.text.clone(), &inb.pre_rejected, CAP)
        };
        let message = goat2_host_channels::unified_runtime::UnifiedInboundMessage {
            platform: goat2_contracts::ChannelPlatform::Slack,
            connection_id: std::mem::take(&mut ev.connection_id),
            conversation_key,
            existing_thread_id: Some(thread_id.clone()),
            suggested_thread_id: thread_id,
            input_source: acc.input_source,
            sender_id: std::mem::take(&mut ev.user_id),
            linked: acc.linked,
            text: text_for_route,
            effective_runtime_mode: acc.effective_runtime_mode,
            target_bot_id: acc.bound_bot_id,
            client_request_id: format!("slack:{cid}:{key}"),
            attachments: std::mem::take(&mut inb.refs),
            auth_header_value: None,
        };
        let routed = h
            .bot_channels()
            .ok_or("connector unavailable")?
            .supervisor()
            .route_inbound(&message)
            .await?
            .is_some();
        ev.connection_id = message.connection_id;
        ev.user_id = message.sender_id;
        if routed {
            return commit(rt, cid, Some(message_app_event(ev, env)), acc.dedup_keys).await;
        }
        conversation_key = message.conversation_key;
        existing_tid = Some(message.suggested_thread_id);
        acc.input_source = message.input_source;
        acc.effective_runtime_mode = message.effective_runtime_mode;
        acc.bound_bot_id = message.target_bot_id;
        inb.refs = message.attachments;
        if inb.pre_rejected.is_empty() {
            acc.text = message.text;
        }
    }
    let resolved = ResolvedConv {
        key: conversation_key,
        addr: &addr,
        existing_tid,
    };
    let Some((tid, created)) = conv_tid(h, rt, cid, &ev, &acc, resolved).await? else {
        notice(rt, cid, ev.lease_seq, &key, addr, UNAVAIL).await?;
        return commit(rt, cid, Some(message_app_event(ev, env)), acc.dedup_keys).await;
    };
    let framed = frame_channel_inbound("slack", &ev.user_id, acc.linked, &acc.text);
    let target = oauth::slack_agent_target(cid, &ev, &addr);
    let lease_seq = ev.lease_seq;
    let go_ctx = GoContext {
        addr,
        target,
        lease_seq,
        input_source: acc.input_source,
        effective_runtime_mode: acc.effective_runtime_mode,
        linked: acc.linked,
    };
    if inb.refs.is_empty() {
        let txt = ext::append_failure_notices(framed, &inb.pre_rejected, CAP);
        let delivered = go(
            h,
            rt,
            &tid,
            (cid, &key, created),
            go_ctx,
            &ev.text,
            (txt, vec![]),
        )
        .await?;
        let app_event = delivered.then(|| message_app_event(ev, env));
        return commit(rt, cid, app_event, acc.dedup_keys).await;
    }
    let (m, cid2) = (rt.manager.clone(), cid.to_owned());
    let (cid2, tok) = bg(move || {
        let tok = m.socket_credentials(&cid2).ok().map(|c| c.bot_token);
        (cid2, tok)
    })
    .await
    .unwrap_or_else(|_| (cid.to_owned(), None));
    let raw_text = ev.text.clone();
    let app_event = message_app_event(ev, env);
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let (h2, r2) = (h.clone(), rt.clone());
    if !rt.spawn_owned(async move {
        if rx.await.is_err() {
            return;
        }
        let (dir, scope) = (staging_dir_for_host(&h2), format!("slack:{cid2}:{key}"));
        let sink = HostAttachmentStageSink::new(h2.clone(), tid.clone(), scope);
        let ba = ext::download_slack_attachments_with_text(inb, tok.as_deref(), &dir, &sink, framed, CAP).await;
        // The app event was stored before the ACK; only the chat delivery happens here.
        if let Err(e) = go(&h2, &r2, &tid, (&cid2, &key, created), go_ctx, &raw_text, ba).await {
            tracing::warn!(connection_id = %cid2, thread_id = %tid, error = %r2.manager.redact_error(&cid2, &e), "Slack inbound with attachments failed after ACK");
        }
    }) {
        return Err("Slack runtime is closing".into());
    }
    // The app event does not depend on the attachments: it is stored before the ACK, so a
    // retryable failure is redelivered by Slack (Fleet Hub decision 2a).
    commit(rt, cid, Some(app_event), acc.dedup_keys).await?;
    let _ = tx.send(());
    Ok(())
}

/// Offers the app event (when given) and then records the chat deduplication keys. A retryable
/// app event failure returns before the keys are recorded, so Slack redelivers the message.
async fn commit(
    rt: &Rt,
    cid: &str,
    app_event: Option<AppEventEnvelope>,
    keys: SlackDedupKeys,
) -> Res {
    if let Some(app_event) = app_event {
        offer_app_event(rt, cid, app_event)?;
    }
    let m = rt.manager.clone();
    blocking(move || m.commit_admitted(&keys, now_ms()))
        .await
        .map_err(|e| red(rt, cid, e))
}

struct ResolvedConv<'a> {
    key: String,
    addr: &'a ReplyAddress,
    existing_tid: Option<String>,
}

async fn conv_tid(
    h: &Host,
    rt: &Rt,
    cid: &str,
    ev: &Ev,
    acc: &Acc,
    resolved: ResolvedConv<'_>,
) -> OptTid {
    let ResolvedConv {
        key,
        addr,
        existing_tid,
    } = resolved;
    let target = match acc.bound_bot_id.as_ref() {
        Some(id) => h.roster_bot(id),
        None => h.roster_main(),
    };
    let Some(bot) = target.filter(|b| b.archived_at.is_none()) else {
        return Ok(None);
    };
    if let Some(existing_tid) = existing_tid {
        let tid = ThreadId::new(existing_tid);
        let rd = rt.reading_store(h.store().clone());
        let (tid, card) = bg(move || {
            let card = rd.store().card(&tid);
            (tid, card)
        })
        .await
        .map_err(|e| e.to_string())?;
        let gone = |id| h.bot(&id).is_none_or(|b| b.archived_at.is_some());
        return Ok((!card.and_then(|c| c.bot_id).is_some_and(gone)).then_some((tid, false)));
    }
    let (tid, item_id, title) = oauth::build_slack_thread_spec(cid, &key, acc.linked, &ev.text);
    let (kind, bot_id) = (ThreadKind::Bot, Some(bot.bot_id));
    let parent = Some(ParentRef::escalation_only(bot.session_thread_id, item_id));
    let engine = engine_config(
        &bot.default_model_selection,
        acc.effective_runtime_mode.clone(),
        h.options().default_cwd.clone(),
    );
    let mut rec = oauth::new_slack_conv(cid, &key, &tid, addr.clone(), 0);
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
    let created = create_thread(h, Some(tid), nt);
    drop(fence);
    match created {
        Ok(_) | Err(StoreError::ThreadExists(_)) => {}
        Err(e) => return Err(e.to_string()),
    }
    rec.created_at_ms = now_ms();
    let st = rt.conversations.clone();
    let (stored, exact) = sb(move || {
        let stored = st.insert_or_get(&rec)?;
        let exact = stored.thread_id == rec.thread_id;
        Ok::<_, SlackConversationError>((stored, exact))
    })
    .await?;
    let b = json!({ "connectionId": cid, "conversationKeys": [key] });
    let _ = rt.slot.request("slack/track", b, REQUEST_TIMEOUT).await;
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
    let after = conv.notified_seq;
    let Ok((tid, Ok(lines), fold)) = bg(move || {
        let lines = rd.store().read_after(&tid, after);
        let fold = rd.store().fold(&tid);
        (tid, lines, fold)
    })
    .await
    else {
        return;
    };
    let open = fold.map(|f| f.open_requests).unwrap_or_default();
    let scan = ext::collect_slack_scan_items(&lines);
    let bname = h
        .store()
        .card(&tid)
        .and_then(|c| c.bot_id)
        .filter(|id| id.as_str() != MAIN_BOT)
        .and_then(|id| h.bot(&id))
        .map(|b| b.name);
    rt.agent.set_bot_name(&conv.thread_id, bname);
    let conv = if let Some(last) = lines.last().map(|l| l.seq) {
        if !scan.replies.is_empty() && rt.agent.stream_open(&conv.thread_id) {
            ag::reconcile_cards(h, rt, &conv, seq, &open, &scan.filed);
            return;
        }
        if h.control_plane().is_auto() && crate::bot::output_still_valid(h, &tid).is_err() {
            return;
        }
        let (r, rep) = (rt.clone(), scan.replies);
        let enqueued = bg(move || {
            let res = oauth::enqueue(
                &r.manager,
                &r.conversations,
                &r.holder,
                &conv,
                seq,
                &rep,
                last,
                now_ms(),
            );
            res.map(|()| conv)
        })
        .await
        .unwrap_or(Err(SlackManagerError::SecretStore("slack task failed")));
        let conv = match enqueued {
            Ok(conv) => conv,
            Err(err) => {
                tracing::debug!(thread = %thread_id, %err, "Slack replies not queued yet");
                rt.flush.notify_one();
                return;
            }
        };
        rt.live.outbox_read(&tid, last);
        for req_id in &scan.resolved {
            ag::request_resolved(rt, &conv.connection_id, seq, req_id.as_str());
        }
        conv
    } else {
        conv
    };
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
