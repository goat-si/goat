//! Project provider objects into bounded, framed tool data. In particular, do
//! not forward embeds, nested messages, attachment URLs or member permissions.
use super::*;

pub(super) fn in_scope(c: &ChannelConnectionConfig, channel: &Value) -> bool {
    let Some(id) = channel["id"].as_str().filter(|s| decimal(s)) else {
        return false;
    };
    let parent = if is_thread(channel) {
        channel["parent_id"].as_str().filter(|s| decimal(s))
    } else {
        None
    };
    listed(c, id, parent)
}

/// Whether a server channel is in the connection's scope; a thread also through its `other` id.
pub(super) fn listed(c: &ChannelConnectionConfig, id: &str, other: Option<&str>) -> bool {
    crate::channel_scope::channel_in_scope(
        c.channel_scope == ChannelScope::Listed,
        &c.allowed_scope_ids,
        false,
        id,
        other,
    )
}

pub(super) fn is_thread(channel: &Value) -> bool {
    matches!(channel["type"].as_u64(), Some(10..=12))
}
pub(super) fn channel_info(ch: &Value) -> Value {
    json!({"id":ch["id"].as_str(),"guildId":ch["guild_id"].as_str(),"name":ch["name"].as_str(),
        "type":ch["type"].as_u64(),"parentId":ch["parent_id"].as_str(),"topic":ch["topic"].as_str()})
}
fn member(m: &Value) -> ToolResult<Value> {
    let u = &m["user"];
    let id = id_of(u)?;
    Ok(
        json!({"id":id,"username":u["username"].as_str(),"globalName":u["global_name"].as_str(),
        "nick":m["nick"].as_str(),"bot":u["bot"].as_bool().unwrap_or(false),"mention":format!("<@{id}>")}),
    )
}

impl Session<'_> {
    pub async fn guild_info(&self, guild: &str) -> ToolResult<Value> {
        let g = self
            .get(
                "guild_info",
                json!({}),
                format!("/guilds/{guild}?with_counts=true"),
            )
            .await?;
        if id_of(&g)? != guild {
            return Err(outside());
        }
        Ok(
            json!({"id":guild,"name":g["name"].as_str(),"description":g["description"].as_str(),
            "approximateMemberCount":g["approximate_member_count"].as_u64()}),
        )
    }

    pub async fn channels(
        &self,
        manager: &DiscordChannelManager,
        guild: &str,
        args: &Value,
    ) -> ToolResult<Value> {
        let c = &self.connection;
        let channels = self
            .get(
                "channels_list",
                json!({}),
                format!("/guilds/{guild}/channels"),
            )
            .await?;
        let q = args["query"].as_str().unwrap_or_default().to_lowercase();
        let visible = |ch: &Value| {
            in_scope(c, ch)
                && ch.get("guild_id").is_none_or(|g| g == guild)
                && ["name", "topic"].iter().any(|field| {
                    ch[field]
                        .as_str()
                        .unwrap_or_default()
                        .to_lowercase()
                        .contains(&q)
                })
        };
        let filtered = rows(&channels)?
            .iter()
            .filter(|ch| visible(ch))
            .filter_map(|ch| {
                let kind = match ch["type"].as_u64()? {
                    0 => "text",
                    5 => "announcement",
                    15 => "forum",
                    2 => "voice",
                    _ => return None,
                };
                Some(json!({"id":ch["id"],"name":ch["name"].as_str(),"kind":kind,
                "parentId":ch["parent_id"].as_str(),"topic":ch["topic"].as_str()}))
            })
            .collect::<Vec<_>>();
        let threads = if args["includeThreads"] != false {
            let v = self
                .get(
                    "threads",
                    json!({}),
                    format!("/guilds/{guild}/threads/active"),
                )
                .await?;
            rows(&v["threads"])?
                .iter()
                .filter(|t| is_thread(t) && visible(t))
                .map(channel_info)
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        let dms = if !self.managed() && args["includeDms"] != false {
            manager
                .store()
                .list_dm_conversations(&c.connection_id, 1000)
                .map_err(|_| failed())?
                .into_iter()
                .filter(|d| decimal(&d.channel_id))
                .map(|d| json!({"channelId":d.channel_id,"conversation":d.conversation_key}))
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        Ok(
            json!({"connections":[{"connectionId":c.connection_id,"guildId":guild,"guildName":c.display_name,"channels":filtered,"threads":threads,"dms":dms}]}),
        )
    }

    pub async fn members(&self, guild: &str, args: &Value, lookup: bool) -> ToolResult<Value> {
        if let Some(user) = args["userId"].as_str() {
            return member(&self.lookup(guild, user).await?);
        }
        let limit = args["limit"]
            .as_u64()
            .unwrap_or(if lookup { 10 } else { 25 });
        let mut fields = json!({"limit":limit});
        let url = if let Some(q) = args["query"].as_str() {
            fields["query"] = json!(q);
            format!(
                "/guilds/{guild}/members/search?query={}&limit={limit}",
                encode(q)
            )
        } else {
            let mut url = format!("/guilds/{guild}/members?limit={limit}");
            if let Some(id) = args["after"].as_str() {
                fields["after"] = json!(id);
                url.push_str(&format!("&after={id}"));
            }
            url
        };
        let result = self.get("members_list", fields, url).await?;
        let members = rows(&result)?
            .iter()
            .take(limit as usize)
            .map(member)
            .collect::<ToolResult<Vec<_>>>()?;
        Ok(json!({"members":members}))
    }

    pub async fn history(&self, channel: &str, args: &Value) -> ToolResult<Value> {
        let limit = args["limit"].as_u64().unwrap_or(50);
        let mut url = format!("/channels/{channel}/messages?limit={limit}");
        let mut fields = json!({"channelId":channel,"limit":limit});
        for k in ["before", "after"] {
            if let Some(id) = args[k].as_str() {
                fields[k] = json!(id);
                url.push_str(&format!("&{k}={id}"));
            }
        }
        let v = self.get("history", fields, url).await?;
        let page = rows(&v)?;
        let mut empty = false;
        let mut messages = Vec::new();
        for m in page.iter().take(limit as usize).rev() {
            if m.get("channel_id").is_some_and(|id| id != channel) {
                return Err(outside());
            }
            let author = &m["author"];
            let attachments = m["attachments"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| a["filename"].as_str())
                .collect::<Vec<_>>();
            let content = m["content"].as_str();
            empty |= content.unwrap_or_default().is_empty()
                && attachments.is_empty()
                && m["embeds"].as_array().is_none_or(Vec::is_empty);
            messages.push(json!({"id":id_of(m)?,"authorId":author["id"].as_str(),
                "authorName":author["global_name"].as_str().or_else(||author["username"].as_str()),
                "bot":author["bot"].as_bool().unwrap_or(false),"content":content,"timestamp":m["timestamp"].as_str(),
                "attachments":attachments,"replyTo":m["message_reference"]["message_id"].as_str()}));
        }
        Ok(
            json!({"channelId":channel,"messages":messages,"hasMore":page.len() as u64==limit,
            "note":empty.then_some("Empty text usually means the Message Content Intent is off.")}),
        )
    }
}
