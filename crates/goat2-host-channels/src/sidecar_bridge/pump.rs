//! The inbound gate and pump of a slot, and the outbound reply loop.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ChannelPlatform, InputSource, SIDECAR_CONVERSATION_THREAD_PREFIX, SidecarDeliveryFailureReason,
    SidecarDeliveryReceiptState, SidecarEventEnvelope, SidecarOutboundMessage, SidecarSlotState,
    ThreadId,
};
use serde_json::json;
use tokio::sync::{mpsc, watch};

use super::gate::{self, SidecarEventKind};
use super::ledger::{InboundBegin, InboundOutcome, NewOutbound, SendAttempt, SidecarConversation};
use super::manifest::SidecarSlotManifest;
use super::{SidecarAppEvent, SidecarBridge, now_ms};
use crate::sidecar::{SidecarError, SidecarSlot, is_resumable_event_id};
use crate::unified_runtime::{UnifiedChannelInboundSink, UnifiedInboundMessage};

/// A `Pending` row whose admission failed this many times is given up (`Failed`).
pub(super) const MAX_INBOUND_ATTEMPTS: u32 = 8;
/// A held reply whose send failed transiently this many times is given up (`Failed`).
pub(super) const MAX_SEND_ATTEMPTS: u32 = 20;
const OUTBOUND_RETRY_INTERVAL: Duration = Duration::from_secs(5);
const RESTART_BASE_DELAY: Duration = Duration::from_millis(500);
const RESTART_MAX_DELAY: Duration = Duration::from_secs(30);
const SEND_RETRY_BASE_MS: i64 = 1_000;
const SEND_RETRY_MAX_MS: i64 = 60_000;

/// Where an event came from: the live stream (its id may become the committed cursor) or a
/// replayed `Pending` row (older than the cursor, never moves it).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EventOrigin {
    Live,
    Replay,
}

/// Why the slot's events stop at this one. Admission is strictly in stream order: no later event
/// is processed before this one is admitted or given up, so the committed cursor only moves
/// over a contiguous prefix of admitted (or finally refused) events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Halt {
    /// The event could not be recorded or decided (ledger or manifest unreadable).
    NotRecorded,
    /// Downstream admission failed; retried after a backoff (`attempts` so far).
    NotAdmitted { attempts: u32 },
}

impl Halt {
    pub(super) fn retry_delay(self) -> Duration {
        let attempts = match self {
            Self::NotRecorded => 1,
            Self::NotAdmitted { attempts } => attempts,
        };
        RESTART_BASE_DELAY
            .saturating_mul(1u32 << attempts.min(6))
            .min(RESTART_MAX_DELAY)
    }
}

fn slot_stopped(state: SidecarSlotState) -> bool {
    matches!(
        state,
        SidecarSlotState::Failed | SidecarSlotState::Stopping | SidecarSlotState::Stopped
    )
}

/// Reads one slot generation's events in stream order. The slot ends its stream at a drop (a
/// full queue), so every queued event precedes the gap and is processed; then a fresh
/// generation resumes from the committed cursor. An event that cannot be admitted ends the
/// generation too (after a backoff the next one replays it first).
pub(super) async fn run_inbound_pump(
    bridge: Arc<SidecarBridge>,
    slot: Arc<SidecarSlot>,
    mut rx: mpsc::Receiver<SidecarEventEnvelope>,
    mut shutdown: watch::Receiver<bool>,
    generation: u64,
    endpoint: String,
) {
    let slot_id = slot.slot_id().to_owned();
    loop {
        tokio::select! {
            biased;
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    return;
                }
            }
            event = rx.recv() => {
                let Some(event) = event else { break };
                if let Err(halt) = bridge.process_event(event, EventOrigin::Live, &endpoint).await {
                    drop(rx);
                    bridge.schedule_restart(&slot_id, generation, halt.retry_delay());
                    return;
                }
            }
        }
    }
    if *shutdown.borrow() {
        return;
    }
    let summary = slot.summary();
    if summary.events_dropped > 0 && summary.state != SidecarSlotState::Failed {
        tracing::warn!(slot_id = %slot_id, "sidecar events were dropped; resuming from the committed cursor");
        bridge.schedule_restart(&slot_id, generation, RESTART_BASE_DELAY);
    } else if summary.state == SidecarSlotState::Failed {
        // The stream ended because the slot stopped on its own (rejected credentials): no
        // automatic restart; the owner is told once.
        let reason = summary
            .last_error
            .unwrap_or_else(|| "the slot stopped".into());
        bridge.alert_once(
            &slot_id,
            format!(
                "The sidecar slot stopped: {reason}. Check its bearer token, then reconnect it."
            ),
        );
    }
}

