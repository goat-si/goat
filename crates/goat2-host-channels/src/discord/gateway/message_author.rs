use super::{DiscordGatewayInteraction, DiscordGatewayMessage, GatewaySessionState, Value};
use crate::discord::bot_mentions::question;

pub(super) fn classify(d: &Value, author: &Value) -> (bool, String) {
    let author_is_bot = d.get("webhook_id").is_some()
        || author.get("bot").and_then(Value::as_bool).unwrap_or(false);
    let content = d
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    // Require Discord to resolve the leading mention on the new message itself.
    let content = if author_is_bot
        && (d.get("webhook_id").is_some()
            || d.get("type").and_then(Value::as_u64) != Some(0)
            || !d
                .get("mentions")
                .and_then(Value::as_array)
                .is_some_and(|users| {
                    users.iter().any(|user| {
                        user.get("id")
                            .and_then(Value::as_str)
                            .is_some_and(|id| question(&content, id).is_some())
                    })
                })) {
        String::new()
    } else {
        content
    };
    (author_is_bot, content)
}

impl GatewaySessionState {
    pub fn should_drop_message(&self, msg: &DiscordGatewayMessage) -> bool {
        (msg.author_is_bot
            && (msg.guild_id.is_none()
                || msg.referenced_message_id.is_some()
                || msg.thread_id.is_some()
                || !msg.attachments.is_empty()
                || self
                    .bot_user_id
                    .as_deref()
                    .and_then(|id| question(&msg.content, id))
                    .is_none()))
            || self
                .bot_user_id
                .as_deref()
                .is_some_and(|id| id == msg.author_id)
    }

    pub fn should_drop_interaction(&self, inter: &DiscordGatewayInteraction) -> bool {
        inter.user_is_bot
            || self
                .bot_user_id
                .as_deref()
                .is_some_and(|id| id == inter.user_id)
    }
}
