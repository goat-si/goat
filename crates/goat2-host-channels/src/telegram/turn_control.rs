//! The inline `Stop` button of a Telegram turn: its tokens and the strict fail-closed authorization of its callback
//! queries. [crate::live_progress] owns the message the button is on.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;

use async_trait::async_trait;
use goat2_contracts::{ChannelAuthMode, ChannelScope, RuntimeMode, ThreadId};

use crate::slack::lease::LeaseError;

use super::InboundOrigin;
use super::bot_api::{InlineKeyboardButton, InlineKeyboardMarkup};
use super::format::{build_conversation_key, normalize_message_thread_id};
use super::manager::{TelegramChannelManager, TelegramManagerError};
use super::manager_inbound::{TelegramAuthDenyReason, TelegramInboundEvent};

/// Callback-data prefix for Telegram inline `Stop` buttons (`"goat:stop:<32-hex>"`, 42 bytes).
pub const TELEGRAM_STOP_CALLBACK_PREFIX: &str = "goat:stop:";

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

/// What the Stop handler needs from the task that owns the turn's message, and the callback answer.
#[async_trait]
pub trait TelegramStopControl: Send + Sync {
    /// Written to the thread's log with the interruption.
    fn reason(&self) -> &'static str {
        "Stopped in Telegram"
    }
    /// Stop is being resolved: the message is not written until [Self::stopped] or [Self::refused].
    fn stopping(&self, turn_id: u64);
    fn refused(&self, turn_id: u64);
    /// Writes the message's last text, without the button.
    fn stopped(&self, turn_id: u64, interrupted: bool);

    async fn answer_callback_query(
        &self,
        connection_id: &str,
        chat_id: &str,
        callback_query_id: &str,
        text: Option<&str>,
        show_alert: bool,
    );
}

/// Who may press the Stop button of one turn, and where.
#[derive(Debug, Clone)]
pub struct StartTelegramTurnRequest {
    pub connection_id: String,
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

struct ActiveTurn {
    stop_token: String,
    connection_id: String,
    chat_id: String,
    message_thread_id: Option<i64>,
    initiator_user_id: String,
    thread_id: ThreadId,
    /// The message carrying the button, once Telegram answered its post.
    message_id: Option<i64>,
    /// A run is active: Stop acts on it.
    active: bool,
    /// A press is being resolved: a second one does nothing.
    stopping: bool,
}

impl ActiveTurn {
    fn authorizes(&self, req: &StopCallbackRequest) -> bool {
        self.connection_id == req.connection_id
            && self.chat_id == req.chat_id
            && self.message_thread_id == req.normalized_message_thread_id
            && self.initiator_user_id == req.user_id
            && self
                .message_id
                .is_none_or(|expected| req.callback_message_id == Some(expected))
    }
}

/// The Stop buttons in chats now, by the id of the task that owns each message
/// ([crate::live_progress]). Unknown tokens act on nothing.
#[derive(Default)]
pub struct TelegramTurnTracker {
    turns: Mutex<HashMap<u64, ActiveTurn>>,
}

impl TelegramTurnTracker {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u64, ActiveTurn>> {
        self.turns.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn active_count(&self) -> usize {
        self.lock().len()
    }

    /// Registers the turn a new message belongs to and returns its opaque 128-bit Stop token. An older button of the
    /// same thread stops working.
    pub fn register(&self, turn_id: u64, req: StartTelegramTurnRequest) -> String {
        let stop_token = uuid::Uuid::new_v4().simple().to_string();
        let mut turns = self.lock();
        turns.retain(|_, turn| turn.thread_id != req.thread_id);
        turns.insert(
            turn_id,
            ActiveTurn {
                stop_token: stop_token.clone(),
                connection_id: req.connection_id,
                chat_id: req.chat_id,
                message_thread_id: normalize_message_thread_id(req.message_thread_id),
                initiator_user_id: req.initiator_user_id,
                thread_id: req.thread_id,
                message_id: None,
                active: true,
                stopping: false,
            },
        );
        stop_token
    }

