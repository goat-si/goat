//! Addressing a message to one of this machine's bots by name or id: the candidate model, the active-bot rule and the
//! "Reachable bots" notice shared by Slack channel routing ([crate::slack_oauth::resolve_channel_bot_route]) and a
//! person's bot-chat message addressed to another bot (host `send_input` with a `bot` composer record).

use std::collections::HashMap;

use goat2_contracts::{
    AgentSurfaceErrorCode, BotId, BotProfile, CommandError, ComposerContextRecord, ThreadId,
};

/// At most this many bot names in a "Reachable bots" notice.
pub const MAX_REACHABLE_BOTS_NOTICE: usize = 12;

/// One bot a message could be addressed to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRouteCandidate {
    pub bot_id: BotId,
    pub name: String,
    pub archived: bool,
    pub hidden: bool,
    pub ready: bool,
}

impl BotRouteCandidate {
    /// Whether a message may be delivered to this bot now.
    pub fn is_active(&self) -> bool {
        !self.archived && !self.hidden && self.ready
    }
}

pub(crate) fn norm_key(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

pub fn format_reachable_bots_notice(bots: &[BotRouteCandidate]) -> String {
    let mut active: Vec<_> = bots
        .iter()
        .filter(|b| !b.archived && !b.hidden && b.ready)
        .collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for b in &active {
        *counts.entry(norm_key(&b.name)).or_default() += 1;
    }
    active.sort_by(|a, b| {
        norm_key(&a.name)
            .cmp(&norm_key(&b.name))
            .then_with(|| a.bot_id.as_str().cmp(b.bot_id.as_str()))
    });
    let labels: Vec<&str> = active
        .into_iter()
        .filter(|b| counts.get(&norm_key(&b.name)) == Some(&1))
        .take(MAX_REACHABLE_BOTS_NOTICE)
        .map(|b| {
            let t = b.name.trim();
            if t.is_empty() { b.bot_id.as_str() } else { t }
        })
        .collect();
    if labels.is_empty() {
        "Reachable bots: none.".into()
    } else {
        format!("Reachable bots: {}.", labels.join(", "))
    }
}

/// Where a message addressed to one bot by id goes, seen from the chat it was typed in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotTargetDecision<'a> {
    /// The addressed bot is the chat's own bot: the message stays where it was typed.
    Current,
    /// Deliver the message to this other bot.
    Route(&'a BotRouteCandidate),
    /// The addressed bot cannot take it (unknown, archived, hidden or not ready): say so, deliver nothing.
    Refuse(String),
}

/// Resolves `target_bot_id` (exact id) against this machine's `bots` for a message typed in `current_bot_id`'s chat.
/// Only an active bot takes a message; anything else is a visible refusal naming the reachable bots, never a fall back
/// to the current bot.
pub fn resolve_bot_target<'a>(
    target_bot_id: &str,
    current_bot_id: &str,
    bots: &'a [BotRouteCandidate],
) -> BotTargetDecision<'a> {
    let target = target_bot_id.trim();
    let found = bots.iter().find(|b| b.bot_id.as_str() == target);
    match found {
        Some(bot) if bot.is_active() && bot.bot_id.as_str() == current_bot_id => {
            BotTargetDecision::Current
        }
        Some(bot) if bot.is_active() => BotTargetDecision::Route(bot),
        _ => {
            let label = found
                .map(|b| b.name.trim())
                .filter(|name| !name.is_empty())
                .unwrap_or(target);
            BotTargetDecision::Refuse(format!(
                "Bot \"{label}\" is not available. {}",
                format_reachable_bots_notice(bots)
            ))
        }
    }
}

/// `send_input`'s refusal reason for a message addressed to a bot that cannot take it (unknown or archived).
pub const BOT_TARGET_UNAVAILABLE: &str = "bot_target_unavailable";

fn refusal(
    code: AgentSurfaceErrorCode,
    reason: &str,
    message: impl Into<String>,
) -> Box<CommandError> {
    Box::new(CommandError {
        code,
        reason: reason.to_owned(),
        message: message.into(),
        retryable: false,
        details: None,
    })
}

