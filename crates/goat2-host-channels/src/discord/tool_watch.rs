//! Discord channels for the main bot's proactive reader, through a connected Discord bot and inside
//! that connection's scope. Read only.
use super::*;
use crate::discord_passive::{DiscordPassiveMessage, compare_snowflakes};
use crate::watch::{ReadCheck, WatchChannel, WatchError};

const ADMINISTRATOR: u64 = 1 << 3;
const VIEW_CHANNEL: u64 = 1 << 10;
/// Servers one connection is asked about when it is not bound to a single one.
const MAX_GUILDS: usize = 10;
/// Messages a read check looks at, to tell a blank message from a missing permission.
const CHECK_MESSAGES: u8 = 5;

fn bits(value: &Value) -> Option<u64> {
    value.as_str()?.parse().ok()
}

/// Whether the `@everyone` role of `guild` sees `channel`: the role's own permissions, then its
/// overwrite on the channel. Anything missing reads as no.
fn everyone_views(guild: &str, roles: &Value, channel: &Value) -> bool {
    let everyone = |list: &Value| {
        list.as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == guild).cloned())
    };
    let Some(base) = everyone(roles).and_then(|role| bits(&role["permissions"])) else {
        return false;
    };
    if base & ADMINISTRATOR != 0 {
        return true;
    }
    let overwrites = &channel["permission_overwrites"];
    if !overwrites.is_array() {
        return false;
    }
    let Some(overwrite) = everyone(overwrites) else {
        return base & VIEW_CHANNEL != 0;
    };
    match (bits(&overwrite["allow"]), bits(&overwrite["deny"])) {
        (Some(allow), Some(deny)) => ((base & !deny) | allow) & VIEW_CHANNEL != 0,
        _ => false,
    }
}

fn watch_error(error: &DiscordToolError) -> WatchError {
    match error.code {
        "discord_forbidden" => WatchError::Unreadable(
            "Discord does not let the bot read this channel. Allow View Channel and Read Message History for it there.",
        ),
        "discord_channel_not_in_scope" | "discord_not_found" | "discord_connection_unknown" => {
            WatchError::NotFound
        }
        _ => WatchError::Unavailable,
    }
}

impl Session<'_> {
    /// The ids among `channels` of `guild` that everyone in the server sees.
    async fn public_ids(&self, guild: &str, channels: &[Value]) -> ToolResult<Vec<String>> {
        if self.managed() {
            let found = self
                .get("public_channels", json!({}), String::new())
                .await?;
            return Ok(rows(&found["ids"])?
                .iter()
                .filter_map(|id| id.as_str().map(str::to_owned))
                .collect());
        }
        let info = self
            .get("guild_info", json!({}), format!("/guilds/{guild}"))
            .await?;
        Ok(channels
            .iter()
            .filter(|channel| everyone_views(guild, &info["roles"], channel))
            .filter_map(|channel| channel["id"].as_str().map(str::to_owned))
            .collect())
    }

    async fn guild_channels(&self, guild: &str) -> ToolResult<Vec<Value>> {
        let url = format!("/guilds/{guild}/channels");
        let found = self.get("channels_list", json!({}), url).await?;
        Ok(rows(&found)?.to_vec())
    }

    /// A thread is as public as its parent, a private thread never is.
    async fn is_public(&self, channel: &Value) -> bool {
        let id = match channel["type"].as_u64() {
            Some(0 | 5) => channel["id"].as_str(),
            Some(10 | 11) => channel["parent_id"].as_str(),
            _ => None,
        };
        let (Some(id), Some(guild)) = (id, channel["guild_id"].as_str()) else {
            return false;
        };
        let Ok(channels) = self.guild_channels(guild).await else {
            return false;
        };
        self.public_ids(guild, &channels)
            .await
            .is_ok_and(|public| public.iter().any(|p| p == id))
    }
}