impl SidecarBridge {
    /// Processes the slot's `Pending` rows in arrival order, stopping at the first one that
    /// cannot be admitted (idempotent: the dedup key binds the input's client request id).
    pub(super) async fn replay_pending(&self, slot_id: &str, endpoint: &str) -> Result<(), Halt> {
        let rows = self.db.pending_inbound(slot_id).map_err(|err| {
            tracing::warn!(slot_id = %slot_id, %err, "could not read pending sidecar events");
            Halt::NotRecorded
        })?;
        for row in rows {
            let envelope = SidecarEventEnvelope {
                slot_id: slot_id.to_owned(),
                event_id: row.event_id,
                event_type: row.event_type,
                payload: row.payload,
                received_at_ms: now_ms(),
            };
            self.process_event(envelope, EventOrigin::Replay, endpoint)
                .await?;
        }
        Ok(())
    }

    /// The unified inbound gate, for message and non-message events alike. `Ok` when the event
    /// is final (admitted, refused or a duplicate); `Err` when the slot must stop here.
    /// `endpoint` is the base URL of the generation the event came from.
    pub(super) async fn process_event(
        &self,
        received: SidecarEventEnvelope,
        origin: EventOrigin,
        endpoint: &str,
    ) -> Result<(), Halt> {
        let slot_id = received.slot_id.clone();
        let key = gate::dedup_key(&received);
        let cursor = match origin {
            // Only an id the stream can resume from becomes the cursor; the last usable one stays.
            EventOrigin::Live => received
                .event_id
                .clone()
                .filter(|id| is_resumable_event_id(id)),
            EventOrigin::Replay => None,
        };
        let now = now_ms();
        // Step 4 (receipt half): record the event as Pending before anything else, so a crash
        // from here on replays it, and a duplicate stops here.
        let begin = self.db.begin_inbound(&received, &key, endpoint, now);
        let (envelope, pinned_route, prior_attempts) = match begin {
            Ok(InboundBegin::Done) => {
                if let Some(c) = cursor.as_deref()
                    && let Err(err) = self.db.commit_cursor(&slot_id, c, endpoint, now)
                {
                    tracing::warn!(slot_id = %slot_id, %err, "could not commit sidecar cursor");
                }
                return Ok(());
            }
            Ok(InboundBegin::New) => (received, None, 0),
            Ok(InboundBegin::StaleEndpoint) => {
                tracing::info!(slot_id = %slot_id, "event of an older sidecar endpoint generation dropped");
                return Err(Halt::NotRecorded);
            }
            // The recorded event is the one admitted, never a different copy under the same key.
            Ok(InboundBegin::Pending(stored)) => (
                SidecarEventEnvelope {
                    event_id: stored.event_id,
                    event_type: stored.event_type,
                    payload: stored.payload,
                    ..received
                },
                stored.route,
                stored.attempts,
            ),
            Err(err) => {
                tracing::warn!(slot_id = %slot_id, %err, "could not record sidecar event");
                return Err(Halt::NotRecorded);
            }
        };
        let finish = |outcome: InboundOutcome, thread_id: Option<&str>| {
            self.db
                .finish_inbound(
                    &slot_id,
                    &key,
                    outcome,
                    thread_id,
                    cursor.as_deref().map(|c| (c, endpoint)),
                    now_ms(),
                )
                .map_err(|err| {
                    tracing::warn!(slot_id = %slot_id, %err, "could not finish sidecar event");
                    Halt::NotRecorded
                })
        };
        let reject = |reason: &str| {
            tracing::info!(slot_id = %slot_id, reason, event_type = %envelope.event_type, "sidecar event rejected");
            finish(InboundOutcome::Rejected, None)
        };
        // Step 1: the slot exists and is on, with the settings of the generation that read the
        // event (a newer endpoint's settings never decide an older endpoint's events).
        let manifest = match self.manifests.load(&slot_id) {
            Ok(Some(m)) if m.enabled && m.base_url == endpoint => m,
            Ok(Some(m)) if m.enabled => {
                tracing::info!(slot_id = %slot_id, "sidecar settings changed under a running generation");
                return Err(Halt::NotRecorded);
            }
            Ok(_) => return reject("slot missing or disabled"),
            Err(err) => {
                tracing::warn!(slot_id = %slot_id, %err, "sidecar manifest unreadable");
                return Err(Halt::NotRecorded);
            }
        };
        let kind = match gate::classify(&envelope) {
            Ok(kind) => kind,
            Err(reason) => return reject(reason),
        };
        // Step 2: the fail-closed sender policy. A confirmation of a direct reply is attributed
        // to that reply's recipient when it names no sender.
        let sender = match &kind {
            SidecarEventKind::Message(m) => Some(m.sender_id.clone()),
            SidecarEventKind::App { sender_id } => sender_id.clone(),
            SidecarEventKind::DeliveryConfirmed(c) => match self.db.outbound(&c.request_id) {
                // A group reply has no single recipient: its confirmation must name its sender.
                Ok(Some(row)) if row.slot_id == slot_id => {
                    match c
                        .sender_id
                        .clone()
                        .or(Some(row.recipient_id).filter(|r| !r.is_empty()))
                    {
                        Some(sender) => Some(sender),
                        None => return reject("group confirmation without senderId"),
                    }
                }
                Ok(_) => return reject("confirmation names no reply of this slot"),
                Err(err) => {
                    tracing::warn!(slot_id = %slot_id, %err, "sidecar receipt lookup failed");
                    return Err(Halt::NotRecorded);
                }
            },
        };
        if !gate::sender_allowed(
            &manifest.allowed_sender_ids,
            manifest.open_dm,
            sender.as_deref(),
        ) {
            return reject("sender not allowed");
        }
        // Steps 3 and 5: host-owned routing, then dispatch.
        let admitted = match kind {
            SidecarEventKind::Message(msg) => {
                self.admit_message(&manifest, &key, pinned_route, msg).await
            }
            SidecarEventKind::DeliveryConfirmed(c) => self
                .db
                .confirm_outbound(
                    &slot_id,
                    &c.request_id,
                    c.external_message_id.as_deref(),
                    now_ms(),
                )
                .map(|_| None),
            SidecarEventKind::App { sender_id } => self
                .app_sink()
                .on_sidecar_event(SidecarAppEvent {
                    slot_id: slot_id.clone(),
                    event_type: envelope.event_type.clone(),
                    dedup_key: key.clone(),
                    sender_id,
                    target_bot_id: manifest.target_bot_id.clone(),
                    payload: envelope.payload.clone(),
                })
                .await
                .map(|()| None),
        };
        match admitted {
            // Only now, after downstream admission, the row turns Delivered and the cursor moves.
            Ok(thread_id) => finish(InboundOutcome::Delivered, thread_id.as_deref()),
            Err(err) => match self.db.note_inbound_attempt(&slot_id, &key, now_ms()) {
                Ok(attempts) if attempts >= MAX_INBOUND_ATTEMPTS => {
                    tracing::warn!(slot_id = %slot_id, attempts, %err, "sidecar event given up");
                    finish(InboundOutcome::Failed, None)
                }
                Ok(attempts) => {
                    tracing::warn!(slot_id = %slot_id, attempts, %err, "sidecar event not admitted yet");
                    Err(Halt::NotAdmitted { attempts })
                }
                // The attempt could not be counted: keep the row Pending, never give it up here.
                Err(count_err) => {
                    tracing::warn!(slot_id = %slot_id, %err, %count_err, "sidecar event not admitted yet");
                    Err(Halt::NotAdmitted {
                        attempts: prior_attempts.saturating_add(1),
                    })
                }
            },
        }
    }

