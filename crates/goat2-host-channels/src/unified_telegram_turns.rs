//! Runtime glue between Telegram conversations and [crate::live_progress]: what the engine asks the host, how a
//! connection is reached, and the inbound `goat:stop:` callback.

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::ThreadId;
use goat2_host_api::ThreadLive;
use serde_json::json;
use tokio::sync::broadcast;

use crate::live_progress::hop::Hop;
use crate::live_progress::telegram::{PLATFORM, StopButton, TelegramTarget};
use crate::live_progress::telegram_draft::Drafts;
use crate::live_progress::{Detail, Follow, Lang, LiveProgress, LiveSource, ReplyState};
use crate::telegram::format::normalize_message_thread_id;
use crate::telegram::turn_control::{
    StartTelegramTurnRequest, StopCallbackRequest, StopPrecheckOutcome, TelegramStopControl,
};
use crate::telegram::{
    InboundOrigin, TelegramAuthDenyReason, TelegramDedupKeys, TelegramInboundEvent,
};

use super::{RuntimeDeps, UnifiedChannelInboundSink, now_ms, resolve_runtime_creds};

/// The host as [LiveProgress] sees it for Telegram conversations.
struct TelegramLiveSource {
    deps: RuntimeDeps,
    sink: Arc<dyn UnifiedChannelInboundSink>,
    connection: String,
}

#[async_trait]
impl LiveSource for TelegramLiveSource {
    async fn watch(&self, thread: &ThreadId) -> Option<broadcast::Receiver<ThreadLive>> {
        self.sink.watch_thread_live(thread).await
    }
    async fn busy(&self, thread: &ThreadId) -> bool {
        self.sink.is_thread_running(thread).await
    }
    fn output_ok(&self, thread: &ThreadId) -> bool {
        self.sink.live_output_allowed(thread)
    }
    fn reply_state(&self, thread: &ThreadId, since_ms: u64) -> ReplyState {
        self.deps
            .telegram
            .store()
            .reply_state(&self.connection, thread.as_str(), since_ms)
            .unwrap_or_default()
    }
}

/// How Telegram calls of this host travel.
fn hop(deps: &RuntimeDeps, sink: &Arc<dyn UnifiedChannelInboundSink>) -> Hop {
    let (creds_deps, creds_sink) = (deps.clone(), sink.clone());
    let lease_deps = deps.clone();
    Hop {
        telegram: deps.telegram.clone(),
        bridge: deps.bridge_http.clone(),
        credentials: Arc::new(move || resolve_runtime_creds(&creds_deps, creds_sink.as_ref())),
        telegram_lease: Arc::new(move |connection| {
            let seq = lease_deps
                .leases
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .telegram
                .get(connection)
                .copied();
            seq.is_some_and(|seq| {
                lease_deps
                    .telegram
                    .leases()
                    .verify_fence(connection, &lease_deps.holder_id, seq, now_ms())
                    .is_ok()
            })
        }),
    }
}

/// The person's message, as far as its progress message needs it.
pub(super) struct TelegramTurn<'a> {
    pub(super) connection: &'a str,
    pub(super) chat: &'a str,
    pub(super) topic: Option<i64>,
    pub(super) sender: &'a str,
    pub(super) thread: &'a ThreadId,
    pub(super) text: &'a str,
    /// Only a linked person in a private chat reads the plan's step text.
    pub(super) private_and_linked: bool,
    pub(super) since_ms: u64,
}

/// Starts typing and the progress message with its Stop button for the turn of one accepted message.
pub(super) fn follow_telegram_turn(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    turn: TelegramTurn<'_>,
) {
    let id = deps.live.next_id();
    let token = deps.telegram_turns.register(
        id,
        StartTelegramTurnRequest {
            connection_id: turn.connection.to_owned(),
            chat_id: turn.chat.to_owned(),
            message_thread_id: turn.topic,
            initiator_user_id: turn.sender.to_owned(),
            thread_id: turn.thread.clone(),
        },
    );
    let target = TelegramTarget {
        hop: hop(deps, sink),
        connection: turn.connection.to_owned(),
        chat: turn.chat.to_owned(),
        topic: turn.topic,
        stop: Some(StopButton {
            turns: deps.telegram_turns.clone(),
            turn: id,
            token,
        }),
    };
    let followed = deps.live.follow(
        id,
        Follow {
            thread: turn.thread.clone(),
            platform: PLATFORM,
            connection: turn.connection.to_owned(),
            channel: turn.chat.to_owned(),
            since_ms: turn.since_ms,
            lang: Lang::of(turn.text),
            detail: if turn.private_and_linked {
                Detail::Steps
            } else {
                Detail::Counts
            },
            source: Arc::new(TelegramLiveSource {
                deps: deps.clone(),
                sink: sink.clone(),
                connection: turn.connection.to_owned(),
            }),
            transport: Arc::new(target),
        },
    );
    // Drafts exist in private chats only, and show what the linked person may read.
    if followed && turn.private_and_linked && deps.live.details() {
        let drafts = Drafts {
            live: deps.live.clone(),
            sink: sink.clone(),
            id,
            thread: turn.thread.clone(),
            target: TelegramTarget {
                hop: hop(deps, sink),
                connection: turn.connection.to_owned(),
                chat: turn.chat.to_owned(),
                topic: turn.topic,
                stop: None,
            },
        };
        // Refused once the channels close.
        let _started = deps.live.spawn(drafts.run());
    }
}

