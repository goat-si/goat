//! How a Discord connection reaches Discord: a personal bot calls it itself, a one-click connection goes through the
//! channels bridge. Like `hop.rs` it may know the connection mode; `tests.rs` holds it to 120 lines.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ChannelConnectionMode, ChannelPlatform};
use serde_json::Value;

use super::discord::read_direct;
use super::hop::bridge_error;
use super::transport::{Cadence, HopError};
use crate::bridge_client::{BridgeError, BridgeHttpClient, never_sent};
use crate::discord::{DiscordChannelManager, DiscordLiveCall};

/// The bridge puts this before the code Discord answered with.
const UPSTREAM: &str = "discord_upstream_";

#[derive(Clone)]
pub(crate) struct DiscordHop {
    pub(crate) discord: Arc<DiscordChannelManager>,
    pub(crate) bridge: BridgeHttpClient,
    /// The bridge credential of this host: entitlement token and node id.
    pub(crate) credentials: Arc<dyn Fn() -> Option<(String, String)> + Send + Sync>,
    /// Whether this host holds the connection's lease now.
    pub(crate) lease: Arc<dyn Fn(&str) -> bool + Send + Sync>,
}

impl DiscordHop {
    fn shared(&self, connection: &str) -> bool {
        let known = self.discord.store().get_connection(connection);
        known.is_ok_and(|c| c.is_some_and(|c| c.mode == ChannelConnectionMode::OAuthManaged))
    }

    /// Discord shows typing for ten seconds. The one-click bot is shared by every GOAT user, so it writes less often.
    pub(crate) fn cadence(&self, connection: &str, direct: bool) -> Cadence {
        let shared = self.shared(connection);
        Cadence {
            typing: Duration::from_secs(8),
            typing_with_message: !shared,
            first_message: Duration::from_secs(1),
            edit: Duration::from_millis(match (shared, direct) {
                (false, true) => 1_500,
                (true, true) => 2_500,
                (false, false) => 4_000,
                (true, false) => 5_000,
            }),
        }
    }

    /// Whether the chat can be written to without an interaction: the bridge has no way into direct messages.
    pub(crate) fn reaches(&self, connection: &str, direct: bool) -> bool {
        !(direct && self.shared(connection))
    }

    /// One call. Answers the message id when there is one. For a delete, `body` is what the message becomes on a bridge
    /// that cannot delete.
    pub(crate) async fn call(
        &self,
        connection: &str,
        call: DiscordLiveCall<'_>,
        body: &Value,
    ) -> Result<Option<String>, HopError> {
        if !(self.lease)(connection) {
            return Err(HopError::NotSent(None));
        }
        if self.shared(connection) {
            return self.over_bridge(connection, call, body).await;
        }
        let token = self.discord.load_bot_token(connection).ok().flatten();
        let token = token.ok_or(HopError::NotSent(None))?;
        read_direct(self.discord.api().live_call(&token, call, body).await)
    }

    async fn over_bridge(
        &self,
        connection: &str,
        call: DiscordLiveCall<'_>,
        body: &Value,
    ) -> Result<Option<String>, HopError> {
        let known = self
            .discord
            .store()
            .get_connection(connection)
            .ok()
            .flatten();
        let guild = known.and_then(|c| c.guild_id).ok_or(HopError::Forbidden)?;
        let (jwt, node) = (self.credentials)().ok_or(HopError::NotSent(None))?;
        let send = |call: DiscordLiveCall<'_>| {
            let request = call.for_bridge(&guild, body);
            self.bridge
                .send_managed_outbound(&jwt, &node, ChannelPlatform::Discord, request)
        };
        let mut answer = send(call).await;
        if let Some(edit) = call.instead_of_delete()
            && let Err(BridgeError::HttpStatus {
                status: 400, code, ..
            }) = &answer
            && !code.starts_with(UPSTREAM)
        {
            answer = send(edit).await;
        }
        match answer {
            Ok(answer) => Ok(answer["messageId"].as_str().map(str::to_owned)),
            Err(BridgeError::HttpStatus {
                status,
                code,
                retry_after_secs,
                ..
            }) if code.starts_with(UPSTREAM) => Err(HopError::Platform {
                status,
                detail: code[UPSTREAM.len()..].to_owned(),
                retry_after: retry_after_secs.map(Duration::from_secs),
            }),
            Err(BridgeError::Transport(raw)) if never_sent(&raw) => Err(HopError::NotSent(None)),
            Err(err) => Err(bridge_error(err, "discord_upstream_error")),
        }
    }
}
