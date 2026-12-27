//! How a connection reaches its platform: a personal bot calls the platform itself, a one-click connection goes through
//! the channels bridge. The only file of live progress that knows the connection mode; `tests.rs` holds it to that and
//! to 150 lines.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ChannelConnectionMode, ChannelPlatform};
use serde_json::{Value, json};

use super::transport::{Cadence, HopError};
use crate::bridge_client::{BridgeError, BridgeHttpClient};
use crate::telegram::{TelegramChannelManager, is_group_chat_id, parse_chat_id};
use crate::unified_manager::now_ms;

/// The bridge credential of this host: entitlement token and node id.
type Credentials = Arc<dyn Fn() -> Option<(String, String)> + Send + Sync>;
/// Whether this host holds the connection's lease now.
type Lease = Arc<dyn Fn(&str) -> bool + Send + Sync>;

#[derive(Clone)]
pub(crate) struct Hop {
    pub(crate) telegram: Arc<TelegramChannelManager>,
    pub(crate) bridge: BridgeHttpClient,
    pub(crate) credentials: Credentials,
    pub(crate) telegram_lease: Lease,
}

impl Hop {
    fn telegram_mode(&self, connection: &str) -> Option<ChannelConnectionMode> {
        let (config, _) = self.telegram.get_connection(connection).ok().flatten()?;
        Some(config.mode)
    }

    /// One-click connections share one bot, and its limits, with every GOAT user: they write less often and stop
    /// typing once the message shows.
    pub(crate) fn telegram_cadence(&self, connection: &str, chat: &str) -> Cadence {
        let group = parse_chat_id(chat).is_ok_and(is_group_chat_id);
        let shared = self.telegram_mode(connection) == Some(ChannelConnectionMode::OAuthManaged);
        Cadence {
            // Telegram keeps typing visible for about five seconds. Align the
            // keepalive with that window so calls do not arrive early enough
            // to be coalesced or late enough to let the indicator disappear.
            typing: Duration::from_secs(5),
            typing_with_message: !shared,
            first_message: Duration::from_secs(1),
            edit: Duration::from_millis(match (shared, group) {
                (false, false) => 1_500,
                (true, false) => 2_500,
                (false, true) => 4_000,
                (true, true) => 5_000,
            }),
        }
    }

    /// One Bot API call. Answers the message id when the method returns a message.
    pub(crate) async fn telegram(
        &self,
        connection: &str,
        chat: &str,
        method: &'static str,
        payload: Value,
    ) -> Result<Option<i64>, HopError> {
        if !(self.telegram_lease)(connection) {
            return Err(HopError::NotSent(None));
        }
        // Answers go first: progress waits out every limit the shared limiter knows, and tells it a new one.
        let (limiter, now) = (self.telegram.rate_limiter(), now_ms());
        let id = parse_chat_id(chat).ok();
        if method != "answerCallbackQuery"
            && let Some(until) = id.and_then(|id| limiter.blocked_until_ms(id, now))
        {
            let wait = until.saturating_sub(now);
            return Err(HopError::NotSent(Some(Duration::from_millis(wait))));
        }
        let answer = match self.telegram_mode(connection) {
            Some(ChannelConnectionMode::Byob) => {
                let token = self.telegram.load_bot_token(connection).ok().flatten();
                let token = token.ok_or(HopError::NotSent(None))?;
                self.telegram
                    .api()
                    .live_call(&token, method, &payload)
                    .await
            }
            Some(ChannelConnectionMode::OAuthManaged) => {
                let (jwt, node) = (self.credentials)().ok_or(HopError::NotSent(None))?;
                let body = json!({"chatId": chat, "method": method, "payload": payload});
                self.bridge
                    .send_managed_outbound(&jwt, &node, ChannelPlatform::Telegram, body)
                    .await
                    .map(|answer| {
                        let id = &answer["messageId"];
                        id.as_i64().or_else(|| id.as_str()?.parse().ok())
                    })
                    .map_err(|err| bridge_error(err, "telegram_upstream_error"))
            }
            None => return Err(HopError::Forbidden),
        };
        // Neither typing nor a draft may make the answer wait.
        if !matches!(method, "sendChatAction" | "sendMessageDraft")
            && let Err(HopError::Platform {
                status: 429,
                retry_after,
                ..
            }) = &answer
        {
            let secs = retry_after.map_or(1, |wait| wait.as_secs());
            limiter.record_retry_after(id, secs, now_ms());
        }
        answer
    }
}

/// Keeps what the platform said apart from what the bridge said about this host.
pub(super) fn bridge_error(err: BridgeError, platform_code: &str) -> HopError {
    let BridgeError::HttpStatus {
        status,
        code,
        message,
        retry_after_secs,
    } = err
    else {
        return match err {
            BridgeError::InvalidRequest(_) => HopError::Forbidden,
            _ => HopError::Unknown,
        };
    };
    let retry_after = retry_after_secs.map(Duration::from_secs);
    if code == platform_code {
        return HopError::Platform {
            status,
            detail: message,
            retry_after,
        };
    }
    match status {
        429 => HopError::NotSent(retry_after),
        401 => HopError::NotSent(None),
        408 => HopError::Unknown,
        400..=499 => HopError::Forbidden,
        _ => HopError::Unknown,
    }
}
