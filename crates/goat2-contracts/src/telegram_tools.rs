//! Host-local Telegram Bot API tools, gated on an enabled chat binding or BYOB bot.
pub const TELEGRAM_TOOL_PATHS: [&str; 9] = [
    "telegram.chats_list",
    "telegram.chat_info",
    "telegram.administrators",
    "telegram.members_count",
    "telegram.history",
    "telegram.send",
    "telegram.reply",
    "telegram.react",
    "telegram.upload",
];

/// Whether `path` is a Telegram tool.
pub fn is_telegram_tool_path(path: &str) -> bool {
    TELEGRAM_TOOL_PATHS.contains(&path)
}

/// What this host's Telegram connections turn on for agents. The default lists no Telegram tool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TelegramToolGate {
    pub connected: bool,
}

impl TelegramToolGate {
    /// Why every Telegram tool is unavailable now, or None.
    pub fn refusal(self) -> Option<crate::SlackToolRefusal> {
        (!self.connected).then_some(crate::SlackToolRefusal {
            code: "telegram_not_connected",
            message: "Telegram is not connected on this host.",
        })
    }

    /// Whether `path` is a Telegram tool this gate keeps from agents.
    pub fn hides(self, path: &str) -> bool {
        is_telegram_tool_path(path) && !self.connected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unconnected_hides_every_telegram_tool_and_nothing_else() {
        let off = TelegramToolGate::default();
        for path in TELEGRAM_TOOL_PATHS {
            assert!(off.hides(path), "{path}");
        }
        assert_eq!(
            off.refusal().map(|r| r.code),
            Some("telegram_not_connected")
        );
        assert!(!off.hides("slack.reply") && !off.hides("thread.read"));
        let on = TelegramToolGate { connected: true };
        assert!(TELEGRAM_TOOL_PATHS.iter().all(|p| !on.hides(p)));
        assert_eq!(on.refusal(), None);
    }
}
