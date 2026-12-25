//! A connected channel credential belongs to the local owner. A linked sender,
//! a child of a shared conversation or a constrained bot cannot borrow it.
use super::*;
use goat2_contracts::BotSessionCapabilities;
use goat2_host_channels::unified_manager::UnifiedBotChannelsManager;
use goat2_host_kit::fenced_files::FencedCaller;

fn allowed(path: &str, caps: BotSessionCapabilities, owner: bool) -> bool {
    owner
        && caps.chats
        && (caps.history
            || !matches!(
                path,
                "discord.history" | "discord.thread_read" | "telegram.history"
            ))
}

fn authorize_caller(
    host: &Host,
    caller: &Caller,
    path: &str,
) -> Result<std::sync::Arc<UnifiedBotChannelsManager>, Box<SurfaceResult>> {
    // P0-05: internal board work reaches no connected channel.
    if goat2_host_bot::bot::board_collab::is_internal_run(host, &caller.run_id) {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "internal_board_run",
            "This run is internal board work between bots: it does not use connected channels.",
            false,
        )));
    }
    let mut notes = goat2_host_channels::slack::tools::SlackLineage::default();
    let (caps, external) = crate::bot::capabilities::walk_capabilities(
        host,
        &caller.thread_id,
        false,
        Some(&mut notes),
    );
    let who = notes.caller(!external);
    let discord = goat2_contracts::is_discord_tool_path(path);
    if !allowed(path, caps, who.owner && who.lineage_connections.is_empty()) {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            if discord {
                "discord_owner_only"
            } else {
                "telegram_owner_only"
            },
            "Use channel tools from an owner conversation with the necessary chat and history permissions.",
            false,
        )));
    }
    host.bot_channels()
        .filter(|_| host.bot_channels_enabled())
        .ok_or_else(|| {
            Box::new(SurfaceResult::err(
                ErrorCode::Unavailable,
                if discord {
                    "discord_not_connected"
                } else {
                    "telegram_not_connected"
                },
                "Channel tools are unavailable on this host.",
                false,
            ))
        })
}

pub(super) async fn channel_action(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> Result<String, SurfaceResult> {
    let channels = authorize_caller(host, caller, path).map_err(|r| *r)?;
    if goat2_contracts::is_discord_tool_path(path) {
        channels
            .discord_tools()
            .authorize(path, args)
            .await
            .map_err(discord_error)
    } else {
        channels
            .telegram_tools()
            .authorize(path, args)
            .await
            .map_err(telegram_error)
    }
}

pub(super) async fn run(host: &Host, caller: &Caller, path: &str, args: Value) -> SurfaceResult {
    let channels = match authorize_caller(host, caller, path) {
        Ok(manager) => manager,
        Err(refusal) => return *refusal,
    };
    let fenced = FencedCaller::of(caller.thread_id.as_str());
    if goat2_contracts::is_discord_tool_path(path) {
        channels
            .discord_tools()
            .for_caller(fenced)
            .run(true, path, args)
            .await
            .map_or_else(discord_error, SurfaceResult::ok)
    } else {
        channels
            .telegram_tools()
            .for_caller(fenced)
            .run(true, path, args)
            .await
            .map_or_else(telegram_error, SurfaceResult::ok)
    }
}

fn discord_error(e: goat2_host_channels::discord::tools::DiscordToolError) -> SurfaceResult {
    let mut error = SurfaceError::new(e.surface_code(), e.code, e.message, e.retryable);
    error.details = e.details;
    SurfaceResult::Error { error }
}

fn telegram_error(e: goat2_host_channels::telegram::tools::TelegramToolError) -> SurfaceResult {
    let mut error = SurfaceError::new(e.surface_code(), e.code, e.message, e.retryable);
    error.details = e.details;
    SurfaceResult::Error { error }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_tools_respect_both_capability_ceilings() {
        let mut caps = BotSessionCapabilities::PERSONAL_CAPABILITIES;
        for path in [
            "discord.send",
            "telegram.send",
            "discord.history",
            "telegram.history",
        ] {
            assert!(!allowed(path, caps, false));
            assert!(allowed(path, caps, true));
            assert!(!allowed(
                path,
                BotSessionCapabilities {
                    chats: false,
                    ..caps
                },
                true
            ));
        }
        caps.history = false;
        for path in ["discord.history", "discord.thread_read", "telegram.history"] {
            assert!(!allowed(path, caps, true));
        }
    }
}
