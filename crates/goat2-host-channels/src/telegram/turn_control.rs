//! Telegram active-turn typing indicator (`sendChatAction("typing")`) and inline `Stop` button
//! lifecycle with strict fail-closed callback-query authorization.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{ChannelAuthMode, ChannelScope, RuntimeMode, ThreadId};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};

use crate::slack::lease::LeaseError;

use super::InboundOrigin;
use super::bot_api::{InlineKeyboardButton, InlineKeyboardMarkup};
use super::format::{build_conversation_key, normalize_message_thread_id};
use super::manager::{TelegramChannelManager, TelegramManagerError};
use super::manager_inbound::{TelegramAuthDenyReason, TelegramInboundEvent};

/// Callback-data prefix for Telegram inline `Stop` buttons (`"goat:stop:<32-hex>"`, 42 bytes).
pub const TELEGRAM_STOP_CALLBACK_PREFIX: &str = "goat:stop:";
/// Default cadence for periodic `sendChatAction("typing")` refreshes (Telegram expires at ~5s).
pub const DEFAULT_TYPING_INTERVAL: Duration = Duration::from_secs(4);
/// Delay before posting the ephemeral `"Working…"` message with the inline `Stop` button.
pub const DEFAULT_STOP_BUTTON_DELAY: Duration = Duration::from_secs(1);
/// Hard safety ceiling on a single typing indicator loop so runaway loops are impossible.
pub const MAX_TYPING_DURATION: Duration = Duration::from_secs(600);
/// Hard upper bound on concurrently tracked Telegram turns.
pub const MAX_ACTIVE_TELEGRAM_TURNS: usize = 2048;

/// Returns `true` when `callback_data` targets the Telegram inline `Stop` button handler.
pub fn is_stop_callback_data(data: &str) -> bool {
    data.trim().starts_with(TELEGRAM_STOP_CALLBACK_PREFIX)
}

/// Builds the inline keyboard markup carrying a single `Stop` button bound to `stop_token`.
pub fn build_stop_reply_markup(stop_token: &str) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup {
        inline_keyboard: vec![vec![InlineKeyboardButton {
            text: "Stop".to_owned(),
            callback_data: Some(format!("{TELEGRAM_STOP_CALLBACK_PREFIX}{stop_token}")),
            url: None,
        }]],
    }
}

/// Empty inline keyboard markup used to clear the `Stop` button when a turn ends or is stopped.
pub fn empty_reply_markup() -> InlineKeyboardMarkup {
    InlineKeyboardMarkup {
        inline_keyboard: Vec::new(),
    }
}

/// Outcome of a single `sendChatAction("typing")` emission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypingSendResult {
    Sent,
    RetryableError,
    PermanentError,
}

/// Transport seam for Telegram typing/status/callback API calls (injectable for deterministic tests).
#[async_trait]
pub trait TelegramTurnTransport: Send + Sync {
    async fn send_typing(
        &self,
        connection_id: &str,
        chat_id: &str,
        message_thread_id: Option<i64>,
    ) -> TypingSendResult;

    async fn send_stop_status_message(
        &self,
        connection_id: &str,
        chat_id: &str,
        message_thread_id: Option<i64>,
        text: &str,
        reply_markup: InlineKeyboardMarkup,
    ) -> Option<i64>;

    async fn edit_status_message(
        &self,
        connection_id: &str,
        chat_id: &str,
        message_id: i64,
        text: &str,
        reply_markup: InlineKeyboardMarkup,
    );

    async fn delete_status_message(&self, connection_id: &str, chat_id: &str, message_id: i64);

    async fn answer_callback_query(
        &self,
        connection_id: &str,
        chat_id: &str,
        callback_query_id: &str,
        text: Option<&str>,
        show_alert: bool,
    );
}

/// Timing configuration for [`TelegramTurnTracker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelegramTurnConfig {
    pub typing_interval: Duration,
    pub stop_button_delay: Duration,
    pub max_typing_duration: Duration,
    pub max_active_turns: usize,
}

impl Default for TelegramTurnConfig {
    fn default() -> Self {
        Self {
            typing_interval: DEFAULT_TYPING_INTERVAL,
            stop_button_delay: DEFAULT_STOP_BUTTON_DELAY,
            max_typing_duration: MAX_TYPING_DURATION,
            max_active_turns: MAX_ACTIVE_TELEGRAM_TURNS,
        }
    }
}

