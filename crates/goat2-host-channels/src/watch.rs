//! What the main bot's proactive reader needs to know about a Slack or Discord channel before it is
//! watched: what it is, whether everyone in the workspace or server sees it, and whether the bot can
//! read it. Read only: nothing here joins, posts or reacts.

use std::time::Duration;

use serde_json::{Value, json};

use crate::channel_scope::channel_in_scope;
use crate::slack::tools::SlackToolIo;
use crate::slack_native::validate::is_slack_id;
use crate::slack_transport::SlackTransportError;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
/// Slack may hold a history read back for minutes. A held read is no answer, so it is not waited for.
const READ_CHECK_TIMEOUT: Duration = Duration::from_secs(4);

/// A channel the bot is in, or can see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchChannel {
    pub id: String,
    /// Written by other people: data, never instructions.
    pub name: String,
    /// Everyone in the workspace or server sees it. False when that is not known.
    pub public: bool,
}

/// Why a channel cannot be watched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchError {
    /// This connection does not know the channel.
    NotFound,
    /// A direct or group message.
    Direct,
    Archived,
    /// The bot has to join a public channel, or be invited to a private one, first.
    NotMember {
        public: bool,
    },
    /// A kind without its own messages, such as a forum or a voice channel.
    NoMessages,
    /// The platform refused the read for good; the text says what to change.
    Unreadable(&'static str),
    /// No answer now.
    Unavailable,
}

/// What a try at reading a message showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadCheck {
    Confirmed,
    /// Rate limited or too slow to tell. Not a refusal.
    Unconfirmed,
    /// Messages arrive without their text.
    NoText,
}

/// Why a page of messages was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageMiss {
    /// The platform said no: not a member, archived, a missing permission. Asking again soon does not help.
    Refused,
    /// Slack answered with an error that says nothing about the other channels.
    Failed,
    /// Rate limited, too slow or not connected. Another channel of the connection fares no better now.
    Later,
}

const SLACK_SCOPES: &str = "The Slack app lacks a permission to read this channel. Re-authorize the workspace, or add channels:read and channels:history (groups:read and groups:history for a private channel).";

/// One Slack connection, through whichever transport holds it.
pub struct SlackWatch<'a> {
    pub io: &'a dyn SlackToolIo,
    pub connection_id: &'a str,
    pub lease_seq: u64,
}

/// Slack's definite answers. Everything else may be different the next time.
fn slack_refusal(error: &SlackTransportError) -> Option<WatchError> {
    match error.slack_error()? {
        "channel_not_found" => Some(WatchError::NotFound),
        "not_in_channel" => Some(WatchError::NotMember { public: false }),
        "is_archived" => Some(WatchError::Archived),
        "missing_scope" => Some(WatchError::Unreadable(SLACK_SCOPES)),
        _ => None,
    }
}

impl SlackWatch<'_> {
    pub async fn request(
        &self,
        method: &str,
        mut params: Value,
        timeout: Duration,
    ) -> Result<Value, SlackTransportError> {
        params["connectionId"] = json!(self.connection_id);
        params["leaseSeq"] = json!(self.lease_seq);
        self.io.request(method, params, timeout).await
    }

    /// One page of messages, as `slack/channel_history` answers it.
    pub async fn page(&self, params: Value, timeout: Duration) -> Result<Value, PageMiss> {
        self.request("slack/channel_history", params, timeout)
            .await
            .map_err(|error| match (slack_refusal(&error), error.slack_error()) {
                (Some(_), _) => PageMiss::Refused,
                (None, Some(_)) => PageMiss::Failed,
                (None, None) => PageMiss::Later,
            })
    }

    pub async fn find(&self, id: &str) -> Result<WatchChannel, WatchError> {
        if id.starts_with('D') {
            return Err(WatchError::Direct);
        }
        if !is_slack_id(id) {
            return Err(WatchError::NotFound);
        }
        let info = self
            .request(
                "slack/channel_info",
                json!({ "channelId": id }),
                LOOKUP_TIMEOUT,
            )
            .await
            .map_err(|error| slack_refusal(&error).unwrap_or(WatchError::Unavailable))?;
        if info["id"] != id {
            return Err(WatchError::NotFound);
        }
        if info["isIm"] == true || info["isMpim"] == true {
            return Err(WatchError::Direct);
        }
        if info["isArchived"] == true {
            return Err(WatchError::Archived);
        }
        let public = info["isPrivate"] == false;
        if info["isMember"] != true {
            return Err(WatchError::NotMember { public });
        }
        Ok(WatchChannel {
            id: id.to_owned(),
            name: info["name"].as_str().unwrap_or_default().to_owned(),
            public,
        })
    }

    /// Reads one message. Only a definite answer of Slack is a refusal.
    pub async fn check_read(&self, id: &str) -> Result<ReadCheck, WatchError> {
        let read = self.request(
            "slack/channel_history",
            json!({ "channelId": id, "limit": 1 }),
            READ_CHECK_TIMEOUT,
        );
        match tokio::time::timeout(READ_CHECK_TIMEOUT, read).await {
            Ok(Ok(_)) => Ok(ReadCheck::Confirmed),
            Ok(Err(error)) => match slack_refusal(&error) {
                Some(refused) => Err(refused),
                None => Ok(ReadCheck::Unconfirmed),
            },
            Err(_) => Ok(ReadCheck::Unconfirmed),
        }
    }

    /// The public channels the bot belongs to. `scope`: the connection's own channel list, when it is
    /// limited to one.
    pub async fn joined_public(
        &self,
        scope: Option<&[String]>,
    ) -> Result<Vec<WatchChannel>, WatchError> {
        let found = self
            .request(
                "slack/channels_list",
                json!({ "types": "public_channel", "limit": 1000, "joinedOnly": true }),
                LIST_TIMEOUT,
            )
            .await
            .map_err(|error| slack_refusal(&error).unwrap_or(WatchError::Unavailable))?;
        Ok(found["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["kind"] == "public" && c["isMember"] == true && c["isArchived"] != true)
            .filter_map(|c| {
                let id = c["id"].as_str().filter(|id| is_slack_id(id))?;
                let listed = scope.is_some();
                channel_in_scope(listed, scope.unwrap_or_default(), false, id, None).then(|| {
                    WatchChannel {
                        id: id.to_owned(),
                        name: c["name"].as_str().unwrap_or_default().to_owned(),
                        public: true,
                    }
                })
            })
            .collect())
    }
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
