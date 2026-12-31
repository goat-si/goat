//! The original connector is the only machine that ever touches platform
//! credentials. A route identifies a conversation already installed by the
//! sealed archive. Neither end accepts a peer-selected destination address.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{BotId, InputSource, LogEvent, RuntimeMode, ThreadId, ThreadKind};
use goat2_host_channels::discord::AUTOMATION_THREAD_PREFIX;
use goat2_host_channels::unified_runtime::{
    ChannelRoute, HubConnector, UnifiedInboundMessage, extract_reply_texts,
};
use goat2_host_core::bot::untrusted::frame_channel_inbound;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::archive::channels::{Binding, references};
use super::{Result, json, node};
use crate::api::WsHost as _;
use crate::bot::HostBots as _;
use crate::core::{
    Host, WeakHost,
    actor::{Msg, NewInput},
    commands::ask,
};

const OFFLINE: &str = "Hub channel connector unavailable";
const MAX_BODY: usize = 64 * 1024;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fence {
    cluster: String,
    generation: u64,
    revision: u64,
    owner: String,
    lease: u64,
}

struct View {
    me: String,
    fence: Fence,
    roster: BTreeMap<String, String>,
    sealed: bool,
}

fn view(host: &Host) -> Result<View> {
    if !super::enabled(host) || host.bot_runtime().bot_writes_frozen(host) {
        return Err(OFFLINE.into());
    }
    let n = node(host)?;
    let me = host.this_machine().ok_or(OFFLINE)?.node_id;
    let metrics = n.metrics_view();
    if metrics.leader.is_none()
        || (metrics.leading && !metrics.quorum_fresh)
        || n.superseded().borrow().is_some()
    {
        return Err(OFFLINE.into());
    }
    n.read_applied(|s| {
        let h = s.hub.as_ref()?;
        let lease = s.pool.brain_lease.as_ref()?;
        if !h.ready()
            || s.lineage != *n.lineage()
            || h.reservations.get(&me) != Some(&n.id())
            || s.pool_is_worker(&me)
            || lease.holder_machine != h.owner
            || !lease.live_at(s.clock_ms.max(n.now_ms()))
        {
            return None;
        }
        // With no other member there is no remote copy to acknowledge.
        // Keep the live lease and the exact ingress fence requirements.
        let solo = metrics.leading
            && metrics.voters == [me.as_str()]
            && metrics.learners.is_empty()
            && h.owner == me
            && h.grant.is_none()
            && h.clean.is_none()
            && h.dirty.as_ref().is_some_and(|d| d.replicas.is_empty());
        // The owner sends a reply only once it is sealed here, so its peer relies on that check. An
        // owner that keeps no standby copy has nothing to wait for.
        let unsealed_ok = h.owner != me
            || h.grant.is_none() && host.bot_services().auto_hub.standby.none_kept(host);
        Some(View {
            me,
            roster: h.roster.clone(),
            sealed: h.dirty.is_none() || solo || unsealed_ok,
            fence: Fence {
                cluster: s.lineage.id.clone(),
                generation: h.generation,
                revision: h.roster_revision,
                owner: h.owner.clone(),
                lease: lease.fence,
            },
        })
    })
    .ok_or_else(|| OFFLINE.into())
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    source: ThreadId,
    digest: String,
}

fn route(machine: &str, id: &ThreadId, c: &ChannelRoute) -> Result<Route> {
    // A moved thread cannot prove the local Gateway grant or the sender's external identity.
    if id.as_str().starts_with(AUTOMATION_THREAD_PREFIX) {
        return Err(OFFLINE.into());
    }
    let bytes = serde_json::to_vec(&(
        "goat/hub/channel/v1",
        machine,
        id,
        &c.connection,
        &c.conversation,
        &c.slack_address,
    ))
    .map_err(|_| OFFLINE)?;
    Ok(Route {
        source: id.clone(),
        digest: format!("{:x}", Sha256::digest(bytes)),
    })
}

