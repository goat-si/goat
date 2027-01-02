//! The credential choice is made once, before inspecting the destination.
use super::*;
use crate::bridge_client::BridgeError;
use crate::discord::{DiscordApiClient, DiscordOutboundFile, SecretToken};
use goat2_host_kit::inline_marks::strip_inline_marks;

pub(super) enum Transport<'a> {
    Direct(&'a dyn DiscordToolApi, SecretToken),
    Managed(&'a dyn ManagedTools),
}

pub(super) struct Session<'a> {
    pub manager: &'a DiscordChannelManager,
    pub connection: ChannelConnectionConfig,
    pub transport: Transport<'a>,
}

impl Session<'_> {
    /// A disconnect, credential swap or scope edit may race a metadata lookup
    /// or file read. Never reuse that earlier authorization across the await.
    pub fn current(&self) -> ToolResult<()> {
        let c = &self.connection;
        let row = self
            .manager
            .require_connection(&c.connection_id)
            .map_err(|_| outside())?;
        if !row.enabled
            || row.mode != c.mode
            || row.guild_id != c.external_scope_id
            || row.channel_scope != c.channel_scope
            || row.allowed_scope_ids != c.allowed_scope_ids
        {
            return Err(outside());
        }
        if let Transport::Direct(_, token) = &self.transport {
            let active = self
                .manager
                .load_bot_token(&c.connection_id)
                .map_err(|_| unavailable())?
                .ok_or_else(outside)?;
            if active.expose() != token.expose() {
                return Err(outside());
            }
        }
        Ok(())
    }

    pub fn managed(&self) -> bool {
        matches!(self.transport, Transport::Managed(_))
    }

    pub async fn verify(&self) -> ToolResult<()> {
        if let Transport::Managed(bridge) = self.transport
            && bridge
                .call(&self.connection, "verify", json!({}))
                .await
                .map_err(|e| bridge_error(e, false))?
                != true
        {
            return Err(outside());
        }
        Ok(())
    }

    pub async fn get(&self, op: &str, args: Value, url: String) -> ToolResult<Value> {
        match &self.transport {
            Transport::Managed(bridge) => bridge
                .call(&self.connection, op, args)
                .await
                .map_err(|e| bridge_error(e, false)),
            Transport::Direct(api, token) => api
                .request(token, "GET", &url, None)
                .await
                .map_err(|e| map_error(e, op)),
        }
    }

    /// Unpinned BYOB only. A partial page set never grants access to an unseen guild.
    pub async fn memberships(&self) -> ToolResult<Vec<Value>> {
        let Transport::Direct(api, token) = &self.transport else {
            return Err(outside());
        };
        let mut guilds = Vec::new();
        let mut url = "/users/@me/guilds?limit=200".to_owned();
        for _ in 0..10 {
            let result = api
                .request(token, "GET", &url, None)
                .await
                .map_err(|e| map_error(e, "guilds_list"))?;
            let page = rows(&result)?;
            for g in page {
                let id = id_of(g)?;
                guilds.push(json!({"id":id,"name":g["name"].as_str()}));
            }
            if page.len() < 200 {
                return Ok(guilds);
            }
            url = format!("/users/@me/guilds?limit=200&after={}", id_of(&page[199])?);
        }
        Err(DiscordToolError::invalid(
            "Too many guilds. Pin a Discord guild for this connection.",
        ))
    }

    pub async fn lookup(&self, guild: &str, user: &str) -> ToolResult<Value> {
        let member = self
            .get(
                "user_lookup",
                json!({"userId":user}),
                format!("/guilds/{guild}/members/{user}"),
            )
            .await?;
        if member["user"]["id"] != user {
            return Err(outside());
        }
        Ok(member)
    }

    pub async fn open_dm(&self, user: &str) -> ToolResult<String> {
        let Transport::Direct(api, token) = &self.transport else {
            return Err(outside());
        };
        let result = api
            .request(
                token,
                "POST",
                "/users/@me/channels",
                Some(json!({"recipient_id":user})),
            )
            .await
            .map_err(|e| map_error(e, "discord.send"))?;
        Ok(id_of(&result)?.to_owned())
    }

    async fn send_part(
        &self,
        channel: &str,
        text: &str,
        reply: Option<&str>,
    ) -> ToolResult<String> {
        match &self.transport {
            Transport::Managed(bridge) => {
                let mut args = json!({"channelId":channel,"text":text});
                if let Some(id) = reply {
                    args["replyToMessageId"] = json!(id);
                }
                let v = bridge
                    .call(&self.connection, "send", args)
                    .await
                    .map_err(|e| bridge_error(e, true))?;
                ack(&v)
            }
            Transport::Direct(api, token) => {
                let req = DiscordSendMessageRequest {
                    channel_id: channel.into(),
                    content: text.into(),
                    reply_to_message_id: reply.map(str::to_owned),
                    components: None,
                };
                receipt(api.send(token, &req, &mention_users(text)).await)
            }
        }
    }

    pub async fn send(&self, channel: &str, text: &str, reply: Option<&str>) -> ToolResult<Value> {
        let cleaned = strip_inline_marks(text);
        goat2_host_secrets::scan_outbound_egress("discord_tool", channel, cleaned.as_bytes())
            .map_err(|hold| {
                DiscordToolError::new(
                    DiscordToolErrorKind::Refused,
                    hold.code,
                    hold.confirmation_prompt,
                )
            })?;
        let chunks = crate::discord::chunk_discord_message(&cleaned, 2000);
        let mut ids = Vec::new();
        for chunk in &chunks {
            let part = match self.current() {
                Ok(()) => self.send_part(channel, chunk, reply).await,
                Err(denied) => Err(denied),
            };
            match part {
                Ok(id) => ids.push(id),
                Err(e) if ids.is_empty() => return Err(e),
                Err(e) => {
                    let uncertain = e.code == "discord_outcome_unknown";
                    let mut err = DiscordToolError::new(
                        DiscordToolErrorKind::Failed,
                        "discord_partial_send",
                        if uncertain {
                            "Some parts were posted and the next may have been. Read discord.history before sending the rest. Never resend the whole message."
                        } else {
                            "Some parts were posted. Send only the rest."
                        },
                    );
                    err.details = Some(
                        json!({"partial":true,"postedChunks":ids.len(),"totalChunks":chunks.len(),"messageIds":ids,"channelId":channel,"uncertainChunk":uncertain.then_some(ids.len()+1)}),
                    );
                    return Err(err);
                }
            }
        }
        Ok(json!({"posted":true,"channelId":channel,"messageIds":ids,"chunks":chunks.len()}))
    }

    pub async fn upload(
        &self,
        client: Option<&DiscordRestClient>,
        channel: &str,
        path: &str,
        caption: Option<&str>,
        fenced: Option<&goat2_host_kit::fenced_files::FencedCaller>,
    ) -> ToolResult<Value> {
        let Transport::Direct(_, token) = &self.transport else {
            return Err(no_upload());
        };
        let client = client.ok_or_else(unavailable)?;
        let caption = caption.map(strip_inline_marks);
        let upload = crate::channel_tools::read_upload(path, fenced)
            .await
            .map_err(DiscordToolError::invalid)?;
        if let Some(caption) = caption.as_deref() {
            goat2_host_secrets::scan_outbound_egress("discord_tool", channel, caption.as_bytes())
                .map_err(|hold| {
                DiscordToolError::new(
                    DiscordToolErrorKind::Refused,
                    hold.code,
                    hold.confirmation_prompt,
                )
            })?;
        }
        goat2_host_secrets::scan_outbound_egress("discord_tool", channel, &upload.bytes).map_err(
            |hold| {
                DiscordToolError::new(
                    DiscordToolErrorKind::Refused,
                    hold.code,
                    hold.confirmation_prompt,
                )
            },
        )?;
        self.current()?;
        let file = DiscordOutboundFile {
            filename: upload.filename,
            content_type: upload.content_type,
            bytes: upload.bytes,
        };
        let id = receipt(
            client
                .send_message_with_file(token, channel, caption.as_deref(), None, &file)
                .await,
        )?;
        Ok(json!({"posted":true,"channelId":channel,"messageId":id}))
    }

    pub async fn mutate(
        &self,
        op: &str,
        channel: &str,
        message: &str,
        args: &Value,
    ) -> ToolResult<Value> {
        let react = op == "react";
        let remove = args["remove"].as_bool().unwrap_or(false);
        let value = match &self.transport {
            Transport::Managed(bridge) => {
                let mut fields = json!({"channelId":channel,"messageId":message});
                if react {
                    fields["emoji"] = args["emoji"].clone();
                    if let Some(v) = args.get("remove") {
                        fields["remove"] = v.clone();
                    }
                } else {
                    fields["name"] = args["name"].clone();
                }
                let v = bridge
                    .call(&self.connection, op, fields)
                    .await
                    .map_err(|e| bridge_error(e, true))?;
                if react && v != true {
                    return Err(unknown());
                }
                v
            }
            Transport::Direct(api, token) => {
                let base = format!("/channels/{channel}/messages/{message}");
                let (method, url, body) = if react {
                    let emoji = crate::discord::encode_reaction_emoji(field(args, "emoji")?);
                    (
                        if remove { "DELETE" } else { "PUT" },
                        format!("{base}/reactions/{emoji}/@me"),
                        None,
                    )
                } else {
                    (
                        "POST",
                        format!("{base}/threads"),
                        Some(json!({"name":args["name"]})),
                    )
                };
                api.request(token, method, &url, body)
                    .await
                    .map_err(|e| match e {
                        DiscordRestError::Network(_)
                        | DiscordRestError::Parse(_)
                        | DiscordRestError::Http { status: 500.., .. } => unknown(),
                        _ => map_error(e, op),
                    })?
            }
        };
        if react {
            Ok(json!({"reacted":!remove,"channelId":channel,"messageId":message}))
        } else {
            Ok(json!({"channelId":channel,"messageId":message,"threadId":ack(&value)?}))
        }
    }
}

fn receipt(result: SendOutcome) -> ToolResult<String> {
    match result {
        SendOutcome::Delivered { message_id } if decimal(&message_id) => Ok(message_id),
        SendOutcome::Delivered { .. } => Err(unknown()),
        other => Err(send_error(other)),
    }
}
fn ack(v: &Value) -> ToolResult<String> {
    id_of(v).map(str::to_owned).map_err(|_| unknown())
}
fn bridge_error(error: BridgeError, write: bool) -> DiscordToolError {
    match error {
        BridgeError::HttpStatus {
            status: 429,
            retry_after_secs,
            ..
        } => rate_limited(retry_after_secs.unwrap_or(1).saturating_mul(1000)),
        BridgeError::HttpStatus {
            status: 401 | 403, ..
        } => outside(),
        BridgeError::HttpStatus {
            status: 400..=499, ..
        } => failed(),
        _ if write => unknown(),
        _ => unavailable(),
    }
}
