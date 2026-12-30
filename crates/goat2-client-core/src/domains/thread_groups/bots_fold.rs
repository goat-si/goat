//! Dispatching-bot lineage resolution and pure post-run Bots fold hold state machine.

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use super::bot_visibility::{BotRosterEntry, BotVisibilityThread};
use super::thread_ref::{machine_raw_key, raw_thread_id};

/// Default post-run hold duration (ms) keeping a finished bot coding thread in the Bots fold
/// briefly so the fold does not blink between back-to-back turns (`BOT_CODING_HOLD_MS`).
pub const BOT_CODING_HOLD_MS: i64 = 2_500;

/// Maximum BFS hops when resolving the dispatching bot along a thread's parent/launch lineage.
const MAX_DISPATCHING_BOT_STEPS: usize = 32;

/// Result of resolving which bot dispatched a folded bot coding thread.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchingBotResolution {
    /// Exact roster bot matched along the thread's lineage (`None` if no bot matched).
    pub exact_bot_id: Option<String>,
    /// Resolved bot ID after falling back to the main bot (`is_main`, `"bot-main"`, `"goat"`, or first).
    pub resolved_bot_id: Option<String>,
    /// The machine of the resolved bot, because its id alone does not say whose face to draw.
    pub resolved_bot_machine_id: Option<String>,
    /// Display name for the row subtitle (falls back to `"GOAT"`).
    pub bot_name: String,
}

/// One entry in the pure post-run Bots fold hold state machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotsFoldHoldEntry {
    pub thread_id: String,
    /// `None` while the thread is actively running; `Some(epoch_ms)` once the run ended.
    pub hold_until_ms: Option<i64>,
}

/// The bot itself, or its canonical stand-in when no bot matched.
fn resolution(
    matched: Option<&BotRosterEntry>,
    fallback: Option<&BotRosterEntry>,
) -> DispatchingBotResolution {
    let named = |bot: Option<&BotRosterEntry>| {
        bot.map(|b| b.name.trim())
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
    };
    let shown = matched.or(fallback);
    DispatchingBotResolution {
        exact_bot_id: matched.map(|b| b.id.clone()),
        resolved_bot_id: shown.map(|b| b.id.clone()),
        resolved_bot_machine_id: shown
            .map(|b| b.machine_id.clone())
            .filter(|m| !m.is_empty()),
        bot_name: named(matched)
            .or_else(|| named(fallback))
            .unwrap_or_else(|| "GOAT".to_owned()),
    }
}