    /// The button is on this message now.
    pub(crate) fn set_message(&self, turn_id: u64, message_id: i64) {
        if let Some(turn) = self.lock().get_mut(&turn_id) {
            turn.message_id = Some(message_id);
        }
    }

    /// The run ended (or a follow-up began): Stop must not reach a later run.
    pub(crate) fn set_active(&self, turn_id: u64, active: bool) {
        if let Some(turn) = self.lock().get_mut(&turn_id) {
            turn.active = active;
        }
    }

    pub(crate) fn remove(&self, turn_id: u64) {
        self.lock().remove(&turn_id);
    }

    /// Handles an inline `Stop` callback query fail-closed:
    /// - Rejects unknown, expired, or foreign callback tokens without touching any active turn.
    /// - Verifies exact match on `(connection_id, chat_id, message_thread_id, initiator_user_id)`
    ///   and, once known, the message the button is on.
    /// - On authorization, holds the message, invokes `interrupt_fn`, answers the callback query once, and lets the
    ///   message's task write the outcome. A refusal leaves the turn and its button as they were.
    pub async fn handle_stop_callback<F, Fut>(
        &self,
        req: StopCallbackRequest,
        control: &dyn TelegramStopControl,
        interrupt_fn: F,
    ) -> StopCallbackOutcome
    where
        F: FnOnce(ThreadId, RuntimeMode, String) -> Fut,
        Fut: Future<Output = Result<bool, String>>,
    {
        enum Press {
            Unknown,
            Unauthorized,
            Stop(u64, ThreadId),
        }
        let token = req
            .callback_data
            .trim()
            .strip_prefix(TELEGRAM_STOP_CALLBACK_PREFIX)
            .map(str::trim)
            .filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
        let press = {
            let mut turns = self.lock();
            match turns
                .iter_mut()
                .find(|(_, turn)| Some(turn.stop_token.as_str()) == token)
            {
                None => Press::Unknown,
                Some((_, turn)) if !turn.authorizes(&req) => Press::Unauthorized,
                Some((_, turn)) if turn.stopping || !turn.active => Press::Unknown,
                Some((id, turn)) => {
                    turn.stopping = true;
                    Press::Stop(*id, turn.thread_id.clone())
                }
            }
        };
        let (outcome, text, alert) = match press {
            Press::Unknown => (
                StopCallbackOutcome::UnknownOrExpired,
                "Nothing to stop.",
                false,
            ),
            Press::Unauthorized => (
                StopCallbackOutcome::Unauthorized,
                "Not authorized to stop this run.",
                true,
            ),
            Press::Stop(turn_id, thread_id) => {
                control.stopping(turn_id);
                let reason = control.reason().to_owned();
                match interrupt_fn(thread_id.clone(), req.stop_ceiling, reason).await {
                    Ok(interrupted) => {
                        self.remove(turn_id);
                        control.stopped(turn_id, interrupted);
                        let text = if interrupted {
                            "Stopped."
                        } else {
                            "Nothing to stop."
                        };
                        let outcome = StopCallbackOutcome::Stopped {
                            thread_id,
                            interrupted,
                        };
                        (outcome, text, false)
                    }
                    Err(_) => {
                        if let Some(turn) = self.lock().get_mut(&turn_id) {
                            turn.stopping = false;
                        }
                        control.refused(turn_id);
                        (
                            StopCallbackOutcome::Unauthorized,
                            "Not authorized to stop this run.",
                            true,
                        )
                    }
                }
            }
        };
        control
            .answer_callback_query(
                &req.connection_id,
                &req.chat_id,
                &req.callback_query_id,
                Some(text),
                alert,
            )
            .await;
        outcome
    }
}

#[cfg(test)]
#[path = "turn_control_tests.rs"]
mod tests;