impl DiscordToolRuntime<'_> {
    /// The connections a channel can be read through now, in a stable order.
    pub fn watch_connections(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .connections(self.api.is_some())
            .unwrap_or_default()
            .into_iter()
            .map(|c| c.connection_id)
            .collect();
        ids.sort();
        ids
    }

    fn api(&self) -> Option<&dyn DiscordToolApi> {
        self.api.map(|api| api as &dyn DiscordToolApi)
    }

    pub async fn watch_find(&self, connection: &str, id: &str) -> Result<WatchChannel, WatchError> {
        self.find_with(self.api(), connection, id).await
    }

    async fn find_with(
        &self,
        api: Option<&dyn DiscordToolApi>,
        connection: &str,
        id: &str,
    ) -> Result<WatchChannel, WatchError> {
        if !decimal(id) {
            return Err(WatchError::NotFound);
        }
        let args = json!({ "connectionId": connection, "channelId": id });
        let path = "discord.channel_info";
        let refused = |error: DiscordToolError| watch_error(&error);
        let session = self.select(api, path, &args).map_err(refused)?;
        let target = session.resolve(self.manager, path, &args).await;
        let Target::Channel(_, channel) = target.map_err(refused)? else {
            return Err(WatchError::NotFound);
        };
        match channel["type"].as_u64() {
            Some(0 | 5 | 10..=12) => {}
            Some(1 | 3) => return Err(WatchError::Direct),
            _ => return Err(WatchError::NoMessages),
        }
        Ok(WatchChannel {
            id: id.to_owned(),
            name: channel["name"].as_str().unwrap_or_default().to_owned(),
            public: session.is_public(&channel).await,
        })
    }

    /// The text and announcement channels everyone in the connected servers sees. Threads are left
    /// out.
    pub async fn watch_public(&self, connection: &str) -> Result<Vec<WatchChannel>, WatchError> {
        self.public_with(self.api(), connection)
            .await
            .map_err(|error| watch_error(&error))
    }

    async fn public_with(
        &self,
        api: Option<&dyn DiscordToolApi>,
        connection: &str,
    ) -> ToolResult<Vec<WatchChannel>> {
        let args = json!({ "connectionId": connection });
        let session = self.select(api, "discord.guilds_list", &args)?;
        let guilds = match session.connection.external_scope_id.clone() {
            Some(guild) => vec![guild],
            None => session
                .memberships()
                .await?
                .iter()
                .filter_map(|guild| guild["id"].as_str().map(str::to_owned))
                .take(MAX_GUILDS)
                .collect(),
        };
        let mut out = Vec::new();
        for guild in guilds {
            let channels = session.guild_channels(&guild).await?;
            let public = session.public_ids(&guild, &channels).await?;
            out.extend(channels.iter().filter_map(|channel| {
                let id = channel["id"].as_str()?;
                let kept = matches!(channel["type"].as_u64(), Some(0 | 5))
                    && public.iter().any(|p| p == id)
                    && reads::in_scope(&session.connection, channel);
                kept.then(|| WatchChannel {
                    id: id.to_owned(),
                    name: channel["name"].as_str().unwrap_or_default().to_owned(),
                    public: true,
                })
            }));
        }
        session.current()?;
        Ok(out)
    }

    /// Reads a few messages. Only a definite answer of Discord is a refusal.
    pub async fn watch_check_read(
        &self,
        connection: &str,
        id: &str,
    ) -> Result<ReadCheck, WatchError> {
        self.check_with(self.api(), connection, id).await
    }

    async fn check_with(
        &self,
        api: Option<&dyn DiscordToolApi>,
        connection: &str,
        id: &str,
    ) -> Result<ReadCheck, WatchError> {
        match self
            .messages_with(api, connection, id, None, CHECK_MESSAGES)
            .await
        {
            Ok(messages) => {
                let mut people = messages.iter().filter(|m| !m.author_is_bot).peekable();
                let blank = people.peek().is_some() && people.all(|m| m.content.trim().is_empty());
                Ok(if blank {
                    ReadCheck::NoText
                } else {
                    ReadCheck::Confirmed
                })
            }
            Err(error) => match watch_error(&error) {
                WatchError::Unavailable => Ok(ReadCheck::Unconfirmed),
                refused => Err(refused),
            },
        }
    }

    /// Messages of a channel after `after`, oldest first.
    pub async fn watch_messages(
        &self,
        connection: &str,
        id: &str,
        after: Option<&str>,
        limit: u8,
    ) -> Result<Vec<DiscordPassiveMessage>, DiscordToolError> {
        self.messages_with(self.api(), connection, id, after, limit)
            .await
    }

    async fn messages_with(
        &self,
        api: Option<&dyn DiscordToolApi>,
        connection: &str,
        id: &str,
        after: Option<&str>,
        limit: u8,
    ) -> ToolResult<Vec<DiscordPassiveMessage>> {
        let mut args = json!({ "connectionId": connection, "channelId": id, "limit": limit });
        let mut fields = json!({ "channelId": id, "limit": limit });
        let mut url = format!("/channels/{id}/messages?limit={limit}");
        if let Some(after) = after {
            args["after"] = json!(after);
            fields["after"] = json!(after);
            url.push_str(&format!("&after={after}"));
        }
        // Checks every argument before anything is asked.
        let path = "discord.history";
        let session = self.select(api, path, &args)?;
        let Target::Channel(..) = session.resolve(self.manager, path, &args).await? else {
            return Err(outside());
        };
        session.current()?;
        let page = session.get("history", fields, url).await?;
        session.current()?;
        let mut messages = Vec::new();
        for m in rows(&page)? {
            if m.get("channel_id").is_some_and(|channel| channel != id) {
                return Err(outside());
            }
            let author = &m["author"];
            let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            messages.push(DiscordPassiveMessage {
                id: id_of(m)?.to_owned(),
                channel_id: id.to_owned(),
                author_id: text(&author["id"]),
                author_username: author["global_name"]
                    .as_str()
                    .or_else(|| author["username"].as_str())
                    .unwrap_or("someone")
                    .to_owned(),
                author_is_bot: author["bot"].as_bool().unwrap_or(false),
                content: text(&m["content"]),
                timestamp: text(&m["timestamp"]),
                referenced_message_id: m["message_reference"]["message_id"]
                    .as_str()
                    .map(str::to_owned),
                mentions_user_ids: Vec::new(),
            });
        }
        messages.sort_by(|a, b| compare_snowflakes(&a.id, &b.id));
        Ok(messages)
    }
}

#[cfg(test)]
#[path = "tool_watch_tests.rs"]
mod tests;
