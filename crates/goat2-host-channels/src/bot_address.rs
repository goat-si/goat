//! Addressing a message to one of this machine's bots by name or id: the candidate model, the active-bot rule and the
//! "Reachable bots" notice used by Slack channel routing ([crate::slack_oauth::resolve_channel_bot_route]).

use std::collections::HashMap;

use goat2_contracts::BotId;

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