fn archived(b: &Binding) -> Result<Route> {
    route(
        &b.machine,
        &b.source_thread,
        &ChannelRoute {
            connection: b.connection.clone(),
            conversation: b.conversation.clone(),
            slack_address: b.slack_address.clone(),
            notified_seq: b.notified_seq,
        },
    )
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    v: u8,
    fence: Fence,
    route: Route,
    action: Action,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Resolve,
    Input {
        message: Box<Inbound>,
    },
    Cursor {
        baseline: u64,
    },
    Reply {
        baseline: u64,
        ordinal: u64,
        text: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Inbound {
    from: InputSource,
    key: String,
    ceiling: RuntimeMode,
    text: String,
    linked: bool,
}

fn clean(host: &Host, s: &str) -> bool {
    host.approval_values().redact(s) == s && goat2_secret_redaction::redact_text(s) == s
}

fn envelope(host: &Host, req: &Request) -> Result<Value> {
    fn portable(host: &Host, value: &Value) -> bool {
        match value {
            Value::String(s) => clean(host, s),
            Value::Array(a) => a.iter().all(|v| portable(host, v)),
            Value::Object(m) => m.values().all(|v| portable(host, v)),
            _ => true,
        }
    }
    let value = json(req)?;
    if serde_json::to_vec(&value).map_err(|_| OFFLINE)?.len() > MAX_BODY || !portable(host, &value)
    {
        return Err("Channel payload is not portable".into());
    }
    Ok(value)
}

async fn call(
    host: &Host,
    peer: &str,
    fence: &Fence,
    route: &Route,
    action: Action,
) -> Result<Value> {
    let request = Request {
        v: 1,
        fence: fence.clone(),
        route: route.clone(),
        action,
    };
    let req = envelope(host, &request)?;
    let current = view(host)?;
    if current.fence != *fence
        || (matches!(request.action, Action::Reply { .. }) && !current.sealed)
    {
        return Err(OFFLINE.into());
    }
    let result = if peer == current.me {
        receive(host, peer, req).await?
    } else {
        super::connector_rpc(host, peer, req).await?
    };
    if view(host)?.fence != *fence {
        return Err(OFFLINE.into());
    }
    Ok(result)
}

fn resolve(host: &Host, v: &View, peer: &str, r: &Route) -> Result<(ThreadId, Binding)> {
    if v.me != v.fence.owner {
        return Err(OFFLINE.into());
    }
    let mut found = None;
    for id in v.roster.values() {
        let bot = BotId::new(id);
        for (thread, b) in references(host, &bot)? {
            if b.machine != peer || b.source_thread != r.source {
                continue;
            }
            if found.is_some()
                || archived(&b)? != *r
                || !host.store().card(&thread).is_some_and(|c| {
                    c.kind == ThreadKind::Bot
                        && c.machine.is_none()
                        && c.bot_id.as_ref() == Some(&bot)
                })
            {
                return Err(OFFLINE.into());
            }
            found = Some((thread, b));
        }
    }
    found.ok_or_else(|| OFFLINE.into())
}

impl Inbound {
    fn framed(&self, b: &Binding) -> Result<String> {
        let (platform, conn, sender) = match &self.from {
            InputSource::Slack {
                connection_id,
                user_id,
                ..
            } => ("slack", connection_id, user_id),
            InputSource::Discord {
                connection_id,
                user_id,
                ..
            } => ("discord", connection_id, user_id),
            InputSource::Telegram {
                connection_id,
                user_id,
                ..
            } => ("telegram", connection_id, user_id),
            // A sidecar conversation never moves to the Hub.
            InputSource::Sidecar { .. }
            | InputSource::User
            | InputSource::Child { .. }
            | InputSource::System => return Err(OFFLINE.into()),
        };
        let prefix = format!("thr_{platform}_");
        if conn != &b.connection
            || !b.source_thread.as_str().starts_with(&prefix)
            || b.source_thread
                .as_str()
                .starts_with(&format!("{prefix}unlinked_"))
                == self.linked
            || !self.key.starts_with(&format!("{platform}:{conn}:"))
            || !matches!(
                self.ceiling,
                RuntimeMode::FullAccess
                    | RuntimeMode::Auto
                    | RuntimeMode::AutoAcceptEdits
                    | RuntimeMode::ApprovalRequired
            )
            || self.text.trim().is_empty()
        {
            return Err(OFFLINE.into());
        }
        Ok(frame_channel_inbound(
            platform,
            sender,
            self.linked,
            &self.text,
        ))
    }
}

async fn admit(host: Host, id: ThreadId, b: Binding, msg: Inbound, fence: Fence) -> Result<()> {
    // The client request key survives archive reconstruction. Serialize the
    // receipt check and admission even when the calling RPC is cancelled.
    static INPUTS: [tokio::sync::Mutex<()>; 64] = [const { tokio::sync::Mutex::const_new(()) }; 64];
    let stripe = Sha256::digest(id.as_str())[0] as usize % INPUTS.len();
    let _serial = INPUTS[stripe].lock().await;
    let text = msg.framed(&b)?;
    if !clean(&host, &text) {
        return Err(OFFLINE.into());
    }
    crate::bot::output_allowed(&host, &id).await?;
    let existing = host
        .store()
        .read_after(&id, 0)
        .map_err(|_| OFFLINE)?
        .into_iter()
        .find_map(|line| match line.event {
            LogEvent::InputAccepted(i) if i.client_request_id == msg.key => {
                Some(i.from == msg.from && i.text == text)
            }
            _ => None,
        });
    if view(&host)?.fence != fence {
        return Err(OFFLINE.into());
    }
    crate::bot::output_still_valid(&host, &id)?;
    match existing {
        Some(true) => {
            host.bot_runtime().finish_bot_write(&host, true).await?;
            return confirm_input(&host, &fence);
        }
        Some(false) => return Err("Conflicting channel receipt".into()),
        None => (),
    }
    let input = NewInput {
        caller_run: None,
        from: msg.from,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text,
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: None,
        client_request_id: msg.key,
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    ask(&host, &id, |tx| {
        Msg::InputWithCeiling(input, msg.ceiling, tx)
    })
    .await
    .map_err(|_| OFFLINE)?;
    host.bot_runtime().finish_bot_write(&host, true).await?;
    confirm_input(&host, &fence)
}

// A local turn can finish while replication is pending. Never acknowledge
// an external delivery (including a duplicate) until it is sealed.
fn confirm_input(host: &Host, fence: &Fence) -> Result<()> {
    let current = view(host)?;
    if current.sealed && current.fence == *fence {
        Ok(())
    } else {
        Err(OFFLINE.into())
    }
}

// Imported history drops tool records and can therefore renumber the log.
// Count ordered nonempty UserNotified records instead. Old pending replies
// retain their exact source keys, new replies get consecutive keys above the
// final source reply boundary, including after a move back to this machine.
fn next_reply(seqs: &[u64], last: u64, cursor: u64) -> Option<(u64, u64)> {
    let count = seqs.partition_point(|seq| *seq <= cursor);
    let ordinal = (count as u64).checked_add(cursor.saturating_sub(last))?;
    let next = match seqs.get(count) {
        Some(seq) => *seq,
        None => last.max(cursor).checked_add(1)?,
    };
    Some((ordinal, next))
}

pub(super) async fn receive(host: &Host, peer: &str, request: Value) -> Result<Value> {
    let req: Request = serde_json::from_value(request.clone()).map_err(|_| OFFLINE)?;
    let v = view(host)?;
    if req.v != 1 || req.fence != v.fence || envelope(host, &req)? != request {
        return Err(OFFLINE.into());
    }
    match req.action {
        Action::Resolve | Action::Input { .. } => {
            let (id, b) = resolve(host, &v, peer, &req.route)?;
            if let Action::Input { message } = req.action {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let h = host.clone();
                let task = tokio::spawn(async move {
                    let _ = tx.send(admit(h, id, b, *message, req.fence).await);
                });
                host.track(&task);
                rx.await.map_err(|_| OFFLINE)??;
            }
            Ok(Value::Bool(true))
        }
        Action::Cursor { baseline } | Action::Reply { baseline, .. } => {
            if peer != v.fence.owner || !v.sealed {
                return Err(OFFLINE.into());
            }
            let mgr = host.bot_channels().ok_or(OFFLINE)?;
            let supervisor = mgr.supervisor();
            let id = &req.route.source;
            let current = supervisor.channel_route(id)?;
            if route(&v.me, id, &current)? != req.route {
                return Err(OFFLINE.into());
            }
            let lines = host.store().read_after(id, 0).map_err(|_| OFFLINE)?;
            if current.notified_seq < baseline {
                return Err(OFFLINE.into());
            }
            let replies =
                goat2_host_channels::slack_attachments_extract::collect_slack_scan_items(&lines)
                    .replies;
            let seqs: Vec<_> = replies.iter().map(|(seq, _)| *seq).collect();
            let high = baseline.max(seqs.last().copied().unwrap_or(0));
            let (count, next) = next_reply(&seqs, high, current.notified_seq).ok_or(OFFLINE)?;
            if let Action::Reply { ordinal, text, .. } = req.action {
                // The replies above are without inline marks. An older machine still sends them.
                let text = goat2_contracts::inline_marks::strip_inline_marks(&text).into_owned();
                if ordinal < count {
                    return json(count);
                }
                let fresh = view(host)?;
                if ordinal != count
                    || !clean(host, &text)
                    || fresh.fence != v.fence
                    || !fresh.sealed
                {
                    return Err(OFFLINE.into());
                }
                let line = match replies.into_iter().nth(count as usize) {
                    Some((_, line)) if line.text == text => line,
                    Some(_) => return Err(OFFLINE.into()),
                    None => goat2_host_channels::slack_agent::ReplyLine {
                        text,
                        is_result: false,
                        run_id: None,
                    },
                };
                let slack = goat2_host_core::channels::slack_runtime::runtime(host);
                supervisor
                    .queue_hub_reply(
                        id,
                        &current,
                        next,
                        &line,
                        slack.as_ref().map(|s| s.holder()),
                    )
                    .await?;
                return json(count + 1);
            }
            json(count)
        }
    }
}

struct Connector(WeakHost);

#[async_trait::async_trait]
impl HubConnector for Connector {
    async fn inbound(&self, msg: &UnifiedInboundMessage) -> Result<Option<ThreadId>> {
        let host = self.0.upgrade().ok_or(OFFLINE)?;
        let v = view(&host)?;
        let id = ThreadId::new(
            msg.existing_thread_id
                .as_ref()
                .unwrap_or(&msg.suggested_thread_id),
        );
        let card = host.store().card(&id);
        if v.me == v.fence.owner
            && card.as_ref().is_none_or(|c| {
                c.bot_id
                    .as_ref()
                    .is_some_and(|bot| v.roster.values().any(|p| p == bot.as_str()))
            })
        {
            return Ok(None);
        }
        if card.is_none() || !msg.attachments.is_empty() || msg.auth_header_value.is_some() {
            return Err(OFFLINE.into());
        }
        let c = host
            .bot_channels()
            .ok_or(OFFLINE)?
            .supervisor()
            .channel_route(&id)?;
        if c.connection != msg.connection_id
            || (c.conversation != msg.conversation_key && c.conversation != id.as_str())
        {
            return Err(OFFLINE.into());
        }
        let r = route(&v.me, &id, &c)?;
        let owner = &v.fence.owner;
        // Never forward content for an unrelated archived local account.
        if call(&host, owner, &v.fence, &r, Action::Resolve).await? != Value::Bool(true) {
            return Err(OFFLINE.into());
        }
        let message = Box::new(Inbound {
            from: msg.input_source.clone(),
            key: msg.client_request_id.clone(),
            ceiling: msg.effective_runtime_mode.clone(),
            text: msg.text.clone(),
            linked: msg.linked,
        });
        if call(&host, owner, &v.fence, &r, Action::Input { message }).await? != Value::Bool(true) {
            return Err(OFFLINE.into());
        }
        Ok(Some(id))
    }
}

async fn drain(host: &Host, v: &View, id: &ThreadId, b: &Binding) -> Result<bool> {
    let r = archived(b)?;
    let lines = host.store().read_after(id, 0).map_err(|_| OFFLINE)?;
    let (replies, _) = extract_reply_texts(&lines, 0);
    if replies.is_empty() {
        return Ok(true);
    }
    crate::bot::output_allowed(host, id).await?;
    let count = call(
        host,
        &b.machine,
        &v.fence,
        &r,
        Action::Cursor {
            baseline: b.notified_seq,
        },
    )
    .await?
    .as_u64()
    .ok_or(OFFLINE)?;
    if count > replies.len() as u64 {
        return Err(OFFLINE.into());
    }
    let total = replies.len() as u64;
    let mut done = count;
    for (_, text) in replies.into_iter().skip(count as usize).take(8) {
        if !clean(host, &text) {
            return Err(OFFLINE.into());
        }
        crate::bot::output_allowed(host, id).await?;
        crate::bot::output_still_valid(host, id)?;
        let next = call(
            host,
            &b.machine,
            &v.fence,
            &r,
            Action::Reply {
                baseline: b.notified_seq,
                ordinal: done,
                text,
            },
        )
        .await?;
        done += 1;
        if next.as_u64() != Some(done) {
            return Err(OFFLINE.into());
        }
    }
    Ok(done == total)
}

pub(super) fn start(host: &Host) {
    let weak = host.downgrade();
    let task = tokio::spawn(async move {
        let mut installed = false;
        let mut sent = BTreeMap::new();
        loop {
            let Some(host) = weak.upgrade().filter(|h| !h.is_shutting_down()) else {
                return;
            };
            if let Some(cp) = host.control_plane_slot().get() {
                if !cp.is_auto() {
                    return;
                }
                if !installed && let Some(mgr) = host.bot_channels() {
                    mgr.supervisor()
                        .set_hub_connector(Arc::new(Connector(weak.clone())));
                    installed = true;
                }
                if let Ok(v) = view(&host)
                    && v.me == v.fence.owner
                    && v.sealed
                {
                    let mut keep = BTreeMap::new();
                    for bot in v.roster.values() {
                        let Ok(routes) = references(&host, &BotId::new(bot)) else {
                            continue;
                        };
                        for (id, b) in routes {
                            let Some(card) = host.store().card(&id) else {
                                continue;
                            };
                            if card.kind != ThreadKind::Bot
                                || card.machine.is_some()
                                || card.bot_id.as_ref().map(BotId::as_str) != Some(bot.as_str())
                            {
                                continue;
                            }
                            let stamp = (v.fence.generation, v.fence.revision, card.applied_seq);
                            if sent.get(&id) == Some(&stamp)
                                || drain(&host, &v, &id, &b).await == Ok(true)
                            {
                                keep.insert(id, stamp);
                            }
                        }
                    }
                    sent = keep;
                }
            }
            drop(host);
            tokio::time::sleep(if installed {
                Duration::from_secs(3)
            } else {
                Duration::from_millis(250)
            })
            .await;
        }
    });
    host.track(&task);
}
#[cfg(test)]
pub(super) fn test_confirmation(host: &Host) -> Result<()> {
    confirm_input(host, &view(host)?.fence)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_connector_cursor_uses_original_keys_after_history_compaction() {
        // Original replies were at 4 and 19. Imported replies are now at 3
        // and 8. Neither imported sequence may become an outbox key.
        let seqs = [4, 19];
        assert_eq!(next_reply(&seqs, 22, 4), Some((1, 19)));
        assert_eq!(next_reply(&seqs, 22, 19), Some((2, 23)));
        assert_eq!(next_reply(&seqs, 22, 22), Some((2, 23)));
        assert_eq!(next_reply(&seqs, 22, 23), Some((3, 24)));
        assert_eq!(next_reply(&seqs, 22, u64::MAX), None);
    }

    #[test]
    fn hub_connector_route_binds_machine_conversation_and_connection_not_cursor() {
        let source = ThreadId::new("thr_telegram_original");
        let mut c = ChannelRoute {
            connection: "account".into(),
            conversation: "one".into(),
            slack_address: None,
            notified_seq: 0,
        };
        let automation = ThreadId::new(format!("{AUTOMATION_THREAD_PREFIX}22"));
        assert!(route("origin", &automation, &c).is_err());
        let r = route("origin", &source, &c).unwrap();
        c.notified_seq = 41;
        assert!(r == route("origin", &source, &c).unwrap());
        assert!(r != route("other", &source, &c).unwrap());
        c.connection = "replacement".into();
        assert!(r != route("origin", &source, &c).unwrap());
        c.connection = "account".into();
        c.conversation = "two".into();
        assert!(r != route("origin", &source, &c).unwrap());
    }

    #[test]
    fn hub_connector_ingress_cannot_change_platform_trust_or_source() {
        let b = Binding {
            machine: "origin".into(),
            source_thread: ThreadId::new("thr_telegram_unlinked_chat"),
            connection: "account".into(),
            conversation: "one".into(),
            notified_seq: 0,
            slack_address: None,
            receipts: Vec::new(),
        };
        let mut msg = Inbound {
            from: InputSource::Telegram {
                connection_id: "account".into(),
                chat_id: "one".into(),
                chat_title: None,
                message_thread_id: None,
                user_id: "sender".into(),
                user_name: None,
                is_direct_message: None,
                message_id: "7".into(),
            },
            key: "telegram:account:7".into(),
            ceiling: RuntimeMode::ApprovalRequired,
            text: "incoming".into(),
            linked: false,
        };
        assert_eq!(
            msg.framed(&b).unwrap(),
            frame_channel_inbound("telegram", "sender", false, "incoming")
        );
        msg.linked = true;
        assert!(msg.framed(&b).is_err());
        msg.linked = false;
        msg.key = "telegram:other:7".into();
        assert!(msg.framed(&b).is_err());
        msg.key = "telegram:account:7".into();
        msg.from = InputSource::System;
        assert!(msg.framed(&b).is_err());
        let mut payload = serde_json::to_value(&msg).unwrap();
        payload["authHeaderValue"] = Value::String("forbidden".into());
        assert!(serde_json::from_value::<Inbound>(payload).is_err());
    }

    #[tokio::test]
    async fn hub_connector_checks_installed_binding_and_rejects_nonportable_or_offline_requests() {
        use crate::core::HostOptions;
        use crate::engine::fake::FakeEngine;
        use crate::stall::StallRecorder;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(
                dir.path().into(),
                0,
                "fixture".into(),
                dir.path().display().to_string(),
            ),
            Arc::new(store),
            Arc::new(FakeEngine::new(Default::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let bot = host.bot(&BotId::new("goat")).unwrap();
        let id = ThreadId::new("thr_installed");
        let LogEvent::ThreadCreated(mut created) = host
            .store()
            .read_after(&bot.session_thread_id, 0)
            .unwrap()
            .remove(0)
            .event
        else {
            panic!("missing bot creation")
        };
        created.parent = Some(goat2_contracts::ParentRef::escalation_only(
            bot.session_thread_id.clone(),
            goat2_contracts::ItemId::new("channel"),
        ));
        host.store().create(&id, *created).unwrap();
        let b = Binding {
            machine: "origin".into(),
            source_thread: ThreadId::new("thr_telegram_source"),
            connection: "account".into(),
            conversation: "one".into(),
            notified_seq: 14,
            slack_address: None,
            receipts: Vec::new(),
        };
        let folder = crate::bot::registry::bot_dir(dir.path(), &bot.bot_id);
        std::fs::create_dir_all(&folder).unwrap();
        let saved = BTreeMap::from([(id.clone(), b.clone())]);
        std::fs::write(
            folder.join("hub-channels.json"),
            serde_json::to_vec(&saved).unwrap(),
        )
        .unwrap();
        let mut v = View {
            me: "new".into(),
            fence: Fence {
                cluster: "fleet".into(),
                generation: 2,
                revision: 3,
                owner: "new".into(),
                lease: 5,
            },
            roster: BTreeMap::from([("origin/goat".into(), bot.bot_id.to_string())]),
            sealed: true,
        };
        let r = archived(&b).unwrap();
        assert_eq!(resolve(&host, &v, "origin", &r).unwrap().0, id);
        assert!(resolve(&host, &v, "other", &r).is_err());
        v.roster.clear();
        assert!(resolve(&host, &v, "origin", &r).is_err());
        let mut req = Request {
            v: 1,
            fence: v.fence,
            route: r,
            action: Action::Cursor { baseline: 14 },
        };
        let payload = envelope(&host, &req).unwrap();
        assert!(receive(&host, "origin", payload).await.is_err());
        let canary = "fixture-only-channel-secret";
        let _secret = host.approval_values().register(canary).unwrap();
        req.action = Action::Reply {
            baseline: 14,
            ordinal: 1,
            text: canary.into(),
        };
        assert!(envelope(&host, &req).is_err());
        req.action = Action::Reply {
            baseline: 14,
            ordinal: 1,
            text: "x".repeat(MAX_BODY),
        };
        assert!(envelope(&host, &req).is_err());
        host.shutdown().await;
    }
}