/// Parameters for starting a tracked Telegram turn.
#[derive(Debug, Clone)]
pub struct StartTelegramTurnRequest {
    pub connection_id: String,
    pub conversation_key: String,
    pub chat_id: String,
    pub message_thread_id: Option<i64>,
    pub initiator_user_id: String,
    pub thread_id: ThreadId,
}

/// Verified callback-query input passed to [`TelegramTurnTracker::handle_stop_callback`].
#[derive(Debug, Clone)]
pub struct StopCallbackRequest {
    pub connection_id: String,
    pub chat_id: String,
    pub normalized_message_thread_id: Option<i64>,
    pub user_id: String,
    pub callback_query_id: String,
    pub callback_data: String,
    pub callback_message_id: Option<i64>,
    pub stop_ceiling: RuntimeMode,
}

/// Result of handling an inline `Stop` callback query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopCallbackOutcome {
    Stopped {
        thread_id: ThreadId,
        interrupted: bool,
    },
    UnknownOrExpired,
    Unauthorized,
}

/// Pre-admission verification result for a `goat:stop:` callback query on [`TelegramChannelManager`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopPrecheckOutcome {
    Allowed { stop_ceiling: RuntimeMode },
    Duplicate,
    OwnMessage,
    Denied { reason: TelegramAuthDenyReason },
    RejectedStaleLease { error: LeaseError },
}

impl TelegramChannelManager {
    /// Mirrors every pre-admission guard of [`Self::admit_from_transport`] for a `goat:stop:`
    /// callback query: origin check, lease fence, bot-loop guard, enabled/non-empty check, dedup,
    /// `ChannelScope::Listed`, and live `Linked`/`Workspace` authorization with runtime-mode cap.
    pub(crate) fn precheck_stop_callback(
        &self,
        event: &TelegramInboundEvent,
        origin: Option<InboundOrigin>,
        now_ms: u64,
    ) -> Result<StopPrecheckOutcome, TelegramManagerError> {
        let stored = self
            .connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&event.connection_id)
            .cloned()
            .ok_or_else(|| TelegramManagerError::ConnectionNotFound(event.connection_id.clone()))?;

        let mismatched = match origin {
            Some(InboundOrigin::Managed) => {
                stored.persisted.mode != goat2_contracts::ChannelConnectionMode::OAuthManaged
                    || stored.persisted.chat_id.as_ref() != Some(&event.chat_id)
            }
            Some(InboundOrigin::Poll(generation)) => {
                stored.persisted.mode != goat2_contracts::ChannelConnectionMode::Byob
                    || generation != stored.poll_generation
            }
            None => false,
        };
        if mismatched {
            return Ok(StopPrecheckOutcome::Denied {
                reason: TelegramAuthDenyReason::ChatNotAllowed {
                    chat_id: event.chat_id.clone(),
                },
            });
        }

        if let Err(error) = self.leases.verify_fence(
            &event.connection_id,
            &event.holder_machine_id,
            event.lease_seq,
            now_ms,
        ) {
            return Ok(StopPrecheckOutcome::RejectedStaleLease { error });
        }

        let is_own_bot = stored
            .persisted
            .bot_id
            .as_deref()
            .is_some_and(|bid| bid.trim() == event.user_id.trim());
        if event.is_bot || is_own_bot {
            return Ok(StopPrecheckOutcome::OwnMessage);
        }

        if !stored.persisted.enabled {
            return Ok(StopPrecheckOutcome::Denied {
                reason: TelegramAuthDenyReason::ConnectionDisabled,
            });
        }
        let chat_id = event.chat_id.trim();
        let user_id = event.user_id.trim();
        if chat_id.is_empty() {
            return Ok(StopPrecheckOutcome::Denied {
                reason: TelegramAuthDenyReason::EmptyChatId,
            });
        }
        if user_id.is_empty() {
            return Ok(StopPrecheckOutcome::Denied {
                reason: TelegramAuthDenyReason::EmptyUserId,
            });
        }

        if self.store.is_duplicate_event(
            &event.connection_id,
            event.update_id,
            event.callback_query_id.as_deref(),
            now_ms,
        )? {
            return Ok(StopPrecheckOutcome::Duplicate);
        }

