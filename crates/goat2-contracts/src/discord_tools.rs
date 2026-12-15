//! Discord agent tools (`catalog/discord.json` in goat2-host-mcp-catalog): list servers'
//! channels, active threads and known direct messages, look up members, read a channel or
//! thread, send to a channel, thread or person, and react.
//!
//! - No enabled Discord connection with BYOB credentials or a managed binding on this host: no Discord tool is listed,
//!   described or callable.
//! - Connected: every tool is listed; each runs only for an owner caller (a GOAT thread whose
//!   lineage crosses no external boundary). Discord and Telegram conversations and their
//!   children are external, because one conversation thread serves several senders.

/// Every Discord tool path, in catalog order.
pub const DISCORD_TOOL_PATHS: [&str; 13] = [
    "discord.channels_list",
    "discord.members_list",
    "discord.user_lookup",
    "discord.history",
    "discord.thread_read",
    "discord.send",
    "discord.react",
    "discord.guilds_list",
    "discord.guild_info",
    "discord.channel_info",
    "discord.reply",
    "discord.upload",
    "discord.thread_create",
];

/// Whether `path` is a Discord tool.
pub fn is_discord_tool_path(path: &str) -> bool {
    DISCORD_TOOL_PATHS.contains(&path)
}

/// What this host's Discord connections turn on for agents. The default lists no Discord tool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiscordToolGate {
    pub connected: bool,
}

impl DiscordToolGate {
    /// Why every Discord tool is unavailable now, or None.
    pub fn refusal(self) -> Option<crate::SlackToolRefusal> {
        (!self.connected).then_some(crate::SlackToolRefusal {
            code: "discord_not_connected",
            message: "Discord is not connected on this host.",
        })
    }

    /// Whether `path` is a Discord tool this gate keeps from agents.
    pub fn hides(self, path: &str) -> bool {
        is_discord_tool_path(path) && !self.connected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unconnected_hides_every_discord_tool_and_nothing_else() {
        let off = DiscordToolGate::default();
        for path in DISCORD_TOOL_PATHS {
            assert!(off.hides(path), "{path}");
        }
        assert_eq!(off.refusal().map(|r| r.code), Some("discord_not_connected"));
        assert!(!off.hides("slack.reply") && !off.hides("thread.read"));
        let on = DiscordToolGate { connected: true };
        assert!(DISCORD_TOOL_PATHS.iter().all(|p| !on.hides(p)));
        assert_eq!(on.refusal(), None);
    }
}