    /// Hands a message to the host as an unlinked external sender on the slot's own bot, runtime
    /// mode and attachment policy; nothing in the event can change those. The thread is pinned
    /// on the row before the first dispatch, so a replay after a settings change goes to the
    /// same thread (the host dedups the request id within it).
    async fn admit_message(
        &self,
        manifest: &SidecarSlotManifest,
        key: &str,
        pinned_route: Option<(String, String)>,
        msg: gate::InboundMessage,
    ) -> Result<Option<String>, String> {
        let sink = self
            .inbound_sink()
            .ok_or_else(|| "host inbound sink not started".to_owned())?;
        let conversation_key = gate::conversation_key(&msg);
        let (thread_id, bot_key) = match pinned_route {
            Some(route) => route,
            None => {
                let bot_key = manifest
                    .target_bot_id
                    .as_ref()
                    .map_or("main", |b| b.as_str())
                    .to_owned();
                let derived = gate::conversation_thread_id(
                    &manifest.slot_id,
                    &manifest.base_url,
                    &bot_key,
                    &conversation_key,
                );
                self.db
                    .set_inbound_route(&manifest.slot_id, key, &derived, &bot_key)?;
                (derived, bot_key)
            }
        };
        let target_bot_id =
            (bot_key != "main").then(|| goat2_contracts::BotId::new(bot_key.as_str()));
        let existing = self.db.conversation(&thread_id)?;
        // Replies of a direct conversation go to its sender; a group conversation's replies go
        // to the conversation (no single recipient).
        let recipient = if msg.conversation_id.is_none() {
            msg.sender_id.clone()
        } else {
            String::new()
        };
        self.db.upsert_conversation(&SidecarConversation {
            thread_id: thread_id.clone(),
            slot_id: manifest.slot_id.clone(),
            conversation_key: format!("bot:{bot_key}|{conversation_key}"),
            sender_id: recipient,
            conversation_id: msg.conversation_id.clone(),
            notified_seq: 0,
        })?;
        let inbound = UnifiedInboundMessage {
            platform: ChannelPlatform::Sidecar,
            connection_id: manifest.slot_id.clone(),
            conversation_key: format!("sidecar:{}:{conversation_key}", manifest.slot_id),
            existing_thread_id: existing.map(|c| c.thread_id),
            suggested_thread_id: thread_id,
            input_source: InputSource::Sidecar {
                slot_id: manifest.slot_id.clone(),
                slot_name: Some(manifest.display_name.clone()),
                platform_name: msg.platform_name.clone(),
                sender_id: msg.sender_id.clone(),
                sender_name: msg.sender_name.clone(),
                conversation_id: msg.conversation_id.clone(),
                room_name: msg.room_name.clone(),
                is_direct_message: msg.is_direct_message,
                event_key: key.to_owned(),
            },
            sender_id: msg.sender_id.clone(),
            linked: false,
            text: gate::frame_untrusted_external_app_payload(
                &format!("sidecar:{}", manifest.slot_id),
                &gate::message_text_with_attachment_notices(&msg, manifest.allow_attachments),
            ),
            effective_runtime_mode: manifest.effective_runtime_mode.clone(),
            target_bot_id,
            client_request_id: format!("sidecar:{}:{key}", manifest.slot_id),
            attachments: Vec::new(),
            auth_header_value: None,
        };
        // A sidecar shows no progress, and its conversation is stored before the delivery.
        sink.deliver_inbound(inbound, &|_| {})
            .await
            .map(|tid| Some(tid.as_str().to_owned()))
    }

