//! Rank the conversations themselves. Startup, model selection and indexing all touch cards.
use super::*;
use goat2_contracts::{Actor, BotRole, LogEvent, NotificationSource, ThreadId};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rank {
    pub(super) latest: u64,
    pub(super) main: u64,
    pub(super) members: usize,
}

pub(super) fn winner<'a>(founder: &str, ranks: &[(&'a str, Rank)]) -> Option<&'a str> {
    ranks
        .iter()
        .max_by_key(|(id, rank)| (*rank, *id == founder, std::cmp::Reverse(*id)))
        .map(|(id, _)| *id)
}

/// since: when this Hub first wrote under a pending grant. A person's clear from then on is activity
/// itself, and a routine's fresh session hides nothing a person did from then on. Otherwise the older
/// bots the grant brings would replace messages that were accepted after it.
fn last_activity(host: &Host, thread: &ThreadId, now: u64, since: Option<u64>) -> Result<u64> {
    let store = host.store();
    let mut cleared = false;
    let mut before = store.last_seq(thread).ok_or("missing bot history")? + 1;
    while before > 1 {
        let (lines, _) = store
            .read_page(thread, before, 256)
            .map_err(|e| e.to_string())?;
        let first = lines.first().ok_or("incomplete bot history")?.seq;
        if first >= before {
            return Err("bot history did not advance".into());
        }
        before = first;
        for line in lines.into_iter().rev() {
            let genuine = match line.event {
                LogEvent::InputAccepted(input) => input.from.is_human(),
                LogEvent::UserNotified(note) => {
                    note.kind == goat2_contracts::NotifyKind::Result
                        && note.source == Some(NotificationSource::Session)
                }
                // The prior context is deliberately cleared, including for ranking.
                LogEvent::SessionCleared(_) if since.is_none() => return Ok(0),
                LogEvent::SessionCleared(clear) => {
                    let person = clear.cleared_by != Some(Actor::System);
                    cleared |= !person;
                    person
                }
                _ => false,
            };
            if genuine || cleared {
                let timestamp = chrono::DateTime::parse_from_rfc3339(&line.at)
                    .map_err(|_| "invalid bot activity timestamp")?
                    .timestamp_millis();
                let ms = u64::try_from(timestamp).map_err(|_| "invalid bot activity clock")?;
                if cleared && since.is_some_and(|since| ms < since) {
                    return Ok(0);
                }
                if !genuine {
                    continue;
                }
                if ms > now.saturating_add(goat2_control::state::MAX_BRAIN_SKEW_MS) {
                    return Err("bot activity clock is ahead".into());
                }
                return Ok(ms);
            }
        }
    }
    Ok(0)
}

pub(super) fn roster(host: &Host, me: &str) -> BTreeMap<String, String> {
    host.bots_snapshot()
        .into_iter()
        .filter(|bot| bot.archived_at.is_none() && !crate::bot::pool_sync::is_standin(&bot.bot_id))
        .map(|bot| (format!("{me}/{}", bot.bot_id), bot.bot_id.to_string()))
        .collect()
}

pub(super) async fn activity(host: &Host, roster: BTreeMap<String, String>) -> Result<Rank> {
    activity_since(host, roster, None).await
}

/// [activity] of a Hub with a pending grant, see [last_activity].
pub(super) async fn activity_since(
    host: &Host,
    roster: BTreeMap<String, String>,
    since: Option<u64>,
) -> Result<Rank> {
    let h = host.clone();
    tokio::task::spawn_blocking(move || {
        let mut rank = Rank::default();
        let now = pool_brain::now_ms();
        for id in roster.values() {
            let bot = h
                .bot(&goat2_contracts::BotId::new(id.clone()))
                .ok_or("unknown Hub bot")?;
            if bot.archived_at.is_some() {
                continue;
            }
            let main = bot.role == BotRole::Main;
            if !main {
                rank.members += 1;
            }
            for thread in std::iter::once(&bot.session_thread_id)
                .chain(bot.chat_tabs.iter().map(|tab| &tab.thread_id))
            {
                let ms = last_activity(&h, thread, now, since)?;
                rank.latest = rank.latest.max(ms);
                if main {
                    rank.main = rank.main.max(ms);
                }
            }
        }
        Ok(rank)
    })
    .await
    .map_err(|_| "bot activity scan interrupted")?
}
