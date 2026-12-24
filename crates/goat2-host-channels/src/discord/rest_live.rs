//! The calls of live progress on Discord. They never wait for the shared rate limiter: progress stands back, so answers go
//! first.

use std::time::Duration;

use reqwest::header::AUTHORIZATION;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::SecretToken;
use super::rest::{DiscordRestClient, DiscordRestError, SendOutcome, validate_path_segment};

/// Nothing reached Discord: try again after this.
const CONNECT_RETRY: Duration = Duration::from_secs(5);
/// Message flag: only the person who used the command sees it.
pub(crate) const EPHEMERAL: u64 = 1 << 6;
/// Message flag: no push notification.
pub(crate) const SILENT: u64 = 1 << 12;

/// The reply of one slash command or button press. No `Debug`: the token is a secret.
#[derive(Clone, Copy)]
pub struct DiscordReplySlot<'a> {
    pub application: &'a str,
    pub token: &'a str,
    /// Where the bridge files the interaction: the server, or `user:<id>` in a direct message.
    pub scope: &'a str,
}

/// One call of live progress. A call on a reply slot carries its own credential and no bot token.
#[derive(Clone, Copy)]
pub enum DiscordLiveCall<'a> {
    Typing { channel: &'a str },
    Post { channel: &'a str },
    Edit { channel: &'a str, message: &'a str },
    Delete { channel: &'a str, message: &'a str },
    EditOriginal(DiscordReplySlot<'a>),
    DeleteOriginal(DiscordReplySlot<'a>),
    FollowUp(DiscordReplySlot<'a>),
}

struct Request {
    method: Method,
    path: String,
    /// The limiter's name for the path, without message ids and tokens.
    route: String,
    as_bot: bool,
}

impl DiscordReplySlot<'_> {
    fn for_bridge(self) -> Value {
        let mut target = json!({"externalScopeId": self.scope, "interactionToken": self.token});
        if !self.application.is_empty() {
            target["applicationId"] = json!(self.application);
        }
        target
    }
}

impl<'a> DiscordLiveCall<'a> {
    /// The edit that stands in for a delete where the way there cannot delete.
    pub(crate) fn instead_of_delete(self) -> Option<DiscordLiveCall<'a>> {
        match self {
            Self::Delete { channel, message } => Some(Self::Edit { channel, message }),
            Self::DeleteOriginal(slot) => Some(Self::EditOriginal(slot)),
            _ => None,
        }
    }

    /// The call as the bridge's Discord route takes it. `body` is the message for calls that write one.
    pub(crate) fn for_bridge(self, guild: &str, body: &Value) -> Value {
        let in_channel = |channel: &str| json!({"guildId": guild, "channelId": channel});
        let of_message = |channel: &str, message: &str| json!({"guildId": guild, "channelId": channel, "messageId": message});
        let (action, mut request) = match self {
            Self::Typing { channel } => ("typing", in_channel(channel)),
            Self::Post { channel } => ("send_message", in_channel(channel)),
            Self::Edit { channel, message } => ("edit_message", of_message(channel, message)),
            Self::Delete { channel, message } => ("delete_message", of_message(channel, message)),
            Self::EditOriginal(slot) => ("edit_interaction_original", slot.for_bridge()),
            Self::DeleteOriginal(slot) => ("delete_interaction_original", slot.for_bridge()),
            Self::FollowUp(slot) => ("send_interaction_followup", slot.for_bridge()),
        };
        request["action"] = json!(action);
        if self.writes() {
            request["content"] = body["content"].clone();
            request["components"] = body["components"].clone();
            if body["flags"] == json!(EPHEMERAL) {
                request["ephemeral"] = json!(true);
            }
        }
        request
    }

    fn writes(self) -> bool {
        self.instead_of_delete().is_none() && !matches!(self, Self::Typing { .. })
    }

    fn request(self) -> Result<Request, DiscordRestError> {
        let channel_id = |raw| validate_path_segment("channel_id", raw);
        let message_id = |raw| validate_path_segment("message_id", raw);
        let slot = |raw: DiscordReplySlot<'_>| {
            let application = validate_path_segment("application_id", raw.application)?;
            let token = validate_path_segment("interaction_token", raw.token)?;
            Ok::<_, DiscordRestError>((
                format!("/webhooks/{application}/{token}"),
                format!("/webhooks/{application}/interaction"),
            ))
        };
        let (method, path, route, as_bot) = match self {
            Self::Typing { channel } => {
                let path = format!("/channels/{}/typing", channel_id(channel)?);
                (Method::POST, path.clone(), path, true)
            }
            Self::Post { channel } => {
                let path = format!("/channels/{}/messages", channel_id(channel)?);
                (Method::POST, path.clone(), path, true)
            }
            Self::Edit { channel, message } | Self::Delete { channel, message } => {
                let route = format!("/channels/{}/messages", channel_id(channel)?);
                let path = format!("{route}/{}", message_id(message)?);
                let edit = matches!(self, Self::Edit { .. });
                let method = if edit { Method::PATCH } else { Method::DELETE };
                (method, path, route, true)
            }
            Self::EditOriginal(raw) | Self::DeleteOriginal(raw) => {
                let (path, route) = slot(raw)?;
                let edit = matches!(self, Self::EditOriginal(_));
                let method = if edit { Method::PATCH } else { Method::DELETE };
                let path = format!("{path}/messages/@original");
                (method, path, format!("{route}/@original"), false)
            }
            Self::FollowUp(raw) => {
                let (path, route) = slot(raw)?;
                (Method::POST, path, route, false)
            }
        };
        Ok(Request {
            route: format!("{method} {route}"),
            method,
            path,
            as_bot,
        })
    }
}

impl DiscordRestClient {
    /// An answer without a message, as for typing and deletes, is delivered with an empty id.
    pub(super) async fn live_call_impl(
        &self,
        token: &SecretToken,
        call: DiscordLiveCall<'_>,
        body: &Value,
    ) -> SendOutcome {
        let refused = |status, message: String| SendOutcome::Permanent {
            status,
            code: None,
            message,
        };
        let request = match call.request() {
            Ok(request) => request,
            Err(err) => return refused(400, err.to_string()),
        };
        let mut http = self
            .http
            .request(request.method, format!("{}{}", self.base_url, request.path));
        if request.as_bot {
            let Some(auth) = token.bot_auth_header() else {
                return refused(401, "invalid bot authorization token".into());
            };
            http = http.header(AUTHORIZATION, auth);
        }
        if call.writes() {
            http = http.json(body);
        }
        let wait = self
            .rate_limiter
            .try_acquire_at(&request.route, Instant::now());
        if !wait.is_zero() {
            return later("held back by a known rate limit", wait);
        }
        let result = http.send().await;
        match &result {
            Err(err) if err.is_connect() => later("no connection to discord", CONNECT_RETRY),
            Ok(answer) if answer.status() == StatusCode::NO_CONTENT => {
                self.rate_limiter
                    .update_from_headers(&request.route, answer.headers());
                SendOutcome::Delivered {
                    message_id: String::new(),
                }
            }
            _ => self.classify_send_response(&request.route, result).await,
        }
    }
}

fn later(message: &str, wait: Duration) -> SendOutcome {
    SendOutcome::Retryable {
        message: message.to_owned(),
        retry_after_ms: u64::try_from(wait.as_millis()).unwrap_or(u64::MAX).max(1),
    }
}