    /// Reads a sidecar thread's new replies and persists them as `PendingSend` (advancing the
    /// conversation's reply cursor in the same transaction), then flushes the slot. A read or
    /// write that fails marks the thread for the retry tick.
    pub(super) async fn collect_replies(
        &self,
        sink: &dyn UnifiedChannelInboundSink,
        tid: &ThreadId,
    ) {
        let conv = match self.db.conversation(tid.as_str()) {
            Ok(Some(conv)) => conv,
            Ok(None) => return self.mark_thread_dirty(tid.as_str(), false),
            Err(err) => {
                tracing::warn!(%err, "sidecar conversation lookup failed");
                return self.mark_thread_dirty(tid.as_str(), true);
            }
        };
        let (items, last) = match sink.read_thread_reply_items(tid, conv.notified_seq).await {
            Ok(read) => read,
            Err(err) => {
                tracing::debug!(%err, "sidecar thread replies not readable yet");
                return self.mark_thread_dirty(tid.as_str(), true);
            }
        };
        if last > conv.notified_seq {
            let replies: Vec<NewOutbound> = items
                .into_iter()
                .filter(|i| i.seq > conv.notified_seq && !i.text.trim().is_empty())
                .map(|i| NewOutbound {
                    request_id: gate::outbound_request_id(
                        tid.as_str(),
                        i.run_id.as_deref().unwrap_or(""),
                        i.seq,
                    ),
                    reply_seq: i.seq,
                    text: i.text,
                })
                .collect();
            match self
                .db
                .persist_pending_replies(&conv, &replies, last, now_ms())
            {
                Ok(true) => {}
                // The route was retired while the read ran (an endpoint change): nothing to send.
                Ok(false) => return self.mark_thread_dirty(tid.as_str(), false),
                Err(err) => {
                    tracing::warn!(%err, "could not persist sidecar replies; they are read again");
                    return self.mark_thread_dirty(tid.as_str(), true);
                }
            }
        }
        self.mark_thread_dirty(tid.as_str(), false);
        self.flush_slot(&conv.slot_id).await;
    }