/// Resolves the dispatching bot for a folded bot coding thread by walking its launch / parent
/// lineage (BFS, max 32 steps), checking direct `bot_id` first and then `active_thread_id`,
/// with canonical main-bot fallback (`is_main`, `"bot-main"`, `"goat"`, or first).
///
/// A bot id is unique only on its own machine. An id that several machines have, and the machine of the thread has not,
/// decides only when nothing else on the way does.
pub fn resolve_dispatching_bot(
    thread_id: &str,
    all_threads: &[BotVisibilityThread],
    bots: &[BotRosterEntry],
) -> DispatchingBotResolution {
    let start_machine = all_threads
        .iter()
        .find(|t| t.id == thread_id)
        .map(|t| t.machine_id.as_str());
    let fallback_bot = bots
        .iter()
        .find(|b| b.is_main && Some(b.machine_id.as_str()) == start_machine)
        .or_else(|| bots.iter().find(|b| b.is_main))
        .or_else(|| bots.iter().find(|b| b.id == "bot-main" || b.id == "goat"))
        .or_else(|| bots.first());
    if bots.is_empty() {
        return resolution(None, None);
    }

    let mut by_id: HashMap<&str, &BotVisibilityThread> = HashMap::with_capacity(all_threads.len());
    let mut by_machine_raw: HashMap<String, &BotVisibilityThread> =
        HashMap::with_capacity(all_threads.len());
    for item in all_threads {
        by_id.insert(item.id.as_str(), item);
        by_machine_raw
            .entry(machine_raw_key(&item.machine_id, &raw_thread_id(&item.id)))
            .or_insert(item);
    }

    let Some(&start) = by_id.get(thread_id) else {
        return resolution(None, fallback_bot);
    };

    let mut seen: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<(String, String)> = VecDeque::new();
    queue.push_back((start.machine_id.clone(), start.id.clone()));
    let mut steps = 0usize;
    let mut unclear: Option<&BotRosterEntry> = None;

    while let Some((machine_id, candidate_id)) = queue.pop_front() {
        if steps >= MAX_DISPATCHING_BOT_STEPS {
            break;
        }
        let raw = raw_thread_id(&candidate_id);
        let visit_key = machine_raw_key(&machine_id, &raw);
        if !seen.insert(visit_key.clone()) {
            continue;
        }
        steps += 1;

        let current = by_id
            .get(candidate_id.as_str())
            .or_else(|| by_machine_raw.get(&visit_key))
            .copied()
            .or_else(|| (steps == 1).then_some(start));

        if let Some(cur) = current
            && let Some(direct_bot_id) = cur.bot_id.as_deref().filter(|s| !s.trim().is_empty())
        {
            let same_id: Vec<&BotRosterEntry> =
                bots.iter().filter(|b| b.id == direct_bot_id).collect();
            let own = same_id
                .iter()
                .find(|b| b.machine_id == cur.machine_id)
                .or_else(|| same_id.iter().find(|b| b.machine_id.is_empty()));
            match (own, same_id.as_slice()) {
                (Some(bot), _) | (None, [bot]) => return resolution(Some(bot), fallback_bot),
                (None, [first, ..]) => unclear = unclear.or(Some(first)),
                (None, []) => {}
            }
        }

        if let Some(matched) = bots.iter().find(|bot| {
            let Some(session) = bot
                .active_thread_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return false;
            };
            let session_raw = raw_thread_id(session);
            (bot.machine_id.is_empty() || bot.machine_id == machine_id)
                && (session == candidate_id || session_raw == raw)
        }) {
            return resolution(Some(matched), fallback_bot);
        }

        let Some(cur) = current else {
            continue;
        };
        if let Some(origin) = cur.launch_origin.as_ref()
            && !origin.thread_id.trim().is_empty()
        {
            let env = origin
                .environment_id
                .as_deref()
                .filter(|e| !e.trim().is_empty())
                .unwrap_or(&cur.machine_id);
            queue.push_back((env.to_owned(), origin.thread_id.clone()));
        }
        if let Some(parent) = cur
            .parent_thread_id
            .as_deref()
            .filter(|p| !p.trim().is_empty())
        {
            queue.push_back((cur.machine_id.clone(), parent.to_owned()));
        }
        if let Some(lineage_parent) = cur
            .lineage_parent_thread_id
            .as_deref()
            .filter(|p| !p.trim().is_empty())
            && cur.lineage_parent_thread_id != cur.parent_thread_id
            && cur.lineage_relationship.as_deref() == Some("subagent")
        {
            queue.push_back((cur.machine_id.clone(), lineage_parent.to_owned()));
        }
    }

    resolution(unclear, fallback_bot)
}

/// Updates the post-run Bots fold hold list given currently running bot coding thread IDs and `now_ms`.
///
/// Running IDs appear first (`hold_until_ms: None`), followed by previously held IDs that just stopped
/// and still have `until > now_ms`.
pub fn bots_fold_hold_note(
    current: &[BotsFoldHoldEntry],
    running_ids: &[String],
    now_ms: i64,
    hold_duration_ms: i64,
) -> Vec<BotsFoldHoldEntry> {
    let running_set: HashSet<&str> = running_ids.iter().map(String::as_str).collect();
    let duration = hold_duration_ms.max(0);
    let mut out = Vec::with_capacity(running_ids.len() + current.len());
    let mut seen_running = HashSet::with_capacity(running_ids.len());
    for id in running_ids {
        if seen_running.insert(id.as_str()) {
            out.push(BotsFoldHoldEntry {
                thread_id: id.clone(),
                hold_until_ms: None,
            });
        }
    }
    for entry in current {
        if running_set.contains(entry.thread_id.as_str()) {
            continue;
        }
        let until = entry
            .hold_until_ms
            .unwrap_or_else(|| now_ms.saturating_add(duration));
        // More than the whole time left means that the clock was set back.
        if until > now_ms && until.saturating_sub(now_ms) <= duration {
            out.push(BotsFoldHoldEntry {
                thread_id: entry.thread_id.clone(),
                hold_until_ms: Some(until),
            });
        }
    }
    out
}

/// Drops entries whose hold window has expired (`until <= now_ms`), and those that would last longer than a whole
/// hold, which means that the clock was set back.
pub fn bots_fold_hold_expire(current: &[BotsFoldHoldEntry], now_ms: i64) -> Vec<BotsFoldHoldEntry> {
    current
        .iter()
        .filter(|entry| {
            entry.hold_until_ms.is_none_or(|until| {
                now_ms < until && until.saturating_sub(now_ms) <= BOT_CODING_HOLD_MS
            })
        })
        .cloned()
        .collect()
}

/// Earliest expiration timestamp (ms) among held-but-ended entries, if any.
pub fn bots_fold_hold_next_expiry(current: &[BotsFoldHoldEntry]) -> Option<i64> {
    current.iter().filter_map(|e| e.hold_until_ms).min()
}
