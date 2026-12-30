use serde_json::Value;

use super::{
    DiscordGatewayInteraction, DiscordGatewayMessage, DiscordMessageAttachment,
    DiscordQuotedReference, GatewayDispatch, GatewayError, GatewayFrame, OP_DISPATCH, OP_HEARTBEAT,
    OP_HEARTBEAT_ACK, OP_HELLO, OP_INVALID_SESSION, OP_RECONNECT,
};

pub fn parse_gateway_frame(raw: &str) -> Result<GatewayFrame, GatewayError> {
    let val: Value =
        serde_json::from_str(raw).map_err(|e| GatewayError::InvalidJson(e.to_string()))?;
    let op = val
        .get("op")
        .and_then(Value::as_u64)
        .ok_or(GatewayError::MissingField("op"))? as u8;
    let seq = val.get("s").and_then(Value::as_u64);
    let data = val.get("d");

    match op {
        OP_HELLO => {
            let interval = data
                .and_then(|d| d.get("heartbeat_interval"))
                .and_then(Value::as_u64)
                .ok_or(GatewayError::MissingField("d.heartbeat_interval"))?;
            Ok(GatewayFrame::Hello {
                heartbeat_interval_ms: interval.max(1_000),
            })
        }
        OP_HEARTBEAT => Ok(GatewayFrame::Heartbeat {
            seq: data.and_then(Value::as_u64),
        }),
        OP_HEARTBEAT_ACK => Ok(GatewayFrame::HeartbeatAck),
        OP_RECONNECT => Ok(GatewayFrame::Reconnect),
        OP_INVALID_SESSION => Ok(GatewayFrame::InvalidSession {
            resumable: data.and_then(Value::as_bool).unwrap_or(false),
        }),
        OP_DISPATCH => {
            let event_name = val
                .get("t")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let event = Box::new(parse_dispatch_event(&event_name, data)?);
            Ok(GatewayFrame::Dispatch { seq, event })
        }
        other => Ok(GatewayFrame::Unknown { op: other }),
    }
}

fn non_empty_trimmed_str<'a>(val: &'a Value, key: &str) -> Option<&'a str> {
    val.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn parse_attachment(item: &Value) -> Option<DiscordMessageAttachment> {
    let id = item.get("id")?.as_str()?.to_owned();
    let filename = item
        .get("filename")
        .and_then(Value::as_str)
        .unwrap_or("attachment")
        .to_owned();
    let url = item.get("url")?.as_str()?.to_owned();
    let content_type = item
        .get("content_type")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let size = item.get("size").and_then(Value::as_u64).unwrap_or(0);
    Some(DiscordMessageAttachment {
        id,
        filename,
        url,
        content_type,
        size,
    })
}