    /// Sends the slot's `PendingSend` rows in order. Every retry reuses the row's request id. The
    /// slot state is checked before every POST; a 401/403 fails the row as `Unauthorized`,
    /// alerts the owner once and stops (the slot halts itself; no retry loop).
    pub(super) async fn flush_slot(&self, slot_id: &str) {
        let _flush = self.flush_lock.lock().await;
        let Some(slot) = self.registry.get(slot_id) else {
            return;
        };
        let rows = match self.db.pending_outbound(slot_id) {
            Ok(rows) => rows,
            Err(err) => {
                tracing::warn!(slot_id = %slot_id, %err, "could not read pending sidecar replies");
                return;
            }
        };
        for row in rows {
            // In order: a held reply that is not due yet holds the later ones too.
            if slot_stopped(slot.summary().state) || row.next_attempt_at_ms > now_ms() {
                return;
            }
            let mut metadata = json!({ "replySeq": row.reply_seq });
            if !row.recipient_id.is_empty() {
                metadata["recipientId"] = json!(row.recipient_id);
            }
            let message = SidecarOutboundMessage {
                request_id: row.request_id.clone(),
                kind: "reply".to_owned(),
                thread_id: row.conversation_id.clone(),
                text: Some(row.text.clone()),
                metadata: Some(metadata),
            };
            let rejected = Some(SidecarDeliveryFailureReason::Rejected);
            let (state, failure, status, external_id, stop) = if let Err(hold) =
                crate::unified_runtime::check_channel_egress(
                    "sidecar",
                    slot_id,
                    &row.request_id,
                    &row.text,
                ) {
                self.alert_once(slot_id, hold.confirmation_prompt);
                (
                    SidecarDeliveryReceiptState::Failed,
                    rejected,
                    None,
                    None,
                    false,
                )
            } else {
                match slot.send_message(message).await {
                    Ok(ack) => {
                        let ack_fields = gate::allowlisted_ack(ack.body.as_ref());
                        if ack_fields.accepted == Some(false) {
                            (
                                SidecarDeliveryReceiptState::Failed,
                                rejected,
                                Some(ack.status),
                                ack_fields.external_message_id,
                                false,
                            )
                        } else {
                            (
                                SidecarDeliveryReceiptState::SidecarAccepted,
                                None,
                                Some(ack.status),
                                ack_fields.external_message_id,
                                false,
                            )
                        }
                    }
                    Err(SidecarError::Unauthorized { status }) => {
                        self.alert_once(
                        slot_id,
                        format!("The sidecar refused the bearer token (HTTP {status}). Replies are held until the token is updated."),
                    );
                        (
                            SidecarDeliveryReceiptState::Failed,
                            Some(SidecarDeliveryFailureReason::Unauthorized),
                            Some(status),
                            None,
                            true,
                        )
                    }
                    Err(SidecarError::UnexpectedStatus { status, .. })
                        if (400..500).contains(&status) && !matches!(status, 408 | 425 | 429) =>
                    {
                        (
                            SidecarDeliveryReceiptState::Failed,
                            rejected,
                            Some(status),
                            None,
                            false,
                        )
                    }
                    // Our own message cannot be sent as it is: retrying the same bytes cannot help.
                    Err(SidecarError::RequestTooLarge { .. } | SidecarError::Serialization(_)) => (
                        SidecarDeliveryReceiptState::Failed,
                        rejected,
                        None,
                        None,
                        false,
                    ),
                    Err(err) if row.attempts.saturating_add(1) >= MAX_SEND_ATTEMPTS => {
                        tracing::warn!(slot_id = %slot_id, error = %err, "sidecar reply given up after repeated failures");
                        (
                            SidecarDeliveryReceiptState::Failed,
                            rejected,
                            None,
                            None,
                            false,
                        )
                    }
                    Err(err) => {
                        tracing::debug!(slot_id = %slot_id, error = %err, "sidecar reply send will be retried");
                        (
                            SidecarDeliveryReceiptState::PendingSend,
                            None,
                            None,
                            None,
                            true,
                        )
                    }
                }
            };
            let backoff = SEND_RETRY_BASE_MS
                .saturating_mul(1i64 << row.attempts.min(6))
                .min(SEND_RETRY_MAX_MS);
            let attempt = SendAttempt {
                state,
                failure,
                status_code: status,
                external_message_id: external_id,
                next_attempt_at_ms: now_ms().saturating_add(backoff),
            };
            if let Err(err) = self
                .db
                .record_send_attempt(&row.request_id, &attempt, now_ms())
            {
                tracing::warn!(slot_id = %slot_id, %err, "could not record sidecar send attempt");
            }
            if stop {
                break;
            }
        }
    }

