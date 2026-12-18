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
use super::ledger::{InboundBegin, InboundOutcome, NewOutbound, SidecarConversation};
use super::manifest::SidecarSlotManifest;
use super::{SidecarAppEvent, SidecarBridge, SidecarOwnerAlert, now_ms};
use crate::sidecar::{SidecarError, SidecarSlot};
use crate::unified_runtime::{UnifiedChannelInboundSink, UnifiedInboundMessage};

/// A `Pending` row whose admission failed this many times is given up (`Failed`).
pub(super) const MAX_INBOUND_ATTEMPTS: u32 = 8;
const PENDING_RETRY_INTERVAL: Duration = Duration::from_secs(15);
const OUTBOUND_RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// Where an event came from: the live stream (its id may become the committed cursor) or a
/// replayed `Pending` row (older than the cursor, never moves it).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EventOrigin {
    Live,
    Replay,
}

/// Reads one slot's events in stream order. A dropped event (a full queue) would leave a gap
/// behind a later committed cursor, so on any drop the pump discards what is queued and
/// reconnects: the sidecar resends everything after the committed cursor.
pub(super) async fn run_inbound_pump(
    bridge: Arc<SidecarBridge>,
    slot: Arc<SidecarSlot>,
    mut rx: mpsc::Receiver<SidecarEventEnvelope>,
    mut shutdown: watch::Receiver<bool>,
) {
    let slot_id = slot.slot_id().to_owned();
    let mut seen_dropped = slot.summary().events_dropped;
    let mut retry = tokio::time::interval(PENDING_RETRY_INTERVAL);
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    retry.tick().await;
    loop {
        tokio::select! {
            biased;
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            event = rx.recv() => {
                let Some(event) = event else { break };
                let dropped = slot.summary().events_dropped;
                if dropped > seen_dropped {
                    seen_dropped = dropped;
                    while rx.try_recv().is_ok() {}
                    tracing::warn!(slot_id = %slot_id, "sidecar events were dropped; resuming from the committed cursor");
                    slot.request_reconnect();
                    continue;
                }
                bridge.process_event(event, EventOrigin::Live).await;
            }
            _ = retry.tick() => bridge.replay_pending(&slot_id).await,
        }
    }
}

impl SidecarBridge {
    /// Processes the slot's `Pending` rows again (idempotent: the dedup key binds the input's
    /// client request id).
    pub(super) async fn replay_pending(&self, slot_id: &str) {
        let rows = match self.db.pending_inbound(slot_id) {
            Ok(rows) => rows,
            Err(err) => {
                tracing::warn!(slot_id = %slot_id, %err, "could not read pending sidecar events");
                return;
            }
        };
        for row in rows {
            let envelope = SidecarEventEnvelope {
                slot_id: slot_id.to_owned(),
                event_id: row.event_id,
                event_type: row.event_type,
                payload: row.payload,
                received_at_ms: now_ms(),
            };
            self.process_event(envelope, EventOrigin::Replay).await;
        }
    }

