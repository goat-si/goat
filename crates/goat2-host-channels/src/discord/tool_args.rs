use super::{DiscordToolError, Value};

pub(super) fn decimal(id: &str) -> bool {
    !id.is_empty()
        && id.parse::<u64>().is_ok()
        && !id.starts_with('0')
        && id.bytes().all(|b| b.is_ascii_digit())
}

// Match the Worker reaction grammar before constructing a REST path.
fn reaction(s: &str) -> bool {
    if let Some((name, id)) = s.split_once(':') {
        return (1..=32).contains(&name.len())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && decimal(id);
    }
    static EMOJI: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\A[\p{Emoji}\p{Emoji_Component}]{1,64}\z").ok()
    });
    s.chars().any(|c| !c.is_ascii()) && EMOJI.as_ref().is_some_and(|re| re.is_match(s))
}

/// Check the whole request before any provider calls. No caller-supplied object is
/// forwarded to the bridge. Only fields selected by the operation are copied.
pub(super) fn validate(path: &str, args: &Value) -> Result<(), DiscordToolError> {
    let invalid = DiscordToolError::invalid;
    let (required, optional): (&[&str], &[&str]) = match path {
        "discord.guilds_list" => (&[], &[]),
        "discord.guild_info" => (&[], &["guildId"]),
        "discord.channels_list" => (&[], &["guildId", "query", "includeThreads", "includeDms"]),
        "discord.channel_info" => (&["channelId"], &[]),
        "discord.members_list" => (&[], &["guildId", "query", "limit", "after"]),
        "discord.user_lookup" => (&[], &["guildId", "userId", "query"]),
        "discord.history" => (&["channelId"], &["limit", "before", "after"]),
        "discord.thread_read" => (&["threadId"], &["limit"]),
        "discord.send" => (
            &["text", "clientRequestId"],
            &["channelId", "userId", "replyToMessageId"],
        ),
        "discord.reply" => (
            &["channelId", "text", "replyToMessageId", "clientRequestId"],
            &[],
        ),
        "discord.react" => (
            &["channelId", "messageId", "emoji", "clientRequestId"],
            &["remove"],
        ),
        "discord.thread_create" => (&["channelId", "messageId", "name", "clientRequestId"], &[]),
        "discord.upload" => (&["channelId", "path", "clientRequestId"], &["caption"]),
        _ => return Err(invalid("Unknown Discord tool.")),
    };
    let a = args
        .as_object()
        .ok_or_else(|| invalid("Expected an object."))?;
    if required.iter().any(|k| !a.contains_key(*k)) {
        return Err(invalid("Missing required Discord argument."));
    }
    for (k, v) in a {
        let k = k.as_str();
        if k != "connectionId" && !required.contains(&k) && !optional.contains(&k) {
            return Err(invalid("Unknown Discord argument."));
        }
        let valid = match k {
            "limit" => v.as_u64().is_some_and(|n| (1..=100).contains(&n)),
            "includeThreads" | "includeDms" | "remove" => v.is_boolean(),
            "emoji" => v.as_str().is_some_and(reaction),
            "guildId" | "channelId" | "threadId" | "userId" | "messageId" | "replyToMessageId"
            | "before" | "after" => v.as_str().is_some_and(decimal),
            _ => v.as_str().is_some_and(|s| {
                let max = match k {
                    "connectionId" => 64,
                    "clientRequestId" => 200,
                    "caption" => 1024,
                    "text" => 8000,
                    "path" => 4096,
                    _ => 100,
                };
                !s.trim().is_empty() && s.chars().count() <= max
            }),
        };
        if !valid {
            return Err(invalid("Invalid Discord argument."));
        }
    }
    if path == "discord.send" && a.contains_key("userId") == a.contains_key("channelId") {
        return Err(invalid("Provide exactly one of channelId or userId."));
    }
    if path == "discord.user_lookup" && a.contains_key("userId") == a.contains_key("query") {
        return Err(invalid("Provide exactly one of userId or query."));
    }
    if a.contains_key("after") && (a.contains_key("before") || a.contains_key("query")) {
        return Err(invalid("Conflicting pagination arguments."));
    }
    Ok(())
}