fn resolve_display_username(d: &Value, user: Option<&Value>) -> String {
    d.get("member")
        .and_then(|m| non_empty_trimmed_str(m, "nick"))
        .or_else(|| user.and_then(|u| non_empty_trimmed_str(u, "global_name")))
        .or_else(|| user.and_then(|u| u.get("username")).and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned()
}

fn parse_dispatch_event(
    event_name: &str,
    data: Option<&Value>,
) -> Result<GatewayDispatch, GatewayError> {
    let Some(d) = data else {
        return Ok(GatewayDispatch::Other {
            event_name: event_name.to_owned(),
        });
    };
    match event_name {
        "READY" => {
            let session_id = d
                .get("session_id")
                .and_then(Value::as_str)
                .ok_or(GatewayError::MissingField("d.session_id"))?
                .to_owned();
            let resume_gateway_url = d
                .get("resume_gateway_url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let bot_user_id = d
                .get("user")
                .and_then(|u| u.get("id"))
                .and_then(Value::as_str)
                .ok_or(GatewayError::MissingField("d.user.id"))?
                .to_owned();
            let bot_username = d
                .get("user")
                .and_then(|u| u.get("username"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            Ok(GatewayDispatch::Ready {
                session_id,
                resume_gateway_url,
                bot_user_id,
                bot_username,
            })
        }
        "RESUMED" => Ok(GatewayDispatch::Resumed),
        "MESSAGE_CREATE" => parse_message_create(d).map(GatewayDispatch::MessageCreate),
        "MESSAGE_UPDATE" => parse_message_update(d),
        "INTERACTION_CREATE" => parse_interaction_create(d).map(GatewayDispatch::InteractionCreate),
        "GUILD_CREATE" => {
            if let Some(guild_id) = d.get("id").and_then(Value::as_str).map(str::to_owned) {
                let guild_name = non_empty_trimmed_str(d, "name").map(str::to_owned);
                let mut channels = Vec::new();
                for key in ["channels", "threads"] {
                    if let Some(arr) = d.get(key).and_then(Value::as_array) {
                        for ch in arr {
                            if let (Some(id), Some(name)) = (
                                ch.get("id").and_then(Value::as_str),
                                non_empty_trimmed_str(ch, "name"),
                            ) {
                                channels.push((id.to_owned(), name.to_owned()));
                            }
                        }
                    }
                }
                Ok(GatewayDispatch::GuildNames {
                    guild_id,
                    guild_name,
                    channels,
                })
            } else {
                Ok(GatewayDispatch::Other {
                    event_name: event_name.to_owned(),
                })
            }
        }
        "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "THREAD_CREATE" | "THREAD_UPDATE" => {
            if let (Some(id), Some(name)) = (
                d.get("id").and_then(Value::as_str),
                non_empty_trimmed_str(d, "name"),
            ) {
                Ok(GatewayDispatch::ChannelName {
                    channel_id: id.to_owned(),
                    name: name.to_owned(),
                })
            } else {
                Ok(GatewayDispatch::Other {
                    event_name: event_name.to_owned(),
                })
            }
        }
        _ => Ok(GatewayDispatch::Other {
            event_name: event_name.to_owned(),
        }),
    }
}

fn parse_message_create(d: &Value) -> Result<DiscordGatewayMessage, GatewayError> {
    let message_id = d
        .get("id")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.id"))?
        .to_owned();
    let channel_id = d
        .get("channel_id")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.channel_id"))?
        .to_owned();
    let guild_id = d.get("guild_id").and_then(Value::as_str).map(str::to_owned);
    let thread_id = d
        .get("thread")
        .and_then(|t| t.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let channel_name = d
        .get("thread")
        .and_then(|t| non_empty_trimmed_str(t, "name"))
        .map(str::to_owned);
    let author = d
        .get("author")
        .ok_or(GatewayError::MissingField("d.author"))?;
    let author_id = author
        .get("id")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.author.id"))?
        .to_owned();
    let author_username = resolve_display_username(d, Some(author));
    let author_is_bot = author.get("bot").and_then(Value::as_bool).unwrap_or(false);
    let content = d
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let referenced_message_id = d
        .get("message_reference")
        .and_then(|r| r.get("message_id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let quoted_reference = d
        .get("referenced_message")
        .and_then(Value::as_object)
        .and_then(|quoted| {
            let id = quoted.get("id").and_then(Value::as_str)?;
            let content = quoted
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default();
            Some(DiscordQuotedReference {
                message_id: id.to_owned(),
                content: content.to_owned(),
                author_username: quoted
                    .get("author")
                    .and_then(|author| author.get("username"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                author_is_bot: quoted
                    .get("author")
                    .and_then(|author| author.get("bot"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        });

    let attachments = d
        .get("attachments")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_attachment).collect())
        .unwrap_or_default();

    Ok(DiscordGatewayMessage {
        message_id,
        guild_id,
        guild_name: None,
        channel_id,
        channel_name,
        thread_id,
        author_id,
        author_username,
        author_is_bot,
        content,
        attachments,
        referenced_message_id,
        quoted_reference,
    })
}

fn parse_message_update(d: &Value) -> Result<GatewayDispatch, GatewayError> {
    let message_id = d
        .get("id")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.id"))?
        .to_owned();
    Ok(GatewayDispatch::MessageUpdate {
        message_id,
        content: d.get("content").and_then(Value::as_str).map(str::to_owned),
        author_username: d
            .get("author")
            .and_then(|author| author.get("username"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        author_is_bot: d
            .get("author")
            .and_then(|author| author.get("bot"))
            .and_then(Value::as_bool),
    })
}

fn parse_interaction_create(d: &Value) -> Result<DiscordGatewayInteraction, GatewayError> {
    let interaction_id = d
        .get("id")
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.id"))?
        .to_owned();
    let application_id = d
        .get("application_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let interaction_token = d
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let kind = d.get("type").and_then(Value::as_u64).unwrap_or(0) as u8;
    let guild_id = d.get("guild_id").and_then(Value::as_str).map(str::to_owned);
    let channel_id = d
        .get("channel_id")
        .and_then(Value::as_str)
        .or_else(|| {
            d.get("channel")
                .and_then(|c| c.get("id"))
                .and_then(Value::as_str)
        })
        .map(str::to_owned);
    let channel_name = d
        .get("channel")
        .and_then(|c| non_empty_trimmed_str(c, "name"))
        .map(str::to_owned);

    let user = d
        .get("member")
        .and_then(|m| m.get("user"))
        .or_else(|| d.get("user"));
    let user_id = user
        .and_then(|u| u.get("id"))
        .and_then(Value::as_str)
        .ok_or(GatewayError::MissingField("d.user.id"))?
        .to_owned();
    let username = resolve_display_username(d, user);
    let user_is_bot = user
        .and_then(|u| u.get("bot"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let data = d.get("data");
    let command_name = data
        .and_then(|x| x.get("name"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let custom_id = data
        .and_then(|x| x.get("custom_id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let text =
        extract_gateway_interaction_text(kind, data, command_name.as_deref(), custom_id.as_deref());
    let attachments = data
        .and_then(|x| x.get("resolved"))
        .and_then(|r| r.get("attachments"))
        .and_then(Value::as_object)
        .map(|map| map.values().filter_map(parse_attachment).collect())
        .unwrap_or_default();

    Ok(DiscordGatewayInteraction {
        interaction_id,
        application_id,
        interaction_token,
        kind,
        guild_id,
        guild_name: None,
        channel_id,
        channel_name,
        user_id,
        username,
        user_is_bot,
        command_name,
        custom_id,
        text,
        attachments,
    })
}

fn collect_gateway_option_tokens(options: &[Value], depth: usize, out: &mut Vec<String>) {
    if depth > 4 {
        return;
    }
    for opt in options {
        let opt_type = opt.get("type").and_then(Value::as_u64).unwrap_or(0);
        if opt_type == 1 || opt_type == 2 {
            if let Some(name) = non_empty_trimmed_str(opt, "name") {
                out.push(name.to_owned());
            }
            if let Some(sub) = opt.get("options").and_then(Value::as_array) {
                collect_gateway_option_tokens(sub, depth + 1, out);
            }
            continue;
        }
        if opt_type == 11 {
            continue;
        }
        if let Some(val) = opt.get("value") {
            match val {
                Value::String(s) if !s.trim().is_empty() => out.push(s.trim().to_owned()),
                Value::Number(n) => out.push(n.to_string()),
                Value::Bool(b) => out.push(if *b { "true" } else { "false" }.to_owned()),
                _ => {}
            }
        }
    }
}

fn extract_gateway_interaction_text(
    kind: u8,
    data: Option<&Value>,
    command_name: Option<&str>,
    custom_id: Option<&str>,
) -> Option<String> {
    if kind == 2 {
        let cmd = command_name.map(str::trim).filter(|s| !s.is_empty())?;
        let mut tokens = vec![format!("/{cmd}")];
        if let Some(opts) = data
            .and_then(|x| x.get("options"))
            .and_then(Value::as_array)
        {
            collect_gateway_option_tokens(opts, 0, &mut tokens);
        }
        return Some(tokens.join(" "));
    }
    if kind == 3 {
        let mut parts = Vec::new();
        if let Some(cid) = custom_id.map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(cid.to_owned());
        }
        if let Some(vals) = data.and_then(|x| x.get("values")).and_then(Value::as_array) {
            for v in vals {
                if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    parts.push(s.to_owned());
                }
            }
        }
        return (!parts.is_empty()).then(|| parts.join(" "));
    }
    custom_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