/// A person's bot-chat `send_input` addressed to a bot by the composer's `bot` record (owner decision 2026-12-13):
/// the thread it goes to and the context records left once that record is consumed. `bots` are this machine's bots,
/// `thread` the chat it was typed in. Without a `bot` record nothing changes. With one, the message must be typed in
/// a chat of a bot that is not archived; it stays there when the record names that bot, goes to the named bot's
/// session thread when that bot is active, and is refused with [BOT_TARGET_UNAVAILABLE] (naming the reachable bots)
/// otherwise, never delivered to the current bot instead. The host then runs every other `send_input` check on the
/// thread it goes to, so a routed message gets what a message typed in the target's own chat gets.
pub fn route_bot_target(
    bots: &[BotProfile],
    thread: ThreadId,
    records: Vec<ComposerContextRecord>,
) -> Result<(ThreadId, Vec<ComposerContextRecord>), Box<CommandError>> {
    let Some(target) = records
        .iter()
        .find_map(|r| r.bot_target().map(str::to_owned))
    else {
        return Ok((thread, records));
    };
    if records
        .iter()
        .any(|r| r.bot_target().is_some_and(|other| other != target))
    {
        return Err(refusal(
            AgentSurfaceErrorCode::InvalidRequest,
            "invalid_request",
            "a message goes to one bot at a time",
        ));
    }
    let records: Vec<_> = records
        .into_iter()
        .filter(|r| r.bot_target().is_none())
        .collect();
    let Some(source) = bots.iter().find(|bot| bot.owns_chat(&thread)) else {
        return Err(refusal(
            AgentSurfaceErrorCode::InvalidRequest,
            "invalid_request",
            "a message is addressed to a bot only from a bot chat",
        ));
    };
    if source.archived_at.is_some() {
        return Err(refusal(
            AgentSurfaceErrorCode::PermissionDenied,
            "not_allowed",
            "this bot is archived; restore it before sending messages",
        ));
    }
    let candidates: Vec<BotRouteCandidate> = bots
        .iter()
        .map(|bot| BotRouteCandidate {
            bot_id: bot.bot_id.clone(),
            name: bot.name.clone(),
            archived: bot.archived_at.is_some(),
            // A GOAT 2 bot is hidden by nothing but archiving, and ready while it is listed.
            hidden: false,
            ready: true,
        })
        .collect();
    match resolve_bot_target(&target, source.bot_id.as_str(), &candidates) {
        BotTargetDecision::Current => Ok((thread, records)),
        BotTargetDecision::Route(to) => bots
            .iter()
            .find(|bot| bot.bot_id == to.bot_id)
            .map(|bot| (bot.session_thread_id.clone(), records))
            .ok_or_else(|| {
                refusal(
                    AgentSurfaceErrorCode::NotFound,
                    BOT_TARGET_UNAVAILABLE,
                    "the bot is gone",
                )
            }),
        BotTargetDecision::Refuse(message) => Err(refusal(
            AgentSurfaceErrorCode::NotFound,
            BOT_TARGET_UNAVAILABLE,
            message,
        )),
    }
}

/// A `send_input`'s context records routed by [route_bot_target], then checked like every composer record list.
pub fn route_send_input(
    bots: &[BotProfile],
    thread: ThreadId,
    records: Option<Vec<ComposerContextRecord>>,
) -> Result<(ThreadId, Vec<ComposerContextRecord>), Box<CommandError>> {
    let (thread, records) = route_bot_target(bots, thread, records.unwrap_or_default())?;
    goat2_contracts::validate_composer_context_records(&records).map_err(|msg| {
        refusal(
            AgentSurfaceErrorCode::InvalidRequest,
            "invalid_request",
            msg,
        )
    })?;
    Ok((thread, records))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bot(id: &str, name: &str, archived: bool) -> BotRouteCandidate {
        BotRouteCandidate {
            bot_id: BotId::new(id),
            name: name.into(),
            archived,
            hidden: false,
            ready: true,
        }
    }

    #[test]
    fn a_target_routes_to_an_active_other_bot_stays_for_the_own_bot_and_refuses_the_rest() {
        let bots = [
            bot("goat", "GOAT", false),
            bot("shuffle", "셔플", false),
            bot("old", "Old bot", true),
        ];
        assert_eq!(
            resolve_bot_target("goat", "goat", &bots),
            BotTargetDecision::Current
        );
        assert_eq!(
            resolve_bot_target("shuffle", "goat", &bots),
            BotTargetDecision::Route(&bots[1])
        );
        assert_eq!(
            resolve_bot_target("goat", "shuffle", &bots),
            BotTargetDecision::Route(&bots[0])
        );
        assert_eq!(
            resolve_bot_target("old", "goat", &bots),
            BotTargetDecision::Refuse(
                "Bot \"Old bot\" is not available. Reachable bots: GOAT, 셔플.".into()
            )
        );
        assert_eq!(
            resolve_bot_target("ghost", "goat", &bots),
            BotTargetDecision::Refuse(
                "Bot \"ghost\" is not available. Reachable bots: GOAT, 셔플.".into()
            )
        );
        // Ids match exactly: a name or a differently cased id is not an id.
        assert!(matches!(
            resolve_bot_target("SHUFFLE", "goat", &bots),
            BotTargetDecision::Refuse(_)
        ));
        assert!(matches!(
            resolve_bot_target("셔플", "goat", &bots),
            BotTargetDecision::Refuse(_)
        ));
    }
}