    /// The unified inbound gate, for message and non-message events alike.
    pub(super) async fn process_event(&self, envelope: SidecarEventEnvelope, origin: EventOrigin) {
        let slot_id = envelope.slot_id.clone();
        let key = gate::dedup_key(&envelope);
        let cursor = match origin {
            EventOrigin::Live => envelope.event_id.clone().filter(|id| !id.is_empty()),
            EventOrigin::Replay => None,
        };
        let now = now_ms();
        // Step 4 (receipt half): record the event as Pending before anything else, so a crash
        // from here on replays it, and a duplicate stops here.
        match self.db.begin_inbound(
            &slot_id,
            &key,
            envelope.event_id.as_deref(),
            &envelope.event_type,
            &envelope.payload,
            now,
        ) {
            Ok(InboundBegin::Done) => {
                if let Some(c) = cursor.as_deref()
                    && let Err(err) = self.db.commit_cursor(&slot_id, c, now)
                {
                    tracing::warn!(slot_id = %slot_id, %err, "could not commit sidecar cursor");
                }
                return;
            }
            Ok(InboundBegin::New | InboundBegin::Pending { .. }) => {}
            Err(err) => {
                tracing::warn!(slot_id = %slot_id, %err, "could not record sidecar event; it stays uncommitted");
                return;
            }
        }
        let finish = |outcome: InboundOutcome, thread_id: Option<&str>| {
            if let Err(err) = self.db.finish_inbound(
                &slot_id,
                &key,
                outcome,
                thread_id,
                cursor.as_deref(),
                now_ms(),
            ) {
                tracing::warn!(slot_id = %slot_id, %err, "could not finish sidecar event");
            }
        };
        let reject = |reason: &str| {
            tracing::info!(slot_id = %slot_id, reason, event_type = %envelope.event_type, "sidecar event rejected");
            finish(InboundOutcome::Rejected, None);
        };
        // Step 1: the slot exists and is on.
        let manifest = match self.manifests.load(&slot_id) {
            Ok(Some(m)) if m.enabled => m,
            Ok(_) => return reject("slot missing or disabled"),
            Err(err) => {
                tracing::warn!(slot_id = %slot_id, %err, "sidecar manifest unreadable; event stays pending");
                return;
            }
        };
        let kind = match gate::classify(&envelope) {
            Ok(kind) => kind,
            Err(reason) => return reject(reason),
        };
        // Step 2: the fail-closed sender policy. A confirmation is attributed to the recipient of
        // the reply it confirms when it names no sender.
        let sender = match &kind {
            SidecarEventKind::Message(m) => Some(m.sender_id.clone()),
            SidecarEventKind::App { sender_id } => sender_id.clone(),
            SidecarEventKind::DeliveryConfirmed(c) => match self.db.outbound(&c.request_id) {
                Ok(Some(row)) if row.slot_id == slot_id => {
                    c.sender_id.clone().or(Some(row.recipient_id))
                }
                Ok(_) => return reject("confirmation names no reply of this slot"),
                Err(err) => {
                    tracing::warn!(slot_id = %slot_id, %err, "sidecar receipt lookup failed; event stays pending");
                    return;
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
            SidecarEventKind::Message(msg) => self.admit_message(&manifest, &key, msg).await,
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
            Err(err) => {
                let attempts = self
                    .db
                    .note_inbound_attempt(&slot_id, &key, now_ms())
                    .unwrap_or(MAX_INBOUND_ATTEMPTS);
                tracing::warn!(slot_id = %slot_id, attempts, %err, "sidecar event not admitted yet");
                if attempts >= MAX_INBOUND_ATTEMPTS {
                    finish(InboundOutcome::Failed, None);
                }
            }
        }
    }

    /// Hands a message to the host as an unlinked external sender on the slot's own bot, runtime
    /// mode and attachment policy; nothing in the event can change those.
    async fn admit_message(
        &self,
        manifest: &SidecarSlotManifest,
        key: &str,
        msg: gate::InboundMessage,
    ) -> Result<Option<String>, String> {
        let sink = self
            .inbound_sink()
            .ok_or_else(|| "host inbound sink not started".to_owned())?;
        let conversation_key = gate::conversation_key(&msg);
        let thread_id = gate::conversation_thread_id(&manifest.slot_id, &conversation_key);
        let existing = self.db.conversation(&thread_id)?;
        if existing.is_none() {
            self.db.upsert_conversation(&SidecarConversation {
                thread_id: thread_id.clone(),
                slot_id: manifest.slot_id.clone(),
                conversation_key: conversation_key.clone(),
                sender_id: msg.sender_id.clone(),
                conversation_id: msg.conversation_id.clone(),
                notified_seq: 0,
            })?;
        }
        let inbound = UnifiedInboundMessage {
            platform: ChannelPlatform::Sidecar,
            connection_id: manifest.slot_id.clone(),
            conversation_key: format!("sidecar:{}:{conversation_key}", manifest.slot_id),
            existing_thread_id: existing.map(|c| c.thread_id),
            suggested_thread_id: thread_id,
            input_source: InputSource::Sidecar {
                slot_id: manifest.slot_id.clone(),
                sender_id: msg.sender_id.clone(),
                conversation_id: msg.conversation_id.clone(),
                event_key: key.to_owned(),
            },
            sender_id: msg.sender_id.clone(),
            linked: false,
            text: gate::message_text_with_attachment_notices(&msg, manifest.allow_attachments),
            effective_runtime_mode: manifest.effective_runtime_mode.clone(),
            target_bot_id: manifest.target_bot_id.clone(),
            client_request_id: format!("sidecar:{}:{key}", manifest.slot_id),
            attachments: Vec::new(),
            auth_header_value: None,
        };
        sink.deliver_inbound(inbound)
            .await
            .map(|tid| Some(tid.as_str().to_owned()))
    }

    /// Reads a sidecar thread's new replies and persists them as `PendingSend` (advancing the
    /// conversation's reply cursor in the same transaction), then flushes the slot.
    pub(super) async fn collect_replies(
        &self,
        sink: &dyn UnifiedChannelInboundSink,
        tid: &ThreadId,
    ) {
        let conv = match self.db.conversation(tid.as_str()) {
            Ok(Some(conv)) => conv,
            Ok(None) => return,
            Err(err) => {
                tracing::warn!(%err, "sidecar conversation lookup failed");
                return;
            }
        };
        let (items, last) = match sink.read_thread_reply_items(tid, conv.notified_seq).await {
            Ok(read) => read,
            Err(err) => {
                tracing::debug!(%err, "sidecar thread replies not readable");
                return;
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
            if let Err(err) = self
                .db
                .persist_pending_replies(&conv, &replies, last, now_ms())
            {
                tracing::warn!(%err, "could not persist sidecar replies; they are read again later");
                return;
            }
        }
        self.flush_slot(&conv.slot_id).await;
    }

    /// Sends the slot's `PendingSend` rows in order. Every retry reuses the row's request id. A
    /// 401/403 fails the row as `Unauthorized` and stops (the slot halts itself; no retry loop).
    pub(super) async fn flush_slot(&self, slot_id: &str) {
        let _flush = self.flush_lock.lock().await;
        let Some(slot) = self.registry.get(slot_id) else {
            return;
        };
        if matches!(
            slot.summary().state,
            SidecarSlotState::Failed | SidecarSlotState::Stopping | SidecarSlotState::Stopped
        ) {
            return;
        }
        let rows = match self.db.pending_outbound(slot_id) {
            Ok(rows) => rows,
            Err(err) => {
                tracing::warn!(slot_id = %slot_id, %err, "could not read pending sidecar replies");
                return;
            }
        };
        for row in rows {
            let message = SidecarOutboundMessage {
                request_id: row.request_id.clone(),
                kind: "reply".to_owned(),
                thread_id: row.conversation_id.clone(),
                text: Some(row.text.clone()),
                metadata: Some(
                    json!({ "recipientId": row.recipient_id, "replySeq": row.reply_seq }),
                ),
            };
            let (state, failure, status, external_id, stop) = match slot.send_message(message).await
            {
                Ok(ack) => {
                    let ack_fields = gate::allowlisted_ack(ack.body.as_ref());
                    if ack_fields.accepted == Some(false) {
                        (
                            SidecarDeliveryReceiptState::Failed,
                            Some(SidecarDeliveryFailureReason::Rejected),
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
                    self.app_sink().on_sidecar_alert(SidecarOwnerAlert {
                        slot_id: slot_id.to_owned(),
                        message: format!("The sidecar refused the bearer token (HTTP {status}). Replies are held until the token is updated."),
                    });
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
                        Some(SidecarDeliveryFailureReason::Rejected),
                        Some(status),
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
            };
            if let Err(err) = self.db.record_send_attempt(
                &row.request_id,
                state,
                failure,
                status,
                external_id.as_deref(),
                now_ms(),
            ) {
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

/// Collects replies of sidecar threads as the host wakes them, and retries held sends.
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
            _ = retry.tick() => bridge.flush_all().await,
        }
    }
}
