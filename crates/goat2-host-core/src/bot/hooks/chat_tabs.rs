//! Host-core's side of `crate::bot::chat_tabs` (goat2-host-bot).

use goat2_contracts::{BotChatTabAction, BotId};

use crate::api::CommandReply;
use crate::core::Host;

pub(crate) async fn bot_chat_tab(
    host: &Host,
    bot_id: &BotId,
    action: BotChatTabAction,
) -> CommandReply {
    host.bot_runtime().bot_chat_tab(host, bot_id, action).await
}