/// Deletes progress messages an earlier process or connection left in this connection's chats.
pub(super) fn sweep_telegram(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    connection: &str,
) {
    let (hop, owner) = (hop(deps, sink), connection.to_owned());
    deps.live
        .sweep(PLATFORM, connection, now_ms(), move |chat| {
            Arc::new(TelegramTarget {
                hop: hop.clone(),
                connection: owner.clone(),
                chat: chat.to_owned(),
                topic: None,
                stop: None,
            })
        });
}

struct StopControl {
    live: Arc<LiveProgress>,
    hop: Hop,
}

#[async_trait]
impl TelegramStopControl for StopControl {
    fn stopping(&self, turn_id: u64) {
        self.live.stopping(turn_id);
    }
    fn refused(&self, turn_id: u64) {
        self.live.stop_refused(turn_id);
    }
    fn stopped(&self, turn_id: u64, interrupted: bool) {
        self.live.stopped(turn_id, interrupted);
    }
    async fn answer_callback_query(
        &self,
        connection_id: &str,
        chat_id: &str,
        callback_query_id: &str,
        text: Option<&str>,
        show_alert: bool,
    ) {
        let mut payload = json!({ "callback_query_id": callback_query_id });
        if let Some(text) = text {
            payload["text"] = json!(text);
        }
        if show_alert {
            payload["show_alert"] = json!(true);
        }
        let _answered = self
            .hop
            .telegram(connection_id, chat_id, "answerCallbackQuery", payload)
            .await;
    }
}

/// Handles a `goat:stop:` Telegram callback query end-to-end without ever forwarding it as an
/// agent prompt. Returns `Ok(())` when handled (whether stopped, expired, or denied), or `Err`
/// on stale lease / storage errors.
pub(super) async fn handle_telegram_stop_callback(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    event: &TelegramInboundEvent,
    origin: InboundOrigin,
    callback_query_id: &str,
) -> Result<(), String> {
    let now = now_ms();
    let precheck = deps
        .telegram
        .precheck_stop_callback(event, Some(origin), now)
        .map_err(|e| e.to_string())?;
    let control = StopControl {
        live: deps.live.clone(),
        hop: hop(deps, sink),
    };
    match precheck {
        StopPrecheckOutcome::Allowed { stop_ceiling } => {
            let req = StopCallbackRequest {
                connection_id: event.connection_id.clone(),
                chat_id: event.chat_id.trim().to_owned(),
                normalized_message_thread_id: normalize_message_thread_id(event.message_thread_id),
                user_id: event.user_id.trim().to_owned(),
                callback_query_id: callback_query_id.to_owned(),
                callback_data: event.text.clone(),
                callback_message_id: event.message_id.trim().parse::<i64>().ok(),
                stop_ceiling,
            };
            let sink_for_interrupt = sink.clone();
            let _ = deps
                .telegram_turns
                .handle_stop_callback(req, &control, move |tid, ceiling, reason| async move {
                    sink_for_interrupt
                        .interrupt_thread(&tid, ceiling, reason)
                        .await
                })
                .await;
            deps.telegram
                .commit_admitted(
                    &TelegramDedupKeys {
                        connection_id: event.connection_id.clone(),
                        update_id: event.update_id,
                        album_update_ids: Vec::new(),
                        callback_query_id: Some(callback_query_id.to_owned()),
                    },
                    now_ms(),
                )
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        StopPrecheckOutcome::Denied {
            reason: TelegramAuthDenyReason::AccountNotLinked,
        } => {
            control
                .answer_callback_query(
                    &event.connection_id,
                    event.chat_id.trim(),
                    callback_query_id,
                    Some("Link your Telegram account to GOAT first."),
                    true,
                )
                .await;
            let _ = deps.telegram.commit_admitted(
                &TelegramDedupKeys {
                    connection_id: event.connection_id.clone(),
                    update_id: event.update_id,
                    album_update_ids: Vec::new(),
                    callback_query_id: Some(callback_query_id.to_owned()),
                },
                now,
            );
            Ok(())
        }
        StopPrecheckOutcome::RejectedStaleLease { error } => Err(error.to_string()),
        StopPrecheckOutcome::Duplicate
        | StopPrecheckOutcome::OwnMessage
        | StopPrecheckOutcome::Denied { .. } => Ok(()),
    }
}