        let normalized_thread_id = normalize_message_thread_id(event.message_thread_id);
        let conversation_key = build_conversation_key(chat_id, normalized_thread_id);
        if !event.is_direct_message
            && stored.persisted.channel_scope == ChannelScope::Listed
            && !stored
                .persisted
                .allowed_scope_ids
                .iter()
                .any(|s| s.trim() == chat_id || s.trim() == conversation_key)
        {
            return Ok(StopPrecheckOutcome::Denied {
                reason: TelegramAuthDenyReason::ChatNotAllowed {
                    chat_id: chat_id.to_owned(),
                },
            });
        }

        let linked_row = self
            .store
            .lookup_linked_user(&event.connection_id, user_id)?;
        let stop_ceiling = match (stored.persisted.auth_mode, linked_row) {
            (_, Some(link)) => link.runtime_mode_ceiling,
            (ChannelAuthMode::Linked, None) => {
                return Ok(StopPrecheckOutcome::Denied {
                    reason: TelegramAuthDenyReason::AccountNotLinked,
                });
            }
            (ChannelAuthMode::Workspace, None) => {
                // Match Slack Stop policy: never let an unlinked Workspace user interrupt an
                // elevated full-access session.
                if stored.persisted.unlinked_runtime_mode_ceiling == RuntimeMode::FullAccess {
                    RuntimeMode::Auto
                } else {
                    stored.persisted.unlinked_runtime_mode_ceiling.clone()
                }
            }
        };

        Ok(StopPrecheckOutcome::Allowed { stop_ceiling })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusMessageState {
    Pending,
    Sending,
    Sent(i64),
}

struct ActiveTurn {
    turn_id: u64,
    stop_token: String,
    connection_id: String,
    chat_id: String,
    message_thread_id: Option<i64>,
    initiator_user_id: String,
    thread_id: ThreadId,
    status_message: StatusMessageState,
    cancel_tx: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct TrackerState {
    by_thread: HashMap<String, ActiveTurn>,
    token_to_thread: HashMap<String, String>,
}

/// Coordinates active Telegram turn typing indicators and inline `Stop` button callbacks.
pub struct TelegramTurnTracker {
    config: TelegramTurnConfig,
    next_turn_id: AtomicU64,
    state: Mutex<TrackerState>,
}

impl Default for TelegramTurnTracker {
    fn default() -> Self {
        Self::new(TelegramTurnConfig::default())
    }
}

impl Drop for TelegramTurnTracker {
    fn drop(&mut self) {
        self.stop_all();
    }
}

impl TelegramTurnTracker {
    pub fn new(config: TelegramTurnConfig) -> Self {
        Self {
            config,
            next_turn_id: AtomicU64::new(1),
            state: Mutex::new(TrackerState::default()),
        }
    }

    pub fn active_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .by_thread
            .len()
    }