    pub(super) async fn flush_all(&self) {
        for m in self.manifests.list().into_iter().filter(|m| m.enabled) {
            self.flush_slot(&m.slot_id).await;
        }
    }
}

/// Collects replies of sidecar threads as the host wakes them, and on every tick collects the
/// threads a failed read left behind and retries held sends. Without a slot or such a thread it rests.
pub(super) async fn run_outbound_loop(
    bridge: Arc<SidecarBridge>,
    sink: Arc<dyn UnifiedChannelInboundSink>,
    mut updates: Option<mpsc::UnboundedReceiver<ThreadId>>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut retry = tokio::time::interval(OUTBOUND_RETRY_INTERVAL);
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            tid = async {
                match updates.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => match tid {
                Some(tid) if tid.as_str().starts_with(SIDECAR_CONVERSATION_THREAD_PREFIX) => {
                    bridge.collect_replies(sink.as_ref(), &tid).await;
                }
                Some(_) => {}
                None => updates = None,
            },
            () = bridge.slot_registered.notified() => {}
            _ = retry.tick(), if bridge.may_retry_outbound() => {
                #[cfg(test)]
                bridge.retry_passes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                for tid in bridge.dirty_threads() {
                    bridge.collect_replies(sink.as_ref(), &ThreadId::new(tid)).await;
                }
                bridge.flush_all().await;
            }
        }
    }
}
