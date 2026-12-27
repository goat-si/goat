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

/// Where each chat's log ended when this Hub first wrote under a pending grant.
pub(super) type Granted = BTreeMap<ThreadId, u64>;

/// What a person did past granted ranks above any other computer's bots, whatever its clock says, and
/// a clear is one of those acts. A routine's fresh session past it hides none of them. Otherwise the
/// older bots the grant brings would replace messages that were accepted after it.
fn last_activity(
    host: &Host,
    thread: &ThreadId,
    now: u64,
    granted: Option<&Granted>,
) -> Result<u64> {
    let store = host.store();
    let granted = granted.map_or(u64::MAX, |ends| ends.get(thread).copied().unwrap_or(0));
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
            let since = line.seq > granted;
            if cleared && !since {
                return Ok(0);
            }
            let genuine = match line.event {
                LogEvent::InputAccepted(input) => input.from.is_human(),
                LogEvent::UserNotified(note) => {
                    note.kind == goat2_contracts::NotifyKind::Result
                        && note.source == Some(NotificationSource::Session)
                }
                // The prior context is deliberately cleared, including for ranking.
                LogEvent::SessionCleared(_) if !since => return Ok(0),
                LogEvent::SessionCleared(clear) => {
                    cleared = true;
                    clear.cleared_by != Some(Actor::System)
                }
                _ => false,
            };
            if genuine && since {
                return Ok(u64::MAX);
            }
            if genuine {
                let timestamp = chrono::DateTime::parse_from_rfc3339(&line.at)
                    .map_err(|_| "invalid bot activity timestamp")?
                    .timestamp_millis();
                let ms = u64::try_from(timestamp).map_err(|_| "invalid bot activity clock")?;
                if ms > now.saturating_add(goat2_control::state::MAX_BRAIN_SKEW_MS) {
                    return Err("bot activity clock is ahead".into());
                }
                return Ok(ms);
            }
        }
    }
    Ok(0)
}

fn threads(bot: &goat2_contracts::BotProfile) -> impl Iterator<Item = &ThreadId> {
    std::iter::once(&bot.session_thread_id).chain(bot.chat_tabs.iter().map(|tab| &tab.thread_id))
}

/// Where the logs of these bots end now.
pub(super) fn ends(host: &Host, roster: &BTreeMap<String, String>) -> Granted {
    let bots = roster
        .values()
        .filter_map(|id| host.bot(&goat2_contracts::BotId::new(id.clone())));
    let store = host.store();
    bots.flat_map(|bot| threads(&bot).cloned().collect::<Vec<_>>())
        .filter_map(|thread| store.last_seq(&thread).map(|seq| (thread, seq)))
        .collect()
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
    granted: Option<Granted>,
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
            for thread in threads(&bot) {
                let ms = last_activity(&h, thread, now, granted.as_ref())?;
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