    /// Starts tracking an active Telegram turn: emits `sendChatAction("typing")` immediately and
    /// periodically until cancelled, and posts a `"Working…"` status message with an inline `Stop`
    /// button after `config.stop_button_delay` if `is_running` still reports the turn active.
    ///
    /// Returns the opaque 128-bit `stop_token` (for testing) or `None` if capacity is full.
    pub fn start_turn<F, Fut>(
        self: &Arc<Self>,
        req: StartTelegramTurnRequest,
        transport: Arc<dyn TelegramTurnTransport>,
        is_running: F,
    ) -> Option<String>
    where
        F: Fn(ThreadId) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = bool> + Send + 'static,
    {
        let normalized_thread_id = normalize_message_thread_id(req.message_thread_id);
        let tid_key = req.thread_id.as_str().to_owned();
        let turn_id = self.next_turn_id.fetch_add(1, Ordering::Relaxed);
        let stop_token = uuid::Uuid::new_v4().simple().to_string();
        let (cancel_tx, mut cancel_rx) = watch::channel(false);

        let superseded = {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let prev = st.by_thread.remove(&tid_key);
            if let Some(ref old) = prev {
                st.token_to_thread.remove(&old.stop_token);
            }
            if st.by_thread.len() >= self.config.max_active_turns {
                if let Some(old) = prev {
                    let _ = old.cancel_tx.send(true);
                    if let Some(h) = old.task {
                        h.abort();
                    }
                }
                return None;
            }
            st.token_to_thread
                .insert(stop_token.clone(), tid_key.clone());
            st.by_thread.insert(
                tid_key.clone(),
                ActiveTurn {
                    turn_id,
                    stop_token: stop_token.clone(),
                    connection_id: req.connection_id.clone(),
                    chat_id: req.chat_id.clone(),
                    message_thread_id: normalized_thread_id,
                    initiator_user_id: req.initiator_user_id,
                    thread_id: req.thread_id.clone(),
                    status_message: StatusMessageState::Pending,
                    cancel_tx,
                    task: None,
                },
            );
            prev
        };

        if let Some(old) = superseded {
            let _ = old.cancel_tx.send(true);
            if let Some(h) = old.task {
                h.abort();
            }
            if let StatusMessageState::Sent(msg_id) = old.status_message {
                let t = transport.clone();
                tokio::spawn(async move {
                    t.delete_status_message(&old.connection_id, &old.chat_id, msg_id)
                        .await;
                });
            }
        }

        let tracker = Arc::clone(self);
        let config = self.config;
        let cid = req.connection_id;
        let chat_id = req.chat_id;
        let tid = req.thread_id;
        let token_for_task = stop_token.clone();
        let tid_key_for_task = tid_key.clone();

        let handle = tokio::spawn(async move {
            let started_at = Instant::now();
            let hard_deadline = started_at + config.max_typing_duration;
            let mut stop_button_at = Some(started_at + config.stop_button_delay);

            if *cancel_rx.borrow() {
                return;
            }
            if transport
                .send_typing(&cid, &chat_id, normalized_thread_id)
                .await
                == TypingSendResult::PermanentError
            {
                tracker.clear_turn_if_same(&tid_key_for_task, turn_id);
                return;
            }

            let mut next_typing_at = Instant::now() + config.typing_interval;

            loop {
                if *cancel_rx.borrow() || Instant::now() >= hard_deadline {
                    break;
                }
                tokio::select! {
                    biased;
                    changed = cancel_rx.changed() => {
                        if changed.is_err() || *cancel_rx.borrow() {
                            break;
                        }
                    }
                    () = sleep_until(hard_deadline) => {
                        break;
                    }
                    () = async {
                        if let Some(at) = stop_button_at {
                            sleep_until(at).await;
                        }
                    }, if stop_button_at.is_some() => {
                        stop_button_at = None;
                        if *cancel_rx.borrow() {
                            break;
                        }
                        if !is_running(tid.clone()).await {
                            tracker.finish_turn_if_same(&tid_key_for_task, turn_id, &transport).await;
                            return;
                        }
                        if !tracker.mark_status_sending(&tid_key_for_task, turn_id) {
                            break;
                        }
                        let sent_id = transport
                            .send_stop_status_message(
                                &cid,
                                &chat_id,
                                normalized_thread_id,
                                "Working\u{2026}",
                                build_stop_reply_markup(&token_for_task),
                            )
                            .await;
                        if let Some(msg_id) = sent_id
                            && !tracker.record_status_sent(&tid_key_for_task, turn_id, msg_id)
                        {
                            // Turn finished or was stopped while sendMessage was in flight: clean up immediately.
                            transport.delete_status_message(&cid, &chat_id, msg_id).await;
                            return;
                        }
                    }
                    () = sleep_until(next_typing_at) => {
                        if *cancel_rx.borrow() {
                            break;
                        }
                        if !is_running(tid.clone()).await {
                            tracker.finish_turn_if_same(&tid_key_for_task, turn_id, &transport).await;
                            return;
                        }
                        if transport
                            .send_typing(&cid, &chat_id, normalized_thread_id)
                            .await
                            == TypingSendResult::PermanentError
                        {
                            break;
                        }
                        next_typing_at = Instant::now() + config.typing_interval;
                    }
                }
            }
            tracker
                .finish_turn_if_same(&tid_key_for_task, turn_id, &transport)
                .await;
        });

        {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(active) = st.by_thread.get_mut(&tid_key)
                && active.turn_id == turn_id
            {
                active.task = Some(handle);
            } else {
                handle.abort();
            }
        }

        Some(stop_token)
    }

    fn mark_status_sending(&self, tid_key: &str, turn_id: u64) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(turn) = st.by_thread.get_mut(tid_key) else {
            return false;
        };
        if turn.turn_id != turn_id || turn.status_message != StatusMessageState::Pending {
            return false;
        }
        turn.status_message = StatusMessageState::Sending;
        true
    }

    fn record_status_sent(&self, tid_key: &str, turn_id: u64, message_id: i64) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(turn) = st.by_thread.get_mut(tid_key) else {
            return false;
        };
        if turn.turn_id != turn_id || turn.status_message != StatusMessageState::Sending {
            return false;
        }
        turn.status_message = StatusMessageState::Sent(message_id);
        true
    }

    fn clear_turn_if_same(&self, tid_key: &str, turn_id: u64) {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if st
            .by_thread
            .get(tid_key)
            .is_some_and(|t| t.turn_id == turn_id)
            && let Some(removed) = st.by_thread.remove(tid_key)
        {
            st.token_to_thread.remove(&removed.stop_token);
            let _ = removed.cancel_tx.send(true);
        }
    }

    async fn finish_turn_if_same(
        &self,
        tid_key: &str,
        turn_id: u64,
        transport: &Arc<dyn TelegramTurnTransport>,
    ) {
        let removed = {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if st
                .by_thread
                .get(tid_key)
                .is_some_and(|t| t.turn_id == turn_id)
            {
                let turn = st.by_thread.remove(tid_key);
                if let Some(ref t) = turn {
                    st.token_to_thread.remove(&t.stop_token);
                }
                turn
            } else {
                None
            }
        };
        if let Some(turn) = removed {
            let _ = turn.cancel_tx.send(true);
            if let StatusMessageState::Sent(msg_id) = turn.status_message {
                transport
                    .delete_status_message(&turn.connection_id, &turn.chat_id, msg_id)
                    .await;
            }
        }
    }

    /// Cancels typing and removes the inline `Stop` status message for `thread_id` when a turn ends.
    pub async fn finish_thread(&self, thread_id: &str, transport: &Arc<dyn TelegramTurnTransport>) {
        let removed = {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let turn = st.by_thread.remove(thread_id);
            if let Some(ref t) = turn {
                st.token_to_thread.remove(&t.stop_token);
            }
            turn
        };
        if let Some(turn) = removed {
            let _ = turn.cancel_tx.send(true);
            if let StatusMessageState::Sent(msg_id) = turn.status_message {
                transport
                    .delete_status_message(&turn.connection_id, &turn.chat_id, msg_id)
                    .await;
            }
        }
    }

    /// Handles an inline `Stop` callback query fail-closed:
    /// - Rejects unknown, expired, or foreign callback tokens without touching any active turn.
    /// - Verifies exact match on `(connection_id, chat_id, message_thread_id, initiator_user_id)`
    ///   and optional `status_message_id`.
    /// - On authorization, cancels typing immediately, invokes `interrupt_fn`, answers the callback
    ///   query once, and edits the status message to `"Stopped."` with an empty keyboard.
    pub async fn handle_stop_callback<F, Fut>(
        &self,
        req: StopCallbackRequest,
        transport: &Arc<dyn TelegramTurnTransport>,
        interrupt_fn: F,
    ) -> StopCallbackOutcome
    where
        F: FnOnce(ThreadId, RuntimeMode, String) -> Fut,
        Fut: Future<Output = Result<bool, String>>,
    {
        let Some(token) = req
            .callback_data
            .trim()
            .strip_prefix(TELEGRAM_STOP_CALLBACK_PREFIX)
            .map(str::trim)
            .filter(|t| !t.is_empty() && !t.chars().any(char::is_control))
        else {
            transport
                .answer_callback_query(
                    &req.connection_id,
                    &req.chat_id,
                    &req.callback_query_id,
                    Some("Nothing to stop."),
                    false,
                )
                .await;
            return StopCallbackOutcome::UnknownOrExpired;
        };

        enum Lookup {
            Unknown,
            Unauthorized,
            Matched(ActiveTurn),
        }

        let lookup = {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            match st.token_to_thread.get(token).cloned() {
                None => Lookup::Unknown,
                Some(tid_key) => {
                    if let Some(turn) = st.by_thread.get(&tid_key) {
                        let authorized = turn.connection_id == req.connection_id
                            && turn.chat_id == req.chat_id
                            && turn.message_thread_id == req.normalized_message_thread_id
                            && turn.initiator_user_id == req.user_id
                            && match turn.status_message {
                                StatusMessageState::Sent(expected) => {
                                    req.callback_message_id == Some(expected)
                                }
                                _ => true,
                            };
                        if !authorized {
                            Lookup::Unauthorized
                        } else {
                            st.token_to_thread.remove(token);
                            match st.by_thread.remove(&tid_key) {
                                Some(matched) => Lookup::Matched(matched),
                                None => Lookup::Unknown,
                            }
                        }
                    } else {
                        st.token_to_thread.remove(token);
                        Lookup::Unknown
                    }
                }
            }
        };

        match lookup {
            Lookup::Unknown => {
                transport
                    .answer_callback_query(
                        &req.connection_id,
                        &req.chat_id,
                        &req.callback_query_id,
                        Some("Nothing to stop."),
                        false,
                    )
                    .await;
                StopCallbackOutcome::UnknownOrExpired
            }
            Lookup::Unauthorized => {
                transport
                    .answer_callback_query(
                        &req.connection_id,
                        &req.chat_id,
                        &req.callback_query_id,
                        Some("Not authorized to stop this run."),
                        true,
                    )
                    .await;
                StopCallbackOutcome::Unauthorized
            }
            Lookup::Matched(turn) => {
                match interrupt_fn(
                    turn.thread_id.clone(),
                    req.stop_ceiling,
                    "Stopped in Telegram".to_owned(),
                )
                .await
                {
                    Ok(interrupted) => {
                        let _ = turn.cancel_tx.send(true);
                        let answer_text = if interrupted {
                            "Stopped."
                        } else {
                            "Nothing to stop."
                        };
                        transport
                            .answer_callback_query(
                                &turn.connection_id,
                                &turn.chat_id,
                                &req.callback_query_id,
                                Some(answer_text),
                                false,
                            )
                            .await;
                        if let StatusMessageState::Sent(msg_id) = turn.status_message {
                            transport
                                .edit_status_message(
                                    &turn.connection_id,
                                    &turn.chat_id,
                                    msg_id,
                                    if interrupted {
                                        "Stopped."
                                    } else {
                                        "Run already finished."
                                    },
                                    empty_reply_markup(),
                                )
                                .await;
                        }
                        StopCallbackOutcome::Stopped {
                            thread_id: turn.thread_id,
                            interrupted,
                        }
                    }
                    Err(_) => {
                        let connection_id = turn.connection_id.clone();
                        let chat_id = turn.chat_id.clone();
                        {
                            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
                            let tid_key = turn.thread_id.as_str().to_owned();
                            let still_alive = turn.task.as_ref().is_none_or(|h| !h.is_finished());
                            if still_alive && !st.by_thread.contains_key(&tid_key) {
                                st.token_to_thread
                                    .insert(turn.stop_token.clone(), tid_key.clone());
                                st.by_thread.insert(tid_key, turn);
                            } else {
                                let _ = turn.cancel_tx.send(true);
                                if let Some(h) = turn.task {
                                    h.abort();
                                }
                            }
                        }
                        transport
                            .answer_callback_query(
                                &connection_id,
                                &chat_id,
                                &req.callback_query_id,
                                Some("Not authorized to stop this run."),
                                true,
                            )
                            .await;
                        StopCallbackOutcome::Unauthorized
                    }
                }
            }
        }
    }

    /// Cancels and drops all active turns belonging to `connection_id`.
    pub fn stop_connection(&self, connection_id: &str) {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let keys: Vec<String> = st
            .by_thread
            .iter()
            .filter(|(_, t)| t.connection_id == connection_id)
            .map(|(k, _)| k.clone())
            .collect();
        for k in keys {
            if let Some(turn) = st.by_thread.remove(&k) {
                st.token_to_thread.remove(&turn.stop_token);
                let _ = turn.cancel_tx.send(true);
                if let Some(h) = turn.task {
                    h.abort();
                }
            }
        }
    }

    /// Cancels and aborts all tracked turns (called on supervisor shutdown and `Drop`).
    pub fn stop_all(&self) {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.token_to_thread.clear();
        for (_, turn) in st.by_thread.drain() {
            let _ = turn.cancel_tx.send(true);
            if let Some(h) = turn.task {
                h.abort();
            }
        }
    }
}

#[cfg(test)]
#[path = "turn_control_tests.rs"]
mod tests;
